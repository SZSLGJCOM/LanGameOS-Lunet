#requires -Version 5.1
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Initialize-LunetProcessRunner {
    if ('LanGame.LunetProcess' -as [type]) { return }
    Add-Type -TypeDefinition @'
using System;
using System.Diagnostics;
using System.IO;
using System.Text;
using System.Threading.Tasks;
namespace LanGame {
    public sealed class LunetProcessResult {
        public int ExitCode; public string Output; public string Error;
    }
    sealed class BoundedLogStream : Stream {
        readonly FileStream file; readonly long limit;
        public BoundedLogStream(string path, long maximumBytes) {
            file = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.Read);
            limit = maximumBytes;
        }
        public override bool CanRead { get { return false; } }
        public override bool CanSeek { get { return false; } }
        public override bool CanWrite { get { return true; } }
        public override long Length { get { return file.Length; } }
        public override long Position { get { return file.Position; } set { throw new NotSupportedException(); } }
        public override void Flush() { file.Flush(); }
        public override void Write(byte[] buffer, int offset, int count) {
            if (file.Position > limit - count) throw new IOException("Command log exceeded its " + limit + " byte bound; output is incomplete.");
            file.Write(buffer, offset, count);
        }
        public override int Read(byte[] buffer, int offset, int count) { throw new NotSupportedException(); }
        public override long Seek(long offset, SeekOrigin origin) { throw new NotSupportedException(); }
        public override void SetLength(long value) { throw new NotSupportedException(); }
        protected override void Dispose(bool disposing) { if (disposing) file.Dispose(); base.Dispose(disposing); }
    }
    public static class LunetProcess {
        static StreamWriter OpenLog(string path, long maximumBytes) {
            if (String.IsNullOrEmpty(path)) return null;
            return new StreamWriter(new BoundedLogStream(path, maximumBytes), new UTF8Encoding(false), 4096) { AutoFlush = true };
        }
        public static void StopOwnedTree(Process process) {
            if (process.HasExited) return;
            var killInfo = new ProcessStartInfo {
                FileName = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.System), "taskkill.exe"),
                Arguments = "/PID " + process.Id + " /T /F", UseShellExecute = false,
                CreateNoWindow = true, WindowStyle = ProcessWindowStyle.Hidden,
                RedirectStandardOutput = true, RedirectStandardError = true
            };
            using (var killer = Process.Start(killInfo)) {
                if (!killer.WaitForExit(5000)) { killer.Kill(); throw new TimeoutException("Owned command cleanup timed out."); }
                if (killer.ExitCode != 0 && !process.HasExited) throw new InvalidOperationException("Owned process-tree cleanup failed with exit " + killer.ExitCode);
            }
            if (!process.WaitForExit(5000)) throw new TimeoutException("Owned process did not terminate.");
        }
        static async Task Drain(StreamReader reader, StringBuilder output, StreamWriter log, TextWriter forward) {
            var chunk = new char[4096];
            int read;
            while ((read = await reader.ReadAsync(chunk, 0, chunk.Length).ConfigureAwait(false)) != 0) {
                if (log != null) log.Write(chunk, 0, read);
                if (forward != null) { forward.Write(chunk, 0, read); forward.Flush(); }
                lock (output) {
                    int available = 65536 - output.Length;
                    if (available > 0) output.Append(chunk, 0, Math.Min(available, read));
                }
            }
        }
        public static LunetProcessResult Run(ProcessStartInfo info, string input, int timeoutMs,
            string outputLogPath, string errorLogPath, long maximumLogBytes, bool forwardOutput, bool forwardError) {
            using (var outputLog = OpenLog(outputLogPath, maximumLogBytes))
            using (var errorLog = OpenLog(errorLogPath, maximumLogBytes))
            using (var process = new Process()) {
                process.StartInfo = info;
                var output = new StringBuilder(); var error = new StringBuilder();
                bool started = false;
                Task outputClosed = null, errorClosed = null;
                var watch = Stopwatch.StartNew();
                try {
                    if (!process.Start()) throw new InvalidOperationException("Could not start " + info.FileName);
                    started = true;
                    outputClosed = Drain(process.StandardOutput, output, outputLog, forwardOutput ? Console.Out : null);
                    errorClosed = Drain(process.StandardError, error, errorLog, forwardError ? Console.Error : null);
                    if (input != null) process.StandardInput.Write(input);
                    process.StandardInput.Close();
                    int remaining = Math.Max(0, timeoutMs - (int)watch.ElapsedMilliseconds);
                    while (!process.WaitForExit(Math.Min(250, remaining))) {
                        // A failed bounded log must stop the owned child, not leave it blocked on a full pipe.
                        if (outputClosed.IsFaulted) outputClosed.GetAwaiter().GetResult();
                        if (errorClosed.IsFaulted) errorClosed.GetAwaiter().GetResult();
                        remaining = Math.Max(0, timeoutMs - (int)watch.ElapsedMilliseconds);
                        if (remaining == 0) throw new TimeoutException("Command timed out: " + info.FileName);
                    }
                    // Reader continuations execute in .NET and never enter a PowerShell runspace.
                    remaining = Math.Max(0, timeoutMs - (int)watch.ElapsedMilliseconds);
                    try {
                        if (!Task.WaitAll(new Task[] { outputClosed, errorClosed }, remaining))
                            throw new TimeoutException("Command output did not close: " + info.FileName);
                    } catch (AggregateException failure) { throw failure.GetBaseException(); }
                    lock (output) lock (error) {
                        return new LunetProcessResult { ExitCode = process.ExitCode, Output = output.ToString(), Error = error.ToString() };
                    }
                } finally {
                    if (started && !process.HasExited) {
                        // avdmanager.bat owns a Java child; terminate only this retained process tree.
                        StopOwnedTree(process);
                    }
                    if (outputClosed != null && errorClosed != null) {
                        // Observe reader failures after cleanup; the primary failure above remains authoritative.
                        try { Task.WaitAll(new Task[] { outputClosed, errorClosed }, 5000); } catch (AggregateException) { }
                    }
                }
            }
        }
    }
}
'@
}

function ConvertTo-LunetProcessArgument([AllowEmptyString()][string]$Value) {
    # Windows CRT quoting, including a trailing backslash before the closing quote.
    return '"' + [regex]::Replace([regex]::Replace($Value, '(\\*)"', '$1$1\"'), '(\\+)$', '$1$1') + '"'
}

function New-LunetProcessInfo {
    param([string]$Executable, [string[]]$Arguments, [hashtable]$Environment = @{}, [switch]$Visible)
    $info = New-Object Diagnostics.ProcessStartInfo
    $info.FileName = $Executable
    if ([IO.Path]::GetExtension($Executable) -match '^\.(bat|cmd)$') {
        # CMD expands percent and metacharacters even in some quoted positions.
        foreach ($value in (@($Executable) + $Arguments)) {
            if ($value -match '["%!\^&|<>\r\n]') { throw 'An Android batch-tool argument contains unsupported CMD metacharacters.' }
        }
        $info.FileName = Join-Path ([Environment]::GetFolderPath('System')) 'cmd.exe'
        $info.Arguments = '/d /s /c "' + ((@($Executable) + $Arguments | ForEach-Object { '"' + $_ + '"' }) -join ' ') + '"'
    } else {
        $info.Arguments = ($Arguments | ForEach-Object { ConvertTo-LunetProcessArgument $_ }) -join ' '
    }
    $info.UseShellExecute = $false
    $info.CreateNoWindow = -not $Visible
    $info.WindowStyle = if ($Visible) { [Diagnostics.ProcessWindowStyle]::Normal } else { [Diagnostics.ProcessWindowStyle]::Hidden }
    $info.RedirectStandardInput = -not $Visible
    $info.RedirectStandardOutput = -not $Visible
    $info.RedirectStandardError = -not $Visible
    foreach ($key in $Environment.Keys) { $info.EnvironmentVariables[$key] = [string]$Environment[$key] }
    return $info
}

function Invoke-LunetToolCommand {
    param([string]$Executable, [string[]]$Arguments, [hashtable]$Environment = @{},
        [int]$TimeoutMilliseconds = 30000, [string]$InputText = '', [switch]$AllowFailure,
        [string]$OutputLogPath = '', [string]$ErrorLogPath = '',
        [ValidateRange(65536,67108864)][long]$MaximumLogBytes = 67108864, [switch]$ForwardOutput, [switch]$ForwardError)
    if ($TimeoutMilliseconds -le 0) { throw 'The tool operation timed out.' }
    Initialize-LunetProcessRunner
    $info = New-LunetProcessInfo $Executable $Arguments $Environment
    foreach ($path in @($OutputLogPath, $ErrorLogPath)) {
        if ($path -and -not [IO.Path]::IsPathRooted($path)) { throw 'Command log paths must be absolute.' }
    }
    $result = [LanGame.LunetProcess]::Run($info, $InputText, $TimeoutMilliseconds,
        $OutputLogPath, $ErrorLogPath, $MaximumLogBytes, [bool]$ForwardOutput, [bool]$ForwardError)
    if (-not $AllowFailure -and $result.ExitCode -ne 0) {
        throw "Tool command failed (exit $($result.ExitCode)): $($result.Error.Trim()) $($result.Output.Trim())"
    }
    return $result
}

function Get-LunetRemainingMilliseconds([Diagnostics.Stopwatch]$Watch, [int]$TimeoutSeconds, [int]$Maximum = 30000) {
    $remaining = [Math]::Min($Maximum, $TimeoutSeconds * 1000 - $Watch.ElapsedMilliseconds)
    if ($remaining -le 0) { throw "Lunet Android operation timed out after $TimeoutSeconds seconds." }
    return [int]$remaining
}

function Get-LunetAvdName {
    param([string]$AdbPath, [string]$Serial, [hashtable]$Environment, [int]$TimeoutMilliseconds)
    $result = Invoke-LunetToolCommand $AdbPath @('-s', $Serial, 'emu', 'avd', 'name') $Environment -TimeoutMilliseconds $TimeoutMilliseconds -AllowFailure
    if ($result.ExitCode -ne 0) { return $null }
    $lines = @($result.Output -split '\r?\n' | ForEach-Object { $_.Trim() } | Where-Object { $_ -ne '' -and $_ -cne 'OK' })
    if ($lines.Count -ne 1) { return $null }
    return $lines[0]
}

function Start-LunetEmulatorProcess {
    param([string]$EmulatorPath, [string]$AvdName, [int]$Port, [hashtable]$Environment, [switch]$Headless)
    $arguments = @('-avd', $AvdName, '-port', [string]$Port)
    if ($Headless) { $arguments += '-no-window' }
    $info = New-LunetProcessInfo $EmulatorPath $arguments $Environment -Visible
    if ($Headless) { $info.CreateNoWindow = $true; $info.WindowStyle = [Diagnostics.ProcessWindowStyle]::Hidden }
    $process = New-Object Diagnostics.Process
    $process.StartInfo = $info
    if (-not $process.Start()) { $process.Dispose(); throw 'The Lunet Android emulator could not start.' }
    return $process
}

function Stop-LunetOwnedEmulator {
    param([Diagnostics.Process]$Process, [string]$AdbPath, [string]$Serial, [string]$AvdName, [hashtable]$Environment)
    # A live retained Process handle proves that this invocation still owns its launcher.
    # Never send emu kill to a pre-existing device or after losing process identity.
    if ($Process.HasExited) { return }
    $actualName = $null
    try { $actualName = Get-LunetAvdName $AdbPath $Serial $Environment 3000 }
    catch { Write-Warning "Could not confirm emulator console identity during cleanup: $($_.Exception.Message)" }
    if ($actualName -ceq $AvdName) {
        try {
            $null = Invoke-LunetToolCommand $AdbPath @('-s', $Serial, 'emu', 'kill') $Environment -TimeoutMilliseconds 5000 -AllowFailure
            if ($Process.WaitForExit(5000)) { return }
        } catch { Write-Warning "Emulator console shutdown failed; terminating the owned process tree: $($_.Exception.Message)" }
    }
    if (-not $Process.HasExited) {
        Initialize-LunetProcessRunner
        [LanGame.LunetProcess]::StopOwnedTree($Process)
    }
}

function Get-LunetSystemImage {
    param([string]$SystemImage = 'system-images;android-37.0;google_apis_playstore;x86_64')
    if ($SystemImage -cnotmatch '^system-images;android-(?<version>(?<api>[1-9][0-9])(?:\.[0-9]+)?);(?<tag>google_apis(?:_playstore)?);x86_64$' -or [int]$Matches.api -lt 29) {
        throw 'Lunet systemImage must select an exact google_apis or google_apis_playstore x86_64 SDK package with Android API 29 or newer.'
    }
    $api = [int]$Matches.api
    $name = 'LanGameOS_Lunet_API' + $Matches.version.Replace('.', '_') + '_' + $Matches.tag
    if ($SystemImage -ceq 'system-images;android-37.0;google_apis_playstore;x86_64') { $name = 'LanGameOS_Lunet_API37' }
    return [pscustomobject]@{ Package = $SystemImage; ApiLevel = $api; AvdName = $name; RelativePath = $SystemImage.Replace(';', '\') }
}

function Assert-LunetAvdConfiguration {
    param([string]$AvdHome, [string]$AvdName, [string]$AndroidSdk, $Image)
    $avdPath = Join-Path $AvdHome ($AvdName + '.avd')
    $avdIni = Join-Path $AvdHome ($AvdName + '.ini')
    $configPath = Join-Path $avdPath 'config.ini'
    if (-not (Test-Path -LiteralPath $avdIni -PathType Leaf) -or -not (Test-Path -LiteralPath $configPath -PathType Leaf)) {
        throw "The Lunet AVD is incomplete at $AvdHome; its existing data was preserved."
    }
    $configuredPath = @(Get-Content -LiteralPath $avdIni | Where-Object { $_ -match '^\s*path\s*=' } |
        ForEach-Object { ($_ -split '=', 2)[1].Trim() })
    if ($configuredPath.Count -ne 1 -or -not [IO.Path]::IsPathRooted($configuredPath[0]) -or
        [IO.Path]::GetFullPath($configuredPath[0]).TrimEnd('\') -ine $avdPath.TrimEnd('\')) {
        throw 'The Lunet AVD descriptor points outside its requested local data directory; existing data was preserved.'
    }
    $lines = @(Get-Content -LiteralPath $configPath)
    $imageLines = @($lines | Where-Object { $_ -match '^\s*image\.sysdir\.1\s*=' } | ForEach-Object { ($_ -split '=', 2)[1].Trim() })
    $abiLines = @($lines | Where-Object { $_ -match '^\s*abi\.type\s*=' } | ForEach-Object { ($_ -split '=', 2)[1].Trim() })
    if ($imageLines.Count -ne 1 -or $abiLines.Count -ne 1 -or $abiLines[0] -cne 'x86_64') {
        throw 'The Lunet AVD must record exactly one system image and x86_64 ABI; existing data was preserved.'
    }
    $configuredImage = $imageLines[0].Replace('/', '\')
    if (-not [IO.Path]::IsPathRooted($configuredImage)) { $configuredImage = Join-Path $AndroidSdk $configuredImage }
    $expectedImage = Join-Path $AndroidSdk $Image.RelativePath
    if ([IO.Path]::GetFullPath($configuredImage).TrimEnd('\') -ine [IO.Path]::GetFullPath($expectedImage).TrimEnd('\')) {
        throw "The Lunet AVD system image does not match $($Image.Package); existing data was preserved."
    }
}

function Start-LunetEmulator {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)][string]$AndroidSdk,
        [Parameter(Mandatory = $true)][string]$CommandLineTools,
        [Parameter(Mandatory = $true)][string]$JdkHome,
        [Parameter(Mandatory = $true)][string]$AvdHome,
        [ValidatePattern('^$|^[A-Za-z0-9][A-Za-z0-9_.-]{0,79}$')][string]$AvdName = '',
        [string]$SystemImage = 'system-images;android-37.0;google_apis_playstore;x86_64',
        [ValidateRange(5554, 5682)][int]$Port = 5582,
        [ValidateRange(1, 1800)][int]$TimeoutSeconds = 180,
        [switch]$Headless
    )
    $image = Get-LunetSystemImage $SystemImage
    if (-not $AvdName) { $AvdName = $image.AvdName }
    if ($Port % 2 -ne 0) { throw 'The Android emulator console port must be even.' }
    foreach ($path in @($AndroidSdk, $CommandLineTools, $JdkHome, $AvdHome)) {
        if (-not [IO.Path]::IsPathRooted($path)) { throw 'Android toolchain and AVD paths must be explicit absolute paths.' }
    }
    $AndroidSdk = [IO.Path]::GetFullPath($AndroidSdk)
    $AvdHome = [IO.Path]::GetFullPath($AvdHome)
    $adb = Join-Path $AndroidSdk 'platform-tools\adb.exe'
    $emulator = Join-Path $AndroidSdk 'emulator\emulator.exe'
    $avdmanager = Join-Path $CommandLineTools 'bin\avdmanager.bat'
    foreach ($file in @($adb, $emulator, $avdmanager, (Join-Path $JdkHome 'bin\java.exe'))) {
        if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "Required Android tool is missing: $file" }
    }
    if (-not (Test-Path -LiteralPath (Join-Path (Join-Path $AndroidSdk $image.RelativePath) 'package.xml') -PathType Leaf)) {
        throw "Install $SystemImage before launching Lunet."
    }
    $environment = @{
        ANDROID_HOME = $AndroidSdk; ANDROID_SDK_ROOT = $AndroidSdk; ANDROID_AVD_HOME = $AvdHome
        ANDROID_USER_HOME = (Join-Path $AvdHome '.android-user'); JAVA_HOME = $JdkHome
    }
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $serial = "emulator-$Port"
    $owned = $null
    try {
        $devicesResult = Invoke-LunetToolCommand $adb @('devices') $environment -TimeoutMilliseconds (Get-LunetRemainingMilliseconds $watch $TimeoutSeconds)
        $devices = @($devicesResult.Output -split '\r?\n' | Where-Object { $_ -match '^emulator-\d+\s+' } | ForEach-Object { ($_ -split '\s+')[0] })
        $matchingDevices = @()
        foreach ($device in $devices) {
            $name = Get-LunetAvdName $adb $device $environment (Get-LunetRemainingMilliseconds $watch $TimeoutSeconds 5000)
            if ($device -ceq $serial -and $name -cne $AvdName) { throw "Port $Port is occupied by another or unidentified Android emulator; it was left unchanged." }
            if ($name -ceq $AvdName) { $matchingDevices += $device }
        }
        if ($matchingDevices.Count -gt 1) { throw 'Multiple emulators claim the Lunet AVD name; select one before launching.' }
        if ($matchingDevices.Count -eq 1) {
            Assert-LunetAvdConfiguration $AvdHome $AvdName $AndroidSdk $image
            $serial = $matchingDevices[0]
        }
        else {
            $avdPath = Join-Path $AvdHome ($AvdName + '.avd')
            $avdIni = Join-Path $AvdHome ($AvdName + '.ini')
            if ((Test-Path -LiteralPath $avdIni) -or (Test-Path -LiteralPath $avdPath)) {
                Assert-LunetAvdConfiguration $AvdHome $AvdName $AndroidSdk $image
            } else {
                [void][IO.Directory]::CreateDirectory($AvdHome)
                [void][IO.Directory]::CreateDirectory($environment.ANDROID_USER_HOME)
                $null = Invoke-LunetToolCommand $avdmanager @('create', 'avd', '-n', $AvdName, '-k', $SystemImage, '-d', 'medium_phone', '-p', $avdPath) $environment -TimeoutMilliseconds (Get-LunetRemainingMilliseconds $watch $TimeoutSeconds 120000) -InputText "no`n"
                Assert-LunetAvdConfiguration $AvdHome $AvdName $AndroidSdk $image
            }
            $listed = Invoke-LunetToolCommand $emulator @('-list-avds') $environment -TimeoutMilliseconds (Get-LunetRemainingMilliseconds $watch $TimeoutSeconds)
            if (@($listed.Output -split '\r?\n' | Where-Object { $_.Trim() -ceq $AvdName }).Count -ne 1) { throw 'The dedicated Lunet AVD was not found in the requested local AVD directory.' }
            $owned = Start-LunetEmulatorProcess $emulator $AvdName $Port $environment -Headless:$Headless
        }
        $identityVerified = $false
        while ($true) {
            $remaining = Get-LunetRemainingMilliseconds $watch $TimeoutSeconds 5000
            if ($null -ne $owned -and $owned.HasExited -and $owned.ExitCode -ne 0) { throw "The Lunet emulator exited with code $($owned.ExitCode)." }
            try {
                if (-not $identityVerified) {
                    $actualName = Get-LunetAvdName $adb $serial $environment $remaining
                    if ($null -ne $actualName -and $actualName -cne $AvdName) { throw 'The selected Android serial belongs to a different AVD.' }
                    $identityVerified = $actualName -ceq $AvdName
                }
                if ($identityVerified) {
                    $boot = Invoke-LunetToolCommand $adb @('-s', $serial, 'shell', 'getprop', 'sys.boot_completed') $environment -TimeoutMilliseconds (Get-LunetRemainingMilliseconds $watch $TimeoutSeconds 5000) -AllowFailure
                    if ($boot.ExitCode -eq 0 -and $boot.Output.Trim() -ceq '1') {
                        $platform = Invoke-LunetToolCommand $adb @('-s', $serial, 'shell', 'getprop', 'ro.build.version.sdk') $environment -TimeoutMilliseconds (Get-LunetRemainingMilliseconds $watch $TimeoutSeconds 5000)
                        if ($platform.Output.Trim() -cne [string]$image.ApiLevel) { throw "The Lunet emulator must run Android API $($image.ApiLevel); the existing AVD was left unchanged." }
                        $abi = Invoke-LunetToolCommand $adb @('-s', $serial, 'shell', 'getprop', 'ro.product.cpu.abi') $environment -TimeoutMilliseconds (Get-LunetRemainingMilliseconds $watch $TimeoutSeconds 5000)
                        if ($abi.Output.Trim() -cne 'x86_64') { throw 'The Lunet emulator must run the x86_64 ABI; the existing AVD was left unchanged.' }
                        return [pscustomobject]@{ Serial = $serial; AdbPath = $adb; AvdName = $AvdName; Started = ($null -ne $owned); ApiLevel = $image.ApiLevel; SystemImage = $SystemImage }
                    }
                }
            } catch {
                if ($_.Exception.GetBaseException() -isnot [TimeoutException]) { throw }
                # The emulator console can start responding just after its first probe
                # expires. Retry within the same overall boot deadline, without resetting it.
            }
            Start-Sleep -Milliseconds ([Math]::Min(500, (Get-LunetRemainingMilliseconds $watch $TimeoutSeconds 500)))
        }
    } catch {
        $failure = $_
        if ($null -ne $owned) {
            try { Stop-LunetOwnedEmulator $owned $adb $serial $AvdName $environment }
            catch { Write-Warning "Lunet emulator cleanup failed: $($_.Exception.Message)" }
        }
        throw $failure
    } finally {
        if ($null -ne $owned) { $owned.Dispose() }
    }
}

function Install-LunetDebugApplication {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)][string]$AdbPath,
        [Parameter(Mandatory = $true)][ValidatePattern('^emulator-[0-9]+$')][string]$Serial,
        [Parameter(Mandatory = $true)][string]$ApkPath,
        [ValidatePattern('^[A-Za-z0-9][A-Za-z0-9_.-]{0,79}$')][string]$AvdName = 'LanGameOS_Lunet_API37',
        [ValidateRange(1, 1800)][int]$TimeoutSeconds = 180
    )
    foreach ($file in @($AdbPath, $ApkPath)) {
        if (-not [IO.Path]::IsPathRooted($file) -or -not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "Required Lunet installation file is missing or not absolute: $file" }
    }
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $name = Get-LunetAvdName $AdbPath $Serial @{} (Get-LunetRemainingMilliseconds $watch $TimeoutSeconds 5000)
    if ($name -cne $AvdName) { throw 'The selected Android serial is no longer the requested Lunet AVD; no APK was installed.' }
    $installed = Invoke-LunetToolCommand $AdbPath @('-s', $Serial, 'install', '-r', $ApkPath) -TimeoutMilliseconds (Get-LunetRemainingMilliseconds $watch $TimeoutSeconds ($TimeoutSeconds * 1000))
    if ($installed.Output -cnotmatch '(?m)^Success\s*$' -or $installed.Output -match '(?m)^Failure\b') { throw 'Android did not confirm successful Lunet APK installation.' }
    $launch = Invoke-LunetToolCommand $AdbPath @('-s', $Serial, 'shell', 'am', 'start', '-W', '-n', 'com.langame.lunet/.MainActivity') -TimeoutMilliseconds (Get-LunetRemainingMilliseconds $watch $TimeoutSeconds)
    if ($launch.Output -cnotmatch '(?m)^Status:\s*ok\s*$' -or $launch.Output -match '(?m)^Error:') { throw 'Android did not confirm the Lunet activity launch.' }
    return [pscustomobject]@{ Serial = $Serial; Installed = $true; Launched = $true }
}

Export-ModuleMember -Function Get-LunetSystemImage, Start-LunetEmulator, Install-LunetDebugApplication, Invoke-LunetToolCommand
