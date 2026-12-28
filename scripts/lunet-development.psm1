#requires -Version 5.1
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Get-LunetFirstValue([string[]]$Values) {
    return $Values | Where-Object { -not [string]::IsNullOrWhiteSpace($_) } | Select-Object -First 1
}

# Machine tools and caches come from the environment; Gradle comes from apps/lunet/gradlew.bat.
#   JAVA_HOME (or LUNET_JDK_HOME)          JDK 17+ for Gradle / avdmanager
#   ANDROID_HOME (or ANDROID_SDK_ROOT)     Android SDK with NDK 30.0.16248370, platform 37, emulator
#   LUNET_DEVELOPMENT_CACHE                Gradle/AVD/native staging cache (default <repo>\target\lunet-development\cache)
#   LUNET_DEVELOPMENT_ARTIFACTS            per-run APKs and logs (default <repo>\target\lunet-development\artifacts)
function Read-LunetLocalSettings([string]$Path = '') {
    $repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
    $selected = Get-LunetFirstValue @($Path, $env:LUNET_LOCAL_SETTINGS)
    $required = -not [string]::IsNullOrWhiteSpace($selected)
    if (-not $selected) { $selected = Join-Path $repo '.lunet.local.json' }
    if (-not (Test-Path -LiteralPath $selected -PathType Leaf)) {
        if ($required) { throw "Lunet local settings file is missing: $selected" }
        return @{}
    }
    $selected = (Resolve-Path -LiteralPath $selected).Path
    $document = Get-Content -LiteralPath $selected -Raw | ConvertFrom-Json
    if (-not $document.PSObject.Properties['schema'] -or $document.schema -cne 'langame.lunet-local.v1') {
        throw 'Lunet local settings require schema langame.lunet-local.v1.'
    }
    $values = @{}
    foreach ($name in @('jdkHome','androidSdk','x86_64XkbcommonDir','arm64XkbcommonDir','glibcSysroot','cacheRoot','artifactRoot','debugKeystorePath')) {
        $property = $document.PSObject.Properties[$name]
        if ($null -eq $property -or [string]::IsNullOrWhiteSpace([string]$property.Value)) { continue }
        if ($property.Value -isnot [string]) { throw "Lunet local setting $name must be a path string." }
        $value = [string]$property.Value
        if (-not [IO.Path]::IsPathRooted($value)) { $value = Join-Path (Split-Path $selected -Parent) $value }
        $values[$name] = [IO.Path]::GetFullPath($value)
    }
    $systemImage = $document.PSObject.Properties['systemImage']
    if ($null -ne $systemImage) {
        if ($systemImage.Value -isnot [string]) { throw 'Lunet local setting systemImage must be a package string.' }
        if (-not [string]::IsNullOrWhiteSpace($systemImage.Value)) { $values['systemImage'] = $systemImage.Value }
    }
    return $values
}

function Get-LunetDevelopmentConfiguration {
    param([string]$JdkHome = '', [string]$AndroidSdk = '', [string]$XkbcommonDir = '',
        [string]$CacheRoot = '', [string]$ArtifactRoot = '', [string]$LocalSettingsPath = '',
        [string]$CompilationTarget = 'x86_64-linux-android', [string]$DebugKeystorePath = '', [string]$SystemImage = '')
    $repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..')).TrimEnd('\')
    $defaultRoot = Join-Path $repo 'target\lunet-development'
    $local = Read-LunetLocalSettings $LocalSettingsPath
    $sdk = Get-LunetFirstValue @($AndroidSdk, $env:ANDROID_HOME, $env:ANDROID_SDK_ROOT, $local['androidSdk'])
    $cache = Get-LunetFirstValue @($CacheRoot, $env:LUNET_DEVELOPMENT_CACHE, $local['cacheRoot'], (Join-Path $defaultRoot 'cache'))
    $xkbKey = if ($CompilationTarget -ceq 'aarch64-linux-android') { 'arm64XkbcommonDir' } else { 'x86_64XkbcommonDir' }
    Import-Module (Join-Path $PSScriptRoot 'lunet-emulator.psm1')
    $image = Get-LunetSystemImage (Get-LunetFirstValue @($SystemImage, $env:LUNET_SYSTEM_IMAGE, $local['systemImage'], 'system-images;android-37.0;google_apis_playstore;x86_64'))
    return [pscustomobject]@{
        JdkHome = Get-LunetFirstValue @($JdkHome, $env:LUNET_JDK_HOME, $env:JAVA_HOME, $local['jdkHome'])
        AndroidSdk = $sdk
        XkbcommonDir = Get-LunetFirstValue @($XkbcommonDir, $env:LUNET_XKBCOMMON_LIB_DIR, $local[$xkbKey])
        GlibcSysroot = Get-LunetFirstValue @($env:LUNET_GLIBC_SYSROOT, $local['glibcSysroot'])
        DebugKeystorePath = Get-LunetFirstValue @($DebugKeystorePath, $env:LUNET_DEBUG_KEYSTORE, $local['debugKeystorePath'])
        CommandLineTools = $(if ($sdk) { Join-Path $sdk 'cmdline-tools\latest' } else { $null })
        CacheRoot = $cache
        AvdHome = Join-Path $cache 'android-user\avd'
        AvdName = $image.AvdName
        SystemImage = $image.Package
        ApiLevel = $image.ApiLevel
        Port = 5582
        ArtifactRoot = Get-LunetFirstValue @($ArtifactRoot, $env:LUNET_DEVELOPMENT_ARTIFACTS, $local['artifactRoot'], (Join-Path $defaultRoot 'artifacts'))
    }
}

function Get-LunetAndroidSdk {
    $sdk = (Get-LunetDevelopmentConfiguration).AndroidSdk
    if (-not $sdk) { throw 'Set ANDROID_HOME (or ANDROID_SDK_ROOT) to the Android SDK that holds ndk\30.0.16248370.' }
    return $sdk
}

# Cargo's --target selects the per-target environment; host builds need none.
function Get-LunetCargoTarget([string[]]$CargoArguments) {
    for ($index = 0; $index -lt $CargoArguments.Count; $index++) {
        $argument = $CargoArguments[$index]
        if ($argument -ceq '--') { break }
        if ($argument -ceq '--target') {
            if ($index + 1 -ge $CargoArguments.Count) { throw '--target needs a value.' }
            return $CargoArguments[$index + 1]
        }
        if ($argument.StartsWith('--target=', [StringComparison]::Ordinal)) { return $argument.Substring('--target='.Length) }
    }
    return ''
}

function Get-LunetCargoEnvironment {
    param([AllowEmptyString()][string]$Target = '', [switch]$TestBinaries)
    if ($Target -cmatch '^(x86_64|aarch64)-linux-android$') {
        $configuration = Get-LunetDevelopmentConfiguration -CompilationTarget $Target
        if (-not $configuration.AndroidSdk) { throw 'Set ANDROID_HOME/ANDROID_SDK_ROOT or androidSdk in .lunet.local.json.' }
        $environment = Get-LunetNativeBuildEnvironment -AndroidSdk $configuration.AndroidSdk -CompilationTarget $Target
        if ($configuration.XkbcommonDir) { $environment.LUNET_XKBCOMMON_LIB_DIR = $configuration.XkbcommonDir }
        return $environment
    }
    if ($Target -ceq 'aarch64-unknown-linux-gnu') {
        $sysroot = (Get-LunetDevelopmentConfiguration).GlibcSysroot
        if (-not $sysroot -or -not (Test-Path -LiteralPath $sysroot -PathType Container)) {
            throw 'aarch64-unknown-linux-gnu links against the guest glibc sysroot; set LUNET_GLIBC_SYSROOT to that directory.'
        }
        $root = [IO.Path]::GetFullPath($sysroot).TrimEnd('\').Replace('\', '/')
        # CARGO_ENCODED_RUSTFLAGS (0x1f-separated) keeps sysroot paths with spaces intact; with an
        # explicit --target it applies to target artifacts only, not to host build scripts.
        $flags = @('-C', "link-arg=--sysroot=$root", '-C', "link-arg=-L$root/usr/lib",
            '-C', 'link-arg=--dynamic-linker=/lib/ld-linux-aarch64.so.1', '-C', 'link-arg=--fatal-warnings')
        if ($TestBinaries) {
            # A library test harness also needs glibc's executable entry point. Treat it as
            # an archive so binaries that supply Scrt1.o themselves keep exactly one _start.
            $flags += @('-C', 'link-arg=--start-lib', '-C', 'link-arg=-l:Scrt1.o', '-C', 'link-arg=--end-lib')
        }
        return @{ CARGO_ENCODED_RUSTFLAGS = ($flags -join [char]0x1f); LUNET_GLIBC_SYSROOT = $sysroot }
    }
    return @{}
}

function Get-LunetNativeBuildEnvironment {
    param(
        [Parameter(Mandatory)][string]$AndroidSdk,
        [Parameter(Mandatory)][ValidateSet('x86_64-linux-android', 'aarch64-linux-android')]
        [string]$CompilationTarget
    )
    $ndk = Join-Path $AndroidSdk 'ndk\30.0.16248370'
    $ndkBin = Join-Path $ndk 'toolchains\llvm\prebuilt\windows-x86_64\bin'
    $clang = Join-Path $ndkBin ($CompilationTarget + '29-clang.cmd')
    $clangPlus = Join-Path $ndkBin ($CompilationTarget + '29-clang++.cmd')
    $ar = Join-Path $ndkBin 'llvm-ar.exe'
    $toolchain = Join-Path $ndk 'build\cmake\android.toolchain.cmake'
    foreach ($path in @($clang, $clangPlus, $ar, $toolchain)) {
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "Required Android tool is missing: $path" }
    }
    # The SDK's own CMake package (sdkmanager "cmake;<version>") ships cmake.exe and ninja.exe.
    $sdkCmakeBin = Get-ChildItem -LiteralPath (Join-Path $AndroidSdk 'cmake') -Directory -ErrorAction SilentlyContinue |
        Sort-Object Name -Descending |
        ForEach-Object { Join-Path $_.FullName 'bin' } |
        Where-Object { Test-Path -LiteralPath (Join-Path $_ 'ninja.exe') -PathType Leaf } | Select-Object -First 1
    $ninja = Get-Command ninja.exe -CommandType Application -ErrorAction SilentlyContinue
    $ninjaPath = if ($ninja) { $ninja.Source } elseif ($sdkCmakeBin) { Join-Path $sdkCmakeBin 'ninja.exe' } else { $null }
    if (-not $ninjaPath) {
        $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
        if (Test-Path -LiteralPath $vswhere -PathType Leaf) {
            $found = @(& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.CMake.Project `
                -find 'Common7/IDE/CommonExtensions/Microsoft/CMake/Ninja/ninja.exe')
            if ($LASTEXITCODE -ne 0) { throw "Visual Studio Ninja discovery failed with exit code $LASTEXITCODE." }
            $ninjaPath = $found | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
        }
    }
    if (-not $ninjaPath) { throw 'Ninja is required for Android native builds; add an installed ninja.exe to PATH.' }
    $path = (Split-Path -Parent $ninjaPath) + ';' + $env:PATH
    if (-not (Get-Command cmake.exe -CommandType Application -ErrorAction SilentlyContinue)) {
        if (-not ($sdkCmakeBin -and (Test-Path -LiteralPath (Join-Path $sdkCmakeBin 'cmake.exe') -PathType Leaf))) {
            throw 'CMake is required for Android native builds; add an installed cmake.exe to PATH or install the SDK cmake package.'
        }
        $path = $sdkCmakeBin + ';' + $path
    }
    $targetKey = $CompilationTarget.Replace('-', '_')
    # CMake otherwise chooses the host Visual Studio generator on Windows. Keep the generator
    # target-scoped so host build dependencies retain MSVC. CMAKE_TOOLCHAIN_FILE_<triple> stays in
    # .cargo/config.toml (tools/cmake/android/*.toolchain.cmake pin ANDROID_ABI and android-29);
    # those toolchains read LANGAME_ANDROID_NDK and LANGAME_NINJA.
    return @{
        ('CARGO_TARGET_' + $targetKey.ToUpperInvariant() + '_LINKER') = $clang
        ('CC_' + $targetKey) = $clang
        ('CXX_' + $targetKey) = $clangPlus
        ('AR_' + $targetKey) = $ar
        ('CMAKE_GENERATOR_' + $targetKey) = 'Ninja'
        LANGAME_ANDROID_NDK = $ndk.Replace('\', '/')
        LANGAME_NINJA = $ninjaPath.Replace('\', '/')
        ANDROID_ABI = $(if ($CompilationTarget -eq 'aarch64-linux-android') { 'arm64-v8a' } else { 'x86_64' })
        ANDROID_NDK_HOME = $ndk
        PATH = $path
    }
}

function Invoke-LunetDevelopment {
    param([Parameter(Mandatory)]$Configuration, [switch]$Headless)
    Import-Module (Join-Path $PSScriptRoot 'lunet-emulator.psm1')
    $repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..')).TrimEnd('\')
    if (-not $Configuration.JdkHome) { throw 'Set JAVA_HOME (or LUNET_JDK_HOME) to a JDK 17+ installation.' }
    if (-not $Configuration.AndroidSdk) { throw 'Set ANDROID_HOME (or ANDROID_SDK_ROOT) to the Android SDK.' }
    foreach ($path in @((Join-Path $Configuration.JdkHome 'bin\java.exe'),
        (Join-Path $Configuration.AndroidSdk 'emulator\emulator.exe'),
        (Join-Path $Configuration.CommandLineTools 'bin\avdmanager.bat'))) {
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "Required Android tool is missing: $path" }
    }
    if (-not $Configuration.XkbcommonDir) { throw 'Set LUNET_XKBCOMMON_LIB_DIR or x86_64XkbcommonDir in .lunet.local.json (apps\lunet\tools\xkb\build-libxkbcommon.ps1 -Abi x86_64).' }
    $mutex = [Threading.Mutex]::new($false, 'Global\LanGameOS.Lunet.Development')
    $locked = $false
    $previous = @{}
    try {
        try { $locked = $mutex.WaitOne(1000) } catch [Threading.AbandonedMutexException] { $locked = $true }
        if (-not $locked) { throw 'A Lunet build/install is already running on this machine. Wait for that window to finish.' }
        # scripts/lunet-cargo.ps1 derives the NDK environment from ANDROID_HOME.
        $environment = @{ ANDROID_HOME = $Configuration.AndroidSdk; LUNET_XKBCOMMON_LIB_DIR = $Configuration.XkbcommonDir }
        if ($Configuration.DebugKeystorePath) { $environment.LUNET_DEBUG_KEYSTORE = $Configuration.DebugKeystorePath }
        foreach ($name in $environment.Keys) {
            $previous[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
            [Environment]::SetEnvironmentVariable($name, $environment[$name], 'Process')
        }
        $rustup = (Get-Command rustup.exe -CommandType Application -ErrorAction Stop).Source
        $targetList = Invoke-LunetToolCommand $rustup @('target', 'list', '--installed', '--toolchain', '1.99.0') -TimeoutMilliseconds 30000 -AllowFailure
        [Console]::Out.Write($targetList.Output)
        [Console]::Error.Write($targetList.Error)
        if ($targetList.ExitCode -ne 0) { throw "Rust 1.99.0 target inspection failed with exit code $($targetList.ExitCode)." }
        $targets = @($targetList.Output -split '\r?\n' | ForEach-Object { $_.Trim() } | Where-Object { $_ -ne '' })
        if ($targets -notcontains 'x86_64-linux-android') {
            $targetInstall = Invoke-LunetToolCommand $rustup @('target', 'add', 'x86_64-linux-android', '--toolchain', '1.99.0') -TimeoutMilliseconds 600000 -AllowFailure
            [Console]::Out.Write($targetInstall.Output)
            [Console]::Error.Write($targetInstall.Error)
            if ($targetInstall.ExitCode -ne 0) { throw "Rust Android target installation failed with exit code $($targetInstall.ExitCode)." }
        }
        foreach ($directory in @($Configuration.CacheRoot, $Configuration.ArtifactRoot)) {
            [void][IO.Directory]::CreateDirectory($directory)
        }
        $run = Join-Path $Configuration.ArtifactRoot ((Get-Date -Format 'yyyyMMdd-HHmmss') + '-' + [guid]::NewGuid().ToString('N').Substring(0,8))
        [void][IO.Directory]::CreateDirectory($run)
        $powerShell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
        Write-Host "[Lunet] Build logs: $run"
        Write-Host '[Lunet] Building the source guest payloads embedded by the Android core...'
        $guestArguments = @('-NoLogo', '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass',
            '-File', (Join-Path $PSScriptRoot 'lunet-guest-payloads.ps1'), '-LogDirectory', $run)
        $guestBuild = Invoke-LunetToolCommand $powerShell $guestArguments -TimeoutMilliseconds 3600000 -AllowFailure `
            -OutputLogPath (Join-Path $run 'guest.stdout.log') -ErrorLogPath (Join-Path $run 'guest.stderr.log') -ForwardOutput -ForwardError
        if ($guestBuild.ExitCode -ne 0) { throw "Guest payload build failed with exit code $($guestBuild.ExitCode). No APK was installed." }
        Write-Host '[Lunet] Building the current Rust source (lunet-core, x86_64-linux-android)...'
        $nativeOutput = Join-Path $run 'native.stdout.jsonl'
        $nativeBuild = Invoke-LunetToolCommand $powerShell @('-NoLogo', '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass',
            '-File', (Join-Path $PSScriptRoot 'lunet-cargo.ps1'), 'build', '--target', 'x86_64-linux-android',
            '--package', 'lunet-core', '--features', 'android-jni', '--locked', '--message-format=json-render-diagnostics') `
            -TimeoutMilliseconds 3600000 -AllowFailure `
            -OutputLogPath $nativeOutput -ErrorLogPath (Join-Path $run 'native.stderr.log') -ForwardError
        if ($nativeBuild.ExitCode -ne 0) { throw "Rust build failed with exit code $($nativeBuild.ExitCode). No APK was installed. Logs: $run" }
        $androidBuildScript = Join-Path $repo 'apps\lunet\build.ps1'
        $nativeLibrary = Get-LunetCargoArtifact -CargoOutputPath $nativeOutput -FileName 'liblunet_core.so'
        if (-not $nativeLibrary) { throw "Rust build completed without liblunet_core.so. No APK was installed. Logs: $run" }
        $buildRoot = Join-Path $Configuration.CacheRoot 'build'
        Write-Host '[Lunet] Building Android APK; the first run may download Gradle dependencies...'
        $androidBuild = Invoke-LunetToolCommand $powerShell @('-NoLogo', '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass',
            '-File', $androidBuildScript, '-JdkHome', $Configuration.JdkHome,
            '-AndroidSdk', $Configuration.AndroidSdk,
            '-Abi', 'x86_64', '-NativeLibrary', $nativeLibrary, '-X86_64XkbcommonDir', $Configuration.XkbcommonDir, '-CacheRoot', $Configuration.CacheRoot,
            '-BuildRoot', $buildRoot, '-ApplicationOnly') -TimeoutMilliseconds 1800000 -AllowFailure `
            -OutputLogPath (Join-Path $run 'android.stdout.log') -ErrorLogPath (Join-Path $run 'android.stderr.log') -ForwardOutput -ForwardError
        if ($androidBuild.ExitCode -ne 0) { throw "Android build failed with exit code $($androidBuild.ExitCode). No APK was installed." }
        $apk = Join-Path $run 'lunet-debug.apk'
        Copy-Item -LiteralPath (Join-Path $buildRoot 'app\outputs\apk\debug\app-debug.apk') -Destination $apk
        $apkHash = (Get-FileHash -LiteralPath $apk -Algorithm SHA256).Hash.ToLowerInvariant()
        Write-Host '[Lunet] Starting Android emulator and installing the newly built APK...'
        $device = Start-LunetEmulator -AndroidSdk $Configuration.AndroidSdk -CommandLineTools $Configuration.CommandLineTools `
            -JdkHome $Configuration.JdkHome -AvdHome $Configuration.AvdHome -AvdName $Configuration.AvdName `
            -SystemImage $Configuration.SystemImage -Port $Configuration.Port -TimeoutSeconds 240 -Headless:$Headless
        Install-LunetDebugApplication -AdbPath $device.AdbPath -Serial $device.Serial -ApkPath $apk -AvdName $Configuration.AvdName
        $result = [pscustomobject]@{
            schema = 'langame.lunet-development.v1'; status = 'installed-and-opened'
            serial = $device.Serial; avdName = $device.AvdName; apk = $apk; apkSha256 = $apkHash
            systemImage = $device.SystemImage; apiLevel = $device.ApiLevel
            nativeLibrary = $nativeLibrary
            completedAtUtc = [DateTime]::UtcNow.ToString('o')
        }
        $result | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $run 'launch.json') -Encoding UTF8
        Write-Host "[Lunet] Opened on $($device.Serial). APK: $apk"
    } finally {
        foreach ($name in $previous.Keys) {
            if ($null -eq $previous[$name]) {
                if (Test-Path -LiteralPath "Env:\$name") { Remove-Item -LiteralPath "Env:\$name" }
            } else { [Environment]::SetEnvironmentVariable($name, $previous[$name], 'Process') }
        }
        if ($locked) { $mutex.ReleaseMutex() }
        $mutex.Dispose()
    }
}

function Get-LunetCargoArtifact {
    param([AllowEmptyString()][string]$CargoOutput = '', [Parameter(Mandatory)][string]$FileName, [string]$CargoOutputPath = '')
    $found = $null
    $reader = if ($CargoOutputPath) { [IO.StreamReader]::new($CargoOutputPath) } else { [IO.StringReader]::new($CargoOutput) }
    try { while ($null -ne ($line = $reader.ReadLine())) {
        if ($line.StartsWith('{"reason"')) {
            $message = $line | ConvertFrom-Json
            if ($message.reason -eq 'compiler-artifact') {
                foreach ($file in @($message.filenames)) {
                    if ([IO.Path]::GetFileName([string]$file) -ceq $FileName) { $found = [string]$file }
                }
            }
        } elseif ($line) { Write-Host $line }
    } } finally { $reader.Dispose() }
    return $found
}
Export-ModuleMember -Function Get-LunetDevelopmentConfiguration, Get-LunetAndroidSdk, Get-LunetCargoTarget, Get-LunetCargoEnvironment, Get-LunetCargoArtifact, Get-LunetNativeBuildEnvironment, Invoke-LunetDevelopment
