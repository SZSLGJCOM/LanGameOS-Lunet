#!/usr/bin/env bash
# Reopen both generated components and run an x86-64 program under ARM64 FEX.
set -euo pipefail
ulimit -c 0
here=$(cd -- "$(dirname -- "$0")" && pwd)
out=$(realpath "${1:?Package output directory}")
arm=$(realpath "${2:?Extracted ARM64 Debian root}")
work=$(realpath -e -- "${WORK:?Linux scratch directory}")
(cd "$out" && sha256sum -c SHA256SUMS)
testdir=$(mktemp -d "$work/smoke.XXXXXXXX")
server=
cleanup() {
    if [[ -n $server ]]; then
        if kill -0 "$server" 2>/dev/null; then kill "$server"; fi
        wait "$server" || true
    fi
    rm -rf -- "$testdir"
}
trap cleanup EXIT

# Keep the Unix socket short and independent of any active Steam prefix.
cd "$testdir"
unset STEAM_COMPAT_DATA_PATH
export FEX_APP_DATA_LOCATION=./data/
tree=$testdir/fex
export HOME=$testdir/home FEX_ROOTFS=$testdir/rootfs
export XDG_RUNTIME_DIR=$testdir/runtime FEX_APP_CONFIG_LOCATION=$testdir/config/
mkdir "$tree" "$FEX_ROOTFS" "$HOME" "$XDG_RUNTIME_DIR" "$FEX_APP_CONFIG_LOCATION"
tar --zstd -xf "$out/payloads/lunet-fex-2611.1-arm64.tar.zst" -C "$tree"
tar --zstd -xf "$out/payloads/lunet-fex-trixie-20261228-x86_64.tar.zst" -C "$FEX_ROOTFS"
cc -O2 -Wall -Wextra -Werror "$here/probe.c" -o "$testdir/probe" -ldl

export FEX_THUNKCONFIG=$testdir/thunks.json
export FEX_THUNKHOSTLIBS=$tree/lib/fex-emu/HostThunks FEX_THUNKGUESTLIBS=$tree/share/fex-emu/GuestThunks
printf '{"ThunksDB":{"GL":1,"Vulkan":1}}\n' > "$FEX_THUNKCONFIG"
cp "$tree/share/fex-emu/ThunksDB.json" "$FEX_APP_CONFIG_LOCATION"
printf '{"Config":{"RootFS":"%s","DiskCache":"0"}}\n' "$FEX_ROOTFS" > "$FEX_APP_CONFIG_LOCATION/Config.json"
q=(qemu-aarch64-static -cpu cortex-a76 -L "$arm")
"${q[@]}" "$tree/bin/FEXServer" --version
# No host binfmt registration. Invoke the bundled ARM64 server explicitly.
"${q[@]}" "$tree/bin/FEXServer" -f -p 90 >"$testdir/server.log" 2>&1 &
server=$!
socket="${FEX_APP_DATA_LOCATION}Server/$(id -u).FEXServer.Socket"
for ((i=0; i<200; i++)); do
    if [[ -S $socket ]]; then break; fi
    sleep 0.025
done
if [[ ! -S $socket ]]; then cat "$testdir/server.log" >&2; exit 1; fi

# QEMU user 8.2 lacks openat2. Constrain the nested loader to the guest libraries.
export FEX_ENV=LD_LIBRARY_PATH=$FEX_ROOTFS/usr/lib/x86_64-linux-gnu
run() { timeout -k 2 30 "${q[@]}" "$tree/bin/FEXInterpreter" "$@"; }
run /bin/bash --noprofile --norc -c 'test "$HOSTTYPE" = x86_64 && echo "$BASH_VERSION"'
test "$(run /usr/bin/uname -m)" = x86_64
run "$testdir/probe" "$FEX_THUNKGUESTLIBS/libvulkan-guest.so" "$FEX_THUNKGUESTLIBS/libGL-guest.so"
# This independently tests the i386 ELF loader. It is not an i386-on-FEX result.
timeout 10 qemu-i386-static -L "$FEX_ROOTFS" "$FEX_ROOTFS/usr/lib/i386-linux-gnu/libc.so.6" > "$testdir/i386.log"
grep -F 'GNU C Library (Debian GLIBC 2.41' "$testdir/i386.log"
