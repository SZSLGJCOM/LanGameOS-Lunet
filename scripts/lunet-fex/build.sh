#!/usr/bin/env bash
# Cross-compile the Linux translator and graphics thunks. No binfmt registration.
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd)
: "${WORK:?Use a new directory on a Linux filesystem}"
: "${LLD:?Path to ld.lld}"
: "${ARM64_GL:?Path to the ARM64 libGL.so.1 from the guest base}"
export LC_ALL=C.UTF-8 SOURCE_DATE_EPOCH=1794424438
if (( $# > 1 )); then echo "Usage: build.sh [prepared-source-directory]" >&2; exit 2; fi
if (( $# )); then prepared=$(realpath "$1"); fi
mkdir -p "$WORK"
cd "$WORK"
export WORK="$PWD"
mkdir src
if (( $# )); then
    cp -R "$prepared/fex" "$prepared/fex-build-id" src/
else
    python3 -B - "$here/../../apps/lunet/tools/x86-runtime-build/mobile" <<'PY'
from pathlib import Path
import sys

sys.path.insert(0, sys.argv[1])
import source

# Include the DRM ioctls, Linux allocator and the thunk generator's Vulkan ABI.
source.FEX_LINKS |= {"External/drm-headers", "External/jemalloc_glibc", "External/Vulkan-Headers"}
source.prepare("fex", Path("src"), Path("dl"))
PY
    patch --batch --forward --fuzz=0 -p1 -d src/fex < "$here/generator-order.patch"
fi
flags="-ffile-prefix-map=$WORK=/usr/src/lunet-fex"
link="-fuse-ld=$LLD -Wl,--threads=3,--thinlto-jobs=3,-z,max-page-size=65536"
cmake -S src/fex -B build -G Ninja \
    -DCMAKE_SYSTEM_NAME=Linux -DCMAKE_SYSTEM_PROCESSOR=aarch64 \
    -DCMAKE_C_COMPILER=clang-19 -DCMAKE_CXX_COMPILER=clang++-19 \
    -DCMAKE_C_COMPILER_TARGET=aarch64-linux-gnu -DCMAKE_CXX_COMPILER_TARGET=aarch64-linux-gnu \
    -DCMAKE_ASM_COMPILER_TARGET=aarch64-linux-gnu -DCMAKE_CXX_SCAN_FOR_MODULES=OFF \
    -DCMAKE_FIND_ROOT_PATH=/usr/aarch64-linux-gnu \
    -DCMAKE_FIND_ROOT_PATH_MODE_PROGRAM=NEVER -DCMAKE_FIND_ROOT_PATH_MODE_PACKAGE=ONLY \
    -DCMAKE_FIND_ROOT_PATH_MODE_INCLUDE=ONLY -DCMAKE_FIND_ROOT_PATH_MODE_LIBRARY=ONLY \
    -DCMAKE_C_FLAGS="$flags" -DCMAKE_CXX_FLAGS="$flags" -DCMAKE_EXE_LINKER_FLAGS="$link" \
    -DCMAKE_INSTALL_PREFIX=/opt/lunet/x86 -DCMAKE_BUILD_TYPE=Release \
    -DOVERRIDE_VERSION=FEX-2611.1-lunet -DOVERRIDE_HASH="$(cat src/fex-build-id)" \
    -DTUNE_CPU=none -DENABLE_LTO=ON -DENABLE_CCACHE=OFF -DBUILD_TESTING=OFF \
    -DBUILD_FEXCONFIG=OFF -DBUILD_STEAM_SUPPORT=ON -DENABLE_OFFLINE_TELEMETRY=OFF
cmake --build build --parallel 3 --target FEX FEXServer
bash "$here/thunks.sh"
