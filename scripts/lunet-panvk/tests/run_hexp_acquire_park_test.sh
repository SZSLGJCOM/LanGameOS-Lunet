#!/bin/sh
# Build and run tests/hexp_acquire_park_test.c against a Mesa tree prepared by
# tests/verify_hostexport_series.py (the hostexport series already applied).
set -eu
dest=${1:?usage: run_hexp_acquire_park_test.sh <patched-destination>}
here=$(cd "$(dirname "$0")" && pwd)
wsi="$dest/src/vulkan/wsi"
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
${CC:-cc} -std=c11 -Wall -Werror=implicit-function-declaration \
  -I"$wsi" "$here/hexp_acquire_park_test.c" "$wsi/lunet_hexp_proto.c" \
  "$wsi/lunet_hexp_frame.c" -lpthread -o "$out/hexp_acquire_park_test"
"$out/hexp_acquire_park_test"