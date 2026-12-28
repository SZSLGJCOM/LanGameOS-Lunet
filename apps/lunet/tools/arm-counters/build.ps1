#requires -Version 5.1
# Offline build of the optional arm64 JNI adapter. Use a clean Arm libGPUCounters
# 2.5.0 checkout and pass the resulting OutputRoot to Lunet as -ArmCountersRoot.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$SourceRoot,
    [Parameter(Mandatory)][string]$AndroidSdk,
    [Parameter(Mandatory)][string]$OutputRoot
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$revision = '378c7b59e2dae87cbbffb0ac9cf96ed13c939823'
$source = (Resolve-Path -LiteralPath $SourceRoot).ProviderPath
$sdk = (Resolve-Path -LiteralPath $AndroidSdk).ProviderPath
$output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputRoot)
$checkout = & git --no-lazy-fetch -C $source rev-parse --show-toplevel
if ($LASTEXITCODE -ne 0 -or [IO.Path]::GetFullPath($checkout) -ne $source) {
    throw 'SourceRoot must be the root of the Arm libGPUCounters Git checkout.'
}
$head = & git --no-lazy-fetch -C $source rev-parse --verify HEAD
if ($LASTEXITCODE -ne 0 -or $head -cne $revision) {
    throw "Expected Arm libGPUCounters 2.5.0 at commit $revision."
}
$dirty = & git --no-lazy-fetch -C $source status --porcelain=v1 --ignored --untracked-files=all
if ($LASTEXITCODE -ne 0 -or $dirty) {
    throw 'Use a clean Arm checkout with no local changes or extra files.'
}
if ($output -eq $source -or $output.StartsWith("$source\", [StringComparison]::OrdinalIgnoreCase)) {
    throw 'OutputRoot must be outside the Arm source checkout.'
}

$ndk = Join-Path $sdk 'ndk\30.0.16248370'
if ((Get-Content -LiteralPath (Join-Path $ndk 'source.properties')) -notcontains 'Pkg.Revision = 30.0.16248370') {
    throw 'Use the same Android NDK 30.0.16248370 as Lunet.'
}
$toolchain = Join-Path $ndk 'build\cmake\android.toolchain.cmake'
$llvm = Join-Path $ndk 'toolchains\llvm\prebuilt\windows-x86_64\bin'
$cmake = Join-Path $sdk 'cmake\3.22.1\bin\cmake.exe'
$ninja = Join-Path $sdk 'cmake\3.22.1\bin\ninja.exe'
$build = Join-Path $output 'build'
$config = @(
    '-S', $source, '-B', $build, '-G', 'Ninja',
    "-DCMAKE_MAKE_PROGRAM=$ninja", "-DCMAKE_TOOLCHAIN_FILE=$toolchain",
    '-DANDROID_ABI=arm64-v8a', '-DANDROID_PLATFORM=android-29', '-DANDROID_STL=c++_static',
    '-DCMAKE_BUILD_TYPE=Release', '-DHWCPIPE_ENABLE_LTO=OFF'
)
& $cmake @config
if ($LASTEXITCODE -ne 0) { throw 'Failed to configure Arm libGPUCounters.' }
& $cmake --build $build --target hwcpipe -j 2
if ($LASTEXITCODE -ne 0) { throw 'Failed to build Arm libGPUCounters.' }

$library = Join-Path $build 'liblunet_arm_counters.so'
$link = @(
    '--target=aarch64-linux-android29', '-std=c++17', '-fPIC', '-shared', '-static-libstdc++',
    '-O2', '-fvisibility=hidden', '-fno-rtti', '-fno-exceptions', '-Wl,-z,max-page-size=16384',
    '-Wl,--no-undefined', '-Wl,--exclude-libs,ALL', '-Wl,-soname,liblunet_arm_counters.so',
    '-o', $library, "-I$source\hwcpipe\include", "-I$source\backend\device\include",
    "-I$source\backend\device\src", (Join-Path $PSScriptRoot 'counters.cpp'),
    (Join-Path $build 'hwcpipe\libhwcpipe.a'), (Join-Path $build 'backend\device\libdevice.a'),
    '-ldl', '-llog'
)
& (Join-Path $llvm 'clang++.exe') @link
if ($LASTEXITCODE -ne 0) { throw 'Failed to link liblunet_arm_counters.so.' }
& (Join-Path $llvm 'llvm-strip.exe') --strip-unneeded $library
if ($LASTEXITCODE -ne 0) { throw 'Failed to strip liblunet_arm_counters.so.' }
$exports = @(& (Join-Path $llvm 'llvm-nm.exe') -D --defined-only -j $library | Where-Object { $_ -clike 'Java_*' })
if ($LASTEXITCODE -ne 0) { throw "Could not inspect JNI exports of $library." }
$expected = 'open', 'read', 'close' | ForEach-Object { "Java_com_langame_lunet_ArmCountersNative_$_" }
if (Compare-Object -ReferenceObject $expected -DifferenceObject $exports -CaseSensitive) {
    throw "Unexpected JNI exports in $library ($($exports -join ', '))."
}

# Keep CMake intermediates out of both source sets. Publish only the verified ELF and notice.
$jni = Join-Path $output 'jniLibs\arm64-v8a'
$licenses = Join-Path $output 'assets\licenses'
[void][IO.Directory]::CreateDirectory($jni)
[void][IO.Directory]::CreateDirectory($licenses)
Copy-Item -LiteralPath (Join-Path $source 'LICENSE.md') -Destination (Join-Path $licenses 'arm-libGPUCounters-2.5.0-LICENSE.md')
Copy-Item -LiteralPath $library -Destination $jni
Get-FileHash -LiteralPath (Join-Path $jni 'liblunet_arm_counters.so') -Algorithm SHA256
