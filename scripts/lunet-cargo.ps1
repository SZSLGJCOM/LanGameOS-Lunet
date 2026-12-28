#requires -Version 5.1
# Repository Cargo entry point: prepares the per-target environment, then runs cargo with the
# arguments unchanged and exits with cargo's exit code.
#
#   powershell -File scripts\lunet-cargo.ps1 <cargo arguments...>
#   powershell -File scripts\lunet-cargo.ps1 build --target x86_64-linux-android --package lunet-core --features android-jni --locked
#
# Target requirements:
#   x86_64-linux-android / aarch64-linux-android
#       ANDROID_HOME or ANDROID_SDK_ROOT: SDK holding ndk\30.0.16248370 (the ndkVersion pinned in
#       apps\lunet\app\build.gradle.kts). Sets CC_/CXX_/AR_<triple>, CARGO_TARGET_<TRIPLE>_LINKER,
#       LANGAME_ANDROID_NDK and LANGAME_NINJA (read by tools\cmake\android\*.toolchain.cmake).
#       Ninja/CMake come from PATH or the SDK cmake package. lunet-wl-compositor additionally
#       needs LUNET_XKBCOMMON_LIB_DIR (apps\lunet\tools\xkb\build-libxkbcommon.ps1 output).
#   aarch64-unknown-linux-gnu
#       LUNET_GLIBC_SYSROOT: guest glibc sysroot (crt/libc/libgcc_s copied from the lunet rootfs).
#   aarch64-unknown-linux-musl
#       nothing; rust-lld and the self-contained musl CRT come from the pinned toolchain.
# CARGO_HOME, CARGO_TARGET_DIR and the toolchain in rust-toolchain.toml apply as usual.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'lunet-development.psm1') -Force
$cargoArguments = [string[]]@($args | ForEach-Object { [string]$_ })
if ($cargoArguments.Count -eq 0) { throw 'Usage: lunet-cargo.ps1 <cargo arguments...>' }
$testBinaries = $cargoArguments[0] -ceq 'test' -or $cargoArguments -ccontains '--tests'
$environment = Get-LunetCargoEnvironment -Target (Get-LunetCargoTarget $cargoArguments) -TestBinaries:$testBinaries
$previous = @{}
try {
    foreach ($name in $environment.Keys) {
        $previous[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
        [Environment]::SetEnvironmentVariable($name, $environment[$name], 'Process')
    }
    $cargo = (Get-Command cargo.exe -CommandType Application -ErrorAction Stop).Source
    & $cargo @cargoArguments
    $exitCode = $LASTEXITCODE
} finally {
    foreach ($name in $previous.Keys) { [Environment]::SetEnvironmentVariable($name, $previous[$name], 'Process') }
}
exit $exitCode
