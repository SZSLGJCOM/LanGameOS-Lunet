#!/usr/bin/env bash
# Build clean-room lunet-steam-bridge (AArch64 Linux ELF), lunet-steamclient64.dll (Win64 PE DLL),
# and lunet-steam-agent.exe (Win64 keepalive PE) from source.
set -euo pipefail

DIR="$(cd "$(dirname "$0")" && pwd)"
OUT="${1:-$DIR/dist}"
mkdir -p "$OUT"

echo "[lunet-steam-bridge] Building AArch64 daemon -> $OUT/liblunet-steam-bridge.so"
aarch64-linux-gnu-gcc -O2 -Wall -Wextra -Wno-unused-parameter -fPIE -pie \
    -o "$OUT/liblunet-steam-bridge.so" \
    "$DIR/bridge_daemon.c" -ldl -lpthread

echo "[lunet-steam-bridge] Building Win64 DLL -> $OUT/lunet-steamclient64.dll"
x86_64-w64-mingw32-gcc -O2 -Wall -Wextra -Wno-unused-parameter -shared \
    -o "$OUT/lunet-steamclient64.dll" \
    "$DIR/steamclient64.c" "$DIR/steamclient64.def" \
    -lws2_32 -Wl,--enable-stdcall-fixup

echo "[lunet-steam-bridge] Building Win64 keepalive agent -> $OUT/lunet-steam-agent.exe"
x86_64-w64-mingw32-gcc -O2 -Wall -Wextra -Wno-unused-parameter -mwindows \
    -o "$OUT/lunet-steam-agent.exe" \
    "$DIR/steam_agent.c" \
    -lws2_32 -ladvapi32

ls -la "$OUT/liblunet-steam-bridge.so" "$OUT/lunet-steamclient64.dll" "$OUT/lunet-steam-agent.exe"
