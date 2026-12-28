#!/bin/sh
# Lunet's optional Steam compatibility tool. Only run it inside the Lunet guest.
# Steam owns the Proton payload, client, game and per-app compatdata.
set -eu
umask 077
die() { echo "lunet-proton-arm64: $*" >&2; exit 1; }
case ${1:-} in
    run|waitforexitandrun|runinprefix|getcompatpath|getnativepath) ;;
    destroyprefix) exit 0 ;;
    *) exit 2 ;;
esac

tool=$(CDPATH='' cd -P -- "$(dirname -- "$0")" && pwd)
steam=/opt/steam
common="$steam/steamapps/common"
valve="$common/Proton 11.0 (ARM64)"
runtime="$common/SteamLinuxRuntime_4-arm64"
[ -n "${WAYLAND_DISPLAY:-}" ] || die "Wayland display missing"
[ -r "$valve/version" ] || die "install Proton 11.0 (ARM64) in Steam first"
read -r build release < "$valve/version" || [ -n "${release:-}" ] || die "unreadable Proton version"
[ "$build $release" = "1795447101 proton-11.0-3-arm64" ] || die "unsupported Proton build, rebuild the matching Wine tool"
[ -s "$valve/files/lib/wine/aarch64-unix/lsteamclient.so" ] &&
    [ -s "$valve/files/share/default_pfx_arm64/drive_c/windows/system32/steam.exe" ] ||
    die "incomplete Proton installation"
[ -x "$tool/files/bin-arm64/wine" ] && [ -x "$tool/files/bin-arm64/wineserver" ] &&
    [ -s "$tool/files/lib/wine/aarch64-unix/winebus.so" ] &&
    [ -s "$tool/files/lib/wine/aarch64-unix/winewayland.so" ] &&
    [ -s "$tool/wayland/aarch64-windows/winewayland.drv" ] || die "incomplete Lunet tool"
rt=
for tree in "$runtime"/steamrt4_platform_*/files; do
    [ -x "$tree/bin/python3.13" ] || continue
    [ -z "$rt" ] || die "ambiguous Steam Runtime, finish the Steam update"
    rt=$tree
done
[ -n "$rt" ] || die "install Steam Linux Runtime 4.0 (ARM64) in Steam first"

# Keep Wine on the guest path. Android cannot resolve the absolute /opt/steam
# DLL links if Wine opens the prefix via the device's /data path.
[ -n "${STEAM_COMPAT_DATA_PATH:-}" ] && [ -n "${STEAM_COMPAT_CLIENT_INSTALL_PATH:-}" ] ||
    die "missing Steam paths"
data=${STEAM_COMPAT_DATA_PATH%/}
id=${data##*/}
case $id in ''|*[!0-9]*) die "invalid Steam compatdata id" ;; esac
case ${STEAM_COMPAT_APP_ID:-$id} in "$id"|0) ;; *) die "Steam app id mismatch" ;; esac
real=${STEAM_COMPAT_CLIENT_INSTALL_PATH%/}
case $real in /*) ;; *) die "invalid Steam location" ;; esac
[ "$steam" -ef "$real" ] || die "unexpected Steam directory"
expected="$steam/steamapps/compatdata/$id"
[ -d "$expected" ] && [ ! -L "$expected" ] && [ "$data" -ef "$expected" ] ||
    die "expected Steam-managed per-game compatdata"
export STEAM_COMPAT_DATA_PATH="$expected"
export STEAM_COMPAT_CLIENT_INSTALL_PATH="$steam"

# Steam starts Wine in compatdata/0 for its own D3D probes. Starting the
# game's second wineserver in parallel can exceed Android's process budget.
# Never delay the probe itself or count log lines from an earlier session.
case "$id" in
    3478050|4148240)
        base=${LUNET_STEAM_SHADER_BASE:-}
        case "$base" in
            ''|*[!0-9]*) ;;
            *)
                log="$steam/logs/shader_log.txt"
                waited=0
                while [ "$waited" -lt 15 ]; do
                    if [ -f "$log" ]; then
                        # The minimal guest has coreutils but no grep.
                        case $(tail -c "+$((base + 1))" "$log" 2>/dev/null) in
                            *"base directory: /opt/steam/shader_cache_temp_dir_d3d12_64/fozpipelinesv"*) break ;;
                        esac
                    fi
                    sleep 1
                    waited=$((waited + 1))
                done
                echo "lunet-proton-arm64: D3D probe wait ${waited}s for $id" >&2
                ;;
        esac
        ;;
esac
unset LUNET_STEAM_SHADER_BASE

# Keep the official payload in place. No link may replace an existing file.
link_once() {
    if [ -L "$2" ]; then
        [ "$(readlink "$2")" = "$1" ] || die "foreign link at $2"
    else
        ln -sT "$1" "$2" 2>/dev/null ||
            { [ "$(readlink "$2")" = "$1" ] || die "cannot add $2"; }
    fi
}
if [ ! -L "$tool/proton" ]; then
    for f in "$valve/filelock.py" "$valve/version" "$valve/files/share" \
             "$valve"/files/lib/* "$valve"/files/lib/wine/* "$valve"/files/lib/wine/aarch64-unix/*.so; do
        rel=${f#"$valve"/}
        case "$rel" in files/lib/wine|files/lib/wine/aarch64-unix|*/ntdll.so|*/winewayland.so|*/winebus.so) continue ;; esac
        link_once "$f" "$tool/$rel"
    done
fi
link_once "$valve/proton" "$tool/proton"

# The Steam build includes X11 only. Expose the matching Wayland driver
# to explorer from its first start, including when Steam runs install scripts.
mkdir -p "$tool/wayland/aarch64-unix"
link_once ../../files/lib/wine/aarch64-unix/winewayland.so "$tool/wayland/aarch64-unix/winewayland.so"
sys="$STEAM_COMPAT_DATA_PATH"
for part in pfx drive_c windows system32; do
    sys="$sys/$part"
    [ ! -L "$sys" ] || die "unexpected prefix link"
    mkdir -p "$sys"
done
link_once "$tool/wayland/aarch64-windows/winewayland.drv" "$sys/winewayland.drv"

# Steam keeps its Xwayland display. Only this tool uses Lunet's Wayland compositor.
unset DISPLAY MESA_VK_WSI_DEBUG WINEPREFIX WINEDLLOVERRIDES WINELOADER WINESERVER PYTHONPATH
unset LUNET_STEAM_WINEPREFIX LUNET_STEAM_WINEDLLOVERRIDES
if [ -n "${LUNET_CLEAN_LD_LIBRARY_PATH:-}" ]; then
    export LD_LIBRARY_PATH="$LUNET_CLEAN_LD_LIBRARY_PATH"
else
    unset LD_LIBRARY_PATH
fi
# Steam's libavcodec and Proton's GStreamer plugins need these SONAMEs.
# The runtime ships versioned files. Keep its libc, Vulkan and GL out of the guest.
platform=${rt%/files}
media="$tool/media-${platform##*/}"
mkdir -p "$media"
for soname in libvdpau.so.1 libva.so.2 libva-drm.so.2 libva-x11.so.2 libnettle.so.8 \
              libtheoradec.so.1 libtheoraenc.so.1 libvpx.so.9; do
    for lib in "$rt/lib/aarch64-linux-gnu/$soname".*; do
        [ -f "$lib" ] || continue
        # The ELF loader can open the library outside guest path translation.
        link_once "../../../${lib#"$steam"/}" "$media/$soname"
    done
done
export LD_LIBRARY_PATH="${LD_LIBRARY_PATH:+$LD_LIBRARY_PATH:}$media"
export GST_REGISTRY_FORK=no

if [ -n "${LUNET_CLEAN_HOST_EXPORT:-}" ]; then
    export LUNET_HOST_EXPORT="$LUNET_CLEAN_HOST_EXPORT"
else
    unset LUNET_HOST_EXPORT
fi
if [ -n "${HOST_LC_ALL:-}" ]; then export LC_ALL="$HOST_LC_ALL"; else unset LC_ALL; fi
export WINEDLLPATH="$tool/wayland" PROTON_USE_ARM64=1 PROTON_NO_ESYNC=1 PROTON_NO_FSYNC=1
export PYTHONHOME="$rt" PATH="$PATH:$rt/bin"

# Steam Cloud can populate an XP-style directory before the first launch.
# Proton migrates it with copystat, including xattrs that the guest cannot remap.
user="$expected/pfx/drive_c/users/steamuser"
for old in "Local Settings/Application Data" "Application Data" "My Documents"; do
    if [ -d "$user/$old" ] && [ ! -L "$user/$old" ]; then
        exec "$rt/bin/python3.13" -Bs "$tool/proton-prefix.py" "$real/steamapps/compatdata/$id" "$@"
    fi
done
exec "$rt/bin/python3.13" -Bs "$tool/proton" "$@"
