#!/usr/bin/env bash
# Usage: WORK=/absolute/build-dir bash proton/build-probes.sh /new/output/dir
set -euo pipefail
: "${WORK:?set WORK to a build directory containing tools/llvm-mingw}"
here=$(cd "$(dirname "$0")" && pwd)
out=${1:?set an empty probe output path}
mkdir "$out"
export SOURCE_DATE_EPOCH=1793577600
for pair in arm64:aarch64 x64:x86_64 x86:i686; do
  "$WORK/tools/llvm-mingw/bin/${pair#*:}-w64-mingw32-gcc" \
    -Wall -Wextra -Werror -O2 -s "$here/check-prefix.c" -o "$out/${pair%%:*}.exe" \
    -lmfplat -lmfuuid -lole32
done
"$WORK/tools/llvm-mingw/bin/x86_64-w64-mingw32-gcc" \
  -Wall -Wextra -Werror -O2 -s -mwindows -DLUNET_WINDOW \
  "$here/check-prefix.c" "$here/check-window.c" -o "$out/window.exe" \
  -lmfplat -lmfuuid -lole32 -lgdi32
CHECK_MEDIA_OUT="$out/check-media" bash "$here/check-media.sh" "$WORK/proton/sysroot"
(cd "$out" && sha256sum arm64.exe x64.exe x86.exe window.exe check-media > SHA256SUMS)
