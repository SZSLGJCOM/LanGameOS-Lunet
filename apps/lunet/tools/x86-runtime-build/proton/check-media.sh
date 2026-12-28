#!/usr/bin/env bash
# Run only the local ARM64 check under QEMU. The optional directory contains
# packaged media libraries. CHECK_MEDIA_DEBS_DIR can point to an offline ARM64
# apt cache. Set CHECK_MEDIA_OUT to export the checked binary to a new path.
set -euo pipefail

if [[ $# -lt 1 || $# -gt 2 ]]; then
  echo "Usage: bash check-media.sh SYSROOT [FILES_LIB_AARCH64_LINUX_GNU]" >&2
  exit 2
fi
here=$(cd -- "$(dirname -- "$0")" && pwd)
sdk=$(realpath -e -- "$1")
lib="$sdk/usr/lib/aarch64-linux-gnu"
media=$(realpath -e -- "${2:-$lib}")
[[ -d "$media/gstreamer-1.0" ]] || { echo "Missing GStreamer plugins in $media" >&2; exit 1; }
qemu=$(command -v qemu-aarch64-static) || { echo "qemu-aarch64-static is required" >&2; exit 1; }
scratch=$(realpath -e -- "${TMPDIR:-/tmp}")
tmp=$(mktemp -d "$scratch/lunet-wine-patches-media-XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
debs=$(realpath -m -- "${CHECK_MEDIA_DEBS_DIR:-$sdk/../../dl/debs}")
out=${CHECK_MEDIA_OUT:-}
[[ -z "$out" || "$out" == /* ]] || { echo "CHECK_MEDIA_OUT must be absolute" >&2; exit 2; }
export TMPDIR="$tmp"
cd "$tmp"

clang="$sdk/../../tools/llvm-mingw/bin/clang"
if [[ -x "$clang" ]]; then
  cc=("$clang" --target=aarch64-linux-gnu -fuse-ld=lld -Qunused-arguments)
else
  cc=(aarch64-linux-gnu-gcc)
fi
"${cc[@]}" --sysroot="$sdk" -std=gnu11 -Wall -Werror -O2 -pthread \
  -I"$sdk/usr/include/gstreamer-1.0" -I"$sdk/usr/include/glib-2.0" -I"$lib/glib-2.0/include" \
  -L"$lib" -Wl,-rpath-link,"$lib" -o "$tmp/check-media" "$here/check-media.c" \
  -lgstapp-1.0 -lgstvideo-1.0 -lgstreamer-1.0 -lgobject-2.0 -lglib-2.0 -lavcodec -ldl

# These runtime dependencies of Ubuntu's libtheoradec are supplied by the
# guest. Extract them only inside the test directory, without changing the SDK.
while read -r arch name version hash url; do
  deb="$debs/${url##*/}"
  # apt's archive cache escapes the epoch in versioned Debian filenames.
  if [[ ! -f "$deb" && "$version" == *:* ]]; then
    deb="$debs/${name}_${version/:/%3a}_${arch}.deb"
  fi
  if [[ ! -f "$deb" ]]; then
    deb="$tmp/${url##*/}"
    curl --proto '=https' --proto-redir '=https' -fsSL --retry 2 --max-time 60 "$url" -o "$deb"
  fi
  printf '%s  %s\n' "$hash" "$deb" | sha256sum --quiet -c -
  dpkg-deb -x "$deb" "$tmp/guest"
done < "$here/check-media-debs.lock"

timeout 90s env -i HOME="$tmp" XDG_CACHE_HOME="$tmp" TMPDIR="$tmp" LC_ALL=C \
  "$qemu" "$lib/ld-linux-aarch64.so.1" --inhibit-cache \
  --library-path "$media:$lib:$tmp/guest/usr/lib/aarch64-linux-gnu" \
  "$tmp/check-media" "$media/gstreamer-1.0"

# Optional separate binary for the real guest. Keep the packaged libraries
# first on its LD_LIBRARY_PATH and pass their gstreamer-1.0 directory.
if [[ -n "$out" ]]; then
  [[ ! -e "$out" && ! -L "$out" ]] || { echo "Output exists: $out" >&2; exit 1; }
  install -m 755 -T "$tmp/check-media" "$out"
fi
