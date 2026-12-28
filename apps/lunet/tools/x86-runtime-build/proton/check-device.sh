#!/system/bin/sh
# Invoked by check-device.py under run-as. Only the synthetic guest in this
# cache is writable through the guest namespace. The VFS is not a sandbox.
set -eu
umask 077
D=$PWD
A=$1
C=$2
R=$3
case "$C" in "$D/cache/lunet-proton."????????) ;; *) exit 64 ;; esac
[ -f "$C/.probe" ] && [ ! -L "$C" ] && [ -d "$C/root" ] || exit 65
H=$A/liblunet-native-exec.so
L=$R/usr/lib/ld-linux-aarch64.so.1
G=/opt/steam/compatibilitytools.d/proton-lunet-mobile-arm64
T=$C/root$G
F=$G/files
M=$F/lib/aarch64-linux-gnu
P=/opt/steam/steamapps/compatdata/0
[ -x "$H" ] && [ -r "$L" ] && [ -r "$A/liblunet-vfs.so" ] || exit 66
cd "$C/root/tmp"
binds="$R/usr=/usr;$R/usr/lib=/lib;$R/usr/bin=/bin;$C/root/dev/shm=/dev/shm;$A/liblunet-vfs.so=/usr/lib/liblunet-vfs.so"
if [ -d "$R/etc/fonts" ]; then binds="$binds;$R/etc/fonts=/etc/fonts"; fi
display=wayland-isolated-probe
debug=-all
log=0
game=0
guest() {
    g=$1
    h=$2
    shift 2
    /system/bin/env -i HOME=/root USER=root LANG=C.UTF-8 PATH=/usr/bin:/bin \
        TMPDIR="${probe_tmp:-/tmp}" XDG_RUNTIME_DIR=/run/lunet WAYLAND_DISPLAY="$display" \
        XDG_SESSION_TYPE=wayland XKB_CONFIG_ROOT=/usr/share/X11/xkb \
        GLIBC_TUNABLES=glibc.pthread.rseq=0:glibc.malloc.top_pad=16777216 \
        LUNET_VFS_ROOTFS="$C/root" LUNET_VFS_BINDS="$binds" LUNET_VFS_EXEC_HELPER="$H" \
        LUNET_VFS_LDSO="$L" LUNET_VFS_SELF_EXE="$g" LD_PRELOAD="$A/liblunet-vfs.so" \
        LD_LIBRARY_PATH="$C/root$M:$R/usr/lib:$R/usr/lib/pulseaudio" \
        PYTHONHOME="$F/python" WINELOADERNOEXEC=1 WINEDEBUG="$debug" PROTON_LOG="$log" \
        STEAM_COMPAT_DATA_PATH="$P" STEAM_COMPAT_CLIENT_INSTALL_PATH=/opt/steam \
        STEAM_COMPAT_APP_ID=0 STEAM_COMPAT_INSTALL_PATH=/work SteamAppId=0 SteamGameId="$game" \
        WINEPREFIX="$P/pfx" LUNET_ISOLATED_PROBE=1 \
        "$H" "$L" --library-path "$C/root$M:$R/usr/lib:$R/usr/lib/pulseaudio" --argv0 "$g" "$h" "$@"
}
launch() { guest /usr/bin/bash "$R/usr/bin/bash" "$G/lunet-proton" "$@"; }

echo "DEVICE $(getprop ro.product.model) API $(getprop ro.build.version.sdk) $(getconf PAGESIZE)"
guest "$F/python/bin/python3.12" "$T/files/python/bin/python3.12" -BsS -c \
    'import ctypes,os,sys,resource; print("python", sys.version.split()[0]); assert os.getcwd() == "/tmp"; assert not os.path.exists("/opt/steam/config/config.vdf")'
# dl_iterate_phdr reports the loader's physical path, even under VFS.
probe_tmp="$C/root/tmp" guest /work/check-media "$C/root/work/check-media" "$C/root$M/gstreamer-1.0"
guest "$F/bin-arm64/wineserver" "$T/files/bin-arm64/wineserver" --version
# Loading DXGI can open the display before the first window is created.
if [ -f "$C/root/work/wl_smoke" ]; then
    chmod 755 "$C/root/work/wl_smoke"
    display=wayland-lunet
    guest /work/wl_smoke "$C/root/work/wl_smoke" /run/lunet 45 \
        --dump-last-frame /work/probe.png > "$C/wl.log" 2>&1 &
    server=$!
    i=0
    until [ -S "$C/root/run/lunet/$display" ]; do
        i=$((i + 1))
        if [ "$i" -gt 50 ]; then cat "$C/wl.log"; exit 70; fi
        sleep 0.1
    done
fi
launch getcompatpath /work/arm64.exe
[ -s "$C/root$P/pfx/system.reg" ] && [ -f "$C/root$P/pfx/creation_sync_guard" ] || exit 67
for cpu in arm64 x64 x86; do
    launch runinprefix "Z:\\work\\$cpu.exe"
    token="$C/root$P/pfx/drive_c/lunet-probe-$cpu.ok"
    [ -f "$token" ] && [ "$(cat "$token")" = "LUNET_TEST_OK $cpu" ] || exit 68
    echo "PE $cpu OK"
done
guest "$F/bin-arm64/wineserver" "$T/files/bin-arm64/wineserver" -w
if [ -f "$C/root/work/wl_smoke" ]; then
    if [ "${4:-}" = bridge ]; then
        # Never launch the real client or mount its config, games or prefixes.
        sdk="$D/files/steam/linuxarm64/steamclient.so"
        [ -f "$sdk" ] && [ ! -L "$sdk" ] || exit 69
        mkdir -p "$C/root/opt/steam/linuxarm64" "$C/root/root/.steam"
        cp "$sdk" "$C/root/opt/steam/linuxarm64/steamclient.so"
        ln -s /opt/steam/linuxarm64 "$C/root/root/.steam/sdkarm64"
        valve="steamapps/common/Proton 11.0 (ARM64)"
        for file in version files/lib/wine/aarch64-unix/lsteamclient.so \
                    files/lib/wine/aarch64-windows/lsteamclient.dll files/lib/wine/i386-windows/lsteamclient.dll; do
            src="$D/files/steam/$valve/$file"
            dst="$C/root/opt/steam/$valve/$file"
            [ -f "$src" ] && [ ! -L "$src" ] || exit 69
            mkdir -p "${dst%/*}"
            cp "$src" "$dst"
        done
        debug=-all,+steamclient,+steam
        log=1
        game=1
        launch waitforexitandrun /work/window.exe
        grep -q 'Loaded host steamclient from' "$C/root/root/steam-$game.log" || exit 71
        echo "Offline steam.exe + steamclient.so OK"
    else
        launch runinprefix 'Z:\work\window.exe'
    fi
    [ "$(cat "$C/root$P/pfx/drive_c/lunet-probe-window.ok")" = "LUNET_TEST_OK window" ] || exit 72
    guest "$F/bin-arm64/wineserver" "$T/files/bin-arm64/wineserver" -w
    wait "$server" || { cat "$C/wl.log"; exit 73; }
    tail -3 "$C/wl.log"
    grep -q 'dump_errors=0' "$C/wl.log" || exit 74
fi
echo "LUNET_DEVICE_OK"
