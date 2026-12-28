#!/bin/bash
# Quiet-USB block of guest/lunet-steam under busybox applets and no grep: off prints one line
# and writes nothing (and removes a leftover marker); probe / 1 log entry counts of the paths
# Steam's USB detection reads and write /run/lunet/steam-quiet-usb.marker. Paths are moved
# under a scratch root.
# Usage: quiet-usb.sh [temporary-parent]   (needs busybox)
set -u
source "$(dirname -- "$0")/busybox.bash" || exit 1
setup_busybox "${1:-}" cat mkdir rm
awk '/^# Quiet USB A\/B switch/{f=1} f{print} f&&/^esac$/{exit}' "$SRC" > "$W/block.raw"
[ -s "$W/block.raw" ] || { echo "FAIL extract"; exit 1; }
fail=0
ok() { echo "PASS $*"; }
bad() { echo "FAIL $*"; fail=1; }
# run_case <name> <value|-unset-> ; fake root $W/<name>/root prepared by the caller
run_case() {
  local D="$W/$1" R="$W/$1/root"
  mkdir -p "$R/run/lunet"
  sed -e "s#/sys/#$R/sys/#g; s# /sys/bus)# $R/sys/bus)#; s# /sys/class)# $R/sys/class)#" \
      -e "s#/dev/bus/usb#$R/dev/bus/usb#g; s#/run/udev/control#$R/run/udev/control#g" \
      -e "s#/run/lunet/#$R/run/lunet/#g" "$W/block.raw" > "$D/block.sh"
  {
    echo 'set -u'
    if [ "$2" = -unset- ]; then echo 'unset LUNET_STEAM_QUIET_USB'; else echo "export LUNET_STEAM_QUIET_USB=$2"; fi
    cat "$D/block.sh"
  } > "$D/run.sh"
  PATH="$W/bin" /bin/bash "$D/run.sh" >"$D/out" 2>"$D/err" || bad "$1 rc=$?"
  [ -s "$D/err" ] && bad "$1 stderr: $(cat "$D/err")"
}
expect_out() { # <name> <stdout> <marker or -none->
  local got m
  got=$(cat "$W/$1/out")
  if [ -e "$W/$1/root/run/lunet/steam-quiet-usb.marker" ]; then m=$(cat "$W/$1/root/run/lunet/steam-quiet-usb.marker"); else m=-none-; fi
  if [ "$got" = "$2" ] && [ "$m" = "$3" ]; then ok "$1: $got"; else bad "$1: got '$got' marker '$m' want '$2' / '$3'"; fi
}
# The sed rewrite must have moved every absolute path the block reads or writes.
for p in /sys/ /dev/bus /run/udev /run/lunet; do
  awk -v p="$p" 'index($0, p) && !/^#/ {n++} END {exit n == 0}' "$W/block.raw" || bad "block no longer reads $p (update the test)"
done
populate() { # <root>: a device-like tree
  mkdir -p "$1/sys/bus/usb/devices/usb1" "$1/sys/bus/usb/devices/1-0:1.0" "$1/sys/bus/input" "$1/sys/class/input" "$1/run/udev"
  : > "$1/run/udev/control"
}
mkdir -p "$W/off/root" "$W/zero/root"; populate "$W/off/root"; populate "$W/zero/root"
run_case off -unset-;  expect_out off "lunet-steam: quiet_usb=0" -none-
run_case zero 0;       expect_out zero "lunet-steam: quiet_usb=0" -none-
# A leftover marker from a previous on/probe session must disappear when switched off.
mkdir -p "$W/stale0/root/run/lunet" "$W/staleunset/root/run/lunet"
populate "$W/stale0/root"; populate "$W/staleunset/root"
echo "quiet_usb=1 leftover" > "$W/stale0/root/run/lunet/steam-quiet-usb.marker"
echo "quiet_usb=probe leftover" > "$W/staleunset/root/run/lunet/steam-quiet-usb.marker"
run_case stale0 0;           expect_out stale0 "lunet-steam: quiet_usb=0" -none-
run_case staleunset -unset-; expect_out staleunset "lunet-steam: quiet_usb=0" -none-
mkdir -p "$W/probe/root"; populate "$W/probe/root"
run_case probe probe
s="quiet_usb=probe sys_bus=2 sys_bus_usb_devices=2 sys_class=1 dev_bus_usb=missing run_udev_control=present"
expect_out probe "lunet-steam: $s" "$s"
# On: the app bound an empty dir over /sys/bus/usb (devices/ and drivers/ inside), hidden files count.
mkdir -p "$W/on/root/sys/bus/usb/devices" "$W/on/root/sys/bus/usb/drivers" "$W/on/root/sys/bus/input" "$W/on/root/sys/class" "$W/on/root/dev/bus/usb"
: > "$W/on/root/dev/bus/usb/.keep"
run_case on 1
s="quiet_usb=1 sys_bus=2 sys_bus_usb_devices=0 sys_class=0 dev_bus_usb=1 run_udev_control=absent"
expect_out on "lunet-steam: $s" "$s"
mkdir -p "$W/mkfail/root/sys/bus"
run_case mkfail mkdir-failed
s="quiet_usb=mkdir-failed sys_bus=0 sys_bus_usb_devices=missing sys_class=missing dev_bus_usb=missing run_udev_control=absent"
expect_out mkfail "lunet-steam: $s" "$s"
if [ "$(id -u)" != 0 ]; then
  mkdir -p "$W/deny/root"; populate "$W/deny/root"; chmod 000 "$W/deny/root/sys/bus/usb/devices"
  run_case deny probe
  s="quiet_usb=probe sys_bus=2 sys_bus_usb_devices=unreadable sys_class=1 dev_bus_usb=missing run_udev_control=present"
  expect_out deny "lunet-steam: $s" "$s"
  chmod 755 "$W/deny/root/sys/bus/usb/devices"
else
  echo "SKIP unreadable case (root reads everything)"
fi
[ "$fail" = 0 ] && echo "ALL PASS" || echo "SOME FAILED"
exit "$fail"