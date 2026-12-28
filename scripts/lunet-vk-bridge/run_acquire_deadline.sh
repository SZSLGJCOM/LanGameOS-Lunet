#!/bin/sh
# SPDX-License-Identifier: MIT
# Use a Mesa tree prepared by tests/verify_hostexport_series.py for the WSI run.
# Cross-compile with CC=... VULKAN_INC=... sh run_acquire_deadline.sh --static-out DIR [MESA].
set -eu
out=
if [ "${1:-}" = --static-out ]; then
    mkdir -p "$2"
    out=$(cd "$2" && pwd)
    shift 2
fi
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
if [ "$#" -gt 0 ]; then wsi=$(cd "$1/src/vulkan/wsi" && pwd); fi
cd "$here"
# Compile the actual acquire functions with small device/handle fixtures. No
# Android device or GPU is needed for the real socket, fd and timeout paths.
awk '/^static VkResult host_dev_wait_seq\(/ {emit=1}
     /^static VkResult handle_acquire_next_image\(/ {emit=1}
     emit {print}
     emit && /^}/ {emit=0}' vk_bridge_host.c > "$tmp/bridge_acquire.inc"
build() {
    name=$1
    shift
    if [ -n "$out" ]; then set -- -static "$@"; fi
    "${CC:-cc}" -std=gnu11 -O2 -Wall -Wextra -Werror -pthread -I"$tmp" \
        -I"${VULKAN_INC:-/usr/include}" test_acquire_deadline.c "$@" -o "$tmp/test" || return 1
    if [ -n "$out" ]; then
        cp "$tmp/test" "$out/test_acquire_$name"
        return $?
    fi
    "$tmp/test"
}
result=0
build bridge || result=1
if [ "$#" -gt 0 ]; then
    tr -d '\r' < "$wsi/lunet_acquire.h" | cmp lunet_acquire.h -
    awk '/^wsi_lunet_hexp_acquire\(/ {print "VkResult"; emit=1}
         /^wsi_lunet_hexp_wait_or_session\(/ && seen {print "static enum lunet_hexp_status"; emit=1}
         emit {print}
         emit && /^}/ {emit=0;seen=1}' "$wsi/wsi_common_lunet_host_export.c" > "$tmp/mesa_acquire.inc"
    build mesa -DMESA_TEST -I"$wsi" "$wsi/lunet_hexp_frame.c" || result=1
fi
exit "$result"
