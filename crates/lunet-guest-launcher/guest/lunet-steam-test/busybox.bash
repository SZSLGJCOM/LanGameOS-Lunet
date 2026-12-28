# A private PATH exercises Steam startup with only the requested BusyBox applets.
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd) || exit 1
SRC="$here/../lunet-steam"
BB=$(command -v busybox) || { echo "busybox required" >&2; exit 2; }

setup_busybox() {
  local parent=${1:-${TMPDIR:-/tmp}} applet
  shift
  # Keep caller paths out of the sed replacements used by the launcher fixtures.
  mkdir -p -- "$parent" && cd -- "$parent" || exit 1
  W=$(mktemp -d ./lunet-steam.XXXXXXXX) || exit 1
  trap 'rm -rf -- "$W"' EXIT
  mkdir "$W/bin" || exit 1
  for applet in "$@"; do
    ln -s "$BB" "$W/bin/$applet" || exit 1
  done
  if [[ -e "$W/bin/grep" ]]; then echo "grep leaked into PATH" >&2; exit 2; fi
}
