# Names in the APK are fixed. Optional files come only from the selected kit or an explicit override.
function Get-LunetArmHelpers {
    param([System.Collections.IDictionary]$Overrides = @{})
    @(
        @{ Name = 'liblunet-evdev.so'; Path = $Overrides['GuestEvdevShim'] }
        @{ Name = 'liblunet-evdevd.so'; Path = $Overrides['GuestEvdevd']; Program = 'lunet-evdevd' }
        @{ Name = 'liblunet-audio-export.so'; Path = $Overrides['GuestAudioExport']; Program = 'lunet-audio-export' }
        @{ Name = 'liblunet-gpu-probe.so'; Path = $Overrides['GuestGpuProbe']; Program = 'lunet-gpu-probe' }
        @{ Name = 'liblunet-steam-bridge.so'; Path = $Overrides['GuestSteamBridge'] }
        @{ Name = 'liblunet-vk-hexp-format.so' }
        @{ Name = 'liblunet-egl-hexp.so' }
        @{ Name = 'liblunet-ntsync.so' }
        @{ Name = 'liblunet-vfs.so' }
        @{ Name = 'liblunet-interfaces.so' }
        @{ Name = 'liblunet-native-exec.so' }
        @{ Name = 'libasound_module_pcm_lunet.so' }
        @{ Name = 'liblunet-vk-bridge.so' }
        @{ Name = 'liblunet-vk-host.so'; Android = $true }
    )
}

# Keep large JNI libraries and guest archives out of the PowerShell heap.
function Read-LunetHeader {
    param([Parameter(Mandatory)][string]$Path)
    $fullPath = (Resolve-Path -LiteralPath $Path).ProviderPath
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($fullPath))
    try { return ,$reader.ReadBytes(64) }
    finally { $reader.Dispose() }
}

function Assert-LunetElf {
    param(
        [Parameter(Mandatory)][string]$Path,
        [Parameter(Mandatory)][ValidateSet('arm64-v8a', 'x86_64')][string]$Abi
    )
    $header = Read-LunetHeader -Path $Path
    if ($header.Length -lt 64 -or [BitConverter]::ToString($header, 0, 6) -cne '7F-45-4C-46-02-01') {
        throw "Expected a 64-bit little-endian ELF: $Path"
    }
    $machine = [BitConverter]::ToUInt16($header, 18)
    $expected = if ($Abi -eq 'x86_64') { 62 } else { 183 }
    if ($machine -ne $expected) { throw "ELF machine $machine does not match $Abi in $Path." }
}

function Assert-LunetVfsShim {
    param([Parameter(Mandatory)][string]$Path, [Parameter(Mandatory)][string]$LlvmNm)
    # MemoryGuard sends a real-time signal that an older shim cannot handle.
    $text = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($Path))
    $rebuild = 'Rebuild with make -C scripts/lunet-vfs aarch64 and refresh the runtime kit.'
    if (-not $text.Contains('/memguard.')) {
        throw "Guest VFS shim lacks the MemoryGuard command handler: $Path. $rebuild"
    }
    if (-not $text.Contains('LUNET_WINE_AUTO_TOPOLOGY') -or -not $text.Contains('/opt/steam/linuxarm64/steam-launch-wrapper')) {
        throw "Guest VFS shim lacks Steam launch support in $Path. $rebuild"
    }
    $exports = @(& $LlvmNm -D --defined-only --just-symbol-name $Path)
    if ($LASTEXITCODE -ne 0) { throw "llvm-nm failed on $Path." }
    foreach ($symbol in 'if_nameindex', 'getifaddrs') {
        if ($exports -cnotcontains $symbol) { throw "Guest VFS shim lacks $symbol in $Path. $rebuild" }
    }
}

function Get-LunetBytesSha256 {
    param([Parameter(Mandatory)][byte[]]$Bytes)
    $sha = [Security.Cryptography.SHA256]::Create()
    try { return [BitConverter]::ToString($sha.ComputeHash($Bytes)).Replace('-', '').ToLowerInvariant() }
    finally { $sha.Dispose() }
}

# Hash the decompressed stream without materializing large guest archives in memory.
# Process only the files staged by this build. The original inputs retain their symbols.
function Remove-LunetReleaseDebugInfo {
    param(
        [Parameter(Mandatory)][string]$Root,
        [Parameter(Mandatory)][hashtable]$Hashes,
        [Parameter(Mandatory)][string]$LlvmReadelf,
        [Parameter(Mandatory)][string]$LlvmObjcopy
    )
    $stripped = @{}
    foreach ($entry in @($Hashes.Keys)) {
        $inputSha = $Hashes[$entry]
        if (-not $inputSha) { continue }
        $file = Join-Path $Root $entry.Substring('lib/'.Length)
        $sections = & $LlvmReadelf -SW $file 2>&1
        if ($LASTEXITCODE -ne 0) { throw "Cannot inspect ELF sections in $entry." }
        if (-not ($sections -match '\]\s+\.z?debug_')) { continue }
        if ((Get-FileHash -LiteralPath $file).Hash.ToLowerInvariant() -cne $inputSha) {
            throw "Staged $entry differs from its verified input."
        }
        & $LlvmObjcopy --strip-debug $file
        if ($LASTEXITCODE -ne 0) { throw "Cannot remove DWARF from $entry." }
        $Hashes[$entry] = (Get-FileHash -LiteralPath $file).Hash.ToLowerInvariant()
        $stripped[$entry] = @{ inputSha256 = $inputSha; apkSha256 = $Hashes[$entry] }
    }
    return $stripped
}

function Assert-LunetApkInputs {
    param([Parameter(Mandatory)]$Archive, [Parameter(Mandatory)][hashtable]$Expected)
    $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($entry in $Archive.Entries) {
        $path = $entry.FullName
        if (-not $seen.Add($path)) { throw "APK contains duplicate entry $path." }
        if ($path -cmatch '^(lib/|assets/guest/).*[^/]$' -and -not $Expected.ContainsKey($path)) {
            throw "APK unexpectedly includes $path."
        }
    }
    foreach ($path in $Expected.Keys) {
        $entry = $Archive.GetEntry($path)
        if ($null -eq $Expected[$path]) {
            if ($null -ne $entry) { throw "APK unexpectedly includes $path." }
            continue
        }
        if ($null -eq $entry) { throw "APK omitted $path." }
        $stream = $entry.Open()
        try { $actual = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash.ToLowerInvariant() }
        finally { $stream.Dispose() }
        if ($actual -cne $Expected[$path]) { throw "APK $path differs from the build input." }
    }
}
