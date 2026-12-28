# Reproducible cross-build of libxkbcommon 1.13.2 for Lunet (arm64-v8a or x86_64, android-29).
# The XKB data root is compiled in (meson -Dxkb-config-root); Lunet installs its xkeyboard-config
# subset there from assets/xkb (XkbData.kt). No environment variable is needed at run time.
#   powershell -File build-libxkbcommon.ps1 -WorkRoot <new work directory> -NdkRoot <NDK 30.0.16248370> [-Abi x86_64]
# Output: <WorkRoot>\out\libxkbcommon.so (copy into the guest runtime directory used by build.ps1).
param(
    [Parameter(Mandatory)] [string] $WorkRoot,
    [Parameter(Mandatory)] [string] $NdkRoot,
    # arm64-v8a ships in the APK; x86_64 is what lunet-core links against for the emulator build.
    [ValidateSet('arm64-v8a', 'x86_64')] [string] $Abi = 'arm64-v8a'
)
$ErrorActionPreference = 'Stop'
$Version = '1.13.2'
$Api = 29
$XkbRoot = '/data/data/com.langame.lunet/files/xkb'
$Pins = @{
    "xkbcommon-$Version.tar.gz" = @('https://github.com/xkbcommon/libxkbcommon/archive/refs/tags/xkbcommon-1.13.2.tar.gz', 'acc4d5f7c3cbba5f9f8d08d8bdbeede84ecede46792f47929aa9321873385528')
    'win_flex_bison-2.5.25.zip' = @('https://github.com/lexxmark/winflexbison/releases/download/v2.5.25/win_flex_bison-2.5.25.zip', '8d324b62be33604b2c45ad1dd34ab93d722534448f55a16ca7292de32b6ac135')
}
if (-not (Test-Path -LiteralPath (Join-Path $NdkRoot 'source.properties'))) { throw "NDK not found: $NdkRoot" }
if ((Get-Content (Join-Path $NdkRoot 'source.properties')) -notcontains 'Pkg.Revision = 30.0.16248370') { throw 'NDK must be 30.0.16248370' }
$tc = Join-Path $NdkRoot 'toolchains\llvm\prebuilt\windows-x86_64\bin'
$dl = Join-Path $WorkRoot 'dl'
New-Item -ItemType Directory -Force $dl | Out-Null
foreach ($name in $Pins.Keys) {
    $file = Join-Path $dl $name
    if (-not (Test-Path -LiteralPath $file)) { Invoke-WebRequest -Uri $Pins[$name][0] -OutFile $file }
    $sha = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($sha -ne $Pins[$name][1]) { throw "$name sha256 $sha does not match pin $($Pins[$name][1])" }
}
$src = Join-Path $dl "libxkbcommon-xkbcommon-$Version"
if (-not (Test-Path -LiteralPath $src)) { tar -xzf (Join-Path $dl "xkbcommon-$Version.tar.gz") -C $dl; if ($LASTEXITCODE) { throw 'untar failed' } }
$wfb = Join-Path $dl 'winflexbison'
if (-not (Test-Path -LiteralPath $wfb)) { Expand-Archive (Join-Path $dl 'win_flex_bison-2.5.25.zip') $wfb; Copy-Item (Join-Path $wfb 'win_bison.exe') (Join-Path $wfb 'bison.exe') }
$venv = Join-Path $WorkRoot 'venv'
if (-not (Test-Path -LiteralPath $venv)) { python -m venv $venv; & (Join-Path $venv 'Scripts\pip') install -q meson==1.12.1 ninja; if ($LASTEXITCODE) { throw 'pip failed' } }
$meson = Join-Path $venv 'Scripts\meson.exe'
# bison/ninja are build-machine tools: put them on PATH for this process only.
$env:PATH = "$(Join-Path $venv 'Scripts');$wfb;$env:PATH"

$t = $tc -replace '\\', '/'
$triple, $cpuFamily, $cpu = if ($Abi -eq 'x86_64') { 'x86_64', 'x86_64', 'x86_64' } else { 'aarch64', 'aarch64', 'armv8' }
$cross = Join-Path $WorkRoot "android-$triple-$Api.ini"
@"
[binaries]
c = '$t/$triple-linux-android$Api-clang.cmd'
ar = '$t/llvm-ar.exe'
strip = '$t/llvm-strip.exe'
[host_machine]
system = 'android'
cpu_family = '$cpuFamily'
cpu = '$cpu'
endian = 'little'
"@ | Set-Content -LiteralPath $cross -Encoding ascii

$b = Join-Path $WorkRoot 'build'
if (Test-Path -LiteralPath $b) { throw "$b exists; use a fresh -WorkRoot" }
& $meson setup $b $src --cross-file $cross --prefix /usr --libdir lib --datadir /data/data/com.langame.lunet/files --buildtype release --default-library shared `
    -Denable-x11=false -Denable-wayland=false -Denable-tools=false -Denable-docs=false `
    -Denable-xkbregistry=false -Denable-bash-completion=false `
    "-Dxkb-config-root=$XkbRoot" "-Dxkb-config-extra-path=$XkbRoot" `
    "-Dxkb-config-versioned-extensions-path=$XkbRoot.d" "-Dxkb-config-unversioned-extensions-path=$XkbRoot.d" `
    "-Dx-locale-root=$XkbRoot/locale" `
    -Ddefault-rules=evdev -Ddefault-model=pc105 -Ddefault-layout=us
if ($LASTEXITCODE) { throw 'meson setup failed' }
& $meson compile -C $b
if ($LASTEXITCODE) { throw 'meson compile failed' }
$out = Join-Path $WorkRoot 'out'
New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item -LiteralPath (Join-Path $b 'libxkbcommon.so') -Destination (Join-Path $out 'libxkbcommon.so')
$so = Join-Path $out 'libxkbcommon.so'
$bytes = [IO.File]::ReadAllBytes($so)
$text = [Text.Encoding]::ASCII.GetString($bytes)
if (-not $text.Contains("$XkbRoot`0")) { throw "compiled root $XkbRoot not found in $so" }
foreach ($bad in @('/usr/share/X11/xkb', '/system/usr/share/X11/xkb')) { if ($text.Contains("$bad`0")) { throw "$so still contains $bad" } }
Get-FileHash -LiteralPath $so -Algorithm SHA256 | Format-List Hash, Path
