#!/usr/bin/env bash
# Build a local ARM64 desktop component on Ubuntu. Requires ubuntu-keyring, APT,
# dpkg-deb, glib-compile-schemas, update-mime-database and zstd.
# Also install gcc-aarch64-linux-gnu and libc6-dev-arm64-cross on the builder.
set -euo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd)
out=${1:?Usage: build-desktop.sh NEW_OUTPUT_DIRECTORY}
mkdir "$out"
OUT=$(realpath "$out")
WORK=$(mktemp -d)
trap 'rm -rf -- "$WORK"' EXIT
cd "$WORK"
mkdir -p lists/partial archives/partial empty
touch status
cat > sources.list <<'LIST'
deb [arch=arm64 signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://ports.ubuntu.com/ubuntu-ports noble main universe
deb [arch=arm64 signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://ports.ubuntu.com/ubuntu-ports noble-updates main universe
deb [arch=arm64 signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://ports.ubuntu.com/ubuntu-ports noble-security main universe
LIST
cat > apt.conf <<EOF
Dir::Etc::sourcelist "$WORK/sources.list";
Dir::Etc::sourceparts "$WORK/empty";
Dir::Etc::parts "$WORK/empty";
Dir::Etc::main "-";
Dir::State "$WORK";
Dir::State::status "$WORK/status";
Dir::Cache "$WORK";
APT::Architecture "arm64";
APT::Architectures { "arm64"; };
Acquire::Languages "none";
Acquire::Retries "2";
APT::Install-Recommends "false";
EOF
export APT_CONFIG=$WORK/apt.conf
apt-get -o APT::Update::Error-Mode=any update
apt-get -o Acquire::ForceHash=sha256 --yes --download-only install \
    libgtk-3-0t64 libnss3 libxss1 libsecret-1-0 libgbm1 libasound2t64 libnotify4 libatspi2.0-0t64 libxtst6 libgl1 libdrm2 xdg-utils libuuid1 libnspr4 libxshmfence1 libappindicator3-1 libatomic1 \
    bash coreutils libc-bin sed findutils grep tar apt nano ca-certificates iproute2 dbus-x11 \
    plasma-desktop plasma-workspace-wayland kwin-wayland kwin-x11 xwayland konsole dolphin libgl1-mesa-dri libegl-mesa0 qtwayland5 \
    fonts-dejavu-core fonts-noto-cjk hicolor-icon-theme breeze-icon-theme breeze plasma-integration kded5 \
    x11-utils x11-xserver-utils xkb-data x11-xkb-utils xauth xdg-user-dirs procps shared-mime-info desktop-file-utils
mkdir -p root/usr/{bin,sbin,lib}
dpkg-deb -x archives/base-files_*.deb root
for f in archives/*.deb; do
    [[ "$f" == archives/base-files_* ]] || dpkg-deb -x "$f" root
done
cd root
for d in bin sbin lib; do
    if [[ ! -L "$d" ]]; then
        cp -a --no-clobber "$d/." "usr/$d/"
        mv "$d" "$WORK/unmerged-$d"
        ln -s "usr/$d" "$d"
    fi
done
ln -sfn bash usr/bin/sh
mkdir -p home/lunet root/.config etc/xdg run/lunet usr/lib/lunet usr/local/bin tmp/.X11-unix etc/ssl/certs var/lib/dbus var/lib/dpkg/updates
cp usr/share/base-passwd/passwd.master etc/passwd
cp usr/share/base-passwd/group.master etc/group
printf '127.0.0.1 localhost lunet\n::1 localhost\n' > etc/hosts
printf 'lunet\n' > etc/hostname
printf 'passwd: files\ngroup: files\nhosts: files dns\n' > etc/nsswitch.conf
printf 'deb https://ports.ubuntu.com/ubuntu-ports noble main universe\n' > etc/apt/sources.list
cat usr/share/ca-certificates/mozilla/*.crt > etc/ssl/certs/ca-certificates.crt
glib-compile-schemas usr/share/glib-2.0/schemas
update-mime-database usr/share/mime
ln -snf /etc/machine-id var/lib/dbus/machine-id
printf 'XDG_DESKTOP_DIR="$HOME/Desktop"\nXDG_DOWNLOAD_DIR="$HOME/Downloads"\n' > etc/xdg/user-dirs.defaults.lunet
cd ..
# The Android guest has no display manager. Do not wait for its splash.
rm -f root/usr/share/dbus-1/services/org.kde.KSplash.service
ln -sf which.debianutils root/usr/bin/which
aarch64-linux-gnu-gcc -Wall -Werror -O2 -fPIC -shared -o root/usr/lib/lunet/desktop-qt.so \
    "$repo/crates/lunet-guest-launcher/guest/desktop-qt.c" -ldl
install -m755 "$repo/crates/lunet-guest-launcher/guest/lunet-plasma" root/usr/local/bin/
bash -n root/usr/local/bin/lunet-plasma
if [[ ! -e root/usr/bin/x-terminal-emulator ]]; then ln -s konsole root/usr/bin/x-terminal-emulator; fi
if [[ ! -e root/usr/bin/x-window-manager ]]; then ln -s kwin_x11 root/usr/bin/x-window-manager; fi
test -e root/usr/lib/os-release && test -e root/usr/lib/ld-linux-aarch64.so.1
find root -type f -printf '%s\n' | python3 -c 'import sys; print(sum(map(int,sys.stdin)))' > "$OUT/installed-bytes"
tar -C root --sort=name --format=gnu --owner=0 --group=0 --numeric-owner --mtime=@0 -cf - . | zstd -T3 -4 -q -o "$OUT/desktop.tar.zst"
cd "$OUT"
sha256sum desktop.tar.zst | tee desktop.sha256
cat installed-bytes
