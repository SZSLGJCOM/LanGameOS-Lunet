#!/bin/bash
# Rebuild the release ARM64 glibc ICD in a fresh workspace and private mount namespace.
# Usage: bash build-release.sh {TURNIP-SOURCES.zip|-} NEW_WORKSPACE
set -euo pipefail
umask 022
export LC_ALL=C.UTF-8
here=$(cd -- "$(dirname -- "$0")" && pwd)
turnip=${1:?Pass a Turnip source ZIP or - to download}
[[ $turnip == - ]] || turnip=$(realpath -e "$turnip")
work=$(realpath -m "${2:?New workspace required}")
jobs=${LUNET_BUILD_JOBS:-4}
[[ $jobs =~ ^[1-9][0-9]*$ ]] || { echo 'Invalid LUNET_BUILD_JOBS' >&2; exit 2; }
[[ $EUID == 0 ]] || { echo 'Use an isolated Linux builder with chroot and mount privileges.' >&2; exit 2; }
mkdir -- "$work"
mkdir "$work/tmp"
export TMPDIR="$work/tmp" LUNET_PANVK_WORK_ROOT="$work"
root="$work/rootfs"
kbase=${LUNET_KBASE_ARCHIVE:-"$work/kbase.tar.gz"}
if [[ ! -f $kbase ]]; then
    [[ -z ${LUNET_KBASE_ARCHIVE:-} ]] || { echo "Missing kbase archive: $kbase" >&2; exit 1; }
    curl --proto "=https" -fsSL https://github.com/zenithblue-oss/panvk-kbase-android/archive/cf70e02b918e1864cbcd746a7fefa57b96c673ce.tar.gz -o "$kbase"
fi
if [[ -n ${LUNET_PANVK_TOOLCHAIN:-} ]]; then
    # Only accept a pristine toolchain. Never copy a live mount or a previous build.
    input=$(realpath "$LUNET_PANVK_TOOLCHAIN")
    [[ -d $input/usr && ! -e $input/workspace && $work/ != "$input/"* ]] || {
        echo 'Expected a clean build-panvk-cross.sh rootfs outside the output' >&2
        exit 1
    }
    mounts=$(
        export LUNET_PANVK_SOURCE_ONLY=1 LUNET_PANVK_MOUNTS_FILE=/proc/self/mounts
        source "$here/build-panvk-cross.sh"
        mounts_under "$input"
    )
    if [[ -n $mounts ]]; then
        echo "Refusing to copy mounted directories under $input" >&2
        exit 1
    fi
    cp -a --reflink=auto --one-file-system "$input" "$root"
    bash "$here/build-panvk-cross.sh" verify
else
    curl --proto "=https" -fsSL https://snapshot.debian.org/archive/debian/20261026T022331Z/pool/main/d/debootstrap/debootstrap_1.0.141_all.deb -o "$work/debootstrap.deb"
    unshare --mount --propagation private --fork bash "$here/build-panvk-cross.sh" rootfs
fi
mkdir "$root/workspace"
python3 -B "$here/prepare_release.py" "$turnip" "$kbase" "$root/workspace/panvk"

# All paths seen by Meson and generated source tools stay independent of the
# checkout location. Tar snapshots use Mesa's documented revision override.
unshare --mount --propagation private --fork bash -s -- "$root" "$jobs" <<'BUILD'
set -euo pipefail
for dir in sys proc dev; do
    mount --bind "/$dir" "$1/$dir"
done
cd /
project=/workspace/panvk/panvk-kbase-android
chroot "$1" /usr/bin/env -i LANG=C.UTF-8 HOME=/root PANVK_JOBS="$2" \
    PATH="$project/build/host-tools/bin:/usr/bin:/bin:/sbin:/usr/sbin" \
    MESA_GIT_SHA1_OVERRIDE=5a07217f034b3e50d8c7c7794f97a2df1742613b \
    PYTHONDONTWRITEBYTECODE=1 bash -seu -- "$project" <<'GUEST'
cd "$1"
(
    cd work/mesa
    gcc -std=c11 -Wall -Werror -o /tmp/vp-runs src/panfrost/libpan/tests/vp_runs.c \
        -Isrc/panfrost/libpan -Iinclude -Isrc -Isrc/panfrost
    /tmp/vp-runs
)
sh scripts/bootstrap-host-tools.sh
meson setup build/linux-glibc-cross work/mesa \
    -Dbuildtype=release -Dplatforms=x11,wayland -Dgallium-drivers= -Dvulkan-drivers=panfrost \
    -Dpanfrost-kmds=kbase -Dmesa-clc=system -Dprecomp-compiler=system \
    -Degl=disabled -Dgles1=disabled -Dgles2=disabled -Dopengl=false -Dglx=disabled \
    -Dgbm=disabled -Dzstd=disabled -Dlibunwind=disabled -Dllvm=disabled \
    --cross-file=/workspace/panvk/aarch64-gnu.ini
ninja -j "$PANVK_JOBS" -C build/linux-glibc-cross
aarch64-linux-gnu-strip -o /workspace/panvk/libvulkan_panfrost.so \
    build/linux-glibc-cross/src/panfrost/vulkan/libvulkan_panfrost.so
GUEST
BUILD

out="$work/out"
mkdir "$out"
cp "$root/workspace/panvk/libvulkan_panfrost.so" "$out/"
archive="$out/lunet-panvk-csf-26.3.1-lunet-arm64.tar.zst"
PROFILE=g615-v11-csf EXPECT_SO=b4722ca551b43f40d4580e227b18c9db6e53f3f8a0e94c4e93d5c608d94fad4b \
    bash "$here/pack_component.sh" "$out/libvulkan_panfrost.so" "$here/runtime-debs.lock" "$archive"
echo "9291e3cff5da9ad3387212cf41c01f3999472a649921aefecb858dc5c7df35e2  $archive" | sha256sum -c -
