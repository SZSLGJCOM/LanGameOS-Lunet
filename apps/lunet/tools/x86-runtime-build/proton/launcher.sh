#!/bin/sh
# shellcheck shell=bash
# Steam compatibility tool for the Lunet glibc guest. Keep all Wine paths in
# the guest namespace so builtin links survive both VFS and Steam restarts.
set -eu
umask 077
fail() { echo "lunet-proton-mobile: $*" >&2; exit 1; }
case ${1:-} in
    run|waitforexitandrun|runinprefix|getcompatpath|getnativepath) ;;
    destroyprefix) exit 0 ;;
    *) exit 2 ;;
esac
steam=/opt/steam
tool=$steam/compatibilitytools.d/proton-lunet-mobile-arm64
[ "$0" -ef "$tool/lunet-proton" ] || fail "unexpected tool location"
[ -n "${WAYLAND_DISPLAY:-}" ] || fail "missing Wayland display"
data=${STEAM_COMPAT_DATA_PATH:-}
data=${data%/}
id=${data##*/}
case $id in ''|*[!0-9]*) fail "invalid compatdata id" ;; esac
case ${STEAM_COMPAT_APP_ID:-$id} in "$id"|0) ;; *) fail "Steam app id mismatch" ;; esac
real=${STEAM_COMPAT_CLIENT_INSTALL_PATH:-}
case $real in /*) ;; *) fail "missing Steam client" ;; esac
[ "$steam" -ef "$real" ] || fail "unexpected Steam directory"
expected=$steam/steamapps/compatdata/$id
if [ ! -d "$expected" ] || [ -L "$expected" ] || [ ! "$expected" -ef "$data" ]; then
    fail "expected Steam-managed per-game compatdata"
fi
for rel in pfx pfx/drive_c pfx/drive_c/windows pfx/drive_c/windows/system32 pfx/drive_c/windows/syswow64; do
    [ ! -L "$expected/$rel" ] || fail "unexpected prefix link"
done
export STEAM_COMPAT_DATA_PATH="$expected" STEAM_COMPAT_CLIENT_INSTALL_PATH="$steam"
files=$tool/files
for exe in bin-arm64/wine bin-arm64/wineserver python/bin/python3.12; do
    [ -x "$files/$exe" ] || fail "missing $exe"
done
for module in ntdll winewayland winebus winegstreamer winedmo; do
    [ -s "$files/lib/wine/aarch64-unix/$module.so" ] || fail "missing $module"
done
# steam.exe checks the presence of this variable, including a literal zero.
# Steam's D3D probes and standalone launches do not have a game session.
if [ "${SteamGameId:-0}" = 0 ]; then unset SteamGameId; fi
case "$1" in
    run|waitforexitandrun)
        if [ -n "${SteamGameId+x}" ]; then
            if [ -z "${HOME:-}" ] || [ ! -s "$HOME/.steam/sdkarm64/steamclient.so" ]; then
                fail "missing Steam ARM64 client (sdkarm64/steamclient.so)"
            fi
        fi
        ;;
esac
# Avoid two simultaneous wineservers on titles for which Steam probes D3D12.
# Only accept a line written in this session. Log rotation cancels the wait.
case "$id/$1" in
    3478050/run|3478050/waitforexitandrun|4148240/run|4148240/waitforexitandrun)
        base=${LUNET_STEAM_SHADER_BASE:-}
        case $base in
            ''|*[!0-9]*|????????????*) ;;
            *)
                log=$steam/logs/shader_log.txt
                waited=0
                while [ "$waited" -lt 15 ]; do
                    if [ -f "$log" ]; then
                        size=$(stat -c %s "$log" 2>/dev/null || echo 0)
                        [ "$size" -ge "$base" ] || break
                        case $(tail -c "+$((base + 1))" "$log" 2>/dev/null | tail -c 65536) in
                            *"base directory: /opt/steam/shader_cache_temp_dir_d3d12_64/fozpipelinesv"*) break ;;
                        esac
                    fi
                    sleep 1
                    waited=$((waited + 1))
                done
                echo "lunet-proton-mobile: D3D probe wait ${waited}s for $id" >&2
                ;;
        esac
        ;;
esac

# Keep the client's Xwayland, graphics driver and Python settings out of the
# game. Never add a runtime libc, GL or Vulkan provider to the guest.
unset DISPLAY MESA_VK_WSI_DEBUG WINEPREFIX WINEDLLOVERRIDES WINELOADER WINESERVER WINEDLLPATH
unset LUNET_STEAM_WINEPREFIX LUNET_STEAM_WINEDLLOVERRIDES LUNET_STEAM_SHADER_BASE
unset PYTHONPATH PYTHONUSERBASE GST_PLUGIN_PATH GST_PLUGIN_PATH_1_0
if [ -n "${LUNET_CLEAN_LD_LIBRARY_PATH:-}" ]; then
    export LD_LIBRARY_PATH="$LUNET_CLEAN_LD_LIBRARY_PATH"
else
    unset LD_LIBRARY_PATH
fi
if [ -n "${LUNET_CLEAN_HOST_EXPORT:-}" ]; then
    export LUNET_HOST_EXPORT="$LUNET_CLEAN_HOST_EXPORT"
else
    unset LUNET_HOST_EXPORT
fi
if [ -n "${HOST_LC_ALL:-}" ]; then export LC_ALL="$HOST_LC_ALL"; else unset LC_ALL; fi
export PROTON_USE_ARM64=1 PROTON_NO_ESYNC=1 PROTON_NO_FSYNC=1 PROTON_DISABLE_NVAPI=1
export PROTON_USE_XALIA=0
export GST_REGISTRY_FORK=no PYTHONHOME="$files/python"
# The helper uses the device path only for xattrs during XP-style cloud migration.
exec "$PYTHONHOME/bin/python3.12" -BsS "$tool/proton-prefix.py" \
    "${real%/}/steamapps/compatdata/$id" "$@"
