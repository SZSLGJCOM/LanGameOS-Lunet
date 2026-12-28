#!/usr/bin/env bash
# Package an ICD built by build-turnip.sh. The archive is published only after compression succeeds.
set -euo pipefail
export LC_ALL=C
work=$(realpath -e -- "${1:?usage: pack-turnip.sh <build directory> [output directory]}")
here=$(cd -- "$(dirname -- "$0")" && pwd)
out=${2:-$work}
mkdir -p -- "$out"
out=$(cd -- "$out" && pwd)
pin=$(cat "$work/mesa_commit.txt")
[[ "$pin" =~ ^[a-f0-9]{40}$ ]] || { echo "Invalid Mesa pin" >&2; exit 1; }
archive=lunet-turnip-glibc-vulkanDriver-${pin:0:8}-hexp.tar.zst
[[ ! -e "$out/$archive" && ! -e "$out/$archive.sha256" ]] || { echo "Output already exists: $out/$archive" >&2; exit 1; }
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
tmp=$(mktemp -d "$out/.turnip-package.XXXXXXXX")
trap 'rm -rf -- "$stage" "$tmp"' EXIT
driver="$work/build/src/freedreno/vulkan"
name=libvulkan_freedreno.so
aarch64-linux-gnu-strip --strip-unneeded -o "$stage/$name" "$driver/$name"
patchelf --set-rpath '$ORIGIN/lib' "$stage/$name"
readelf -h "$stage/$name" | grep 'Machine:.*AArch64' > /dev/null
readelf -d "$stage/$name" | grep 'Shared library: \[libc.so.6\]' > /dev/null
python3 - "$driver" "$stage/icd.json" "$name" <<'PY'
import json
import sys
from pathlib import Path

manifests = list(Path(sys.argv[1]).glob("freedreno_icd.*.json"))
if len(manifests) != 1:
    raise ValueError(f"Expected exactly one Mesa Freedreno ICD manifest, found {len(manifests)}")
manifest = json.loads(manifests[0].read_text())
if Path(manifest["ICD"]["library_path"]).name != sys.argv[3]:
    raise ValueError("Unexpected library in Mesa's generated ICD manifest")
manifest["ICD"]["library_path"] = "./" + sys.argv[3]
Path(sys.argv[2]).write_text(json.dumps(manifest, indent=2) + "\n")
PY
export LUNET_DEB_MIRROR=${LUNET_DEB_MIRROR:-https://snapshot.debian.org/archive/debian/20261026T022331Z}
bash "$here/../lunet-panvk/install-runtime-libs.sh" "$here/runtime-debs.lock" "$stage/lib" libxcb.so.1
cp "$work/mesa_commit.txt" "$work/patches.sha256" "$here/runtime-debs.lock" "$stage/"
mkdir "$stage/mesa-notices"
cp -R "$work/mesa/licenses" "$work/mesa/docs/license.rst" "$stage/mesa-notices/"
tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner \
  --mode='u+rwX,go+rX,go-w' -C "$stage" -cf - . | zstd -q -T1 -19 -o "$tmp/$archive"
(cd "$tmp" && sha256sum "$archive" > "$archive.sha256")
ln -- "$tmp/$archive" "$out/$archive"
ln -- "$tmp/$archive.sha256" "$out/$archive.sha256"
cat "$out/$archive.sha256"
