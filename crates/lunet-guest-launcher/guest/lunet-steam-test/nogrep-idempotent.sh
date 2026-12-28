#!/bin/bash
# No-grep idempotency tests for guest/lunet-steam (passwd/group seed, dbus wrapper check, user
# args). Runs the script's own snippets, extracted by their comments, with a PATH of busybox
# applets and no grep. Usage: nogrep-idempotent.sh [temporary-parent]   (needs busybox)
set -u
source "$(dirname -- "$0")/busybox.bash" || exit 1
setup_busybox "${1:-}" tail wc tr cat mkdir rm id head printf
awk '/^# passwd\/group lookups without grep/{f=1} /^if \[ -z "\$\{LUNET_STEAM_NO_SYSTEM_DBUS/{if(f==1)f=0} f' "$SRC" > "$W/helpers.sh"
awk '/^  # Pure bash, no grep\(1\): the guest rootfs/{f=1} f{print} f&&/lunet_db_append \/etc\/group/{g=1} g&&/^  fi$/{exit}' "$SRC" > "$W/seed.sh"
awk '/^add\(\) /{print} /^  # Was `add \$\(grep/{f=1} f{print} f&&/^  fi$/{exit}' "$SRC" > "$W/userargs.sh"
for f in helpers seed userargs; do [ -s "$W/$f.sh" ] || { echo "FAIL extract $f"; exit 1; }; done
fail=0
ok() { echo "PASS $*"; }
bad() { echo "FAIL $*"; fail=1; }
# run_seed <case> <uid> <gid> <runs>
run_seed() {
  local D="$W/$1" i
  { echo 'set -u'; sed "s#/etc/#$D/etc/#g" "$W/helpers.sh"; echo "UID_NOW=$2; GID_NOW=$3"; sed "s#/etc/#$D/etc/#g" "$W/seed.sh"; } > "$D/run.sh"
  for i in $(seq "$4"); do PATH="$W/bin" /bin/bash "$D/run.sh" >/dev/null 2>&1 || bad "$1 run $i rc"; done
}
mk() { mkdir -p "$W/$1/etc"; printf '%b' "$2" > "$W/$1/etc/passwd"; printf '%b' "$3" > "$W/$1/etc/group"; }
lines() { wc -l < "$1" | tr -d ' '; }

# 1) no entry for the uid: one seed line, then idempotent over 5 runs
mk none 'root:x:0:0:root:/root:/bin/sh\n' 'root:x:0:\n'
run_seed none 10123 10123 5
[ "$(lines "$W/none/etc/passwd")" = 2 ] && [ "$(tail -n 1 "$W/none/etc/passwd")" = "lunet:x:10123:10123:lunet:/home/lunet:/bin/sh" ] && ok "none: passwd +1 line after 5 runs" || bad "none passwd: $(cat "$W/none/etc/passwd")"
[ "$(lines "$W/none/etc/group")" = 2 ] && [ "$(tail -n 1 "$W/none/etc/group")" = "lunet:x:10123:" ] && ok "none: group +1 line after 5 runs" || bad "none group: $(cat "$W/none/etc/group")"
# 2) uid/gid already present under another name: nothing added
mk present 'root:x:0:0::/root:/bin/sh\nu0_a123:x:10123:10123::/data:/bin/sh\n' 'root:x:0:\nu0_a123:x:10123:\n'
run_seed present 10123 10123 3
[ "$(lines "$W/present/etc/passwd")" = 2 ] && [ "$(lines "$W/present/etc/group")" = 2 ] && ok "present: unchanged" || bad "present changed"
# 3) similar names / ids only: steam vs steamuser, lunetx, uid 1012 / 101230 -> still seeds
mk similar 'steam:x:1012:1012::/h:/bin/sh\nsteamuser:x:101230:101230::/h:/bin/sh\nlunetx:x:10:10::/h:/bin/sh\n' 'steam:x:1012:\nsteamuser:x:101230:\nlunetx:x:10:\n'
run_seed similar 10123 10123 4
[ "$(lines "$W/similar/etc/passwd")" = 4 ] && [ "$(tail -n 1 "$W/similar/etc/passwd")" = "lunet:x:10123:10123:lunet:/home/lunet:/bin/sh" ] && ok "similar: exact field match, one seed" || bad "similar: $(cat "$W/similar/etc/passwd")"
[ "$(lines "$W/similar/etc/group")" = 4 ] && ok "similar: group one seed" || bad "similar group: $(cat "$W/similar/etc/group")"
# 4) name 'lunet' taken by another uid: seed as lunet-<uid>, once
mk taken 'lunet:x:500:500::/h:/bin/sh\n' 'lunet:x:500:\n'
run_seed taken 10123 10123 3
[ "$(lines "$W/taken/etc/passwd")" = 2 ] && [ "$(tail -n 1 "$W/taken/etc/passwd")" = "lunet-10123:x:10123:10123:lunet:/home/lunet:/bin/sh" ] && ok "taken: lunet-<uid>, once" || bad "taken: $(cat "$W/taken/etc/passwd")"
[ "$(tail -n 1 "$W/taken/etc/group")" = "lunet-10123:x:10123:" ] && [ "$(lines "$W/taken/etc/group")" = 2 ] && ok "taken: group lunet-<gid>, once" || bad "taken group: $(cat "$W/taken/etc/group")"
# 5) last line without newline: never merged with the seed
mk nonl 'root:x:0:0:root:/root:/bin/sh' 'root:x:0:'
run_seed nonl 10123 10123 3
[ "$(head -n 1 "$W/nonl/etc/passwd")" = "root:x:0:0:root:/root:/bin/sh" ] && [ "$(lines "$W/nonl/etc/passwd")" = 2 ] && ok "no-newline: root line intact, one seed" || bad "nonl: $(cat "$W/nonl/etc/passwd")"
[ "$(head -n 1 "$W/nonl/etc/group")" = "root:x:0:" ] && [ "$(lines "$W/nonl/etc/group")" = 2 ] && ok "no-newline: group intact" || bad "nonl group: $(cat "$W/nonl/etc/group")"
# 6) uid 0 present as last unterminated line: found, nothing added
mk root0 'daemon:x:1:1::/:/bin/sh\nroot:x:0:0:root:/root:/bin/sh' 'root:x:0:'
run_seed root0 0 0 3
[ "$(cat "$W/root0/etc/passwd")" = "$(printf 'daemon:x:1:1::/:/bin/sh\nroot:x:0:0:root:/root:/bin/sh')" ] && ok "root0: unterminated match, unchanged" || bad "root0: $(cat "$W/root0/etc/passwd")"
# 7) lunet_file_has: our wrapper vs a binary without the marker
D="$W/files"; mkdir -p "$D"
printf '#!/bin/sh\n# cut-k dbus-launch wrapper\nexec x\n' > "$D/wrap"; head -c 4096 "$BB" > "$D/bin"
{ cat "$W/helpers.sh"; echo "lunet_file_has '$D/wrap' 'cut-k dbus-launch wrapper' && echo W1"; echo "lunet_file_has '$D/bin' 'cut-k dbus-launch wrapper' || echo B0"; echo "lunet_file_has '$D/missing' x || echo M0"; } > "$D/t.sh"
[ "$(PATH="$W/bin" /bin/bash "$D/t.sh" 2>/dev/null | tr '\n' ' ')" = "W1 B0 M0 " ] && ok "lunet_file_has: wrapper/binary/missing" || bad "lunet_file_has"
# 8) user args: same result as grep -v '^#' | tr , ' '
D="$W/args"; mkdir -p "$D"; printf -- '-a,b\n#-x\n -c ,-d\n\n-a\n#\n-e' > "$D/steam_args"
{ echo 'ARGS=()'; sed "s#\"\$USER_ARGS_FILE\"#$D/steam_args#g" "$W/userargs.sh"; echo 'printf "%s|" "${ARGS[@]}"'; } > "$D/t.sh"
got=$(PATH="$W/bin" /bin/bash "$D/t.sh" 2>&1)
[ "$got" = "-a|b|-c|-d|-e|" ] && ok "user args: $got" || bad "user args: got '$got'"
exit $fail