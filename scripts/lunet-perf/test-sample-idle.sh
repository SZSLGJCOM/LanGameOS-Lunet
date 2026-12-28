#!/bin/sh
# Local tests for sample-idle.sh. POSIX sh. Does not touch a device.
# Builds a fake /proc from the 1633 idle-sample shape (CSteamControlle
# 15-char comm, faccessat AT_FDCWD, libproot wait4) and checks matching,
# parsing, pathname reads, and that a USER token is never treated as a pid.
set -u

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
SAMPLER=$SCRIPT_DIR/sample-idle.sh
PASS=0
FAIL=0

assert_ok() {
	_msg=$1
	_rc=$2
	if [ "$_rc" -eq 0 ]; then
		printf 'PASS %s\n' "$_msg"
		PASS=$((PASS + 1))
	else
		printf 'FAIL %s (rc=%s)\n' "$_msg" "$_rc"
		FAIL=$((FAIL + 1))
	fi
}

assert_file_has() {
	_msg=$1
	_file=$2
	_pat=$3
	if [ -f "$_file" ] && grep -E "$_pat" "$_file" >/dev/null 2>&1; then
		assert_ok "$_msg" 0
	else
		printf 'FAIL %s (file=%s pat=%s)\n' "$_msg" "$_file" "$_pat"
		FAIL=$((FAIL + 1))
	fi
}

assert_file_missing() {
	_msg=$1
	_file=$2
	if [ ! -e "$_file" ]; then
		assert_ok "$_msg" 0
	else
		printf 'FAIL %s (exists %s)\n' "$_msg" "$_file"
		FAIL=$((FAIL + 1))
	fi
}

assert_no_header_only() {
	_msg=$1
	_file=$2
	if [ ! -f "$_file" ]; then
		assert_ok "$_msg (no file)" 0
		return
	fi
	_lines=$(sed -n '$=' "$_file")
	# A single header line like "pid comm voluntary nonvoluntary" is the 1510 bug.
	if [ "$_lines" -le 1 ] && grep -E 'pid comm voluntary|voluntary nonvoluntary' "$_file" >/dev/null 2>&1; then
		printf 'FAIL %s (header-only file %s)\n' "$_msg" "$_file"
		FAIL=$((FAIL + 1))
	else
		assert_ok "$_msg" 0
	fi
}

write_status() {
	# $1 path, $2 Name, $3 State, $4 Pid, $5 Tgid, $6 vol, $7 nvol
	mkdir -p "$(dirname "$1")"
	printf '%s\n' \
		"Name:	$2" \
		"State:	$3" \
		"Tgid:	$5" \
		"Pid:	$4" \
		"PPid:	20858" \
		"Uid:	10286	10286	10286	10286" \
		"Seccomp:	2" \
		"Seccomp_filters:	1" \
		"voluntary_ctxt_switches:	$6" \
		"nonvoluntary_ctxt_switches:	$7" > "$1"
}

# Fixture modeled on device-20261111-1633 steam-A-r1 (paths/numbers from tasks.txt).
setup_fixture() {
	_root=$1
	rm -rf "$_root"
	mkdir -p "$_root"

	# A non-numeric name must never be picked as a pid (the 1510 USER-column bug).
	mkdir -p "$_root/u0_a286"
	printf 'notaprocess\n' > "$_root/u0_a286/comm"

	# libproot.so leader
	mkdir -p "$_root/20946/task/20946" "$_root/20946/root"
	printf 'libproot.so' > "$_root/20946/comm"
	printf 'libproot.so --kill-on-exit --link2symlink --sysvipc -r /rootfs\0' > "$_root/20946/cmdline"
	printf 'PROOT_TMP_DIR=/data/user/0/com.langame.lunet/cache/guest-tmp\0PATH=/usr/bin\0' > "$_root/20946/environ"
	write_status "$_root/20946/status" "libproot.so" "R (running)" 20946 20946 154399 26723
	cp "$_root/20946/status" "$_root/20946/task/20946/status"
	cp "$_root/20946/comm" "$_root/20946/task/20946/comm"
	printf 'do_wait' > "$_root/20946/wchan"
	printf 'do_wait' > "$_root/20946/task/20946/wchan"
	printf '260 0xffffffff 0x7fe09e339c 0x40000000 0x0 0x38 0x8000000000000000 0x7fe09e3390 0x798995bec8\n' \
		> "$_root/20946/syscall"
	cp "$_root/20946/syscall" "$_root/20946/task/20946/syscall"

	# steam leader + CSteamController thread (comm truncated to 15 chars)
	mkdir -p "$_root/21029/task/21029" "$_root/21029/task/23005" "$_root/21029/task/23003"
	mkdir -p "$_root/21029/root/dev/input" "$_root/21029/fd" "$_root/21029/fdinfo"
	printf 'steam' > "$_root/21029/comm"
	printf '/opt/steam/steamrtarm64/steam -no-cef-sandbox -nocrashmonitor -gamepadui\0' > "$_root/21029/cmdline"
	printf 'SteamDeck=1\0STEAMOS=1\0SDL_JOYSTICK_DISABLE_UDEV=1\0PROBE_TOKEN=secret-value\0DBUS_SESSION_BUS_ADDRESS=unix:path=/tmp/dbus\0PATH=/usr/bin\0' > "$_root/21029/environ"
	write_status "$_root/21029/status" "steam" "S (sleeping)" 21029 21029 37238 1612
	cp "$_root/21029/status" "$_root/21029/task/21029/status"
	cp "$_root/21029/comm" "$_root/21029/task/21029/comm"
	printf 'pipe_read' > "$_root/21029/wchan"
	printf 'pipe_read' > "$_root/21029/task/21029/wchan"
	printf '63 0x75 0x77ad4b40d0 0x1000 0x0 0x0 0x0 0x7fc61251b0 0x7814331c6c\n' > "$_root/21029/syscall"
	cp "$_root/21029/syscall" "$_root/21029/task/21029/syscall"

	# Controller Work (not the hotspot)
	printf 'Controller Work' > "$_root/21029/task/23003/comm"
	write_status "$_root/21029/task/23003/status" "Controller Work" "S (sleeping)" 23003 21029 29 1
	printf 'futex_wait_queue_me' > "$_root/21029/task/23003/wchan"
	printf '98 0x77a833d438 0x189 0x4 0x0 0x0 0xffffffff 0x77ac9b6bf0 0x7814331c6c\n' \
		> "$_root/21029/task/23003/syscall"

	# CSteamControlle — 15-character comm from 1633 tasks.txt, mid-faccessat.
	# Pathname pointer is 0x1000 so the local mem file can stay small.
	printf 'CSteamControlle' > "$_root/21029/task/23005/comm"
	write_status "$_root/21029/task/23005/status" "CSteamControlle" "t (tracing stop)" 23005 21029 18111 223
	printf '0' > "$_root/21029/task/23005/wchan"
	printf '48 0xffffffffffffff9c 0x1000 0x0 0x77e0d15900 0x8080808000000000 0x0 0x77ac8a67b0 0x781437feb4\n' \
		> "$_root/21029/task/23005/syscall"

	# Thread also appears as /proc/<tid> (Tgid != Pid). Must not be a process target.
	mkdir -p "$_root/23005"
	cp "$_root/21029/task/23005/comm" "$_root/23005/comm"
	cp "$_root/21029/task/23005/status" "$_root/23005/status"
	cp "$_root/21029/task/23005/wchan" "$_root/23005/wchan"
	cp "$_root/21029/task/23005/syscall" "$_root/23005/syscall"

	# mem image: path at offset 0x1000 (used by both /proc/23005/mem and task mem)
	# Created by Python/dd in the caller if needed; placeholder here.
	: > "$_root/23005/mem"
	: > "$_root/21029/task/23005/mem"

	# inotify fd, as in 1633 fd-ls.txt fd 73.
	# The real link text is anon_inode:inotify. A colon in the target
	# is treated as a drive letter on MSYS/Git-bash, so fall back.
	# Some hosts (MSYS without symlink privilege) cannot create the link
	# at all; the Linux box still exercises the real path, and the
	# Windows test then SKIPs the inotify assertion.
	mkdir -p "$_root/21029/fd" "$_root/21029/fdinfo"
	_inotify_ok=0
	if ln -s 'anon_inode:inotify' "$_root/21029/fd/73" 2>/dev/null; then
		_inotify_ok=1
	elif ln -s 'anon_inode_inotify' "$_root/21029/fd/73" 2>/dev/null; then
		_inotify_ok=1
	fi
	printf '%s\n' "$_inotify_ok" > "$WORKDIR/inotify_ok"
	printf 'pos:\t0\nflags:\t02000000\nmnt_id:\t1\ninotify wd:1 ino:1 sdev:1 mask:800002ce ignored_mask:0 fhandle-bytes:0 fhandle-type:0\n' \
		> "$_root/21029/fdinfo/73"
	printf 'event64\n' > "$_root/21029/root/dev/input/event64"

	# steamwebhelper
	mkdir -p "$_root/22841/task/22841" "$_root/22841/root"
	printf 'steamwebhelper' > "$_root/22841/comm"
	printf '/opt/steam/ubuntu12_64/steamwebhelper --ozone-platform=wayland\0' > "$_root/22841/cmdline"
	printf 'LUNET_STEAM_CEF_GPU=1\0PATH=/usr/bin\0' > "$_root/22841/environ"
	write_status "$_root/22841/status" "steamwebhelper" "S (sleeping)" 22841 22841 10921 1975
	cp "$_root/22841/status" "$_root/22841/task/22841/status"
	cp "$_root/22841/comm" "$_root/22841/task/22841/comm"
	printf 'do_sys_poll' > "$_root/22841/wchan"
	printf 'do_sys_poll' > "$_root/22841/task/22841/wchan"
	printf '73 0x7c0c54d6f0 0x2 0x7fc81a2648 0x0 0x8 0x0 0x7fc81a2610 0x7c36ab1c6c\n' > "$_root/22841/syscall"
	cp "$_root/22841/syscall" "$_root/22841/task/22841/syscall"
}

# Bump CSteam and libproot counters the way 1633 r2 did, during the window hook.
write_hook() {
	_hook=$1
	_root=$2
	cat > "$_hook" << EOF
#!/bin/sh
set -u
ROOT=\${1:-$_root}
# 1633 A r2 tasks.txt values
sed -i 's/voluntary_ctxt_switches:	18111/voluntary_ctxt_switches:	258154/' \\
	"\$ROOT/21029/task/23005/status" "\$ROOT/23005/status"
sed -i 's/nonvoluntary_ctxt_switches:	223/nonvoluntary_ctxt_switches:	13367/' \\
	"\$ROOT/21029/task/23005/status" "\$ROOT/23005/status"
sed -i 's/voluntary_ctxt_switches:	154399/voluntary_ctxt_switches:	331585/' \\
	"\$ROOT/20946/status" "\$ROOT/20946/task/20946/status"
sed -i 's/State:	t (tracing stop)/State:	R (running)/' \\
	"\$ROOT/21029/task/23005/status" "\$ROOT/23005/status"
printf 'running\\n' > "\$ROOT/21029/task/23005/syscall"
printf 'running\\n' > "\$ROOT/23005/syscall"
EOF
	# sed -i is not POSIX (and differs on macOS/BSD). Use a portable rewrite.
	cat > "$_hook" << 'EOF'
#!/bin/sh
set -u
ROOT=$1
bump() {
	_f=$1
	_from=$2
	_to=$3
	_tmp=$_f.hook
	# awk is POSIX; matches the 1633 before/after counts.
	awk -v from="$_from" -v to="$_to" '{
		if (index($0, from)) {
			sub(from, to)
		}
		print
	}' "$_f" > "$_tmp" && mv "$_tmp" "$_f"
}
bump "$ROOT/21029/task/23005/status" "voluntary_ctxt_switches:	18111" "voluntary_ctxt_switches:	258154"
bump "$ROOT/23005/status" "voluntary_ctxt_switches:	18111" "voluntary_ctxt_switches:	258154"
bump "$ROOT/21029/task/23005/status" "nonvoluntary_ctxt_switches:	223" "nonvoluntary_ctxt_switches:	13367"
bump "$ROOT/23005/status" "nonvoluntary_ctxt_switches:	223" "nonvoluntary_ctxt_switches:	13367"
bump "$ROOT/21029/task/23005/status" "State:	t (tracing stop)" "State:	R (running)"
bump "$ROOT/23005/status" "State:	t (tracing stop)" "State:	R (running)"
bump "$ROOT/20946/status" "voluntary_ctxt_switches:	154399" "voluntary_ctxt_switches:	331585"
bump "$ROOT/20946/task/20946/status" "voluntary_ctxt_switches:	154399" "voluntary_ctxt_switches:	331585"
EOF
	chmod +x "$_hook"
}

WORKDIR=$(mktemp -d "${TMPDIR:-/tmp}/sample-idle-test.XXXXXX")
PROC=$WORKDIR/proc
OUT=$WORKDIR/out
HOOK=$WORKDIR/window-hook.sh
setup_fixture "$PROC"
write_hook "$HOOK" "$PROC"

# Path at 0x1000 in /proc/23005/mem (and the task copy).
python3 -c "
from pathlib import Path
for p in [Path(r'$PROC')/'23005'/'mem', Path(r'$PROC')/'21029'/'task'/'23005'/'mem']:
    data = b'\\x00'*4096 + b'/dev/hidraw0\\x00next'
    p.write_bytes(data)
" || {
	# Fallback without Python: dd seek.
	dd if=/dev/zero of="$PROC/23005/mem" bs=1 count=0 seek=4096 2>/dev/null
	printf '/dev/hidraw0\0' | dd of="$PROC/23005/mem" bs=1 seek=4096 conv=notrunc 2>/dev/null
	cp "$PROC/23005/mem" "$PROC/21029/task/23005/mem"
}

# 1) forbidden out dir
_f_out=$WORKDIR/forbidden-out
if SAMPLE_IDLE_PROC="$PROC" SAMPLE_IDLE_OUT=/data/local/tmp/idle \
	sh "$SAMPLER" 0 /data/local/tmp/idle 0 >/dev/null 2>"$_f_out.err"; then
	_frc=0
else
	_frc=$?
fi
if [ "$_frc" -eq 2 ]; then
	assert_ok "refuse /data/local/tmp out dir (exit 2)" 0
else
	assert_ok "refuse /data/local/tmp out dir (exit 2)" 1
fi

# 2) empty proc: exit 1, summary exists, no header-only ctx-switches
_empty=$WORKDIR/empty-proc
mkdir -p "$_empty"
_eout=$WORKDIR/empty-out
if SAMPLE_IDLE_PROC="$_empty" sh "$SAMPLER" 0 "$_eout" 0 >/dev/null 2>&1; then
	_erc=0
else
	_erc=$?
fi
if [ "$_erc" -eq 1 ]; then
	assert_ok "empty proc exits 1" 0
else
	assert_ok "empty proc exits 1" 1
fi
assert_file_has "empty proc writes summary" "$_eout/summary.txt" 'no target pids|status=fail'
assert_no_header_only "empty proc has no header-only ctx-switches" "$_eout/ctx-switches.txt"

# 3) main fixture run
if SAMPLE_IDLE_PROC="$PROC" SAMPLE_IDLE_WINDOW_HOOK="$HOOK" \
	SAMPLE_IDLE_INTERVAL=0 \
	sh "$SAMPLER" 0 "$OUT" 0.05 0 >"$WORKDIR/run.stdout" 2>"$WORKDIR/run.stderr"; then
	_mrc=0
else
	_mrc=$?
fi
assert_ok "fixture run exits 0" "$_mrc"

assert_file_has "discovers libproot pid 20946" "$OUT/target-pids.txt" '^20946$'
assert_file_has "discovers steam pid 21029" "$OUT/target-pids.txt" '^21029$'
assert_file_has "discovers steamwebhelper 22841" "$OUT/target-pids.txt" '^22841$'
if grep -qx '23005' "$OUT/target-pids.txt" 2>/dev/null || grep -qx 'u0_a286' "$OUT/target-pids.txt" 2>/dev/null; then
	printf 'FAIL process pid list must not include thread tid 23005 or USER u0_a286\n'
	printf 'pids were:\n'; cat "$OUT/target-pids.txt"
	FAIL=$((FAIL + 1))
else
	assert_ok "pid list excludes thread tid and USER string" 0
fi
assert_file_has "finds CSteam tid 23005 despite 15-char comm" "$OUT/csteam-tids.txt" '^23005$'
assert_file_has "status includes Seccomp" "$OUT/pid-20946/status-before.txt" '^Seccomp:'
assert_file_has "tasks-before records truncated comm" "$OUT/pid-21029/tasks-before.txt" 'comm=CSteamControlle'
assert_file_has "tasks-before records faccessat 48 AT_FDCWD" "$OUT/pid-21029/tasks-before.txt" 'syscall=48 0xffffffffffffff9c 0x1000'
assert_file_has "delta dvol for CSteam matches 1633 A (240043)" "$OUT/pid-21029/tasks-delta.txt" 'tid=23005 comm=CSteamControlle dvol=240043'
assert_file_has "delta dvol for libproot matches 1633 A tasks (177186)" "$OUT/pid-20946/tasks-delta.txt" 'tid=20946 comm=libproot.so dvol=177186'
assert_file_has "redacts PROBE_TOKEN" "$OUT/pid-21029/environ.txt" '^PROBE_TOKEN=<redacted>$'
assert_file_has "redacts DBUS_SESSION_BUS_ADDRESS" "$OUT/pid-21029/environ.txt" '^DBUS_SESSION_BUS_ADDRESS=<redacted>$'
assert_file_has "keeps SteamDeck" "$OUT/pid-21029/environ.txt" '^SteamDeck=1$'
assert_file_has "cmdline has steamrtarm64" "$OUT/pid-21029/cmdline.txt" 'steamrtarm64/steam'
assert_file_has "pathname read from fake mem" "$OUT/csteam-23005/paths.txt" 'nr=48 arg1=0x1000 path=/dev/hidraw0'
assert_file_has "device listing has event64" "$OUT/dev-ls.txt" 'event64'
if [ "$(cat "$WORKDIR/inotify_ok" 2>/dev/null || echo 0)" = "1" ]; then
	assert_file_has "inotify fdinfo collected" "$OUT/inotify-fdinfo.txt" 'anon_inode:inotify|inotify wd'
else
	printf 'SKIP inotify fdinfo collected (this host cannot create the fd symlink)\n'
fi
assert_file_has "summary records success" "$OUT/summary.txt" 'done status=ok'
assert_no_header_only "no header-only ctx-switches on success" "$OUT/ctx-switches.txt"
assert_file_has "syscall series has a 48 sample before hook" "$OUT/csteam-23005/syscall-series.txt" ' 48 0xffffffffffffff9c 0x1000'

# 4) syntax already checked by the caller via dash -n; keep a reminder in the log
printf 'RAN assert pass=%s fail=%s out=%s\n' "$PASS" "$FAIL" "$OUT"
if [ "$FAIL" -ne 0 ]; then
	printf '%s\n' '---- summary ----'
	[ -f "$OUT/summary.txt" ] && cat "$OUT/summary.txt"
	printf '%s\n' '---- stderr ----'
	[ -f "$WORKDIR/run.stderr" ] && cat "$WORKDIR/run.stderr"
	exit 1
fi
# Leave the fixture if SAMPLE_IDLE_KEEP_TEST=1, else clean.
if [ "${SAMPLE_IDLE_KEEP_TEST:-}" = "1" ]; then
	printf 'kept %s\n' "$WORKDIR"
else
	rm -rf "$WORKDIR"
fi
exit 0
