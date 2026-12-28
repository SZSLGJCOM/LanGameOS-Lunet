#!/usr/bin/env bash
# Smoke-test a trusted, locally built archive. Run on Linux as root with a
# private mount namespace. Never point this at an unverified download.
set -euo pipefail
archive=$(realpath "${1:?usage: verify-debian.sh ARCHIVE.tar.zst PROFILE}")
profile=${2:?expected base or steam}
[[ $profile == base || $profile == steam ]]
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
tar --zstd -xf "$archive" -C "$work"
[[ ! -s "$work/etc/machine-id" && ! -s "$work/etc/resolv.conf" ]]
for directory in home/lunet opt/steam root; do
    [[ -z $(ls -A "$work/$directory") ]]
done
[[ -z $(find "$work" -type f -perm /6000 -print -quit) ]]
cp "$(command -v qemu-aarch64-static)" "$work/.probe-qemu"
# The outer trap removes the temporary tree only after all mounts are gone.
unshare --mount --propagation private --fork bash -s -- "$work" "$profile" <<'PROBE'
set -euo pipefail
cd "$1"
for file in null zero random urandom; do
    touch "dev/$file"
    mount --bind "/dev/$file" "dev/$file"
done
guest=(env -i PATH=/usr/bin:/bin HOME=/home/lunet LANG=C.UTF-8 TZ=UTC
       "$(command -v chroot)" "$PWD" /.probe-qemu)
run() { timeout 45s "${guest[@]}" "$@"; }
run /usr/bin/bash --noprofile --norc -ec 'enable -f /usr/lib/bash/sleep sleep; sleep 0.001; echo "bash $HOSTTYPE"'
run /usr/bin/Xwayland -version
run /usr/bin/xkbcomp -version
# Vulkan Tools 1.4 returns 1 after printing usage for both commands.
help=$(run /usr/bin/vulkaninfo --help 2>&1 || [[ $? == 1 ]])
[[ $help == *"vulkaninfo --summary"* ]]
help=$(run /usr/bin/vkcube --help 2>&1 || [[ $? == 1 ]])
[[ $help == *wayland* ]]
run /usr/bin/dbus-uuidgen >etc/machine-id
"${guest[@]}" /usr/bin/dbus-daemon --session --address=unix:path=/tmp/lunet-bus --nofork &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" || true' EXIT
for _ in {1..100}; do
    [[ ! -S tmp/lunet-bus ]] || break
    sleep .05
done
response=$(run /usr/bin/dbus-send --bus=unix:path=/tmp/lunet-bus --type=method_call --print-reply \
    --dest=org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus.ListNames)
[[ $response == *org.freedesktop.DBus* ]]
echo 'D-Bus ListNames passed'
run /usr/bin/fc-match sans
if [[ $2 == steam ]]; then
    font=$(run /usr/bin/fc-match :lang=zh-cn)
    [[ $font == *CJK* ]]
    echo "$font"
fi
run /usr/bin/python3 -I -B - "$2" <<'PY'
import ctypes
import locale
import os
import socket
import ssl
import sys

libraries = """
libEGL.so.1 libX11.so.6 libXext.so.6 libasound.so.2 libbz2.so.1.0 libcairo.so.2
libc.so.6 libdrm.so.2 libexpat.so.1 libffi.so.8 libgcc_s.so.1 libglib-2.0.so.0
libgmodule-2.0.so.0 libgobject-2.0.so.0 liblzma.so.5 libmpg123.so.0 libm.so.6
libogg.so.0 libopus.so.0 libpulse.so.0 libresolv.so.2 libstdc++.so.6 libudev.so.1
libvorbisenc.so.2 libvorbis.so.0 libwayland-client.so.0 libwayland-cursor.so.0
libwayland-egl.so.1 libxkbcommon.so.0 libxkbregistry.so.0 libz.so.1 libvulkan.so.1
libfreetype.so.6 libfontconfig.so.1 libcurl.so.4 libnss3.so libGL.so.1 libgbm.so.1
libXrandr.so.2 libxkbcommon-x11.so.0 libdbus-1.so.3 libX11-xcb.so.1
""".split()
if sys.argv[1] == "steam":
    libraries.extend("""
libatk-bridge-2.0.so.0 libatk-1.0.so.0 libatspi.so.0 libnm.so.0 libcups.so.2
libgtk-x11-2.0.so.0 libgdk-x11-2.0.so.0 libibus-1.0.so.5 libgtk-3.so.0 libgdk-3.so.0
libpango-1.0.so.0 libpangocairo-1.0.so.0 libnspr4.so libnssutil3.so libsmime3.so
libavcodec.so.61 libavutil.so.59 libopenal.so.1 libva.so.2 libvdpau.so.1
libasyncns.so.0 libsndfile.so.1 libICE.so.6 libSM.so.6 libXi.so.6 libXinerama.so.1
libXcomposite.so.1 libXdamage.so.1 libXfixes.so.3 libXss.so.1 libXtst.so.6
libpipewire-0.3.so.0 libcurl-gnutls.so.4 libsecret-1.so.0 libnotify.so.4
""".split())
for lib in libraries:
    ctypes.CDLL(lib)
for lang in ("en_US.UTF-8", "zh_CN.UTF-8"):
    locale.setlocale(locale.LC_ALL, lang)
cas = ssl.create_default_context().cert_store_stats()["x509_ca"]
assert cas > 0 and socket.gethostbyname("localhost") == "127.0.0.1"
print(sys.argv[1], "Python", sys.version.split()[0], os.confstr("CS_GNU_LIBC_VERSION"), ssl.OPENSSL_VERSION)
print(f"PASS: {len(libraries)} shared libraries, {cas} trusted roots, en_US and zh_CN")
PY
PROBE
