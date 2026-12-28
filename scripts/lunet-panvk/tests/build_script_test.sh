#!/bin/bash
# Offline tests for build-panvk-cross.sh mount safety (trap/umnt/safe_rm) and patch handling.
# No real mount: mountpoint/mount/umount are shell functions over a fake mounts file.
# Usage: bash tests/build_script_test.sh   (exit 0 = all pass)
set -u
HERE=$(cd "$(dirname "$0")" && pwd); SCRIPT=$HERE/../build-panvk-cross.sh
T=$(mktemp -d); trap 'rm -rf --one-file-system -- "$T"' EXIT
PASS=0; FAIL=0
ok() { PASS=$((PASS+1)); echo "ok   $1"; }
bad() { FAIL=$((FAIL+1)); echo "FAIL $1" >&2; }
# Runs "$@" in a subshell that has the script's functions and fake mount tools.
inject() {
  ( export LUNET_PANVK_MOUNTS_FILE=$T/mounts LUNET_PANVK_SOURCE_ONLY=1 PATCH_SERIES=${PATCH_SERIES-}
    mountpoint() { grep -q " $2 " "$LUNET_PANVK_MOUNTS_FILE"; }
    mount() { echo "fake $3 bind rw 0 0" >> "$LUNET_PANVK_MOUNTS_FILE"; }
    umount() { local m=${!#}; [ "$m" = "${STUCK:-}" ] && return 1
      grep -v " $m " "$LUNET_PANVK_MOUNTS_FILE" > "$T/m.new" || true; mv "$T/m.new" "$LUNET_PANVK_MOUNTS_FILE"; }
    # shellcheck source=/dev/null
    source "$SCRIPT"; "$@" )
}
reset() { : > "$T/mounts"; rm -rf --one-file-system -- "$T/r"; mkdir -p "$T/r/etc" "$T/r2"; }
add() { echo "fake $1 bind rw 0 0" >> "$T/mounts"; }

reset; add "$T/r/proc"; add "$T/r2/proc"; add "$T/r/with\\040space"
got=$(inject mounts_under "$T/r" | sort | tr '\n' ' ')
[ "$got" = "$T/r/proc $T/r/with space " ] && ok mounts_under_prefix_and_escape || bad "mounts_under: $got"

reset; add "$T/r/proc"; add "$T/r/dev"; add "$T/r/dev/pts"
inject umnt "$T/r" && [ ! -s "$T/mounts" ] && ok umnt_clears_all || bad umnt_clears_all

reset; add "$T/r/sys"
STUCK=$T/r/sys inject umnt "$T/r" 2>"$T/err"; rc=$?
[ $rc -ne 0 ] && grep -q " $T/r/sys " "$T/mounts" && ok umnt_fails_when_stuck || bad "umnt_reports_stuck rc=$rc"

reset; add "$T/r/proc"
STUCK=$T/r/proc inject umnt "$T/r" 2>"$T/err"; rc=$?
[ $rc -ne 0 ] && grep -q "UMOUNT-FAIL $T/r/proc" "$T/err" && grep -q " $T/r/proc " "$T/mounts" && ok umnt_prints_umount_fail_diag || bad "umnt_diag rc=$rc $(cat "$T/err")"

reset; add "$T/r/sys"; touch "$T/r/keep"
STUCK=$T/r/sys inject safe_rm "$T/r" 2>"$T/err"; rc=$?
[ $rc -ne 0 ] && [ -e "$T/r/keep" ] && ok safe_rm_refuses_with_mounts || bad "safe_rm_refuses rc=$rc"

reset; add "$T/r/proc"; touch "$T/r/x"
inject safe_rm "$T/r" && [ ! -e "$T/r" ] && [ ! -s "$T/mounts" ] && ok safe_rm_removes_clean || bad safe_rm_removes_clean

reset; add "$T/r/proc"; add "$T/r/dev"
inject eval "ACTIVE_ROOT='$T/r'; exit 0"; rc=$?
[ $rc -eq 0 ] && [ ! -s "$T/mounts" ] && ok trap_unmounts_on_exit || bad "trap_unmounts_on_exit rc=$rc"

reset; add "$T/r/proc"
STUCK=$T/r/proc inject eval "ACTIVE_ROOT='$T/r'; exit 0" 2>/dev/null; rc=$?
[ $rc -eq 1 ] && ok trap_fails_exit_when_umount_fails || bad "trap_fails_exit rc=$rc"

# apply_series on throwaway git trees
mk() { mkdir -p "$T/$1"; git -C "$T/$1" init -q; printf 'a\n' > "$T/$1/f"; }
rm -rf --one-file-system -- "$T/zb" "$T/me" "$T/p"; mk zb; mk me; mkdir -p "$T/p"
printf -- '--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n+z\n' > "$T/p/1.diff"
printf -- '--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n+m\n' > "$T/p/2.diff"
printf '# c\nzb 1.diff\n\nmesa 2.diff\n' > "$T/p/series"
PATCH_SERIES=$T/p/series inject apply_series zb "$T/zb" >/dev/null && PATCH_SERIES=$T/p/series inject apply_series mesa "$T/me" >/dev/null
[ "$(cat "$T/zb/f")$(cat "$T/me/f")" = zm ] && ok apply_series_routes_by_tree || bad apply_series_routes_by_tree
PATCH_SERIES=$T/p/series inject apply_series zb "$T/zb" >/dev/null 2>"$T/err"; rc=$?
[ $rc -ne 0 ] && grep -q PATCH-DRIFT "$T/err" && ok apply_series_detects_drift || bad "drift rc=$rc"
printf 'gpu 1.diff\n' > "$T/p/bad"
PATCH_SERIES=$T/p/bad inject apply_series zb "$T/me" >/dev/null 2>&1 && bad apply_series_rejects_bad_tree || ok apply_series_rejects_bad_tree
PATCH_SERIES= inject apply_series zb "$T/me" && ok apply_series_disabled_is_noop || bad apply_series_disabled

# Some upstream files have unified headers only, repeated hunks or an empty header.
mkdir -p "$T/profiles" "$T/patches/common"
echo '{"panArch":11,"frontend":"CSF"}' > "$T/profiles/demo.json"
cat > "$T/patches/common/mix.patch" <<'PATCH'
diff --git a/a.c b/a.c
--- a/a.c
+++ b/a.c
@@ -1 +1 @@
-a
+b
--- a/empty
+++ b/empty
--- /dev/null
+++ b/b.c
@@ -0,0 +1 @@
+/* SPDX-License-Identifier: MIT */
--- a/a.c
+++ b/a.c
@@ -2 +2 @@
-c
+d
PATCH
cat > "$T/expected" <<'TSV'
series: common android kbase-common app-loader wsi csf csf-v11
common	mix.patch	a.c	modified	-
common	mix.patch	b.c	new	MIT
TSV
audit() { python3 "$HERE/../spdx_audit.py" "$T" demo; }
audit > "$T/out" && diff -u "$T/expected" "$T/out" && ok audit_mixed_headers || bad audit_mixed_headers
echo 'unrecognized patch' > "$T/patches/common/unknown.patch"
if audit > /dev/null 2>"$T/err" || ! grep -q 'unknown.patch' "$T/err"; then
    bad audit_rejects_unrecognized_patch
else
    ok audit_rejects_unrecognized_patch
fi
if bash -n "$HERE/../build-release.sh" && python3 -B "$HERE/test_release.py" >"$T/release.log" 2>&1; then
    ok release_source_selection
else
    cat "$T/release.log" >&2
    bad release_source_selection
fi
echo "pass=$PASS fail=$FAIL"; [ $FAIL -eq 0 ]
