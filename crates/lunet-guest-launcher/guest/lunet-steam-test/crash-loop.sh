#!/bin/bash
# Exercise the launcher's retry loop with a simulated Steam client and no grep.
# Usage: crash-loop.sh [temporary-parent]   (needs busybox)
source "$(dirname -- "$0")/busybox.bash" || exit 1
setup_busybox "${1:-}" tail wc tr ls cat mkdir rm env head sleep kill ln chmod readlink
busybox_path="$PWD/$W/bin"
ulimit -c 0
start=$(awk '/^HANDOFF_OPT_OUT=/{print NR; exit}' "$SRC")
[ -n "$start" ] || { echo "missing launch loop" >&2; exit 1; }
run_case() {
  local D="$W/$1"
  ( cd "$D" && env -i PATH="$busybox_path" /bin/bash ./harness.sh >out.txt 2>&1 )
  echo $? > "$D/rc"
}
scenario() { # name, actions..., then checks are done by caller
  local name=$1; shift
  local D="$W/$name"; mkdir -p "$D/run" "$D/var" "$D/S/steamrtarm64" "$D/S/logs" "$D/S/package"
  printf '%s\n' "$@" > "$D/actions"
  cat > "$D/S/steamrtarm64/steam" <<'EOF'
#!/bin/bash
a=$(head -n 1 actions); tail -n +2 actions > actions.n; cat actions.n > actions
printf 'steam %s %s\n' "$DISPLAY" "$*" >> trace
echo "Init: Installing breakpad exception handler for appid(steam)/version(1794424036)/tid($$)"
case "$a" in
  first_install)
    service=S/steamrtarm64/pv-runtime/steam-runtime-steamrt/bin
    mkdir -p "$service" S/linuxarm64
    printf '#!/bin/bash\nexit 0\n' > "$service/steam-runtime-launcher-service"
    chmod +x "$service/steam-runtime-launcher-service"
    echo sdk > S/linuxarm64/steam-launch-wrapper
    echo vgui > S/steamrtarm64/vgui2_s.so
    echo 'Update complete, launching...'
    exit 42 ;;
  installed)
    [[ "$HOME/.steam/sdkarm64/steam-launch-wrapper" -ef S/linuxarm64/steam-launch-wrapper &&
       S/bin/vgui2_s.so -ef S/steamrtarm64/vgui2_s.so ]] || exit 93
    steam-runtime-launcher-service || exit 94
    exit 0 ;;
  upd42) echo "Update complete, launching Steam..."; exit 42 ;;
  plain42) exit 42 ;;
  seg) kill -SEGV $$ ;;
  kill9) kill -KILL $$ ;;
  launched0) echo "Steam Client launched"; exit 0 ;;
  ran190)
    echo "Steam Client launched"
    printf 'Startup - updater OLD\nFatalError\n' > S/logs/bootstrap_log.txt
    printf 'old %d\n' {1..509} >> S/logs/bootstrap_log.txt
    printf 'Startup - updater NEW\nVerification complete\n' >> S/logs/bootstrap_log.txt
    sleep 0.03
    echo 'BrowserReady' >> S/logs/webhelper.txt
    exit 190 ;;
  verify0) exit 0 ;;
  ok) exit 0 ;;
esac
exit 1
EOF
  chmod +x "$D/S/steamrtarm64/steam"
  {
    cat <<'EOF'
S="$PWD/S"
export HOME="$PWD/home"
mkdir -p "$HOME/.steam"
ARGS=(-gamepadui)
STEAM_EXEC=()
LUNET_STEAM_GS=0
cef_gpu_check() { :; }
lunet_sleep() { sleep "$1"; }
gamescope() { echo gamescope >> trace; return 1; }
start_xwayland() { echo Xwayland >> trace; export DISPLAY=:1; }
lunet_steam_gl() { echo gl >> trace; }
EOF
    [ "$name" = gamescope_failure ] && echo 'LUNET_STEAM_GS=1'
    [ -n "${PRESECONDS:-}" ] && echo "SECONDS=$PRESECONDS"
    tail -n +"$start" "$SRC" | sed -e 's#/run/lunet#./run#g' -e 's#/var/lib/lunet#./var#g' \
      -e 's#/run/dbus#./dbus#g' -e 's#/tmp/dumps#./dumps#g' -e 's#/proc/sys/kernel/core_pattern#./core_pattern#g'
  } > "$D/harness.sh"
  run_case "$name"
}
check() { # name want_rc want_markers want_restarts
  local D="$W/$1" rc m r
  rc=$(cat "$D/rc"); m=0; r=0
  [ -f "$D/run/steam-crash.marker" ] && m=$(wc -l < "$D/run/steam-crash.marker")
  r=$(awk '/crash-restart/{n++} END{print n+0}' "$D/run/post-verify-handoff.log" 2>/dev/null)
  if [ "$rc" = "$2" ] && [ "$m" = "$3" ] && [ "$r" = "$4" ]; then echo "PASS $1 rc=$rc markers=$m restarts=$r"
  else echo "FAIL $1 rc=$rc(want $2) markers=$m(want $3) restarts=$r(want $4)"; sed 's/^/   | /' "$D/out.txt" | tail -n 15; FAIL=1; fi
}
FAIL=0
scenario first_install first_install installed
check first_install 0 0 0
first="$W/first_install"
if [[ ! -L "$first/home/.steam/sdkarm64" || ! -L "$first/S/bin/vgui2_s.so" ]]; then
  echo "FAIL links missing after update"; FAIL=1
fi
# Keep real files on later launches, repair a dangling symlink.
rm "$first/home/.steam/sdkarm64" "$first/S/bin/vgui2_s.so"
mkdir "$first/home/.steam/sdkarm64"
echo kept > "$first/home/.steam/sdkarm64/original"
ln -s missing "$first/S/bin/vgui2_s.so"
echo ok > "$first/actions"
run_case first_install
if [[ $(cat "$first/home/.steam/sdkarm64/original") != kept ||
      ! "$first/S/bin/vgui2_s.so" -ef "$first/S/steamrtarm64/vgui2_s.so" ]]; then
  echo "FAIL client link repair"; FAIL=1
fi
scenario gamescope_failure plain42 ok
check gamescope_failure 0 0 0
client='steam :1 -no-cef-sandbox -nocrashmonitor -gamepadui'
if [ "$(cat "$W/gamescope_failure/trace")" != "$(printf '%s\n' gamescope Xwayland gl "$client" "$client")" ]; then
  echo "FAIL gamescope must fall back once and keep Xwayland across client restarts"
  cat "$W/gamescope_failure/trace"
  FAIL=1
fi
scenario J_ui_already_ran ran190 launched0; check J_ui_already_ran 190 0 0
if [ "$(cat "$W/J_ui_already_ran/run/handoff-last-startup.txt")" != "$(printf 'Startup - updater NEW\nVerification complete\n')" ]; then
  echo "FAIL J last startup spans two batches"; FAIL=1
fi
scenario A_update_then_crash_twice upd42 seg seg; check A_update_then_crash_twice 139 2 1
scenario B_crash_no_update seg; check B_crash_no_update 139 1 0
scenario C_plain42_then_crash plain42 seg; check C_plain42_then_crash 139 1 0
scenario D_update_then_sigkill upd42 kill9; check D_update_then_sigkill 137 1 0
scenario F_update_crash_then_ok upd42 seg ok; check F_update_crash_then_ok 0 1 1
PRESECONDS=200 scenario E_update_crash_late upd42 seg; check E_update_crash_late 139 1 0
scenario G_optout upd42 seg; : # rerun with opt-out file
D="$W/G_optout"; mkdir -p "$D/var"; : > "$D/var/steam_no_crash_restart"; printf 'upd42\nseg\n' > "$D/actions"; rm -rf "$D/run"; mkdir -p "$D/run"
run_case G_optout; check G_optout 139 1 0
# no-grep handoff: verify complete, no webhelper, client printed "Steam Client launched" -> re-exec
mk_boot() { printf 'Startup - updater built\nVerification complete\n' > "$W/$1/S/logs/bootstrap_log.txt"; }
scenario H_handoff_launched launched0 ok; mk_boot H_handoff_launched; printf 'launched0\nok\n' > "$W/H_handoff_launched/actions"; rm -rf "$W/H_handoff_launched/run"; mkdir -p "$W/H_handoff_launched/run"
run_case H_handoff_launched
if awk '/trigger verify-ok-no-webhelper/{f=1} END{exit !f}' "$W/H_handoff_launched/run/post-verify-handoff.log"; then echo "PASS H handoff triggers without grep when Steam Client launched"; else echo "FAIL H"; cat "$W/H_handoff_launched/run/post-verify-handoff.log"; FAIL=1; fi
scenario I_handoff_not_launched verify0; mk_boot I_handoff_not_launched; printf 'verify0\n' > "$W/I_handoff_not_launched/actions"; rm -rf "$W/I_handoff_not_launched/run"; mkdir -p "$W/I_handoff_not_launched/run"
run_case I_handoff_not_launched
if awk '/skip steam-not-started/{f=1} END{exit !f}' "$W/I_handoff_not_launched/run/post-verify-handoff.log"; then echo "PASS I handoff skipped when Steam never launched"; else echo "FAIL I"; cat "$W/I_handoff_not_launched/run/post-verify-handoff.log"; FAIL=1; fi
echo "--- A marker:"; cat "$W/A_update_then_crash_twice/run/steam-crash.marker"; ls "$W/A_update_then_crash_twice/run/steam-crash-logs"
# busybox ash/sh: the no-grep case expression alone
cat > "$W/case.sh" <<'EOF'
f=$1
if [ -f "$f" ] && ! case "$(tail -c 1048576 "$f" 2>/dev/null)" in *"Steam Client launched"*) true ;; *) false ;; esac; then echo skip; else echo go; fi
EOF
printf 'x\nSteam Client launched\n' > "$W/yes.log"; printf 'x\n' > "$W/no.log"
for sh in "busybox sh" dash bash; do echo "$sh: yes=$($sh "$W/case.sh" "$W/yes.log") no=$($sh "$W/case.sh" "$W/no.log") missing=$($sh "$W/case.sh" "$W/none.log")"; done
exit $FAIL
