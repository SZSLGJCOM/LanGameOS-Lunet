#!/system/bin/sh
# sample-idle.sh — /proc idle sampler for libproot and CSteamController.
# POSIX sh only (Android toybox / mksh). No bash arrays or other bash-only syntax.
#
# Run under: adb shell run-as com.langame.lunet
# Do not inject input. Do not write /data/local/tmp.
#
# Why device-20261111-1510/idle-ctx-switches.txt was a header-only 32-byte file:
#   The earlier helper (offline-20261111-task2/sample-idle.sh) did
#     awk '... {print $1; exit}' on `ps -A -o PID,... || ps -A`.
#   Android toybox `ps -A` prints USER as column 1. The 1510 run recorded
#     pids=u0_a286
#   in idle-meta.txt (rest-runner.log, same line). /proc/u0_a286 does not
#   exist, so no status-after files were written, yet the script still
#   echoed "pid comm voluntary nonvoluntary" and exited 0 because of `|| true`.
#   top -H in the same capture still showed libproot.so / CSteamControlle,
#   so the processes were there; the pid parser was wrong.
#   A second miss, seen in 1633 idle-threads.txt: kernel comm is 15 visible
#   characters (TASK_COMM_LEN), so "CSteamController" does not match
#   "CSteamControlle". This script walks $PROC_ROOT (default /proc) and
#   treats a 15-character comm as equal to the wanted name.
#
# Usage (cwd = package data dir, typically /data/data/com.langame.lunet):
#   sh sample-idle.sh [window_sec] [out_dir] [series_sec] [series_interval_sec]
# Env (overrides args): SAMPLE_IDLE_WINDOW SAMPLE_IDLE_OUT SAMPLE_IDLE_SERIES
#   SAMPLE_IDLE_INTERVAL SAMPLE_IDLE_PROC SAMPLE_IDLE_PATH_ATTEMPTS
# Default out dir: files/tmp/evidence/idle-YYYYmmdd-HHMMSS
#
# window_sec: seconds between the before/after /proc snapshots (default 30).
# series_sec: how long to poll CSteamController syscall lines (default 15).
# series_interval_sec: sleep between those polls (default 0.05).

set -u

PROC_ROOT=${SAMPLE_IDLE_PROC:-/proc}
PATH_ATTEMPTS=${SAMPLE_IDLE_PATH_ATTEMPTS:-16}
PKG=com.langame.lunet

note() { printf '%s\n' "$*"; }
append() { printf '%s\n' "$*" >> "$2"; }

# Strip CR in case a host-side editor touched the file.
comm_text() {
	if [ -r "$1" ]; then
		tr -d '\n\r' < "$1"
	fi
}

# TASK_COMM_LEN is 16 bytes including NUL; userspace sees at most 15 characters.
comm_match() {
	_obs=$1
	_want=$2
	[ -n "$_obs" ] && [ -n "$_want" ] || return 1
	[ "$_obs" = "$_want" ] && return 0
	_want15=$(printf '%.15s' "$_want")
	[ "$_obs" = "$_want15" ]
}

is_csteam_comm() {
	comm_match "$1" "CSteamController"
}

is_target_comm() {
	_c=$1
	comm_match "$_c" "libproot.so" && return 0
	comm_match "$_c" "libproot" && return 0
	comm_match "$_c" "CSteamController" && return 0
	comm_match "$_c" "steamwebhelper" && return 0
	comm_match "$_c" "lunet-steam" && return 0
	comm_match "$_c" "lunet-evdevd" && return 0
	comm_match "$_c" "Xwayland" && return 0
	comm_match "$_c" "lunet-wl-present" && return 0
	comm_match "$_c" "com.langame.lunet" && return 0
	[ "$_c" = "steam" ] && return 0
	[ "$_c" = "proot" ] && return 0
	return 1
}

is_target_cmdline() {
	_cmd=$1
	case $_cmd in
	*steamwebhelper*) return 0 ;;
	*steamrtarm64/steam*) return 0 ;;
	*/usr/local/bin/lunet-steam*) return 0 ;;
	*libproot.so*) return 0 ;;
	*Xwayland*) return 0 ;;
	*lunet-evdevd*) return 0 ;;
	*com.langame.lunet*) return 0 ;;
	esac
	return 1
}

# Unique line in a file. Missing file is fine.
add_line() {
	_f=$1
	_s=$2
	[ -n "$_s" ] || return 0
	if [ -f "$_f" ] && grep -qx "$_s" "$_f"; then
		return 0
	fi
	printf '%s\n' "$_s" >> "$_f"
}

forbidden_out() {
	case $1 in
	/data/local/tmp|/data/local/tmp/*|*/data/local/tmp|/*/data/local/tmp/*)
		return 0
		;;
	esac
	return 1
}

status_fields() {
	# $1 status file, $2 dest (no dest written on failure; $2.err instead)
	_src=$1
	_dst=$2
	if [ ! -r "$_src" ]; then
		printf 'unreadable %s\n' "$_src" > "$_dst.err"
		return 1
	fi
	if ! grep -E '^(Name|State|PPid|Uid|Seccomp|Seccomp_filters|voluntary_ctxt_switches|nonvoluntary_ctxt_switches):' "$_src" > "$_dst.tmp"; then
		printf 'grep failed rc=%s src=%s\n' "$?" "$_src" > "$_dst.err"
		rm -f "$_dst.tmp"
		return 1
	fi
	if [ ! -s "$_dst.tmp" ]; then
		printf 'grep matched no fields src=%s\n' "$_src" > "$_dst.err"
		rm -f "$_dst.tmp"
		return 1
	fi
	mv "$_dst.tmp" "$_dst"
}

one_line() {
	if [ -r "$1" ]; then
		tr '\n\r' '  ' < "$1"
	fi
}

dump_tasks() {
	# $1 pid, $2 dest
	_pid=$1
	_dst=$2
	_td=$PROC_ROOT/$_pid/task
	if [ ! -d "$_td" ]; then
		printf 'no task dir %s\n' "$_td" > "$_dst.err"
		return 1
	fi
	rm -f "$_dst.tmp"
	touch "$_dst.tmp"
	for _t in "$_td"/[0-9]*; do
		[ -d "$_t" ] || continue
		_tid=${_t##*/}
		_tcomm=$(comm_text "$_t/comm")
		_twchan=$(comm_text "$_t/wchan")
		_tsys=$(one_line "$_t/syscall")
		_tstate=""
		_tvol=""
		_tnvol=""
		if [ -r "$_t/status" ]; then
			_tstate=$(grep '^State:' "$_t/status" | tr '\n\r' '  ')
			_tvol=$(grep '^voluntary_ctxt_switches:' "$_t/status" | tr '\n\r' '  ')
			_tnvol=$(grep '^nonvoluntary_ctxt_switches:' "$_t/status" | tr '\n\r' '  ')
		fi
		printf 'tid=%s comm=%s %s%s%s wchan=%s syscall=%s\n' \
			"$_tid" "$_tcomm" "$_tstate" "$_tvol" "$_tnvol" "$_twchan" "$_tsys" >> "$_dst.tmp"
	done
	if [ ! -s "$_dst.tmp" ]; then
		printf 'no threads enumerated for pid %s under %s\n' "$_pid" "$_td" > "$_dst.err"
		rm -f "$_dst.tmp"
		return 1
	fi
	mv "$_dst.tmp" "$_dst"
}

dump_cmdline() {
	_src=$1
	_dst=$2
	if [ ! -r "$_src" ]; then
		printf 'unreadable %s\n' "$_src" > "$_dst.err"
		return 1
	fi
	tr '\0' ' ' < "$_src" > "$_dst.tmp" || {
		printf 'tr cmdline failed rc=%s src=%s\n' "$?" "$_src" > "$_dst.err"
		rm -f "$_dst.tmp"
		return 1
	}
	mv "$_dst.tmp" "$_dst"
}

dump_environ() {
	_src=$1
	_dst=$2
	if [ ! -r "$_src" ]; then
		printf 'unreadable %s\n' "$_src" > "$_dst.err"
		return 1
	fi
	tr '\0' '\n' < "$_src" > "$_dst.raw" || {
		printf 'tr environ failed rc=%s src=%s\n' "$?" "$_src" > "$_dst.err"
		rm -f "$_dst.raw"
		return 1
	}
	rm -f "$_dst.tmp"
	touch "$_dst.tmp"
	# IFS= read is POSIX. Redact secret-looking keys only; keep the key name.
	while IFS= read -r _line || [ -n "${_line:-}" ]; do
		[ -n "$_line" ] || continue
		_k=${_line%%=*}
		case $_k in
		*TOKEN*|*SECRET*|*PASSWORD*|*Cookie*|*COOKIE*|*passwd*|DBUS_SESSION_BUS_ADDRESS)
			printf '%s=<redacted>\n' "$_k" >> "$_dst.tmp"
			;;
		*)
			printf '%s\n' "$_line" >> "$_dst.tmp"
			;;
		esac
	done < "$_dst.raw"
	rm -f "$_dst.raw"
	if [ ! -s "$_dst.tmp" ]; then
		printf 'environ empty or unparsed src=%s\n' "$_src" > "$_dst.err"
		rm -f "$_dst.tmp"
		return 1
	fi
	mv "$_dst.tmp" "$_dst"
}

hex_to_dec() {
	_h=$1
	case $_h in
	0x*|0X*) ;;
	*) _h=0x$_h ;;
	esac
	printf '%d\n' "$_h" 2>/dev/null
}

# Read a NUL-terminated path at a userspace pointer from /proc/<tid>/mem.
# Failure is recorded; this is optional and must not abort the sampler.
try_read_path() {
	_tid=$1
	_line=$2
	_dest=$3
	_err=$4
	# syscall: nr arg0 arg1 arg2 ...  — faccessat/openat pathname is arg1.
	set -- $_line
	_nr=${1:-}
	_arg1=${3:-}
	case $_nr in
	48|56) ;;
	*) return 0 ;;
	esac
	case $_arg1 in
	''|0|0x0|0X0|running)
		printf 'skip tid=%s nr=%s arg1=%s\n' "$_tid" "$_nr" "$_arg1" >> "$_err"
		return 0
		;;
	esac
	_dec=$(hex_to_dec "$_arg1") || _dec=
	if [ -z "$_dec" ]; then
		printf 'hex_to_dec failed tid=%s arg1=%s\n' "$_tid" "$_arg1" >> "$_err"
		return 1
	fi
	# Refuse non-positive or obviously-not-user pointers if the shell wrapped.
	if [ "$_dec" -le 0 ] 2>/dev/null; then
		printf 'non-positive address tid=%s arg1=%s dec=%s\n' "$_tid" "$_arg1" "$_dec" >> "$_err"
		return 1
	fi
	_mem=$PROC_ROOT/$_tid/mem
	if [ ! -r "$_mem" ]; then
		printf 'unreadable %s\n' "$_mem" >> "$_err"
		return 1
	fi
	_dderr=$(mktemp_err "$_err")
	_raw=$(mktemp_err "$_err").raw
	if ! dd if="$_mem" of="$_raw" bs=1 skip="$_dec" count=256 2>"$_dderr"; then
		printf 'dd failed tid=%s arg1=%s dec=%s\n' "$_tid" "$_arg1" "$_dec" >> "$_err"
		[ -s "$_dderr" ] && cat "$_dderr" >> "$_err"
		rm -f "$_dderr" "$_raw"
		return 1
	fi
	if [ -s "$_dderr" ] && grep -E 'error|denied|Illegal|Bad|Permission|I/O|cannot' "$_dderr" >/dev/null 2>&1; then
		cat "$_dderr" >> "$_err"
	fi
	rm -f "$_dderr"
	_path=""
	if [ -s "$_raw" ]; then
		_path=$(tr '\0' '\n' < "$_raw" | sed -n '1p')
	fi
	rm -f "$_raw"
	if [ -n "$_path" ]; then
		printf 'tid=%s nr=%s arg1=%s path=%s\n' "$_tid" "$_nr" "$_arg1" "$_path" >> "$_dest"
		return 0
	fi
	printf 'empty string at tid=%s nr=%s arg1=%s\n' "$_tid" "$_nr" "$_arg1" >> "$_err"
	return 1
}

mktemp_err() {
	# Prefer a sibling of the err file so we stay inside the out dir.
	_base=$1
	printf '%s.tmp.%s\n' "$_base" "$$"
}

tasks_delta() {
	_before=$1
	_after=$2
	_dst=$3
	if [ ! -s "$_before" ] || [ ! -s "$_after" ]; then
		printf 'delta skipped: missing before=%s after=%s\n' "$_before" "$_after" > "$_dst.err"
		return 1
	fi
	awk '
		function tid_of(s,   m) {
			if (match(s, /tid=[0-9]+/)) return substr(s, RSTART+4, RLENGTH-4)
			return ""
		}
		function field_num(s, name,   m, rest) {
			if (match(s, name ":[ \t]*[0-9]+")) {
				rest = substr(s, RSTART, RLENGTH)
				sub(/.*:[ \t]*/, "", rest)
				return rest + 0
			}
			return -1
		}
		function comm_of(s,   m, rest) {
			if (match(s, /comm=[^ ]+/)) return substr(s, RSTART+5, RLENGTH-5)
			return "?"
		}
		FNR==NR {
			t = tid_of($0)
			if (t != "") {
				b[t] = $0
				bv[t] = field_num($0, "voluntary_ctxt_switches")
				bn[t] = field_num($0, "nonvoluntary_ctxt_switches")
			}
			next
		}
		{
			t = tid_of($0)
			if (t == "" || !(t in b)) next
			av = field_num($0, "voluntary_ctxt_switches")
			an = field_num($0, "nonvoluntary_ctxt_switches")
			if (bv[t] < 0 || av < 0) next
			printf "tid=%s comm=%s dvol=%s dnvol=%s vol %s->%s nvol %s->%s\n", \
				t, comm_of($0), av-bv[t], an-bn[t], bv[t], av, bn[t], an
			printf "  before: %s\n", b[t]
			printf "  after:  %s\n", $0
			n++
		}
		END {
			if (n == 0) exit 2
		}
	' "$_before" "$_after" > "$_dst.tmp"
	_rc=$?
	if [ "$_rc" -ne 0 ] || [ ! -s "$_dst.tmp" ]; then
		printf 'delta produced no paired rows rc=%s before=%s after=%s\n' "$_rc" "$_before" "$_after" > "$_dst.err"
		rm -f "$_dst.tmp"
		return 1
	fi
	mv "$_dst.tmp" "$_dst"
}

discover() {
	_pids=$1
	_tids=$2
	rm -f "$_pids" "$_tids"
	for _d in "$PROC_ROOT"/[0-9]*; do
		[ -d "$_d" ] || continue
		_pid=${_d##*/}
		case $_pid in
		*[!0-9]*) continue ;;
		esac
		# Skip processes whose status we cannot read (other uids).
		[ -r "$_d/status" ] || continue
		# /proc also lists threads. Only thread-group leaders are process targets.
		_tgid=$(sed -n 's/^Tgid:[[:space:]]*//p' "$_d/status" | tr -d '\r' | sed -n '1p')
		_spid=$(sed -n 's/^Pid:[[:space:]]*//p' "$_d/status" | tr -d '\r' | sed -n '1p')
		_is_leader=1
		if [ -n "$_tgid" ] && [ -n "$_spid" ] && [ "$_tgid" != "$_spid" ]; then
			_is_leader=0
		fi
		_comm=$(comm_text "$_d/comm")
		_cmd=""
		[ -r "$_d/cmdline" ] && _cmd=$(tr '\0' ' ' < "$_d/cmdline")
		_keep=1
		if [ "$_is_leader" -eq 1 ] && { is_target_comm "$_comm" || is_target_cmdline "$_cmd"; }; then
			_keep=0
		fi
		# A thread /proc/<tid> entry still contributes a CSteam tid.
		if [ "$_is_leader" -eq 0 ] && is_csteam_comm "$_comm"; then
			add_line "$_tids" "$_pid"
		fi
		for _t in "$_d"/task/[0-9]*; do
			[ -d "$_t" ] || continue
			_tcomm=$(comm_text "$_t/comm")
			if is_csteam_comm "$_tcomm"; then
				_keep=0
				add_line "$_tids" "${_t##*/}"
			fi
		done
		if [ "$_keep" -eq 0 ] && [ "$_is_leader" -eq 1 ]; then
			add_line "$_pids" "$_pid"
		fi
	done
	[ -s "$_pids" ]
}

list_devs() {
	_pid=$1
	_txt=$2
	_err=$3
	rm -f "$_txt" "$_err"
	_root=$PROC_ROOT/$_pid/root
	_any=1
	# Host-side evdev overlay used by Lunet (visible under run-as).
	# Plus the process root view of guest /dev /sys /run.
	set -- \
		"$_root/dev/input" \
		"$_root/sys/class/input" \
		"$_root/sys/class/hidraw" \
		"$_root/run/udev" \
		"$_root/dev" \
		files/guest/run/evdev-fs/dev-input \
		files/guest/run/evdev-fs/sys-class-input \
		files/guest/run/evdev-fs/run-udev \
		files/guest/run/evdev-fs/sys-devices-input
	for _p in "$@"; do
		if [ -e "$_p" ] || [ -L "$_p" ]; then
			printf '== %s ==\n' "$_p" >> "$_txt"
			if ls -la "$_p" >> "$_txt" 2>> "$_err"; then
				_any=0
			else
				printf 'ls failed rc=%s path=%s\n' "$?" "$_p" >> "$_err"
			fi
		else
			printf 'missing %s\n' "$_p" >> "$_err"
		fi
	done
	# hidraw nodes may be char devices, not a directory.
	for _p in "$_root"/dev/hidraw*; do
		[ -e "$_p" ] || continue
		printf '== %s ==\n' "$_p" >> "$_txt"
		if ls -la "$_p" >> "$_txt" 2>> "$_err"; then
			_any=0
		fi
	done
	if [ "$_any" -ne 0 ]; then
		[ -f "$_err" ] || printf 'no device paths visible for pid %s\n' "$_pid" > "$_err"
		rm -f "$_txt"
		return 1
	fi
	return 0
}

list_inotify() {
	_pid=$1
	_txt=$2
	_err=$3
	rm -f "$_txt" "$_err"
	_fdd=$PROC_ROOT/$_pid/fd
	if [ ! -d "$_fdd" ]; then
		printf 'no fd dir %s\n' "$_fdd" > "$_err"
		return 1
	fi
	_any=1
	for _fd in "$_fdd"/[0-9]*; do
		[ -e "$_fd" ] || [ -L "$_fd" ] || continue
		_link=$(readlink "$_fd" 2>/dev/null) || _link=
		case $_link in
		*inotify*)
			_num=${_fd##*/}
			printf '== %s -> %s ==\n' "$_fd" "$_link" >> "$_txt"
			if [ -r "$PROC_ROOT/$_pid/fdinfo/$_num" ]; then
				cat "$PROC_ROOT/$_pid/fdinfo/$_num" >> "$_txt" || printf 'cat fdinfo failed fd=%s\n' "$_num" >> "$_err"
			else
				printf 'unreadable fdinfo %s\n' "$PROC_ROOT/$_pid/fdinfo/$_num" >> "$_err"
			fi
			_any=0
			;;
		esac
	done
	if [ "$_any" -ne 0 ]; then
		printf 'no inotify fds for pid %s\n' "$_pid" > "$_err"
		rm -f "$_txt"
		return 1
	fi
	return 0
}

now_stamp() {
	# toybox date understands this; fall back if not.
	date +%Y%m%d-%H%M%S 2>/dev/null || date +%s
}

now_ts() {
	date +%s.%N 2>/dev/null || date +%s
}

usage() {
	note "usage: sh sample-idle.sh [window_sec] [out_dir] [series_sec] [series_interval_sec]"
}

run_csteam_series() {
	# Dense /proc/<tid>/syscall poll plus optional pathname reads.
	# Intended to run inside the idle window, before the after snapshot.
	if [ -z "${CTIDS:-}" ] || [ "$SERIES" = "0" ] || [ "$SERIES" = "0.0" ]; then
		append "ok: syscall series skipped (no CSteam tid or series_sec=0)" "$SUMMARY"
		return 0
	fi
	_attempts=0
	_series_start=$(date +%s)
	for _tid in $(cat "$OUT/csteam-tids.txt"); do
		_sd=$OUT/csteam-$_tid
		mkdir -p "$_sd"
		_ser=$_sd/syscall-series.txt
		_paths=$_sd/paths.txt
		_perr=$_sd/paths.err
		rm -f "$_ser" "$_paths" "$_perr"
		_end=$(( _series_start + ${SERIES%.*} ))
		_loops=0
		while :; do
			_ts=$(now_ts)
			if [ -r "$PROC_ROOT/$_tid/syscall" ]; then
				_line=$(one_line "$PROC_ROOT/$_tid/syscall")
				printf '%s %s\n' "$_ts" "$_line" >> "$_ser"
				_nr=${_line%% *}
				if [ "$_nr" = "48" ] || [ "$_nr" = "56" ]; then
					if [ "$_attempts" -lt "$PATH_ATTEMPTS" ]; then
						try_read_path "$_tid" "$_line" "$_paths" "$_perr" || true
						_attempts=$((_attempts + 1))
					fi
				fi
			else
				printf '%s unreadable %s/syscall\n' "$_ts" "$PROC_ROOT/$_tid" >> "$_sd/syscall-series.err"
			fi
			_loops=$((_loops + 1))
			# Sub-second SERIES (e.g. 0.05) yields ${SERIES%.*}=0; take at least one sample.
			if [ "$(date +%s)" -ge "$_end" ] && [ "$_loops" -ge 1 ]; then
				break
			fi
			if ! sleep "$INTERVAL" 2>/dev/null; then
				sleep 1
			fi
		done
		if [ -s "$_ser" ]; then
			append "ok: syscall series tid=$_tid lines=$_loops" "$SUMMARY"
		else
			append "fail: syscall series tid=$_tid (see csteam-$_tid/syscall-series.err)" "$SUMMARY"
			rm -f "$_ser"
		fi
		if [ -s "$_paths" ]; then
			append "ok: pathname reads tid=$_tid" "$SUMMARY"
		else
			rm -f "$_paths"
			if [ -s "$_perr" ]; then
				append "fail: pathname reads tid=$_tid (see csteam-$_tid/paths.err)" "$SUMMARY"
			else
				append "fail: pathname reads tid=$_tid (no 48/56 samples or no attempt log)" "$SUMMARY"
				printf 'no faccessat/openat (48/56) samples with a usable pointer, or mem reads skipped\n' > "$_perr"
			fi
		fi
		[ -s "$_perr" ] || rm -f "$_perr"
	done
}


# ---- args ----
if [ "${1:-}" = "-h" ] || [ "${1:-}" = "--help" ]; then
	usage
	exit 0
fi

WINDOW=${SAMPLE_IDLE_WINDOW:-${1:-30}}
OUT=${SAMPLE_IDLE_OUT:-${2:-}}
SERIES=${SAMPLE_IDLE_SERIES:-${3:-15}}
INTERVAL=${SAMPLE_IDLE_INTERVAL:-${4:-0.05}}

case $WINDOW in
*[!0-9.]*) note "bad window_sec: $WINDOW"; usage; exit 2 ;;
esac
case $SERIES in
*[!0-9.]*) note "bad series_sec: $SERIES"; usage; exit 2 ;;
esac

if [ -z "$OUT" ]; then
	OUT=files/tmp/evidence/idle-$(now_stamp)
fi

if forbidden_out "$OUT"; then
	note "refusing out dir under /data/local/tmp: $OUT"
	exit 2
fi

if ! mkdir -p "$OUT"; then
	note "cannot create out dir: $OUT"
	exit 2
fi

SUMMARY=$OUT/summary.txt
META=$OUT/meta.txt
: > "$SUMMARY"
note "lunet-idle-sample start window=$WINDOW series=$SERIES interval=$INTERVAL out=$OUT proc=$PROC_ROOT" | tee "$META"
append "host=$(uname -a 2>/dev/null || echo unknown)" "$META"
append "pkg=$PKG" "$META"
append "pid_of_sampler=$$" "$META"

# Auxiliary ps (not used to pick pids). Failures go to .err, not an empty table.
if command -v ps >/dev/null 2>&1; then
	if ps -A -T > "$OUT/ps-T.txt" 2>"$OUT/ps-T.err"; then
		[ -s "$OUT/ps-T.txt" ] || { printf 'ps -A -T wrote no rows\n' >> "$OUT/ps-T.err"; rm -f "$OUT/ps-T.txt"; }
	else
		printf 'ps -A -T rc=%s\n' "$?" >> "$OUT/ps-T.err"
		rm -f "$OUT/ps-T.txt"
		ps -A > "$OUT/ps-A.txt" 2>>"$OUT/ps-T.err" || rm -f "$OUT/ps-A.txt"
	fi
	[ -s "$OUT/ps-T.err" ] || rm -f "$OUT/ps-T.err"
else
	printf 'ps not found on PATH\n' > "$OUT/ps-T.err"
fi

if ! discover "$OUT/target-pids.txt" "$OUT/csteam-tids.txt"; then
	append "fail: no target pids under $PROC_ROOT (readable status + comm/cmdline/thread match)" "$SUMMARY"
	append "pids=" "$META"
	note "no target pids found"
	append "done status=fail reason=no-pids out=$OUT" "$SUMMARY"
	exit 1
fi

PIDS=$(tr '\n' ' ' < "$OUT/target-pids.txt")
append "pids=$PIDS" "$META"
append "ok: target pids: $PIDS" "$SUMMARY"
if [ -s "$OUT/csteam-tids.txt" ]; then
	CTIDS=$(tr '\n' ' ' < "$OUT/csteam-tids.txt")
	append "csteam_tids=$CTIDS" "$META"
	append "ok: CSteamController tids (15-char comm tolerated): $CTIDS" "$SUMMARY"
else
	printf 'no CSteamController thread comm under target / all readable processes\n' > "$OUT/csteam-tids.err"
	rm -f "$OUT/csteam-tids.txt"
	append "fail: no CSteamController tid (comm may be absent this session)" "$SUMMARY"
	CTIDS=
fi

# ---- before snapshot ----
BEFORE_OK=1
for _pid in $(cat "$OUT/target-pids.txt"); do
	_pd=$OUT/pid-$_pid
	mkdir -p "$_pd"
	if dump_cmdline "$PROC_ROOT/$_pid/cmdline" "$_pd/cmdline.txt"; then
		append "ok: cmdline pid=$_pid" "$SUMMARY"
	else
		append "fail: cmdline pid=$_pid (see pid-$_pid/cmdline.txt.err)" "$SUMMARY"
	fi
	if dump_environ "$PROC_ROOT/$_pid/environ" "$_pd/environ.txt"; then
		append "ok: environ pid=$_pid" "$SUMMARY"
	else
		append "fail: environ pid=$_pid (see pid-$_pid/environ.txt.err)" "$SUMMARY"
	fi
	if status_fields "$PROC_ROOT/$_pid/status" "$_pd/status-before.txt"; then
		append "ok: status-before pid=$_pid" "$SUMMARY"
	else
		append "fail: status-before pid=$_pid (see pid-$_pid/status-before.txt.err)" "$SUMMARY"
		BEFORE_OK=0
	fi
	if dump_tasks "$_pid" "$_pd/tasks-before.txt"; then
		append "ok: tasks-before pid=$_pid" "$SUMMARY"
	else
		append "fail: tasks-before pid=$_pid (see pid-$_pid/tasks-before.txt.err)" "$SUMMARY"
		BEFORE_OK=0
	fi
	if [ -r "$PROC_ROOT/$_pid/wchan" ]; then
		one_line "$PROC_ROOT/$_pid/wchan" > "$_pd/wchan-before.txt"
	else
		printf 'unreadable %s\n' "$PROC_ROOT/$_pid/wchan" > "$_pd/wchan-before.txt.err"
	fi
	if [ -r "$PROC_ROOT/$_pid/syscall" ]; then
		one_line "$PROC_ROOT/$_pid/syscall" > "$_pd/syscall-before.txt"
	else
		printf 'unreadable %s\n' "$PROC_ROOT/$_pid/syscall" > "$_pd/syscall-before.txt.err"
	fi
done

# Prefer a steam pid for device/inotify views; else first target.
STEAM_PID=
for _pid in $(cat "$OUT/target-pids.txt"); do
	_c=$(comm_text "$PROC_ROOT/$_pid/comm")
	if [ "$_c" = "steam" ]; then
		STEAM_PID=$_pid
		break
	fi
done
if [ -z "$STEAM_PID" ]; then
	STEAM_PID=$(head -n 1 "$OUT/target-pids.txt")
fi
append "device_pid=$STEAM_PID" "$META"
if list_devs "$STEAM_PID" "$OUT/dev-ls.txt" "$OUT/dev-ls.err"; then
	append "ok: device listing from pid=$STEAM_PID" "$SUMMARY"
	[ -s "$OUT/dev-ls.err" ] || rm -f "$OUT/dev-ls.err"
else
	append "fail: device listing pid=$STEAM_PID (see dev-ls.err)" "$SUMMARY"
fi
if list_inotify "$STEAM_PID" "$OUT/inotify-fdinfo.txt" "$OUT/inotify-fdinfo.err"; then
	append "ok: inotify fdinfo from pid=$STEAM_PID" "$SUMMARY"
	[ -s "$OUT/inotify-fdinfo.err" ] || rm -f "$OUT/inotify-fdinfo.err"
else
	append "fail: inotify fdinfo pid=$STEAM_PID (see inotify-fdinfo.err)" "$SUMMARY"
fi

# ---- idle window: optional test hook, syscall series, then remaining sleep ----
append "window_sleep_start=$(now_ts)" "$META"
_window_start=$(date +%s)
run_csteam_series
if [ -n "${SAMPLE_IDLE_WINDOW_HOOK:-}" ]; then
	if ! sh "$SAMPLE_IDLE_WINDOW_HOOK" "$PROC_ROOT" "$OUT"; then
		append "fail: SAMPLE_IDLE_WINDOW_HOOK rc=$?" "$SUMMARY"
	fi
fi
_elapsed=$(( $(date +%s) - _window_start ))
_remain=0
# Integer remainder only; a 30s window with a 15s series sleeps ~15s more.
case $WINDOW in
''|0|0.0) _remain=0 ;;
*) _remain=$(( ${WINDOW%.*} - _elapsed )) ;;
esac
if [ "$_remain" -gt 0 ]; then
	if ! sleep "$_remain"; then
		append "fail: sleep remain=$_remain rc=$?" "$SUMMARY"
	fi
fi
append "window_sleep_end=$(now_ts)" "$META"

# ---- after snapshot ----
AFTER_OK=1
for _pid in $(cat "$OUT/target-pids.txt"); do
	_pd=$OUT/pid-$_pid
	mkdir -p "$_pd"
	if [ ! -d "$PROC_ROOT/$_pid" ]; then
		printf 'pid %s gone after window\n' "$_pid" > "$_pd/gone-after.err"
		append "fail: pid=$_pid gone after window" "$SUMMARY"
		AFTER_OK=0
		continue
	fi
	if status_fields "$PROC_ROOT/$_pid/status" "$_pd/status-after.txt"; then
		append "ok: status-after pid=$_pid" "$SUMMARY"
	else
		append "fail: status-after pid=$_pid (see pid-$_pid/status-after.txt.err)" "$SUMMARY"
		AFTER_OK=0
	fi
	if dump_tasks "$_pid" "$_pd/tasks-after.txt"; then
		append "ok: tasks-after pid=$_pid" "$SUMMARY"
	else
		append "fail: tasks-after pid=$_pid (see pid-$_pid/tasks-after.txt.err)" "$SUMMARY"
		AFTER_OK=0
	fi
	if [ -r "$PROC_ROOT/$_pid/wchan" ]; then
		one_line "$PROC_ROOT/$_pid/wchan" > "$_pd/wchan-after.txt"
	else
		printf 'unreadable %s\n' "$PROC_ROOT/$_pid/wchan" > "$_pd/wchan-after.txt.err"
	fi
	if [ -r "$PROC_ROOT/$_pid/syscall" ]; then
		one_line "$PROC_ROOT/$_pid/syscall" > "$_pd/syscall-after.txt"
	else
		printf 'unreadable %s\n' "$PROC_ROOT/$_pid/syscall" > "$_pd/syscall-after.txt.err"
	fi
	if tasks_delta "$_pd/tasks-before.txt" "$_pd/tasks-after.txt" "$_pd/tasks-delta.txt"; then
		append "ok: tasks-delta pid=$_pid" "$SUMMARY"
	else
		append "fail: tasks-delta pid=$_pid (see pid-$_pid/tasks-delta.txt.err)" "$SUMMARY"
	fi
done

# ---- final status ----
if [ "$BEFORE_OK" -eq 1 ] && [ "$AFTER_OK" -eq 1 ]; then
	append "done status=ok out=$OUT" "$SUMMARY"
	note "lunet-idle-sample done $OUT"
	exit 0
fi
append "done status=fail core_before_ok=$BEFORE_OK core_after_ok=$AFTER_OK out=$OUT" "$SUMMARY"
note "lunet-idle-sample finished with core snapshot failures $OUT"
exit 1
