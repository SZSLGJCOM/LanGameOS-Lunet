[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$JdkHome,
    [Parameter(Mandatory)][string]$AndroidSdk,
    [Parameter(Mandatory)][ValidateSet('x86_64', 'arm64-v8a')][string[]]$Abi,
    [Parameter(Mandatory)][string[]]$NativeLibrary,
    [Parameter(Mandatory)][string]$CacheRoot,
    [string]$BuildRoot = '',
    # Standard Android debug signing only. Existing release installs require their original signer.
    # Keep the default identity in the user's Android home, separate from disposable build caches.
    [string]$DebugKeystorePath = '',
    # Directory with the local guest runtime (libproot.so, libproot-loader.so, libxkbcommon.so) for arm64-v8a.
    # Must hold PRoot built with --sysvipc and libxkbcommon rooted at files/xkb (tools\xkb\build-libxkbcommon.ps1).
    [string]$GuestRuntimeLibraryDir = '',
    # Optional audited Mali Android ICD. Without it the Verified Mali path is unavailable.
    # Only an explicitly selected file with the pinned driver-plan size and hash is packaged.
    [string]$VerifiedAndroidIcd = '',
    # Guest (glibc aarch64) evdev shim shipped as nativeLibraryDir/liblunet-evdev.so and bound over the
    # rootfs /usr/lib/liblunet-evdev.so at session start. Default: GuestRuntimeLibraryDir\liblunet-evdev.so if present.
    [string]$GuestEvdevShim = '',
    # Guest (glibc x86_64) evdev shim shipped as assets/guest/liblunet-evdev-x86_64.so and bound at
    # /run/lunet/liblunet-evdev-x86_64.so (outside FEX's /usr/lib overlay) for FEX/Box64 Wine gamepads. Default: GuestRuntimeLibraryDir\liblunet-evdev-x86_64.so if present.
    [string]$GuestEvdevShimX86_64 = '',
    # Guest (glibc/musl aarch64) evdevd shipped as nativeLibraryDir/liblunet-evdevd.so and bound
    # over rootfs /usr/lib/lunet/lunet-evdevd at session start.
    [string]$GuestEvdevd = '',
    # Guest (static musl aarch64) lunet-audio-export shipped as nativeLibraryDir/liblunet-audio-export.so
    # and bound over /usr/local/bin/lunet-audio-export for ALSA -> /run/lunet/audio.ring -> AAudio.
    [string]$GuestAudioExport = '',
    # Guest (glibc aarch64) lunet-gpu-probe shipped as nativeLibraryDir/liblunet-gpu-probe.so and bound
    # over /usr/lib/lunet/lunet-gpu-probe; the X11 session gate runs it before choosing Zink or llvmpipe.
    [string]$GuestGpuProbe = '',
    # Clean-room AArch64 Steamworks bridge daemon shipped as nativeLibraryDir/liblunet-steam-bridge.so
    # and bound over /usr/lib/lunet/lunet-steam-bridge; delegates to the user's /opt/steam/linuxarm64/steamclient.so.
    [string]$GuestSteamBridge = '',
    # Clean-room Win64 Steamworks bridge DLL shipped as assets/guest/lunet-steamclient64.dll.
    [string]$GuestSteamClient64 = '',
    # Clean-room Win64 ActiveProcess keepalive agent shipped as assets/guest/lunet-steam-agent.exe.
    [string]$GuestSteamAgent = '',
    # Self-contained AArch64 Wine Media Foundation runtime (winedmo.so with LGPL FFmpeg + winegstreamer
    # + GStreamer 1.24/gst-libav plugins) shipped as assets/guest/wine-media-arm64ec.tar.zst.
    [string]$GuestWineMedia = '',
    # Self-contained DXVK-Sarek (Vulkan 1.1, ARM64EC + i686 with Wine D3DKMT shared-resource support)
    # shipped as assets/guest/dxvk-sarek-arm64ec.tar.zst for Vendor-Vulkan Bridge devices.
    [string]$GuestDxvkSarek = '',
    # Explicit local integration build only. Release builds install through the signed catalog.
    [string]$GuestProtonArm64 = '',
    # Independent ARM64 Steam tool. The native installer reads the same reviewed receipt.
    [string]$GuestProtonMobile = '',
    # x86_64 only: directory with the x86_64 libxkbcommon.so that liblunet_core.so was linked against
    # (tools\xkb\build-libxkbcommon.ps1 -Abi x86_64). arm64-v8a takes it from GuestRuntimeLibraryDir.
    [string]$X86_64XkbcommonDir = '',
    # Repository Cargo entry used to build debug-only ELFs (libwl_smoke.so) from source.
    # Default: <repo>\scripts\lunet-cargo.ps1 (resolved below; $PSScriptRoot is empty in Windows PowerShell param defaults).
    [string]$CargoScriptPath = '',
    # Debug (default) packages the debug-only ELFs, wl_smoke built from source; Release builds none of them.
    [ValidateSet('Debug', 'Release')][string]$Variant = 'Debug',
    [switch]$ApplicationOnly,
    # Optional output of tools\arm-counters\build.ps1. Ignored for x86_64-only builds.
    [string]$ArmCountersRoot = '',
    # Private debug only. The public key and signed setup are isolated from production provisioning.
    [string]$OfflineAssetsRoot = ''
)
$ErrorActionPreference = 'Stop'
$lunetRoot = $PSScriptRoot
$Variant = if ($Variant -eq 'Debug') { 'Debug' } else { 'Release' }
if ($OfflineAssetsRoot -and ($Variant -ne 'Debug' -or $Abi.Count -ne 1 -or $Abi[0] -ne 'arm64-v8a')) {
    throw 'OfflineAssetsRoot is supported only for a local arm64-v8a debug APK.'
}
if (-not $CargoScriptPath) { $CargoScriptPath = Join-Path $lunetRoot '..\..\scripts\lunet-cargo.ps1' }
. (Join-Path $lunetRoot 'build-trust.ps1')
if (-not $DebugKeystorePath -and $env:LUNET_DEBUG_KEYSTORE) { $DebugKeystorePath = $env:LUNET_DEBUG_KEYSTORE }
if ($DebugKeystorePath -and -not (Test-Path -LiteralPath $DebugKeystorePath -PathType Leaf)) {
    throw "Selected debug keystore does not exist: $DebugKeystorePath"
}
if (-not $DebugKeystorePath) {
    $DebugKeystorePath = Join-Path ([Environment]::GetFolderPath('UserProfile')) '.android\debug.keystore'
}
if ($Abi.Count -ne $NativeLibrary.Count -or @($Abi | Select-Object -Unique).Count -ne $Abi.Count) {
    throw 'Provide one matching NativeLibrary for each distinct ABI, in the same order.'
}
if ($Abi -contains 'arm64-v8a' -and -not $GuestRuntimeLibraryDir) {
    throw 'ARM64 packaging needs -GuestRuntimeLibraryDir with PRoot and libxkbcommon.'
}
$libraries = @{}
$runtimeHashes = @{}
$armHelpers = Get-LunetArmHelpers $PSBoundParameters
foreach ($helper in $armHelpers) { $runtimeHashes["lib/arm64-v8a/$($helper.Name)"] = $null }
$guestInputs = @{}
$guestAssets = $null
$ximEntry = 'lib/arm64-v8a/liblunet-xim-bridge.so'
$runtimeHashes[$ximEntry] = $null
$icdSha = $null
for ($index = 0; $index -lt $Abi.Count; $index++) {
    $libraryPath = (Resolve-Path -LiteralPath $NativeLibrary[$index]).Path
    Assert-LunetElf -Path $libraryPath -Abi $Abi[$index]
    $libraries[$Abi[$index]] = $libraryPath
    $runtimeHashes["lib/$($Abi[$index])/liblunet_core.so"] = (Get-FileHash -LiteralPath $libraryPath).Hash.ToLowerInvariant()
}
# Check the JNI declarations of both main and debug Kotlin against their owning libraries.
$ndkHome = Get-Item -LiteralPath (Join-Path $AndroidSdk 'ndk\30.0.16248370')
$ndkToolchain = Join-Path $ndkHome.FullName 'toolchains\llvm\prebuilt\windows-x86_64'
$llvmNm = Join-Path $ndkToolchain 'bin\llvm-nm.exe'
$llvmReadelf = Join-Path $ndkToolchain 'bin\llvm-readelf.exe'
if (-not (Test-Path -LiteralPath $llvmNm -PathType Leaf)) { throw "llvm-nm is missing: $llvmNm" }
if (-not (Test-Path -LiteralPath $llvmReadelf -PathType Leaf)) { throw "llvm-readelf is missing: $llvmReadelf" }
$declaredJni = foreach ($source in Get-ChildItem -Path (Join-Path $lunetRoot 'app\src\main\java'), (Join-Path $lunetRoot 'app\src\debug\java') -Recurse -Filter *.kt) {
    $text = [IO.File]::ReadAllText($source.FullName)
    $objects = [regex]::Matches($text, '(?m)^\s*(?:(?:internal|private)\s+)?object\s+(\w+)')
    foreach ($external in [regex]::Matches($text, 'external\s+fun\s+(\w+)')) {
        $owner = $objects | Where-Object { $_.Index -lt $external.Index } | Select-Object -Last 1
        if ($null -eq $owner) { throw "external fun $($external.Groups[1].Value) in $($source.Name) is not inside an object." }
        "Java_com_langame_lunet_$($owner.Groups[1].Value)_$($external.Groups[1].Value)"
    }
}
# The optional counter adapter and the core library own disjoint JNI entry points.
function Assert-LunetJniExports([string]$Library, [string[]]$Expected) {
    if (!$Expected.Count) { throw "No JNI declarations found for $Library" }
    $exports = @(& $llvmNm -D --defined-only -j $Library | Where-Object { $_ -clike 'Java_*' })
    if ($LASTEXITCODE -ne 0) { throw "llvm-nm failed on $Library" }

    $diff = @(Compare-Object -ReferenceObject $Expected -DifferenceObject $exports -CaseSensitive)
    if ($diff.Count) {
        $missing = @($diff | Where-Object SideIndicator -eq '<=' | ForEach-Object InputObject)
        $extra = @($diff | Where-Object SideIndicator -eq '=>' | ForEach-Object InputObject)
        throw ("JNI exports do not match $Library. " +
            "missing $($missing.Count): $($missing -join ', '). " +
            "unexpected $($extra.Count): $($extra -join ', ').")
    }
    Write-Host "[Lunet] Verified $($Expected.Count) JNI exports in $Library."
}

$counterJni = @($declaredJni | Where-Object { $_ -clike 'Java_com_langame_lunet_ArmCountersNative_*' })
$requiredJni = @($declaredJni | Where-Object { $counterJni -cnotcontains $_ })
foreach ($library in $libraries.Values) {
    Assert-LunetJniExports -Library $library -Expected $requiredJni
}
$counterLibrary = 'lib/arm64-v8a/liblunet_arm_counters.so'
$counterLicense = 'assets/licenses/arm-libGPUCounters-2.5.0-LICENSE.md'
$counterHashes = @{ $counterLibrary = $null; $counterLicense = $null; 'lib/x86_64/liblunet_arm_counters.so' = $null }
if (-not $ArmCountersRoot) { $ArmCountersRoot = $env:LUNET_ARM_COUNTERS_ROOT }
if ($ArmCountersRoot -and $Abi -contains 'arm64-v8a') {
    $ArmCountersRoot = (Resolve-Path -LiteralPath $ArmCountersRoot).ProviderPath
    $adapter = Join-Path $ArmCountersRoot 'jniLibs\arm64-v8a\liblunet_arm_counters.so'
    $notice = Join-Path $ArmCountersRoot $counterLicense
    $bytes = [IO.File]::ReadAllBytes($adapter)
    if ($bytes.Length -lt 64 -or [BitConverter]::ToString($bytes, 0, 6) -cne '7F-45-4C-46-02-01' -or
        [BitConverter]::ToUInt16($bytes, 16) -ne 3 -or [BitConverter]::ToUInt16($bytes, 18) -ne 183) {
        throw "Expected an arm64-v8a ELF shared library: $adapter"
    }
    Assert-LunetJniExports -Library $adapter -Expected $counterJni
    $counterHashes[$counterLibrary] = Get-LunetBytesSha256 $bytes
    $counterHashes[$counterLicense] = (Get-FileHash -LiteralPath $notice -Algorithm SHA256).Hash.ToLowerInvariant()
}
# Gradle comes from the checked-in wrapper (gradle\wrapper\gradle-wrapper.properties pins version and sha256).
$gradle = Join-Path $lunetRoot 'gradlew.bat'
foreach ($required in @((Join-Path $JdkHome 'bin\java.exe'), $gradle, (Join-Path $AndroidSdk 'platforms\android-37.0\android.jar'))) {
    if (-not (Test-Path -LiteralPath $required -PathType Leaf)) { throw "Required tool is missing: $required" }
}
$previous = @{}
foreach ($name in @('JAVA_HOME', 'ANDROID_HOME', 'ANDROID_USER_HOME', 'GRADLE_USER_HOME')) {
    $previous[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
}
try {
    $env:JAVA_HOME = (Resolve-Path -LiteralPath $JdkHome).Path
    $env:ANDROID_HOME = (Resolve-Path -LiteralPath $AndroidSdk).Path
    $env:ANDROID_USER_HOME = Join-Path $CacheRoot 'android-user'
    $env:GRADLE_USER_HOME = Join-Path $CacheRoot 'gradle-cache'
    $nativeRoot = if ($Variant -ceq 'Release') {
        Join-Path $CacheRoot 'release-native-libraries'
    } elseif ($BuildRoot) {
        Join-Path $CacheRoot 'native-libraries'
    } else {
        Join-Path $lunetRoot 'app\src\main\jniLibs'
    }
    foreach ($architecture in $Abi) {
        $nativeOutput = Join-Path $nativeRoot $architecture
        New-Item -ItemType Directory -Path $nativeOutput -Force | Out-Null
        Copy-Item -LiteralPath $libraries[$architecture] -Destination (Join-Path $nativeOutput 'liblunet_core.so')
        # liblunet_core.so may DT_NEEDED libc++_shared.so (c++_shared). Keep that runtime;
        # switching to c++_static changes the shared runtime used by the helpers.
        $stlTriple = @{ 'arm64-v8a' = 'aarch64-linux-android'; 'x86_64' = 'x86_64-linux-android' }
        if (-not $stlTriple.ContainsKey($architecture)) { throw "No NDK libc++_shared.so triple for ABI $architecture." }
        $stlSource = Join-Path $ndkToolchain ("sysroot\usr\lib\{0}\libc++_shared.so" -f $stlTriple[$architecture])
        if (-not (Test-Path -LiteralPath $stlSource -PathType Leaf)) { throw "NDK libc++_shared.so is missing: $stlSource" }
        Copy-Item -LiteralPath $stlSource -Destination (Join-Path $nativeOutput 'libc++_shared.so')
        $runtimeHashes["lib/$architecture/libc++_shared.so"] = (Get-FileHash -LiteralPath $stlSource).Hash.ToLowerInvariant()
        Write-Host "[Lunet] $architecture libc++_shared.so shipped from NDK $($ndkHome.Name) ($((Get-Item -LiteralPath $stlSource).Length) bytes)."

        $helperSrc = Join-Path ([IO.Path]::GetDirectoryName($libraries[$architecture])) 'liblunet_gralloc4_helper.so'
        if (-not (Test-Path -LiteralPath $helperSrc -PathType Leaf)) { throw "Gralloc4 helper is missing next to liblunet_core.so: $helperSrc" }
        Assert-LunetElf -Path $helperSrc -Abi $architecture
        Copy-Item -LiteralPath $helperSrc -Destination (Join-Path $nativeOutput 'liblunet_gralloc4_helper.so')
        $runtimeHashes["lib/$architecture/liblunet_gralloc4_helper.so"] = (Get-FileHash -LiteralPath $helperSrc).Hash.ToLowerInvariant()
        if ($architecture -eq 'x86_64') {
            # liblunet_core.so has DT_NEEDED libxkbcommon.so (lunet-wl-compositor links smithay's keyboard).
            $xkbSource = if ($X86_64XkbcommonDir) { Join-Path $X86_64XkbcommonDir 'libxkbcommon.so' } else { '' }
            if (-not $xkbSource -or -not (Test-Path -LiteralPath $xkbSource -PathType Leaf)) {
                throw 'x86_64 packaging needs -X86_64XkbcommonDir holding the x86_64 libxkbcommon.so liblunet_core.so links against.'
            }
            Assert-LunetElf -Path $xkbSource -Abi $architecture
            Copy-Item -LiteralPath $xkbSource -Destination (Join-Path $nativeOutput 'libxkbcommon.so')
            $runtimeHashes["lib/$architecture/libxkbcommon.so"] = (Get-FileHash -LiteralPath $xkbSource).Hash.ToLowerInvariant()
        }
        if ($architecture -eq 'arm64-v8a') {
            foreach ($guestLibrary in @('libproot.so', 'libproot-loader.so', 'libxkbcommon.so')) {
                $guestSource = Join-Path $GuestRuntimeLibraryDir $guestLibrary
                if (-not (Test-Path -LiteralPath $guestSource -PathType Leaf)) { throw "Guest runtime library is missing: $guestSource" }
                Assert-LunetElf -Path $guestSource -Abi $architecture
                Copy-Item -LiteralPath $guestSource -Destination (Join-Path $nativeOutput $guestLibrary)
                $runtimeHashes["lib/$architecture/$guestLibrary"] = (Get-FileHash -LiteralPath $guestSource).Hash.ToLowerInvariant()
            }
            # The launcher passes
            # --sysvipc/--link2symlink to PRoot and libxkbcommon must use filesDir/xkb as its data root.
            $guestMarkers = @{ 'libproot.so' = 'sysvipc'; 'libxkbcommon.so' = '/data/data/com.langame.lunet/files/xkb' }
            foreach ($guestLibrary in $guestMarkers.Keys) {
                $guestText = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes((Join-Path $GuestRuntimeLibraryDir $guestLibrary)))
                if (-not $guestText.Contains($guestMarkers[$guestLibrary])) { throw "Guest runtime $guestLibrary in $GuestRuntimeLibraryDir lacks '$($guestMarkers[$guestLibrary])'; rebuild it (scripts\lunet-proot, tools\xkb)." }
            }
            foreach ($helper in $armHelpers) {
                $name = $helper.Name
                $source = $helper['Path']
                if ($source) {
                    if (-not (Test-Path -LiteralPath $source -PathType Leaf)) { throw "Selected $name is missing: $source" }
                } else {
                    $source = Join-Path $GuestRuntimeLibraryDir $name
                    # Standalone guest tools may also be supplied under their build output names.
                    if ($helper['Program']) {
                        $program = Join-Path $GuestRuntimeLibraryDir $helper.Program
                        if (Test-Path -LiteralPath $program -PathType Leaf) { $source = $program }
                    }
                    if (-not (Test-Path -LiteralPath $source -PathType Leaf)) { continue }
                }
                $source = (Resolve-Path -LiteralPath $source).ProviderPath
                Assert-LunetElf -Path $source -Abi $architecture
                if ($name -eq 'liblunet-vfs.so') {
                    Assert-LunetVfsShim -Path $source -LlvmNm $llvmNm
                } elseif ($name -eq 'liblunet-vk-hexp-format.so') {
                    $layer = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($source))
                    if (-not $layer.Contains('LUNET_DXVK_HOST_TIMELINES')) {
                        throw "Guest Vulkan layer lacks DXVK host timelines in $source. Rebuild with make -C scripts/lunet-vk-hexp-format and refresh the runtime kit."
                    }
                }
                $digest = (Get-FileHash -LiteralPath $source).Hash.ToLowerInvariant()
                Copy-Item -LiteralPath $source -Destination (Join-Path $nativeOutput $name)
                $runtimeHashes["lib/$architecture/$name"] = $digest
                Write-Host "[Lunet] $name from $source, sha256 $digest."
            }
            $assets = @{
                'liblunet-evdev-x86_64.so'    = $GuestEvdevShimX86_64
                'lunet-steamclient64.dll'      = $GuestSteamClient64
                'lunet-steam-agent.exe'        = $GuestSteamAgent
                'wine-media-arm64ec.tar.zst'   = $GuestWineMedia
                'dxvk-sarek-arm64ec.tar.zst'   = $GuestDxvkSarek
            }
            # Existing signed Steam tools are immutable. Supply the reviewed
            # ARM64X + WoW64 pair together for Mobile, including old installs.
            $mobileDxvk = Join-Path $GuestRuntimeLibraryDir 'mobile-d3d9'
            $setup = if ($env:LUNET_SETUP_ASSETS) { Join-Path $env:LUNET_SETUP_ASSETS 'lunet-setup\default-setup.json' }
            $shipsMobile = $setup -and (Test-Path -LiteralPath $setup -PathType Leaf) -and
                (Select-String -LiteralPath $setup -SimpleMatch 'proton-lunet-mobile-arm64' -Quiet)
            if ((Test-Path -LiteralPath $mobileDxvk) -or ($shipsMobile -and $Variant -ceq 'Release')) {
                $receipt = Join-Path $lunetRoot '..\..\crates\lunet-core\src\steam_proton\mobile-d3d9.json'
                foreach ($entry in (Get-Content -LiteralPath $receipt -Raw | ConvertFrom-Json)) {
                    $source = Join-Path $mobileDxvk $entry.file
                    if (!(Test-Path -LiteralPath $source -PathType Leaf) -or
                        (Get-Item -LiteralPath $source).Length -ne $entry.size -or
                        (Get-FileHash -LiteralPath $source).Hash.ToLowerInvariant() -cne $entry.sha256) {
                        throw "Missing or mismatched Mobile D3D9 file: $source. Run mobile/export-d3d9.py."
                    }
                    $assets[$entry.file] = $source
                }
                $name = 'dxvk-d3d9-notices.txt'
                $source = Join-Path $mobileDxvk $name
                if (!(Test-Path -LiteralPath $source -PathType Leaf) -or !(Get-Item -LiteralPath $source).Length) {
                    throw "Mobile D3D9 notices are missing: $source"
                }
                $guestInputs[$name] = @{ Path = $source; Sha256 = (Get-FileHash -LiteralPath $source).Hash.ToLowerInvariant() }
            }
            foreach ($name in $assets.Keys) {
                $override = $assets[$name]
                $source = if ($override) { $override } else { Join-Path $GuestRuntimeLibraryDir $name }
                if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
                    if ($override) { throw "Selected $name is missing: $source" }
                    continue
                }
                $source = (Resolve-Path -LiteralPath $source).ProviderPath
                $digest = (Get-FileHash -LiteralPath $source).Hash.ToLowerInvariant()
                if ($name.EndsWith('.so')) {
                    Assert-LunetElf -Path $source -Abi 'x86_64'
                } else {
                    $header = Read-LunetHeader $source
                    if ($name.EndsWith('.zst')) {
                        if ($header.Length -lt 64 -or [BitConverter]::ToString($header, 0, 4) -cne '28-B5-2F-FD') {
                            throw "$name is not a zstd archive: $source"
                        }
                    } elseif ($header.Length -lt 64 -or $header[0] -ne 0x4D -or $header[1] -ne 0x5A) {
                        throw "$name is not a PE image: $source"
                    }
                }
                $guestInputs[$name] = @{ Path = $source; Sha256 = $digest }
            }
            $ximSrc = Join-Path $lunetRoot '..\..\crates\lunet-xim-bridge\dist\lunet-xim-bridge'
            $ximPinFile = Join-Path $lunetRoot '..\..\crates\lunet-xim-bridge\dist\lunet-xim-bridge.sha256'
            if (-not (Test-Path -LiteralPath $ximSrc -PathType Leaf)) { throw "Official xim bridge payload is missing: $ximSrc" }
            if (-not (Test-Path -LiteralPath $ximPinFile -PathType Leaf)) { throw "Official xim bridge pin is missing: $ximPinFile" }
            $ximBytes = [IO.File]::ReadAllBytes((Resolve-Path -LiteralPath $ximSrc).Path)
            $ximPin = ((Get-Content -LiteralPath $ximPinFile -Raw).Trim().ToLowerInvariant())
            $ximSha = Get-LunetBytesSha256 $ximBytes
            if ($ximSha -cne $ximPin) { throw "xim bridge payload sha256 $ximSha does not match pin $ximPin" }
            if ($ximBytes.Length -lt 64 -or [BitConverter]::ToUInt16($ximBytes, 18) -ne 183) { throw "xim bridge payload is not an aarch64 ELF: $ximSrc" }
            $ximInterpOff = [BitConverter]::ToUInt64($ximBytes, 32)
            $ximPhentsize = [BitConverter]::ToUInt16($ximBytes, 54)
            $ximPhnum = [BitConverter]::ToUInt16($ximBytes, 56)
            for ($xi = 0; $xi -lt $ximPhnum; $xi++) {
                $ph = [int]($ximInterpOff + [uint64]$xi * $ximPhentsize)
                if ($ph + 40 -gt $ximBytes.Length) { throw "xim bridge ELF program headers truncated" }
                $pType = [BitConverter]::ToUInt32($ximBytes, $ph)
                if ($pType -eq 3) {
                    $pOffset = [int][BitConverter]::ToUInt64($ximBytes, $ph + 8)
                    $pFilesz = [int][BitConverter]::ToUInt64($ximBytes, $ph + 32)
                    $interp = [Text.Encoding]::ASCII.GetString($ximBytes, $pOffset, [Math]::Max(0, $pFilesz)).Trim([char]0)
                    throw "xim bridge payload has PT_INTERP=$interp; official payload must be static musl (no Android linker)"
                }
            }
            Copy-Item -LiteralPath (Resolve-Path -LiteralPath $ximSrc).Path -Destination (Join-Path $nativeOutput 'liblunet-xim-bridge.so')
            $runtimeHashes[$ximEntry] = $ximSha
            Write-Host "[Lunet] XIM input: $($ximBytes.Length) bytes, sha256 $ximSha."

            $icdName = 'liblunet_panvk_android.so'
            $icdDest = Join-Path $nativeOutput $icdName
            if (-not $VerifiedAndroidIcd) {
                if (Test-Path -LiteralPath $icdDest) { throw "Unselected ICD remains in staging: $icdDest. Use a fresh CacheRoot or select the audited ICD explicitly." }
                Write-Host '[Lunet] Verified Mali Android ICD unavailable: no audited binary supplied; runtime capability checks remain enforced.'
            } else {
                if (-not (Test-Path -LiteralPath $VerifiedAndroidIcd -PathType Leaf)) { throw "Verified Android ICD is missing: $VerifiedAndroidIcd" }
                $icdItem = Get-Item -LiteralPath $VerifiedAndroidIcd
                # Keep in sync with crates/lunet-pc-runtime/src/driver_plan.rs VERIFIED_MALI_ANDROID_ICD_*.
                $verifiedIcdSize = 35676632
                $verifiedIcdSha = 'df3793e8f7b4766c2bba45d44872e7b9b65dfbff23e87f42f1f7cbedcfd6ed0d'
                if ($icdItem.Length -ne $verifiedIcdSize) {
                    throw "Verified Android ICD size $($icdItem.Length) does not match pin $verifiedIcdSize."
                }
                $icdSha = (Get-FileHash -LiteralPath $icdItem.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
                if ($icdSha -cne $verifiedIcdSha) { throw 'Verified Android ICD sha256 does not match VERIFIED_MALI_ANDROID_ICD_SHA256.' }
                $icdSourceFull = $icdItem.FullName
                $sameFile = (Test-Path -LiteralPath $icdDest -PathType Leaf) -and ((Resolve-Path -LiteralPath $icdDest).Path -eq $icdSourceFull)
                if (-not $sameFile) { Copy-Item -LiteralPath $icdSourceFull -Destination $icdDest -Force }
                Write-Host "[Lunet] $icdName shipped: $($icdItem.Length) bytes, sha256 matches verified pin."
            }
        }
    }
    # Debug-only ELFs are built from source, never taken from a checked-in prebuilt. They go to a
    # separate root that Gradle appends to the debug source set only (-PlunetDebugNativeRoot).
    $debugNativeRoot = Join-Path $CacheRoot 'debug-native-libraries'
    $wlSmokeSha = $null
    if ($Variant -ceq 'Debug' -and $Abi -contains 'arm64-v8a') {
        $xkbDir = if ($env:LUNET_XKBCOMMON_LIB_DIR) { $env:LUNET_XKBCOMMON_LIB_DIR } else { $GuestRuntimeLibraryDir }
        if (-not $xkbDir -or -not (Test-Path -LiteralPath (Join-Path $xkbDir 'libxkbcommon.so') -PathType Leaf)) {
            throw 'wl_smoke needs LUNET_XKBCOMMON_LIB_DIR (or -GuestRuntimeLibraryDir) holding the aarch64 libxkbcommon.so.'
        }
        if (-not (Test-Path -LiteralPath $CargoScriptPath -PathType Leaf)) { throw "Cargo script is missing: $CargoScriptPath" }
        $previousXkb = $env:LUNET_XKBCOMMON_LIB_DIR
        # Cargo reports progress on stderr; keep it as plain output instead of a terminating error.
        $previousPreference = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        $env:LUNET_XKBCOMMON_LIB_DIR = (Resolve-Path -LiteralPath $xkbDir).Path
        try {
            $cargoOutput = @(& powershell.exe -NoProfile -ExecutionPolicy Bypass -File $CargoScriptPath build --target aarch64-linux-android `
                --package lunet-wl-compositor --example wl_smoke --locked --message-format=json-render-diagnostics 2>&1)
            $cargoExit = $LASTEXITCODE
        } finally { $ErrorActionPreference = $previousPreference; $env:LUNET_XKBCOMMON_LIB_DIR = $previousXkb }
        $wlSmoke = $null
        foreach ($line in $cargoOutput) {
            $text = "$line"
            if ($text.StartsWith('{"reason"')) {
                $message = $text | ConvertFrom-Json
                if ($message.reason -eq 'compiler-artifact' -and $message.target.name -eq 'wl_smoke' -and $message.executable) {
                    $wlSmoke = $message.executable
                }
            } elseif ($text) { Write-Host $text }
        }
        if ($cargoExit -ne 0 -or -not $wlSmoke -or -not (Test-Path -LiteralPath $wlSmoke -PathType Leaf)) {
            throw "wl_smoke source build failed (exit $cargoExit, artifact '$wlSmoke'); refusing to package a debug APK without it."
        }
        $wlBytes = [IO.File]::ReadAllBytes($wlSmoke)
        if ($wlBytes.Length -lt 64 -or [BitConverter]::ToString($wlBytes, 0, 4) -ne '7F-45-4C-46' -or
            [BitConverter]::ToUInt16($wlBytes, 18) -ne 183) { throw "wl_smoke artifact is not an aarch64 ELF: $wlSmoke" }
        if (Test-Path -LiteralPath $debugNativeRoot) { Remove-Item -LiteralPath $debugNativeRoot -Recurse -Force }
        $debugOutput = Join-Path $debugNativeRoot 'arm64-v8a'
        New-Item -ItemType Directory -Path $debugOutput -Force | Out-Null
        Copy-Item -LiteralPath $wlSmoke -Destination (Join-Path $debugOutput 'libwl_smoke.so')
        $wlSmokeSha = Get-LunetBytesSha256 $wlBytes
        Write-Host "[Lunet] libwl_smoke.so built from source: $($wlBytes.Length) bytes, sha256 $wlSmokeSha."
    }
    $arguments = @('--no-daemon', '-p', $lunetRoot, "-PlunetAbi=$($Abi -join ',')")
    $stripped = @{}
    if ($Variant -ceq 'Release') {
        # Audited ICDs and the optional counter adapter have independent, byte-exact pins.
        $objcopy = Join-Path $ndkToolchain 'bin\llvm-objcopy.exe'
        $stripped = Remove-LunetReleaseDebugInfo -Root $nativeRoot -Hashes $runtimeHashes -LlvmReadelf $llvmReadelf -LlvmObjcopy $objcopy
    }
    if ($BuildRoot -or $Variant -ceq 'Release') {
        $arguments += "-PlunetNativeRoot=$([IO.Path]::GetFullPath($nativeRoot))"
    }
    if ($OfflineAssetsRoot) {
        $arguments += "-PlunetOfflineAssets=$((Resolve-Path -LiteralPath $OfflineAssetsRoot).Path)"
    }
    if ($counterHashes[$counterLibrary]) { $arguments += "-PlunetArmCountersRoot=$ArmCountersRoot" }
    if ($Variant -ceq 'Debug') { $arguments += "-PlunetDebugKeystore=$([IO.Path]::GetFullPath($DebugKeystorePath))" }
    if ($wlSmokeSha) { $arguments += "-PlunetDebugNativeRoot=$([IO.Path]::GetFullPath($debugNativeRoot))" }
    $protonSha = if ($GuestProtonArm64) { (Get-FileHash -LiteralPath $GuestProtonArm64).Hash.ToLowerInvariant() }
    if ($GuestProtonArm64 -and ($Variant -cne 'Debug' -or $Abi -notcontains 'arm64-v8a' -or
        $protonSha -cne '5d672fb5b178c3026eb714cb9e0735ab0add20e1b98129629757a5db1955f5a5')) {
        throw 'GuestProtonArm64 requires the reviewed local tool archive and a debug arm64 APK.'
    }
    if ($GuestProtonArm64) {
        $guestInputs['proton-lunet-arm64.tar.zst'] = @{ Path = $GuestProtonArm64; Sha256 = $protonSha }
    }
    if ($GuestProtonMobile) {
        $receiptPath = Join-Path $lunetRoot '..\..\crates\lunet-core\src\steam_proton\mobile-receipt.json'
        $receipt = (Get-Content -Raw -LiteralPath $receiptPath | ConvertFrom-Json).current
        $mobileSha = (Get-FileHash -Algorithm SHA256 -LiteralPath $GuestProtonMobile).Hash.ToLowerInvariant()
        if ($Variant -cne 'Debug' -or $Abi -notcontains 'arm64-v8a' -or $receipt.schema -ne 1 -or
            $receipt.id -cne 'proton-lunet-mobile-arm64' -or $mobileSha -cne $receipt.archiveSha256) {
            throw 'GuestProtonMobile requires the reviewed Mobile component and a debug arm64 APK.'
        }
        $guestInputs['proton-lunet-mobile-arm64.tar.zst'] = @{ Path = $GuestProtonMobile; Sha256 = $mobileSha }
    }
    if ($guestInputs.Count) {
        $guestAssets = Join-Path ([IO.Path]::GetFullPath($CacheRoot)) ('guest-assets-' + [guid]::NewGuid().ToString('N'))
        $guestAssetDir = Join-Path $guestAssets 'guest'
        [void][IO.Directory]::CreateDirectory($guestAssetDir)
        $lines = foreach ($name in $guestInputs.Keys | Sort-Object) {
            $inputFile = $guestInputs[$name]
            Copy-Item -LiteralPath $inputFile.Path -Destination (Join-Path $guestAssetDir $name)
            "$($inputFile.Sha256)  $name"
        }
        $manifest = Join-Path $guestAssetDir 'MANIFEST.sha256'
        [IO.File]::WriteAllText($manifest, ($lines -join [char]10) + [char]10, [Text.UTF8Encoding]::new($false))
        $manifestSha = (Get-FileHash -LiteralPath $manifest).Hash.ToLowerInvariant()
        $arguments += "-PlunetGuestAssets=$guestAssets"
    }
    if ($BuildRoot) {
        $arguments += @("-PlunetBuildRoot=$([IO.Path]::GetFullPath($BuildRoot))",
            '--project-cache-dir', (Join-Path $CacheRoot 'project-cache'))
    }
    $arguments += ":app:assemble$Variant"
    if ($Variant -ceq 'Debug' -and -not $ApplicationOnly) { $arguments += ':app:assembleDebugAndroidTest' }
    & $gradle @arguments
    if ($LASTEXITCODE -ne 0) { throw "Android build failed with exit code $LASTEXITCODE" }
    $outputRoot = if ($BuildRoot) { $BuildRoot } else { $lunetRoot }
    $apkName = if ($Variant -ceq 'Debug') { 'debug\app-debug.apk' } else { 'release\app-release-unsigned.apk' }
    $apkPath = Join-Path $outputRoot $(if ($BuildRoot) { "app\outputs\apk\$apkName" } else { "app\build\outputs\apk\$apkName" })
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::OpenRead($apkPath)
    try {
        if ($Abi -contains 'arm64-v8a' -and -not $runtimeHashes[$ximEntry]) {
            throw 'APK build omitted the pinned xim bridge payload.'
        }
        # A null digest forbids stale, unselected inputs from an earlier build.
        $expected = @{
            'assets/relay-verifier-key-ring.json' = $null
            'lib/arm64-v8a/liblunet_panvk_android.so' = $icdSha
            'lib/arm64-v8a/libwl_smoke.so' = $wlSmokeSha
        }
        if ($guestAssets) { $expected['assets/guest/MANIFEST.sha256'] = $manifestSha }
        foreach ($name in $guestInputs.Keys) { $expected["assets/guest/$name"] = $guestInputs[$name].Sha256 }
        $expected += $runtimeHashes
        Assert-LunetApkInputs -Archive $archive -Expected ($expected + $counterHashes)
    } finally { $archive.Dispose() }
    # Invoke in a child scope (do not dot-source): the helper's param() names would
    # otherwise overwrite $apkPath in this script.
    & (Join-Path $lunetRoot 'assert-apk-native-needed.ps1') -ApkPath $apkPath -LlvmReadelf $llvmReadelf -Release:($Variant -ceq 'Release')
    if ($LASTEXITCODE -ne 0) { throw "APK native dependency check failed with exit code $LASTEXITCODE" }
    $receiptRoot = if ($BuildRoot) { $BuildRoot } else { $CacheRoot }
    [ordered]@{ schema='langame.lunet-apk-build.v1'; variant=$Variant
        strippedLibraries=$stripped
        verifiedMaliAndroidIcdAvailable=($null -ne $icdSha); verifiedMaliAndroidIcdSha256=$icdSha
        apk=$apkPath; apkSha256=(Get-FileHash -LiteralPath $apkPath -Algorithm SHA256).Hash.ToLowerInvariant() } |
        ConvertTo-Json | Set-Content -LiteralPath (Join-Path $receiptRoot 'lunet-build.json') -Encoding UTF8
} finally {
    foreach ($name in $previous.Keys) {
        if ($null -eq $previous[$name]) {
            if (Test-Path -LiteralPath "Env:\$name") { Remove-Item -LiteralPath "Env:\$name" }
        } else { [Environment]::SetEnvironmentVariable($name, $previous[$name], 'Process') }
    }
    if ($guestAssets -and [IO.Directory]::Exists($guestAssetDir)) {
        foreach ($name in $guestInputs.Keys) { [IO.File]::Delete((Join-Path $guestAssetDir $name)) }
        [IO.File]::Delete((Join-Path $guestAssetDir 'MANIFEST.sha256'))
        [IO.Directory]::Delete($guestAssetDir)
        [IO.Directory]::Delete($guestAssets)
    }
}
