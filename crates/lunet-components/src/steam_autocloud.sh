# This tool is selected per title. Steam downloads Auto-Cloud files before
# waitforexitandrun. Keep Steam's directory authoritative for its exit scan.
_lunet_cloud_slots() (
    app=${STEAM_COMPAT_APP_ID:-${SteamAppId:-}}
    case "$app" in ''|0|*[!0-9]*) return 0 ;; esac
    [ "${WINEPREFIX:-}" = /opt/lunet/prefix ] || return 1
    steam=/opt/steam
    wine=$WINEPREFIX
    # Do not follow an imported prefix or a library symlink into another title.
    for part in steamapps compatdata "$app" pfx drive_c users steamuser AppData LocalLow; do
        steam=$steam/$part
        [ ! -L "$steam" ] || return 1
        [ -d "$steam" ] || return 0
    done

    # Only handle the verified LocalLow/<studio>/<game>/SaveData/<SteamID64>
    # layout. Neither the shared Wine user nor local graphics settings move.
    for studio in "$steam"/*; do
        [ -d "$studio" ] && [ ! -L "$studio" ] || continue
        for game in "$studio"/*; do
            [ -d "$game" ] && [ ! -L "$game" ] || continue
            [ -d "$game/SaveData" ] && [ ! -L "$game/SaveData" ] || continue
            for slot in "$game"/SaveData/*; do
                [ -d "$slot" ] && [ ! -L "$slot" ] || continue
                id=${slot##*/}
                case "$id" in *[!0-9]*) continue ;; esac
                [ "${#id}" = 17 ] || continue
                marker=$slot/steam_autocloud.vdf
                [ -f "$marker" ] && [ ! -L "$marker" ] || continue
                dest=$wine
                for part in drive_c users lunet AppData LocalLow "${studio##*/}" "${game##*/}" SaveData; do
                    dest=$dest/$part
                    [ ! -L "$dest" ] || return 1
                    if [ ! -d "$dest" ]; then
                        mkdir -- "$dest" || return 1
                    fi
                done
                # A local save (even an empty directory) or a different link
                # needs a user's decision. Never merge, rename or replace it.
                if [ -L "$dest/$id" ]; then
                    [ "$slot" -ef "$dest/$id" ] || return 1
                else
                    [ ! -e "$dest/$id" ] || return 1
                    ln -sT -- "$slot" "$dest/$id" || return 1
                fi
            done
        done
    done
    return 0
)
if [ "$verb" = waitforexitandrun ] && ! _lunet_cloud_slots; then
    echo "lunet-proton: Steam Cloud save path conflict or unavailable. Existing saves kept." >&2
    exit 1
fi
