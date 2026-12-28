#!/bin/bash
# Pack the PanVK-kbase glibc ICD as a Lunet vulkanDriver component (mounted at /opt/lunet/vulkan).
# Usage: [PROFILE=g610-v10-csf EXPECT_SO=<sha256>] pack_component.sh <stripped libvulkan_panfrost.so> <runtime-debs.lock> <out.tar.zst>
# PROFILE/EXPECT_SO default to the g615-v11-csf build; the .so must match EXPECT_SO.
# Keep the arm64 runtime in sync with the trixie cross build. XCB 1.15 lacks
# xcb_present_pixmap_synced and xcb_dri3_import_syncobj_checked used by this ICD.
set -euo pipefail
SO=$1 LOCK=$2 OUT=$3
PROFILE=${PROFILE:-g615-v11-csf}
EXPECT_SO=${EXPECT_SO:-b4722ca551b43f40d4580e227b18c9db6e53f3f8a0e94c4e93d5c608d94fad4b}
echo "$EXPECT_SO  $SO" | sha256sum -c -
W=$(mktemp -d); trap 'rm -rf "$W"' EXIT
here=$(cd -- "$(dirname -- "$0")" && pwd)
export LUNET_DEB_MIRROR=${LUNET_DEB_MIRROR:-https://snapshot.debian.org/archive/debian/20261026T022331Z}
bash "$here/install-runtime-libs.sh" "$LOCK" "$W/c/lib" libxcb.so.1
install -m 644 "$LOCK" "$W/c/runtime-debs.lock"
install -m 644 "$SO" "$W/c/libvulkan_panfrost.so"
patchelf --set-rpath '$ORIGIN/lib' "$W/c/libvulkan_panfrost.so"
printf '%s\n' '{"file_format_version": "1.0.1", "ICD": {"library_path": "./libvulkan_panfrost.so", "library_arch": "64", "api_version": "1.4.363"}}' > "$W/c/icd.json"
cat > "$W/c/README" <<R
PanVK-kbase for the Lunet Linux guest (ARM64 glibc)
Mesa 5a07217f + zenithblue-oss/panvk-kbase-android cf70e02b, profile $PROFILE
Stripped ICD SHA-256 before RUNPATH adjustment: $EXPECT_SO
See the release notices for Mesa, kbase, Lunet and the bundled runtime libraries.
R
tar --sort=name --mtime=@1793404800 --owner=0 --group=0 --numeric-owner -C "$W/c" -cf "$W/c.tar" .
zstd -q -19 -f "$W/c.tar" -o "$OUT"
sha256sum "$OUT"; tar --zstd -tvf "$OUT"
