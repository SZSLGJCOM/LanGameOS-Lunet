#!/bin/sh
set -eu
dest="${1:?usage: $0 <verify_hostexport_series destination>}"
here="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
wsi="$dest/src/vulkan/wsi"
cc="${CC:-cc}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
"$cc" -std=c11 -Wall -Wextra -Werror \
  -I"$wsi" \
  "$here/hexp_negotiate_count_test.c" \
  "$wsi/lunet_hexp_proto.c" \
  "$wsi/lunet_hexp_frame.c" \
  -lpthread \
  -o "$tmp/hexp_negotiate_count_test"
"$tmp/hexp_negotiate_count_test"
