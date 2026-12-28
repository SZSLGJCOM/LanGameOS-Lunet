#!/bin/sh
# Regenerates apps/lunet/app/src/main/assets/xkb from official xkeyboard-config 2.48 and checks it
# with xkbcli from libxkbcommon 1.13.2 (host build whose root is the subset itself).
# Host tools: curl, tar(xz), meson>=1.4, ninja, python3, cc, bison, sha256sum.
#   sh make-xkb-subset.sh <work dir> <repo>/apps/lunet/app/src/main/assets/xkb
set -eu
W=$1; DEST=$2
XKC=xkeyboard-config-2.48; XKC_SHA=b77041324f0109f77161ee43743fe04baa485866af8460d31e476ad3f7648fd5
XKB=xkbcommon-1.13.2; XKB_SHA=acc4d5f7c3cbba5f9f8d08d8bdbeede84ecede46792f47929aa9321873385528
mkdir -p "$W"; cd "$W"
[ -f $XKC.tar.xz ] || curl -fsSLO https://www.x.org/releases/individual/data/xkeyboard-config/$XKC.tar.xz
[ -f $XKB.tar.gz ] || curl -fsSL -o $XKB.tar.gz https://github.com/xkbcommon/libxkbcommon/archive/refs/tags/$XKB.tar.gz
echo "$XKC_SHA  $XKC.tar.xz" | sha256sum -c -
echo "$XKB_SHA  $XKB.tar.gz" | sha256sum -c -
tar xf $XKC.tar.xz; tar xzf $XKB.tar.gz
meson setup xkc-b $XKC --prefix="$W/xkc-inst" -Dxorg-rules-symlinks=false >/dev/null && ninja -C xkc-b install >/dev/null
FULL="$W/xkc-inst/share/xkeyboard-config-2"
SUB="$W/subset"; rm -rf "$SUB"; mkdir -p "$SUB"
meson setup xkb-b libxkbcommon-$XKB -Dxkb-config-root="$SUB" -Dxkb-config-extra-path="$SUB" \
  -Dxkb-config-versioned-extensions-path="$SUB.d" -Dxkb-config-unversioned-extensions-path="$SUB.d" \
  -Dx-locale-root="$SUB/locale" -Denable-x11=false -Denable-wayland=false -Denable-docs=false \
  -Denable-xkbregistry=false -Denable-bash-completion=false >/dev/null
ninja -C xkb-b xkbcli-compile-keymap >/dev/null
CK="$W/xkb-b/xkbcli-compile-keymap"
# Pull in exactly the files libxkbcommon asks for when compiling evdev/pc105/us.
i=0
while :; do
  f=$(env -i "$CK" --rules evdev --model pc105 --layout us 2>&1 >/dev/null | sed -n 's/.*Couldn.t find file "\([^"]*\)".*/\1/p' | head -1)
  [ -z "$f" ] && break
  mkdir -p "$SUB/$(dirname "$f")"; cp "$FULL/$f" "$SUB/$f"
  i=$((i+1)); [ $i -lt 200 ]
done
env -i "$CK" --rules evdev --model pc105 --layout us > subset.xkb
env -i XKB_CONFIG_ROOT="$FULL" XKB_CONFIG_EXTRA_PATH="$FULL" "$CK" --rules evdev --model pc105 --layout us > full.xkb
cmp subset.xkb full.xkb
rm -rf "$DEST"; mkdir -p "$DEST"; cp -r "$SUB"/. "$DEST"/
(cd "$DEST" && find . -type f | sed 's|^\./||' | LC_ALL=C sort | xargs sha256sum > "$W/MANIFEST.sha256" && mv "$W/MANIFEST.sha256" MANIFEST.sha256)
sha256sum "$DEST/MANIFEST.sha256" subset.xkb
