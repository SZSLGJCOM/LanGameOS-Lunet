#!/bin/bash
# Cross-build of the PanVK-kbase glibc ICD (Mesa 5a07217f + zenithblue-oss cf70e02b / tag panvk-kbase-v26.3.1-3; 【历史】5b87b74d/rc4) in a pinned Debian trixie amd64 chroot.
# Usage: sudo build-panvk-cross.sh rootfs | build <name> [diff-file]
set -euo pipefail
SNAP=20261026T022331Z
SNAP_SEC=20261026T041303Z
M=https://snapshot.debian.org/archive/debian/$SNAP
MS=https://snapshot.debian.org/archive/debian-security/$SNAP_SEC
TOP=${LUNET_PANVK_WORK_ROOT:-/workspace/debrepro-x}
BASE=$TOP/rootfs
SRC_TGZ=$TOP/src.tar.gz
SRC_SHA=3d80ca424b4e4fba9d5e62fb958cea472b8f3bcd6377741b9fef7294ca9e4143  # github archive cf70e02b…; 【历史】2962b580… (5b87b74d)
ZB=panvk-kbase-android-cf70e02b918e1864cbcd746a7fefa57b96c673ce
MESA_COMMIT=5a07217f034b3e50d8c7c7794f97a2df1742613b
MESA_REPO=https://gitlab.freedesktop.org/mesa/mesa.git
PROFILE=g615-v11-csf
JOBS=${LUNET_BUILD_JOBS:-4}
# Lunet patch series (patches/series): "<tree> <file>" per line, tree = zb (panvk-kbase-android
# checkout, before its apply-patches.sh) or mesa (Mesa tree, after it). PATCH_SERIES= disables it.
PATCH_SERIES=${PATCH_SERIES-$(dirname "$(realpath "$0")")/patches/series}
MOUNTS_FILE=${LUNET_PANVK_MOUNTS_FILE:-/proc/self/mounts}
DEBOOTSTRAP_DEB_SHA=8c02cb8ad712eb67afb0d23fab175c562804cc97eda70b70cb0f3bc2a21732d7
PINS=(
  binutils-aarch64-linux-gnu=2.44-3
  binutils=2.44-3
  bison=2:3.8.2+dfsg-1+b2
  ccache=4.11.2-2
  clang-19=1:19.1.7-3+b1
  cpp-14-aarch64-linux-gnu=14.2.0-19cross1
  cpp-aarch64-linux-gnu=4:14.2.0-1
  flex=2.6.4-8.2+b4
  g++-14-aarch64-linux-gnu=14.2.0-19cross1
  g++-14=14.2.0-19
  g++-aarch64-linux-gnu=4:14.2.0-1
  gcc-14-aarch64-linux-gnu-base=14.2.0-19cross1
  gcc-14-aarch64-linux-gnu=14.2.0-19cross1
  gcc-14-base:arm64=14.2.0-19
  gcc-14=14.2.0-19
  gcc-aarch64-linux-gnu=4:14.2.0-1
  git=1:2.47.3-0+deb13u1
  glslang-tools=15.1.0+1.4.309.0-1
  libasan8-arm64-cross=14.2.0-19cross1
  libatomic1-arm64-cross=14.2.0-19cross1
  libbsd0:arm64=0.12.2-2
  libc6-arm64-cross=2.41-11cross1
  libc6-dev-arm64-cross=2.41-11cross1
  libc6-dev:arm64=2.41-12+deb13u4
  libc6-dev=2.41-12+deb13u4
  libc6:arm64=2.41-12+deb13u4
  libclang-19-dev=1:19.1.7-3+b1
  libclc-19-dev=1:19.1.7-3
  libcrypt-dev:arm64=1:4.4.38-1
  libcrypt1:arm64=1:4.4.38-1
  libdrm-amdgpu1:arm64=2.4.124-2
  libdrm-dev:arm64=2.4.124-2
  libdrm-dev=2.4.124-2
  libdrm-etnaviv1:arm64=2.4.124-2
  libdrm-freedreno1:arm64=2.4.124-2
  libdrm-nouveau2:arm64=2.4.124-2
  libdrm-radeon1:arm64=2.4.124-2
  libdrm-tegra0:arm64=2.4.124-2
  libdrm2:arm64=2.4.124-2
  libedit2:arm64=3.1-20250104-1
  libelf-dev:arm64=0.192-4
  libelf-dev=0.192-4
  libelf1t64:arm64=0.192-4
  libexpat1-dev:arm64=2.9.0-1~deb13u1
  libexpat1-dev=2.9.0-1~deb13u1
  libexpat1:arm64=2.9.0-1~deb13u1
  libffi-dev:arm64=3.4.8-2
  libffi8:arm64=3.4.8-2
  libgcc-14-dev-arm64-cross=14.2.0-19cross1
  libgcc-s1-arm64-cross=14.2.0-19cross1
  libgcc-s1:arm64=14.2.0-19
  libgomp1-arm64-cross=14.2.0-19cross1
  libhwasan0-arm64-cross=14.2.0-19cross1
  libidn2-0:arm64=2.3.8-2
  libitm1-arm64-cross=14.2.0-19cross1
  libllvm19:arm64=1:19.1.7-3+b1
  libllvmspirvlib-19-dev=19.1.6-1
  liblsan0-arm64-cross=14.2.0-19cross1
  liblzma5:arm64=5.8.1-1+deb13u2
  libmd0:arm64=1.1.0-2+b1
  libpciaccess-dev:arm64=0.17-3+b3
  libpciaccess0:arm64=0.17-3+b3
  libstdc++-14-dev-arm64-cross=14.2.0-19cross1
  libstdc++-14-dev=14.2.0-19
  libstdc++6-arm64-cross=14.2.0-19cross1
  libstdc++6:arm64=14.2.0-19
  libtinfo6:arm64=6.5+20250216-2
  libtsan2-arm64-cross=14.2.0-19cross1
  libubsan1-arm64-cross=14.2.0-19cross1
  libunistring5:arm64=1.3-2
  libvulkan1:arm64=1.4.309.0-1
  libwayland-bin=1.23.1-3
  libwayland-client0:arm64=1.23.1-3
  libwayland-cursor0:arm64=1.23.1-3
  libwayland-dev:arm64=1.23.1-3
  libwayland-egl1:arm64=1.23.1-3
  libwayland-server0:arm64=1.23.1-3
  libx11-6:arm64=2:1.8.12-1
  libx11-dev:arm64=2:1.8.12-1
  libx11-xcb-dev:arm64=2:1.8.12-1
  libx11-xcb-dev=2:1.8.12-1
  libx11-xcb1:arm64=2:1.8.12-1
  libxau-dev:arm64=1:1.0.11-1
  libxau6:arm64=1:1.0.11-1
  libxcb-dri3-0:arm64=1.17.0-2+b1
  libxcb-dri3-dev:arm64=1.17.0-2+b1
  libxcb-present-dev:arm64=1.17.0-2+b1
  libxcb-present0:arm64=1.17.0-2+b1
  libxcb-randr0-dev:arm64=1.17.0-2+b1
  libxcb-randr0:arm64=1.17.0-2+b1
  libxcb-render0-dev:arm64=1.17.0-2+b1
  libxcb-render0:arm64=1.17.0-2+b1
  libxcb-shape0-dev:arm64=1.17.0-2+b1
  libxcb-shape0:arm64=1.17.0-2+b1
  libxcb-shm0-dev:arm64=1.17.0-2+b1
  libxcb-shm0:arm64=1.17.0-2+b1
  libxcb-sync-dev:arm64=1.17.0-2+b1
  libxcb-sync1:arm64=1.17.0-2+b1
  libxcb-xfixes0-dev:arm64=1.17.0-2+b1
  libxcb-xfixes0:arm64=1.17.0-2+b1
  libxcb1-dev:arm64=1.17.0-2+b1
  libxcb1-dev=1.17.0-2+b1
  libxcb1:arm64=1.17.0-2+b1
  libxdmcp-dev:arm64=1:1.1.5-1
  libxdmcp6:arm64=1:1.1.5-1
  libxext-dev:arm64=2:1.3.4-1+b3
  libxext6:arm64=2:1.3.4-1+b3
  libxml2:arm64=2.12.7+dfsg+really2.9.14-2.1+deb13u3
  libxrandr-dev:arm64=2:1.5.4-1+b3
  libxrandr-dev=2:1.5.4-1+b3
  libxrandr2:arm64=2:1.5.4-1+b3
  libxrender-dev:arm64=1:0.9.12-1
  libxrender1:arm64=1:0.9.12-1
  libxshmfence-dev:arm64=1.3.3-1
  libxshmfence1:arm64=1.3.3-1
  libz3-4:arm64=4.13.3-1
  libzstd-dev:arm64=1.5.7+dfsg-1
  libzstd1:arm64=1.5.7+dfsg-1
  linux-libc-dev-arm64-cross=6.12.38-1cross1
  linux-libc-dev=6.12.113-1
  llvm-19-dev=1:19.1.7-3+b1
  llvm-spirv-19=19.1.6-1
  mesa-vulkan-drivers:arm64=25.0.7-2+deb13u1
  meson=1.7.0-1
  ninja-build=1.12.1-1
  pkgconf=1.8.1-4
  python3-mako=1.3.9-1
  python3-packaging=25.0-1
  python3-yaml=6.0.2-1+b2
  python3=3.13.5-1
  spirv-tools=2025.1~rc1-1
  vulkan-tools:arm64=1.4.304.0+dfsg1-1
  wayland-protocols=1.44-1
  zlib1g-dev:arm64=1:1.3.dfsg+really1.3.1-1+b1
  zlib1g-dev=1:1.3.dfsg+really1.3.1-1+b1
  zlib1g:arm64=1:1.3.dfsg+really1.3.1-1+b1
gcc=4:14.2.0-1
g++=4:14.2.0-1
cpp=4:14.2.0-1
make=4.4.1-2
pkg-config=1.8.1-4
glslang-tools=15.1.0+1.4.309.0-1
python3-packaging=25.0-1
)
cr() { local r=$1; shift; chroot "$r" /usr/bin/env -i PATH=/usr/sbin:/usr/bin:/sbin:/bin HOME=/root LC_ALL=C.UTF-8 TZ=UTC DEBIAN_FRONTEND=noninteractive "$@"; }
# Bind mounts of the host /proc, /sys and /dev live inside each chroot. A plain
# `rm -rf` of a chroot that still has them mounted deletes host device nodes, so
# every mount is undone on any exit and rm refuses a tree that still has mounts.
ACTIVE_ROOT=
mounts_under() { awk -v p="$(realpath -m "$1")/" '{ m = $2; gsub(/\\040/, " ", m); if (index(m "/", p) == 1) print m }' "$MOUNTS_FILE"; }
mnt() {
  ACTIVE_ROOT=$1
  for d in proc sys dev dev/pts; do mkdir -p "$1/$d"; mountpoint -q "$1/$d" || mount --bind /$d "$1/$d"; done
  mkdir -p "$1/tmp"; chmod 1777 "$1/tmp"; cp /etc/resolv.conf "$1/etc/resolv.conf"
}
umnt() {
  for d in dev/pts dev sys proc; do if mountpoint -q "$1/$d"; then umount "$1/$d" || umount -l "$1/$d" ||
    { echo "UMOUNT-FAIL $1/$d: umount and umount -l failed (rc=$?)" >&2; grep -F " $1/$d " "$MOUNTS_FILE" >&2 || true; return 1; }; fi; done
  local left; left=$(mounts_under "$1")
  if [ -n "$left" ]; then echo "UMOUNT-FAIL $1 still has mounts:" >&2; echo "$left" >&2; return 1; fi
  [ "$ACTIVE_ROOT" != "$1" ] || ACTIVE_ROOT=
}
safe_rm() {
  [ -e "$1" ] || return 0
  umnt "$1"
  local left; left=$(mounts_under "$1")
  if [ -n "$left" ]; then echo "REFUSE rm -rf $1: mounts remain" >&2; exit 1; fi
  rm -rf --one-file-system "$1"
}
on_exit() { local rc=$?; [ -z "$ACTIVE_ROOT" ] || umnt "$ACTIVE_ROOT" || rc=1; exit $rc; }
trap on_exit EXIT
trap 'exit 130' INT TERM
apply_series() {
  local tree=$1 dir=$2 t f n=0
  [ -n "$PATCH_SERIES" ] || return 0
  [ -f "$PATCH_SERIES" ] || { echo "PATCH-SERIES missing: $PATCH_SERIES" >&2; exit 1; }
  while read -r t f; do
    case "$t" in ''|'#'*) continue;; zb|mesa) ;; *) echo "PATCH-SERIES bad tree '$t'" >&2; exit 1;; esac
    [ "$t" = "$tree" ] || continue
    f=$(dirname "$PATCH_SERIES")/$f
    git -C "$dir" apply --check "$f" || { echo "PATCH-DRIFT: $f does not apply to $tree" >&2; exit 1; }
    git -C "$dir" apply "$f"; n=$((n+1))
    echo "applied [$tree] $(basename "$f") $(sha256sum "$f" | cut -c1-64)"
  done < "$PATCH_SERIES"
  echo "series [$tree] applied=$n"
}
do_rootfs() {
  local D=$TOP/debootstrap; echo "$DEBOOTSTRAP_DEB_SHA  $TOP/debootstrap.deb" | sha256sum -c -
  rm -rf "$D"; mkdir -p "$D"; dpkg-deb -x "$TOP/debootstrap.deb" "$D"
  safe_rm "$BASE"; mkdir -p "$BASE"
  DEBOOTSTRAP_DIR=$D/usr/share/debootstrap $D/usr/sbin/debootstrap --arch=amd64 --variant=minbase trixie "$BASE" "$M"
  printf 'deb [check-valid-until=no] %s trixie main\ndeb [check-valid-until=no] %s trixie-updates main\ndeb [check-valid-until=no] %s trixie-security main\n' "$M" "$M" "$MS" > "$BASE/etc/apt/sources.list"
  printf 'Acquire::Check-Valid-Until "false";\nAPT::Install-Recommends "false";\n' > "$BASE/etc/apt/apt.conf.d/99snap"
  mnt "$BASE"
  cr "$BASE" dpkg --add-architecture arm64
  cr "$BASE" apt-get update
  cr "$BASE" apt-get install -y --allow-downgrades "${PINS[@]}"
  umnt "$BASE"
  do_verify
}
do_verify() {
  for p in "${PINS[@]}"; do n=${p%%=*}; v=${p#*=}; g=$(cr "$BASE" dpkg-query -W -f '${Version}\n' "$n" | sort -u | tr '\n' ' '); [ "$g" = "$v " ] || { echo "PIN-FAIL $n want $v got $g" >&2; exit 1; }; done
  if cr "$BASE" dpkg-query -W 'spirv-tools:arm64' >/dev/null 2>&1; then echo "FAIL spirv-tools:arm64 present" >&2; exit 1; fi
  cr "$BASE" dpkg-query -W -f '${Package}:${Architecture}=${Version}\n' | sort > "$TOP/rootfs-dpkg.txt"
  (cd "$BASE/var/cache/apt/archives" && sha256sum *.deb) > "$TOP/rootfs-debs-sha256.txt"
  echo "OK rootfs"
}
do_build() {
  local name=$1 diff=${2:-} R=$TOP/run-$1
  safe_rm "$R"; [ -z "$(mounts_under "$BASE")" ] || { echo "REFUSE cp: $BASE has mounts" >&2; exit 1; }; cp -a "$BASE" "$R"
  local W=$R/workspace/panvk; mkdir -p "$W"
  echo "$SRC_SHA  $SRC_TGZ" | sha256sum -c -
  tar xzf "$SRC_TGZ" -C "$W"; mv "$W/$ZB" "$W/panvk-kbase-android"
  cp "$TOP/aarch64-gnu.ini" "$W/aarch64-gnu.ini"
  if [ -n "$diff" ]; then (cd "$W/panvk-kbase-android" && git apply --check "$diff" && git apply "$diff"); echo "applied $diff $(sha256sum "$diff" | cut -c1-64)"; fi
  apply_series zb "$W/panvk-kbase-android"
  local MD=$W/panvk-kbase-android/work/mesa; mkdir -p "$MD"
  git -C "$MD" init -q; git -C "$MD" remote add origin "$MESA_REPO"
  git -C "$MD" fetch -q --depth 1 origin "$MESA_COMMIT"; git -C "$MD" checkout -q --detach "$MESA_COMMIT"
  mnt "$R"
  cr "$R" sh -c "git config --global --add safe.directory '*'; cd /workspace/panvk/panvk-kbase-android && sh scripts/apply-patches.sh --profile $PROFILE --mesa /workspace/panvk/panvk-kbase-android/work/mesa" > "$TOP/$name-apply.log" 2>&1
  apply_series mesa "$MD" >> "$TOP/$name-apply.log" 2>&1
  cr "$R" sh -c "cd /workspace/panvk/panvk-kbase-android && sh scripts/bootstrap-host-tools.sh" > "$TOP/$name-hosttools.log" 2>&1
  cr "$R" sh -c "cd /workspace/panvk/panvk-kbase-android && export PATH=/workspace/panvk/panvk-kbase-android/build/host-tools/bin:\$PATH && meson setup build/linux-glibc-cross work/mesa -Dbuildtype=release -Dplatforms=x11,wayland -Dgallium-drivers= -Dvulkan-drivers=panfrost -Dpanfrost-kmds=kbase -Dmesa-clc=system -Dprecomp-compiler=system -Degl=disabled -Dgles1=disabled -Dgles2=disabled -Dopengl=false -Dglx=disabled -Dgbm=disabled -Dzstd=disabled -Dlibunwind=disabled -Dllvm=disabled --cross-file=/workspace/panvk/aarch64-gnu.ini && ninja -j$JOBS -C build/linux-glibc-cross" > "$TOP/$name-build.log" 2>&1
  local SO=/workspace/panvk/panvk-kbase-android/build/linux-glibc-cross/src/panfrost/vulkan/libvulkan_panfrost.so
  mkdir -p "$TOP/out-$name"
  cr "$R" aarch64-linux-gnu-strip -o /tmp/s.so $SO
  umnt "$R"
  cp "$R$SO" "$TOP/out-$name/libvulkan_panfrost.unstripped.so"; cp "$R/tmp/s.so" "$TOP/out-$name/libvulkan_panfrost.so"
  echo "unstripped: $(sha256sum "$TOP/out-$name/libvulkan_panfrost.unstripped.so" | cut -c1-64)"
  echo "stripped:   $(sha256sum "$TOP/out-$name/libvulkan_panfrost.so" | cut -c1-64)"
  readelf -p .comment "$TOP/out-$name/libvulkan_panfrost.so" | grep GCC || true
  readelf -n "$TOP/out-$name/libvulkan_panfrost.so" | grep 'Build ID' || true
}
# Tests source the functions without running a command.
if [ "${LUNET_PANVK_SOURCE_ONLY:-0}" = 1 ]; then return 0 2>/dev/null || exit 0; fi
case "${1:-}" in rootfs) do_rootfs;; verify) do_verify;; build) shift; do_build "$@";; *) exit 2;; esac
