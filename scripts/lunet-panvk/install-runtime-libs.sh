#!/usr/bin/env bash
# Install the locked arm64 libraries and their notices into a guest ICD component.
set -euo pipefail
lock=${1:?usage: install-runtime-libs.sh <runtime-debs.lock> <lib-directory> [additional SONAMEs]}
dest=${2:?missing destination lib directory}
shift 2
mirror=${LUNET_DEB_MIRROR:-https://ports.ubuntu.com/ubuntu-ports}
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
mkdir -p "$dest" "$tmp/root"
while read -r pkg ver path sha; do
  file="$tmp/${path##*/}"
  if [[ -n ${LUNET_RUNTIME_DEB_DIR:-} ]]; then
    file="$LUNET_RUNTIME_DEB_DIR/${path##*/}"
  else
    curl --fail --silent --show-error --location --output "$file" "$mirror/$path"
  fi
  printf '%s  %s\n' "$sha" "$file" | sha256sum --check --quiet
  dpkg-deb -x "$file" "$tmp/root"
  install -m 644 "$tmp/root/usr/share/doc/$pkg/copyright" "$dest/$pkg.copyright"
done < "$lock"
for so in libdrm.so.2 libX11-xcb.so.1 libxcb-dri3.so.0 libxcb-present.so.0 libxcb-xfixes.so.0 \
          libxcb-sync.so.1 libxcb-randr.so.0 libxcb-shm.so.0 libxshmfence.so.1 libexpat.so.1 "$@"; do
  install -m 644 "$tmp/root/usr/lib/aarch64-linux-gnu/$so" "$dest/$so"
done
