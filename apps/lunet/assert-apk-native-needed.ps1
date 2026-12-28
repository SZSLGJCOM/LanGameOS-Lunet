# Dot-source to get Assert-LunetApkNativeNeeded, or invoke with -ApkPath / -LlvmReadelf.

param(
    [string]$ApkPath = '',
    [string]$LlvmReadelf = '',
    [string]$WorkRoot = '',
    [switch]$Release
)

function Assert-LunetApkNativeNeeded {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)][string]$ApkPath,
        [Parameter(Mandatory)][string]$LlvmReadelf,
        [string]$WorkRoot = '',
        [switch]$Release
    )
    if (-not (Test-Path -LiteralPath $ApkPath -PathType Leaf)) { throw "APK is missing: $ApkPath" }
    if (-not (Test-Path -LiteralPath $LlvmReadelf -PathType Leaf)) { throw "llvm-readelf is missing: $LlvmReadelf" }

    . (Join-Path $PSScriptRoot 'build-trust.ps1')
    $guestNames = @('liblunet-xim-bridge.so')
    $guestNames += Get-LunetArmHelpers | Where-Object { -not $_['Android'] } | ForEach-Object { $_.Name }

    # Android's linker resolves these from the OS.
    $androidSystem = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    @(
        'libc.so', 'libm.so', 'libdl.so', 'liblog.so', 'ld-android.so',
        'libandroid.so', 'libaaudio.so', 'libnativewindow.so', 'libjnigraphics.so',
        'libEGL.so', 'libGLESv1_CM.so', 'libGLESv2.so', 'libGLESv3.so', 'libvulkan.so',
        'libOpenSLES.so', 'libmediandk.so', 'libcamera2ndk.so', 'libbinder_ndk.so',
        'libsync.so', 'libz.so', 'libstdc++.so', 'libneuralnetworks.so',
        'libandroidicu.so', 'libicuuc.so', 'libicui18n.so'
    ) | ForEach-Object { [void]$androidSystem.Add($_) }

    # Guest (glibc/musl) ELFs are shipped in lib/ only so the host can bind them into the
    # rootfs. Their DT_NEEDED entries are satisfied by the guest runtime, not by the APK.
    $guestSystem = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    @(
        'libc.so.6', 'libm.so.6', 'libdl.so.2', 'libpthread.so.0', 'librt.so.1',
        'libresolv.so.2', 'libutil.so.1', 'libgcc_s.so.1', 'libstdc++.so.6',
        'ld-linux-aarch64.so.1', 'ld-musl-aarch64.so.1'
    ) | ForEach-Object { [void]$guestSystem.Add($_) }

    if (-not $WorkRoot) { $WorkRoot = [IO.Path]::GetTempPath() }
    [void][IO.Directory]::CreateDirectory($WorkRoot)
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::OpenRead($ApkPath)
    $missing = [Collections.Generic.List[string]]::new()
    try {
        $packaged = @{}
        $files = foreach ($entry in $archive.Entries) {
            if ($entry.FullName -cnotmatch '^lib/([^/]+)/([A-Za-z0-9_+.-]+\.so)$') { continue }
            $abi = $Matches[1]
            $name = $Matches[2]
            if (-not $packaged.ContainsKey($abi)) {
                $packaged[$abi] = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
            }
            if (-not $packaged[$abi].Add($name)) { throw "Duplicate library: $($entry.FullName)" }
            [pscustomobject]@{ Abi = $abi; Name = $name; Entry = $entry }
        }
        if (-not $files) { throw "APK contains no lib/*/*.so entries: $ApkPath" }
        foreach ($abi in $packaged.Keys) {
            if (-not $packaged[$abi].Contains('liblunet_gralloc4_helper.so')) {
                throw "APK omitted lib/$abi/liblunet_gralloc4_helper.so: $ApkPath"
            }
        }

        # Inspect one file at a time. A caller's work directory can contain unrelated libraries.
        $flags = @('-d')
        if ($Release) { $flags += '-SW' }
        foreach ($so in $files) {
            $label = $so.Entry.FullName
            $temp = Join-Path $WorkRoot ("{0:N}-{1}" -f [guid]::NewGuid(), $so.Name)
            try {
                [IO.Compression.ZipFileExtensions]::ExtractToFile($so.Entry, $temp)
                $raw = & $LlvmReadelf @flags $temp 2>&1 | Out-String
                if ($LASTEXITCODE -ne 0) { throw "llvm-readelf failed on $label (exit $LASTEXITCODE): $raw" }
            } finally {
                [IO.File]::Delete($temp)
            }
            if ($Release -and $raw -match '\]\s+\.z?debug_') { throw "DWARF in release library: $label" }
            $needed = @([regex]::Matches($raw, 'Shared library:\s*\[([^\]]+)\]') | ForEach-Object { $_.Groups[1].Value })
            $guest = $guestNames -ccontains $so.Name
            $platform = if ($guest) { 'Linux' } else { 'Android' }
            Write-Host ("  {0} ({1}) NEEDED: {2}" -f $label, $platform, ($needed -join ', '))
            foreach ($dep in $needed) {
                if ($guest) {
                    if ($guestSystem.Contains($dep)) { continue }
                } elseif ($androidSystem.Contains($dep)) { continue }
                if ($packaged[$so.Abi].Contains($dep) -and ($guestNames -ccontains $dep) -eq $guest) { continue }
                $missing.Add("$label NEEDED $dep (unavailable for $platform $($so.Abi))")
            }
        }
    } finally { $archive.Dispose() }
    if ($missing.Count -gt 0) {
        throw ("APK native dependency check failed ($($missing.Count) missing):`n  " + ($missing -join "`n  "))
    }
    Write-Host '[Lunet] APK native dependency check passed.'
}

if ($ApkPath -and $LlvmReadelf) {
    Assert-LunetApkNativeNeeded -ApkPath $ApkPath -LlvmReadelf $LlvmReadelf -WorkRoot $WorkRoot -Release:$Release
}
