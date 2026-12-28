#!/usr/bin/env bash
# Run after the parent recipe's fetch, tools and sysroot steps on x86_64 Linux.
set -euo pipefail
umask 022

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
: "${WORK:?set WORK to an absolute build directory}"
[[ $WORK = /* && -d "$WORK" ]] || { echo "WORK must be an absolute directory" >&2; exit 2; }
work=$(cd "$WORK" && pwd -P)
jobs=${JOBS:-6}
[[ $jobs =~ ^[1-9][0-9]*$ ]] || { echo "invalid JOBS" >&2; exit 2; }
cache=${DL_DIR:-$work/dl}
tools="$work/tools"
sysroot="$work/sysroot-arm64"
export LC_ALL=C TZ=UTC SOURCE_DATE_EPOCH=1793577600
export PATH="$tools/llvm-mingw/bin:$tools/venv/bin:$tools/glslang/bin:$tools/host/usr/bin:$PATH"
export PYTHONDONTWRITEBYTECODE=1
export M4="$tools/host/usr/bin/m4" BISON_PKGDATADIR="$tools/host/usr/share/bison"

if [[ $# -gt 1 || ${1:-all} != all ]]; then
    echo "usage: WORK=/path bash mobile/build.sh all" >&2
    exit 2
fi
if [[ -e "$work/mobile" || -L "$work/mobile" ]]; then
    echo "Checking existing mobile build. Use a fresh WORK to rebuild." >&2
    exec python3 -B "$here/verify.py" "$work/mobile"
fi
for tool in llvm-mingw/bin/{arm64ec-w64-mingw32-clang,llvm-strip,llvm-readobj} \
            venv/bin/meson venv/bin/ninja glslang/bin/glslangValidator; do
    [[ -x "$tools/$tool" ]] || { echo "Run build.sh tools first. Missing $tool" >&2; exit 2; }
done
[[ -f "$sysroot/usr/include/stdio.h" ]] || { echo "Run build.sh sysroot first." >&2; exit 2; }
tmp=$(mktemp -d "$work/.lunet-mobile.XXXXXXXX")
echo "Building in $tmp" >&2
src="$tmp/src"
out="$tmp/output"
stage="$out/stage"
mkdir -p "$src" "$stage"
python3 -B "$here/verify.py" --inputs > "$tmp/inputs.json"
python3 -B "$here/source.py" "$src" "$cache" --notices "$out/notices" --llvm "$tools/llvm-mingw"
python3 -B "$here/test-runtime.py" "$src"

build_fex() {
    local arch target triple build hash
    hash=$(< "$src/fex-build-id")
    mkdir -p "$stage/fex"/{aarch64-windows,aarch64-unix}
    for arch in arm64ec wow64; do
        triple=arm64ec-w64-mingw32
        if [[ $arch = wow64 ]]; then triple=aarch64-w64-mingw32; fi
        target=${arch}fex
        build="$tmp/fex-$arch"
        cmake -G Ninja -S "$src/fex" -B "$build" \
            -DCMAKE_TOOLCHAIN_FILE="$src/fex/Data/CMake/toolchain_mingw.cmake" \
            -DMINGW_TRIPLE="$triple" -DCMAKE_BUILD_TYPE=Release -DTUNE_CPU=none \
            -DCMAKE_INSTALL_PREFIX=/usr -DCMAKE_INSTALL_LIBDIR=/usr/lib/wine/aarch64-windows \
            -DBUILD_TESTING=OFF -DENABLE_CCACHE=OFF -DENABLE_LTO=OFF \
            -DENABLE_JEMALLOC_GLIBC_ALLOC=OFF -DENABLE_ASSERTIONS=OFF \
            -DOVERRIDE_HASH="$hash" -DOVERRIDE_VERSION="FEX-2611.1-Lunet-${hash:0:12}" \
            -DCMAKE_SHARED_LINKER_FLAGS="-static -Wl,--file-alignment=4096,/mllvm:-align-loops=1,--no-insert-timestamp" \
            -DCMAKE_CXX_FLAGS="-ffile-prefix-map=$tmp=." -DCMAKE_C_FLAGS="-ffile-prefix-map=$tmp=."
        cmake --build "$build" --target "$target" --parallel "$jobs"
        llvm-strip --strip-debug "$build/Bin/lib$target.dll" -o "$stage/fex/aarch64-windows/lib$target.dll"
    done
    build="$tmp/unixlib"
    cmake -G Ninja -S "$src/fex/Source/Windows/UnixLib" -B "$build" \
        -DCMAKE_BUILD_TYPE=Release -DCMAKE_SYSTEM_NAME=Linux -DCMAKE_SYSTEM_PROCESSOR=aarch64 \
        -DCMAKE_CXX_COMPILER="$tools/llvm-mingw/bin/clang++" \
        -DCMAKE_CXX_COMPILER_TARGET=aarch64-linux-gnu -DCMAKE_SYSROOT="$sysroot" \
        -DCMAKE_SHARED_LINKER_FLAGS="-fuse-ld=lld -Wl,-z,max-page-size=16384"
    cmake --build "$build" --parallel "$jobs"
    for arch in arm64ec wow64; do
        llvm-strip --strip-debug "$build/lib${arch}fex.so" -o "$stage/fex/aarch64-unix/lib${arch}fex.so"
    done
    if [[ -n ${QEMU_AARCH64:-} ]]; then
        clang++ --target=aarch64-linux-gnu --sysroot="$sysroot" -fuse-ld=lld -std=c++17 -O2 \
            -I "$src/fex/Source/Windows/UnixLib" "$here/test-unixlib.cpp" -ldl -o "$tmp/test-unixlib"
        "$QEMU_AARCH64" -L "$sysroot" "$tmp/test-unixlib" "$stage"/fex/aarch64-unix/*.so
    fi
}

build_graphics() {
    local name=$1 abi=$2 machine triple build dll d3d8=false
    local -a args=()
    case "$abi" in
        arm64ec|arm64x) machine=arm64ec ;;
        x64) machine=x86_64 ;;
        x32|x86) machine=i686 ;;
        *) echo "Unsupported target $abi" >&2; exit 2 ;;
    esac
    triple=$machine-w64-mingw32
    build="$tmp/$name-$abi"
    mkdir -p "$stage/$name/$abi"
    # Use the same pinned LLVM tools for DXVK and VKD3D. A system widl can
    # generate incompatible Wine headers, even on an otherwise clean host.
    cat > "$build.ini" <<CROSS
[binaries]
widl = '$triple-widl'
widl-mingw-tools-fallback = '$triple-widl'
CROSS
    if [[ $abi = arm64x ]]; then
        cat >> "$build.ini" <<'CROSS'
[host_machine]
cpu = 'aarch64'
[built-in options]
c_args = ['-march=armv8.2-a', '-marm64x']
cpp_args = ['-march=armv8.2-a', '-marm64x']
c_link_args = ['-marm64x', '-Wl,--no-insert-timestamp']
cpp_link_args = ['-marm64x', '-Wl,--no-insert-timestamp']
CROSS
    else
        cat >> "$build.ini" <<'CROSS'
[built-in options]
c_link_args = ['-Wl,--no-insert-timestamp']
cpp_link_args = ['-Wl,--no-insert-timestamp']
CROSS
    fi
    if [[ $name = dxvk ]]; then
        if [[ $abi = arm64x || $abi = x32 ]]; then d3d8=true; fi
        args=(-Dbuild_id=true -Denable_d3d8="$d3d8" -Denable_d3d9=true -Denable_d3d10=true)
    else
        args=(-Dstrip=true -Denable_tests=false -Denable_extras=false -Denable_profiling=false
              -Denable_renderdoc=false -Denable_descriptor_qa=false)
    fi
    meson setup "$build" "$src/$name" --buildtype=release --wrap-mode=nodownload \
        --cross-file "$here/../cross/dxvk-$machine.ini" --cross-file "$build.ini" "${args[@]}"
    ninja -C "$build" -j "$jobs"
    if [[ $name = dxvk ]]; then
        python3 -B "$here/test-runtime.py" --shaders "$build"
        if [[ $d3d8 = true ]]; then cp "$build"/src/d3d8/d3d8.dll "$stage/dxvk/$abi/"; fi
        cp "$build"/src/{d3d9/d3d9,d3d10/d3d10core,d3d11/d3d11,dxgi/dxgi}.dll "$stage/dxvk/$abi/"
    else
        for dll in d3d12 d3d12core; do
            llvm-strip --strip-debug "$build/libs/$dll/$dll.dll" -o "$stage/vkd3d/$abi/$dll.dll"
        done
    fi
}

build_fex
for abi in arm64x x32 arm64ec x64; do build_graphics dxvk "$abi"; done
for abi in arm64x x86 x64; do build_graphics vkd3d "$abi"; done

python3 -B "$here/verify.py" "$out" --package "$tmp/inputs.json"
mv -nT -- "$out" "$work/mobile"
[[ ! -e "$out" ]] || { echo "Another build already populated $work/mobile" >&2; exit 1; }
echo "Mobile components ready in $work/mobile"
