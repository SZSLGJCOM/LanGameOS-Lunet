#!/bin/sh
# Build and run tests/hexp_frame_coalesce_test.c against a Mesa tree prepared by
# tests/verify_hostexport_series.py (the hostexport series already applied).
set -eu
dest=${1:?usage: run_hexp_frame_coalesce_test.sh <patched-destination>}
here=$(cd "$(dirname "$0")" && pwd)
wsi="$dest/src/vulkan/wsi"
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
${CC:-cc} -std=c11 -Wall -Werror=implicit-function-declaration \
  -I"$wsi" "$here/hexp_frame_coalesce_test.c" "$wsi/lunet_hexp_frame.c" \
  -o "$out/hexp_frame_coalesce_test"
"$out/hexp_frame_coalesce_test"