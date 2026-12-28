#!/bin/bash
# Game WSI env tests for guest/lunet-steam: the Steam client's MESA_VK_WSI_DEBUG and
# LUNET_GAME_MESA_VK_WSI_DEBUG after the game-WSI block, the CEF GPU block and the GL gate
# (the real guest/lunet-gl-gate, mode forced so no probe runs), with a PATH of busybox applets
# and no grep. Usage: game-wsi-env.sh [temporary-parent]   (needs busybox)
set -u
source "$(dirname -- "$0")/busybox.bash" || exit 1
setup_busybox "${1:-}" tr cat mkdir rm printf
GATE="$here/../lunet-gl-gate"
mkdir "$W/run" || exit 1
awk '/^# Game Vulkan WSI: LUNET_GAME_MESA_VK_WSI_DEBUG/{f=1} f{print} f&&/^echo "lunet-steam: game_wsi=/{exit}' "$SRC" > "$W/game.sh"
awk '/^if lunet_cef_gpu_wanted; then/{f=1} f{print} f&&/^fi$/{exit}' "$SRC" > "$W/cef.sh"
awk '/^lunet_steam_gl\(\) \{/{f=1} f{print} f&&/^\}$/{exit}' "$SRC" | sed "s#/usr/lib/lunet/lunet-gl-gate#$W/gate.sh#g" > "$W/gl.sh"
sed "s#/run/lunet/#$W/run/#g" "$GATE" > "$W/gate.sh"
for f in game cef gl gate; do [ -s "$W/$f.sh" ] || { echo "FAIL extract $f"; exit 1; }; done
fail=0
ok() { echo "PASS $*"; }
bad() { echo "FAIL $*"; fail=1; }
# run_case <name> <gate mode> <cef 0|1> <prelude> -> "STEAM=.. GAME=.. GL=.." on stdout, log in $W/<name>.log
run_case() {
  local D="$W/$1"
  mkdir -p "$D"
  {
    echo 'set -u'
    echo "export LUNET_GUEST_GL=$2"
    echo "CEF=$3"
    echo 'lunet_cef_gpu_wanted() { [ "$CEF" = 1 ]; }'
    echo 'date() { echo 1000; }'
    echo 'unset MESA_VK_WSI_DEBUG LUNET_GAME_MESA_VK_WSI_DEBUG LUNET_EXP_KEEP_MESA_VK_WSI_DEBUG GALLIUM_DRIVER'
    printf '%s\n' "$4"
    cat "$W/game.sh" "$W/cef.sh" "$W/gl.sh"
    echo 'lunet_steam_gl'
    echo 'echo "STEAM=${MESA_VK_WSI_DEBUG-unset} GAME=${LUNET_GAME_MESA_VK_WSI_DEBUG-unset} GL=$LUNET_GL" >&3'
  } > "$D/run.sh"
  PATH="$W/bin" /bin/bash "$D/run.sh" 3>"$D/out" >"$D/log" 2>&1 || bad "$1 rc=$?"
  cat "$D/out"
}
expect() { # <name> <got> <want> <log needle>
  local log
  log=$(cat "$W/$1/log")
  if [ "$2" = "$3" ] && case "$log" in *"$4"*) true ;; *) false ;; esac; then ok "$1: $2"; else bad "$1: got '$2' want '$3' log: $log"; fi
}
g=$(run_case zink-cef-off zink 0 ''); expect zink-cef-off "$g" "STEAM=sw GAME=sw GL=zink" "lunet-steam: game_wsi=sw steam_wsi_before_rules=unset"
g=$(run_case zink-cef-on zink 1 ''); expect zink-cef-on "$g" "STEAM=unset GAME=sw GL=zink" "lunet-steam: game_wsi=sw"
g=$(run_case llvmpipe llvmpipe 0 ''); expect llvmpipe "$g" "STEAM=unset GAME=sw GL=llvmpipe" "lunet-steam: game_wsi=sw"
g=$(run_case llvmpipe-cef-on llvmpipe 1 ''); expect llvmpipe-cef-on "$g" "STEAM=unset GAME=sw GL=llvmpipe" "lunet-steam: game_wsi=sw"
# cef_exp.env style overrides: an earlier MESA value is carried to games; an explicit game value wins
g=$(run_case preset-noshm zink 0 'export MESA_VK_WSI_DEBUG=noshm'); expect preset-noshm "$g" "STEAM=noshm GAME=noshm GL=zink" "game_wsi=noshm steam_wsi_before_rules=noshm"
g=$(run_case game-empty zink 1 'export LUNET_GAME_MESA_VK_WSI_DEBUG='); expect game-empty "$g" "STEAM=unset GAME= GL=zink" "game_wsi=none"
g=$(run_case preset-empty llvmpipe 0 'export MESA_VK_WSI_DEBUG='); expect preset-empty "$g" "STEAM= GAME=sw GL=llvmpipe" "game_wsi=sw steam_wsi_before_rules="
# exported to children (what Steam hands to lunet-wine)
d="$W/zink-cef-on"; printf '%s\n' '/bin/bash -c '"'"'echo "CHILD=${LUNET_GAME_MESA_VK_WSI_DEBUG-unset}"'"'"' >&3' >> "$d/run.sh"
PATH="$W/bin" /bin/bash "$d/run.sh" 3>"$d/out2" >/dev/null 2>&1
case "$(cat "$d/out2")" in *"CHILD=sw"*) ok "exported to child processes" ;; *) bad "child: $(cat "$d/out2")" ;; esac
[ "$fail" = 0 ] && echo "ALL PASS" || echo "SOME FAILED"
exit "$fail"