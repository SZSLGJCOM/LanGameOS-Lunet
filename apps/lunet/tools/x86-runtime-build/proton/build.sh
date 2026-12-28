#!/usr/bin/env bash
# Sourced by ../build.sh. The legacy Steam overlay keeps its own entry point.
PROTON_RECIPE="$RECIPE/proton"
PROTON_ROOT="$WORK/proton"
PROTON_SDK="$PROTON_ROOT/sysroot"
PROTON_TARGET=aarch64-linux-gnu
PROTON_TOOL=proton-lunet-mobile-arm64
WINE_TOOL=lunet-wine-mobile-arm64
MOBILE_ROOT=${MOBILE_ROOT:-$WORK/mobile}
export LC_ALL=C TZ=UTC
umask 022

proton_wine_patches=(
  wine11-lunet-image-read.patch proton-11-lunet-evdev.patch
  proton-11-lunet-wayland-client.patch lunet-idle-yield.patch lunet-winebus-idle.patch
  lunet-media-format.patch lunet-xinput.patch lunet-proton-xinput-lock.patch
  lunet-image-share.patch
)

# Refuse a package assembled after the inputs or the staged binaries changed.
# The independent mobile translator/graphics build checks its own manifest.
media_inputs() (
  cd "$RECIPE"
  sha256sum sources.lock debs.lock proton/{sources.lock,debs.lock,media.sh}
)

wine_inputs() (
  media_inputs
  cd "$RECIPE"
  sha256sum proton/wine.sh patches/linux-uapi-ntsync.h
  cd patches
  sha256sum "${proton_wine_patches[@]}"
)

tree_digest() (
  cd "$1"
  find . -type f -print0 | sort -z | xargs -0 -r sha256sum | sha256sum
)

check_media() {
  local root="$PROTON_ROOT/media"
  cmp -s "$root/inputs" <(media_inputs) && cmp -s "$root/digest" <(tree_digest "$PROTON_SDK/usr") ||
    die "media build changed or missing, rerun proton-media"
}

proton_sources() {
  local hash name url arch package version
  while read -r hash name url; do
    [[ -z $hash || $hash == \#* ]] && continue
    fetch_file "$hash" "$name" "$url"
  done < "$PROTON_RECIPE/sources.lock"
  while read -r arch package version hash url; do
    [[ -z $arch || $arch == \#* ]] && continue
    fetch_file "$hash" "debs/${url##*/}" "$url"
  done < "$PROTON_RECIPE/debs.lock"
}

# Only unpack names from the reviewed lockfile. Extracting an arbitrary archive
# from a shared download directory could silently mix two upstream revisions.
unpack_proton_source() {
  local key=$1 dest=$2 hash name
  read -r hash name < <(awk -v p="$key-" 'index($2,p)==1 {print $1,$2}' "$PROTON_RECIPE/sources.lock")
  [[ -n "$name" && ! -e "$dest" ]] || die "invalid source or occupied path: $dest"
  printf '%s  %s\n' "$hash" "$DL/$name" | sha256sum -c --quiet -
  mkdir -p "$dest"
  tar -C "$dest" --strip-components=1 --no-same-owner -xf "$DL/$name"
}

proton_sdk() (
  # Do not add media or X11 dependencies to the legacy overlay's sysroot.
  fetch_sdk
  proton_sources
  if [[ ! -x "$TOOLS/llvm-mingw/bin/clang" ]]; then step_tools; fi
  local SYSROOT="$PROTON_SDK"
  step_sysroot
  extract_debs arm64 "$SYSROOT" "$PROTON_RECIPE/debs.lock"
  cat > "$PROTON_ROOT/pkg-config" <<WRAP
#!/bin/sh
export LD_LIBRARY_PATH="$TOOLS/host/usr/lib/x86_64-linux-gnu"
export PKG_CONFIG_SYSROOT_DIR="$SYSROOT"
export PKG_CONFIG_LIBDIR="$SYSROOT/usr/lib/$PROTON_TARGET/pkgconfig:$SYSROOT/usr/share/pkgconfig"
unset PKG_CONFIG_PATH
exec "$TOOLS/host/usr/bin/pkgconf" "\$@"
WRAP
  chmod 755 "$PROTON_ROOT/pkg-config"
  "$PROTON_ROOT/pkg-config" --modversion glib-2.0 x11 libpulse
  log "Proton SDK: $SYSROOT"
)

run_proton() {
  [[ $(uname -sm) == "Linux x86_64" ]] || die "build the ARM64 tool on x86_64 Linux"
  [[ $WORK == /* && $WORK != / && $WORK != *[!a-zA-Z0-9_./-]* ]] || die "WORK needs a simple absolute build path"
  [[ $DL == /* && $JOBS =~ ^[1-9][0-9]*$ ]] || die "invalid DL_DIR or JOBS"
  mkdir -p "$PROTON_ROOT" "$DL/debs" "$WORK/out"
  exec 9>"$PROTON_ROOT/build.lock"
  flock -n 9 || die "another build is using $PROTON_ROOT"
  case "$1" in
    proton-fetch) fetch_sdk; proton_sources ;;
    proton-sdk) proton_sdk ;;
    proton-media) source "$PROTON_RECIPE/media.sh"; build_proton_media ;;
    proton-wine) source "$PROTON_RECIPE/wine.sh"; build_proton_wine ;;
    proton-package) source "$PROTON_RECIPE/package.sh"; package_proton ;;
    proton-verify)
      python3 -B "$PROTON_RECIPE/verify.py" "$WORK/out/$PROTON_TOOL.tar.zst" "$WORK/out/$PROTON_TOOL.lock"
      python3 -B "$PROTON_RECIPE/verify.py" --wine "$WORK/out/$WINE_TOOL.tar.zst" "$WORK/out/$WINE_TOOL.lock" ;;
    proton-full)
      proton_sdk
      source "$PROTON_RECIPE/media.sh"
      build_proton_media
      source "$PROTON_RECIPE/wine.sh"
      build_proton_wine
      if [[ -z ${MOBILE_PREBUILT:-} ]]; then
        [[ $MOBILE_ROOT == "$WORK/mobile" ]] || die "set MOBILE_PREBUILT=1 for external components"
        step_sysroot
        bash "$RECIPE/mobile/build.sh" all
      fi
      source "$PROTON_RECIPE/package.sh"
      package_proton ;;
    *) die "unknown Proton target: $1" ;;
  esac
}
