#!/usr/bin/env bash
# Build ARM64 guest runtimes for direct Wine launches or Steam. See README.md.
#
# Usage: WORK=/abs/dir bash build.sh TARGET
#   Wine: fetch tools dxvk sysroot wine wine-ntsync tri package package-components all
#   Media: wine-media wine-media-check wine-media-package
#   Steam: proton-full proton-fetch proton-sdk proton-media proton-wine proton-package proton-verify
#   Steam with an installed Valve tool: proton-arm64
#   DL_DIR   download cache (default $WORK/dl); SHA-256 pins or Git object IDs.
#   JOBS     parallel jobs (default 8).
#   TRI_SRC  d3d11tri.c test source (optional; tri step is skipped when unset).
set -euo pipefail

RECIPE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
: "${WORK:?set WORK to an absolute build directory}"
DL="${DL_DIR:-$WORK/dl}"
JOBS="${JOBS:-8}"
TOOLS="$WORK/tools"
SYSROOT="$WORK/sysroot-arm64"
STAGE="$WORK/stage"
WINE_PREFIX=/opt/lunet-wine11
export SOURCE_DATE_EPOCH=1793577600 # 2026-11-02 00:00 UTC, fixed for reproducible archives
export LC_ALL=C TZ=UTC
export PATH="$TOOLS/llvm-mingw/bin:$TOOLS/venv/bin:$TOOLS/glslang/bin:$TOOLS/host/usr/bin:$PATH"
export M4="$TOOLS/host/usr/bin/m4" BISON_PKGDATADIR="$TOOLS/host/usr/share/bison"

log() { printf '[%s] %s\n' "$(date +%H:%M:%S)" "$*" >&2; }
die() { log "ERROR: $*"; exit 1; }

fetch_file() ( # sha256 name url
  local sum=$1 name=$2 url=$3 part
  if [[ ! -f "$DL/$name" ]]; then
    log "download $name"
    part=$(mktemp "$DL/$name.XXXXXXXX")
    trap 'rm -f -- "$part"' EXIT
    if ! curl --proto '=https' --proto-redir '=https' -fsSL --retry 3 -o "$part" "$url"; then
      # The ports mirror removes superseded updates. Keep the original hash.
      [[ $url == https://ports.ubuntu.com/ubuntu-ports/* ]] || die "download failed: $name"
      curl --proto '=https' --proto-redir '=https' -fsSL --retry 3 -o "$part" \
        "https://snapshot.ubuntu.com/ubuntu/20261125T120000Z/${url#*ubuntu-ports/}"
    fi
    echo "$sum  $part" | sha256sum -c --quiet - || die "sha256 mismatch: $name"
    ln "$part" "$DL/$name" || [[ -f "$DL/$name" ]] || die "cannot cache $name"
  fi
  echo "$sum  $DL/$name" | sha256sum -c --quiet - || die "sha256 mismatch: $name"
)

fetch_sdk() {
  mkdir -p "$DL/debs"
  while read -r sum name url; do
    [[ -z "$sum" || "$sum" == \#* ]] && continue
    fetch_file "$sum" "$name" "$url"
  done < "$RECIPE/sources.lock"
  while read -r arch pkg ver sum url; do
    [[ -z "$arch" || "$arch" == \#* ]] && continue
    fetch_file "$sum" "debs/$(basename "$url")" "$url"
  done < "$RECIPE/debs.lock"
}

step_fetch() {
  fetch_sdk
  local repo="$DL/dxvk.git" url
  url=$(awk '$1=="." {print $3}' "$RECIPE/dxvk.pins")
  [[ -d "$repo/.git" ]] || git clone -q --no-checkout "$url" "$repo"
  git -C "$repo" checkout -q "$(awk '$1=="." {print $2}' "$RECIPE/dxvk.pins")"
  git -C "$repo" submodule -q update --init --recursive
  while read -r path commit _; do
    [[ -z "$path" || "$path" == \#* ]] && continue
    [[ "$(git -C "$repo/$path" rev-parse HEAD)" == "$commit" ]] || die "dxvk pin mismatch: $path"
  done < "$RECIPE/dxvk.pins"
  log "fetch ok"
}

extract_debs() { # arch destdir
  mkdir -p "$2"
  while read -r arch pkg ver sum url; do
    [[ "$arch" == "$1" ]] || continue
    dpkg-deb -x "$DL/debs/$(basename "$url")" "$2"
  done < "${3:-$RECIPE/debs.lock}"
}

step_tools() {
  mkdir -p "$TOOLS/llvm-mingw" "$TOOLS/glslang"
  tar -C "$TOOLS/llvm-mingw" --strip-components=1 -xf "$DL/llvm-mingw-20261020-ucrt-ubuntu-22.04-x86_64.tar.xz"
  tar -C "$TOOLS/glslang" -xf "$DL/glslang-16.6.0-linux-x86_64-release.tar.gz"
  [[ -x "$TOOLS/glslang/bin/glslangValidator" ]] || die "glslang layout changed"
  python3 -m venv "$TOOLS/venv"
  "$TOOLS/venv/bin/pip" install -q --no-index "$DL"/meson-1.12.1-*.whl "$DL"/ninja-1.13.2-*.whl
  extract_debs amd64 "$TOOLS/host"
  mkdir -p "$TOOLS/bin"
  cat > "$TOOLS/bin/aarch64-linux-gnu-pkg-config" <<WRAP
#!/bin/sh
# pkgconf from the extracted Debian packages, resolving only the arm64 sysroot.
export LD_LIBRARY_PATH="$TOOLS/host/usr/lib/x86_64-linux-gnu"
export PKG_CONFIG_SYSROOT_DIR="$SYSROOT"
export PKG_CONFIG_LIBDIR="$SYSROOT/usr/lib/aarch64-linux-gnu/pkgconfig:$SYSROOT/usr/share/pkgconfig"
exec "$TOOLS/host/usr/bin/pkgconf" "\$@"
WRAP
  chmod +x "$TOOLS/bin/aarch64-linux-gnu-pkg-config"
  log "tools ok: $(clang --version | head -1); meson $(meson --version)"
}

step_dxvk() {
  local src="$WORK/src/dxvk-3.1.1" sm3="$RECIPE/patches/dxvk-sm3.patch" hash version t
  if [[ ! -d "$src" ]]; then
    mkdir -p "$src"
    tar -C "$DL/dxvk.git" --exclude=.git -cf - . | tar -C "$src" -xf -
  fi
  # Reuse existing work directories without patching the download cache.
  if ! patch --force --reverse --dry-run --fuzz=0 -d "$src" -p1 < "$sm3" >/dev/null; then
    patch --batch --forward --dry-run --fuzz=0 -d "$src" -p1 < "$sm3" >/dev/null ||
      die "DXVK source conflicts with $sm3: $src"
    patch --batch --forward --fuzz=0 -d "$src" -p1 < "$sm3"
  fi
  # DXVK keys its shader cache on the version string, not the linker build ID.
  hash=$(sha256sum < "$sm3")
  version="v3.1.1-lunet-${hash:0:12}"
  if grep -qF '@VCS_TAG@' "$src/version.h.in"; then
    sed -i "s/@VCS_TAG@/$version/" "$src/version.h.in"
  elif ! grep -qF "\"$version\"" "$src/version.h.in"; then
    die "DXVK version mismatch: $src/version.h.in"
  fi
  mkdir -p "$WORK/build"
  for t in x86_64 i686 arm64ec; do
    # Relative source path keeps embedded paths as ../../src/dxvk-3.1.1 like the baseline.
    (cd "$WORK/build" && [[ -d "dxvk-$t" ]] || meson setup "dxvk-$t" ../src/dxvk-3.1.1 \
      --cross-file "$RECIPE/cross/dxvk-$t.ini" --buildtype release -Dbuild_id=true \
      -Denable_d3d8=false -Denable_d3d9=true -Denable_d3d10=true \
      -Dc_link_args=-Wl,--no-insert-timestamp -Dcpp_link_args=-Wl,--no-insert-timestamp)
    (cd "$WORK/build/dxvk-$t" && ninja -j "$JOBS")
    mkdir -p "$STAGE/opt/p26/dxvk/$t"
    cp "$WORK/build/dxvk-$t/src/d3d9/d3d9.dll" "$WORK/build/dxvk-$t/src/d3d10/d3d10core.dll" \
      "$WORK/build/dxvk-$t/src/d3d11/d3d11.dll" "$WORK/build/dxvk-$t/src/dxgi/dxgi.dll" \
      "$STAGE/opt/p26/dxvk/$t/"
  done
  (cd "$STAGE/opt/p26/dxvk" && sha256sum */*.dll)
}

step_sysroot() {
  extract_debs arm64 "$SYSROOT"
  [[ -e "$SYSROOT/lib" ]] || ln -s usr/lib "$SYSROOT/lib" # merged /usr (base-files is not extracted)
  # Install Linux 6.14+ UAPI <linux/ntsync.h> into the cross sysroot so Wine 11.21 compiles with
  # HAVE_LINUX_NTSYNC_H=1 (works natively on Linux 6.14+ kernels and with liblunet-ntsync.so on
  # Android Linux 5.10/6.1/6.6 kernels without wineserver IPC overhead).
  install -Dm644 "$RECIPE/patches/linux-uapi-ntsync.h" "$SYSROOT/usr/include/linux/ntsync.h"
  # Debian packages ship absolute symlinks (e.g. libc.so -> /lib/...); make them sysroot-relative.
  find "$SYSROOT" -type l -lname '/*' | while read -r l; do
    ln -sfn "$SYSROOT$(readlink "$l")" "$l"
  done
  log "sysroot ok: $(du -sh "$SYSROOT" | cut -f1)"
}

wine_source_archive() {
  local archive=wine-11.21.tar.xz hash
  hash=$(awk -v name="$archive" '$2 == name {print $1}' "$RECIPE/sources.lock")
  [[ -n "$hash" ]] || die "missing Wine source pin"
  printf '%s  %s\n' "$hash" "$DL/$archive" | sha256sum -c --quiet - || die "invalid Wine source archive"
}

wine_patches=(
  wine11-lunet-image-read.patch wine11-source-reader-dxgi.patch wine11-arm64ec-swscale-rgb.patch
  lunet-idle-yield.patch lunet-image-share.patch lunet-winebus-idle.patch
  lunet-media-format.patch lunet-xinput.patch
)
wine_src() {
  local root=$1 src="$1/wine-11.21" name
  local -a pending=()
  if [[ ! -d "$src" ]]; then
    wine_source_archive
    mkdir -p "$root"
    tar -C "$root" -xf "$DL/wine-11.21.tar.xz"
  fi
  # Existing build caches may already contain some of the patches. Never reapply or
  # silently skip a conflicting local edit. These patches have independent hunks.
  for name in "${wine_patches[@]}"; do
    if patch --force --reverse --dry-run --fuzz=0 -d "$src" -p1 < "$RECIPE/patches/$name" >/dev/null; then
      continue
    fi
    patch --batch --forward --dry-run --fuzz=0 -d "$src" -p1 < "$RECIPE/patches/$name" >/dev/null ||
      die "Wine source conflicts with $name: $src"
    pending+=("$name")
  done
  for name in "${pending[@]}"; do
    patch --batch --forward --fuzz=0 -d "$src" -p1 < "$RECIPE/patches/$name"
  done
}

wine_stage_signature() {
  (cd "$RECIPE/patches" && sha256sum "${wine_patches[@]}")
  (cd "$STAGE/opt/p26/wine11" &&
    sha256sum bin/wineserver lib/wine/aarch64-unix/{ntdll,winebus}.so \
      lib/wine/{aarch64,i386}-windows/{mfreadwrite,msvproc,mfplat,xinput1_3}.dll)
}

check_wine_builtin() {
  [[ "$(dd if="$1" bs=1 skip=64 count=16 status=none)" == "Wine builtin DLL" ]] || die "invalid Wine builtin: $1"
}

step_wine() {
  wine_src "$WORK/src"
  python3 -B "$RECIPE/tools/check-wine-mobile.py" "$WORK/src/wine-11.21"
  local variant=${1:-wine}
  if [[ $variant == ntsync && ! -f "$SYSROOT/usr/include/linux/ntsync.h" ]]; then
    die "wine-ntsync needs linux/ntsync.h in the build sysroot (run sysroot)"
  fi
  local tools="$WORK/build/wine-tools" cross="$WORK/build/wine-aarch64"
  # -fuse-ld=lld in CC too: wine-preloader links without LDFLAGS; -Qunused-arguments keeps -Werror probes clean.
  local cc="clang --target=aarch64-linux-gnu --sysroot=$SYSROOT -fuse-ld=lld -Qunused-arguments"
  # Native x86_64 build of winegcc/widl/wrc/makedep, used by the cross build.
  mkdir -p "$tools" "$cross"
  (cd "$tools" && { [[ -f Makefile ]] || ../../src/wine-11.21/configure --enable-archs=none \
      --without-x --disable-tests >configure.log 2>&1; } && make -j "$JOBS" __tooldeps__ nls/all >make.log 2>&1) \
    || die "wine tools failed, see $tools"
  (cd "$cross" && { [[ -f Makefile ]] || ../../src/wine-11.21/configure \
      --host=aarch64-linux-gnu --prefix="$WINE_PREFIX" --enable-archs=arm64ec,aarch64,i386 \
      --with-wine-tools="$tools" --disable-tests --without-x \
      --with-alsa --with-freetype --with-fontconfig --with-udev --with-gnutls \
      --with-wayland --with-vulkan --with-opengl \
      CC="$cc" CFLAGS="-O2" CROSSCFLAGS="-O2" LDFLAGS="-fuse-ld=lld" PKG_CONFIG="$TOOLS/bin/aarch64-linux-gnu-pkg-config" \
      >configure.log 2>&1; } &&
    { if [[ $variant == ntsync ]] && ! grep -qx '#define HAVE_LINUX_NTSYNC_H 1' include/config.h; then
        ./config.status --recheck >configure.log 2>&1 && ./config.status >>configure.log 2>&1 &&
          grep -qx '#define HAVE_LINUX_NTSYNC_H 1' include/config.h
      fi; } && make -j "$JOBS" >make.log 2>&1) || die "wine build failed, see $cross"
  local inst="$WORK/build/wine-install"
  mkdir -p "$inst"
  make -C "$cross" -j "$JOBS" install-lib DESTDIR="$inst" >"$cross/install.log" 2>&1
  # Baseline ships without debug sections but keeps ELF .symtab: strip debug info only
  # (bin/ and lib/ only; share/wine/fonts/*.fon are 16-bit NE MZ font files, not PE/ELF).
  local f
  find "$inst$WINE_PREFIX/bin" "$inst$WINE_PREFIX/lib" -type f | while read -r f; do
    case "$(head -c4 "$f" | od -An -tx1 | tr -d ' ')" in
      7f454c46|4d5a*) llvm-strip --strip-debug "$f" ;; # ELF or PE
    esac
  done
  mkdir -p "$STAGE/opt/p26/wine11"
  tar -C "$inst$WINE_PREFIX" -cf - bin lib share | tar -C "$STAGE/opt/p26/wine11" -xf -
  wine_stage_signature > "$WORK/build/wine-stage.sha256"
  log "wine ok"
}

# Build only the public builtin media modules. The full Wine build uses these same source patches.
step_wine_media() (
  local out="$WORK/out/aarch64-windows" scratch tools cross src headers module target pending
  local -a modules=(mfreadwrite msvproc) targets=()
  mkdir -p "$WORK/build"
  scratch=$(mktemp -d "$WORK/build/wine-media.XXXXXXXX")
  trap 'rm -rf -- "$scratch"' EXIT
  src="$scratch/src/wine-11.21"
  tools="$scratch/build/wine-tools"
  cross="$scratch/build/wine-aarch64"
  mkdir -p "$tools" "$cross"
  wine_src "$scratch/src"
  if [[ "${1:-}" == check ]]; then
    python3 "$RECIPE/tools/check-arm64ec-swscale.py" "$src"
    python3 "$RECIPE/tools/check-source-reader.py" "$src"
    return
  fi
  (cd "$tools" && ../../src/wine-11.21/configure --enable-archs=none --without-x --disable-tests &&
    make -j "$JOBS" __tooldeps__ nls/all)
  cd "$cross"
  ../../src/wine-11.21/configure --host=aarch64-linux-gnu --prefix="$WINE_PREFIX" \
    --enable-archs=arm64ec,aarch64,i386 --with-wine-tools="$tools" --disable-tests --without-x \
    --with-alsa --with-freetype --with-fontconfig --with-udev --with-gnutls \
    --with-wayland --with-vulkan --with-opengl \
    CC="clang --target=aarch64-linux-gnu --sysroot=$SYSROOT -fuse-ld=lld -Qunused-arguments" \
    CFLAGS=-O2 CROSSCFLAGS=-O2 LDFLAGS=-fuse-ld=lld PKG_CONFIG="$TOOLS/bin/aarch64-linux-gnu-pkg-config"
  for module in "${modules[@]}"; do
    targets+=("dlls/$module/aarch64-windows/$module.dll")
  done
  make -j "$JOBS" "${targets[@]}"
  mkdir -p "$out"
  pending=$(mktemp -d "$out/.incoming.XXXXXXXX")
  trap 'rm -rf -- "$pending" "$scratch"' EXIT
  for target in "${targets[@]}"; do
    headers=$(llvm-readobj --file-headers --coff-load-config "$target")
    grep -q 'Machine: IMAGE_FILE_MACHINE_ARM64X' <<<"$headers" &&
      grep -q 'Machine: IMAGE_FILE_MACHINE_ARM64EC' <<<"$headers" || die "missing ARM64X or ARM64EC image in $target"
    grep -qF "TimeDateStamp: $(date -u -d "@$SOURCE_DATE_EPOCH" '+%F %T')" <<<"$headers" || die "unexpected PE timestamp in $target"
    check_wine_builtin "$target"
    install -m 644 "$target" "$pending/"
    llvm-strip --strip-debug "$pending/${target##*/}"
  done
  # Both modules have been verified. Each independent DLL replaces the old one atomically.
  for module in "${modules[@]}"; do
    mv -fT -- "$pending/$module.dll" "$out/$module.dll"
    sha256sum "$out/$module.dll"
  done
)

# Install public modules in a copy of the trusted media archive without extracting its tree.
step_wine_media_package() (
  local base="${WINE_MEDIA_BASE:?set WINE_MEDIA_BASE to the existing wine-media-arm64ec.tar.zst}"
  local out="${OUT:-$WORK/out}" inputs="$WORK/out" scratch member
  local -a members=(aarch64-windows/mfreadwrite.dll aarch64-windows/msvproc.dll)
  local dest="$out/wine-media-arm64ec.tar.zst"
  [[ -f "$base" ]] || die "missing Wine media base: $base"
  [[ ! "$base" -ef "$dest" ]] || die "Wine media input and output refer to the same file: $dest"
  for member in "${members[@]}"; do
    [[ -f "$inputs/$member" ]] || die "missing $inputs/$member (run wine-media)"
    check_wine_builtin "$inputs/$member"
  done
  mkdir -p "$out"
  scratch=$(mktemp -d "$out/.wine-media.XXXXXXXX")
  trap 'rm -rf -- "$scratch"' EXIT
  zstd -qdc -- "$base" > "$scratch/media.tar"
  tar --list --quoting-style=escape --file="$scratch/media.tar" > "$scratch/members"
  # Accept a conventional ./ prefix and other equivalent relative spellings. Pass the
  # original names back to tar so all old copies of either file are removed.
  # Remove only the two obsolete experimental members from older input archives.
  awk -v first="${members[0]}" -v second="${members[1]}" -v old="compat/2445690/" '{
    name = ""; n = split($0, part, "/")
    for (i = 1; i <= n; i++) if (part[i] != "" && part[i] != ".") name = name (name ? "/" : "") part[i]
    if (name == first || name == second || name == old "mfreadwrite.dll" || name == old "msvproc.dll") print
  }' "$scratch/members" | sort -u > "$scratch/replace"
  if [[ -s "$scratch/replace" ]]; then
    tar --delete --file="$scratch/media.tar" --no-recursion --verbatim-files-from --files-from="$scratch/replace"
  fi
  tar --append --file="$scratch/media.tar" --format=gnu --mtime="@$SOURCE_DATE_EPOCH" \
    --owner=root:0 --group=root:0 --mode=0444 -C "$inputs" "${members[@]}"
  for member in "${members[@]}"; do
    tar -xOf "$scratch/media.tar" -- "$member" | cmp -s - "$inputs/$member" || die "incorrect media member: $member"
  done
  zstd -q -T1 -19 -c -- "$scratch/media.tar" > "$scratch/new.tar.zst"
  zstd -qt -- "$scratch/new.tar.zst"
  mv -fT -- "$scratch/new.tar.zst" "$dest"
  sha256sum "$dest"
)

step_tri() {
  [[ -n "${TRI_SRC:-}" ]] || { log "TRI_SRC unset, skipping d3d11tri"; return 0; }
  local a
  mkdir -p "$STAGE/opt/p26/tri"
  for a in x86_64 i686 aarch64; do
    "$a-w64-mingw32-clang" -O2 -Wall -Wno-unused-variable -Wl,--no-insert-timestamp -I"$TRI_SRC" \
      -o "$STAGE/opt/p26/tri/d3d11tri-$a.exe" "$TRI_SRC/d3d11tri.c" \
      -ld3d11 -ldxgi -ld3dcompiler_47 -luser32
  done
}

step_package() {
  local out="$WORK/out/w11pkg.tgz"
  mkdir -p "$WORK/out"
  # Deterministic archive: sorted names, fixed mtime/owner, gzip without name/time.
  tar -C "$STAGE" --sort=name --mtime="@$SOURCE_DATE_EPOCH" --owner=0 --group=0 --numeric-owner \
    --format=gnu -cf - opt | gzip -9n > "$out"
  log "package: $out $(sha256sum "$out" | cut -d' ' -f1) entries=$(tar -tzf "$out" | wc -l)"
}

pack_component() {
  local source=$1 output=$2
  shift 2
  tar -C "$source" --sort=name --mtime="@$SOURCE_DATE_EPOCH" --owner=0 --group=0 --numeric-owner \
    --format=gnu -cf - "$@" | zstd -q -T"$JOBS" -19 -c > "$output"
}

step_package_components() (
  command -v zstd >/dev/null 2>&1 || die "zstd is required for package-components"
  mkdir -p "$WORK/out"
  local signature="$WORK/build/wine-stage.sha256"
  if [[ ! -f "$signature" ]] || ! cmp -s "$signature" <(wine_stage_signature); then
    log "refreshing staged Wine from the current source patches"
    step_wine
  fi
  local tmp archive dxvk="$STAGE/opt/p26/dxvk"
  local wine_zst=lunet-wine-11.21-arm64ec.tar.zst dxvk_zst=lunet-dxvk-3.1.1-arm64ec.tar.zst
  tmp=$(mktemp -d "$WORK/out/.components.XXXXXXXX")
  trap 'rm -rf -- "$tmp"' EXIT
  mkdir "$tmp"/{x64,x32,arm64ec}
  cp "$dxvk/x86_64"/{d3d9,d3d10core,d3d11,dxgi}.dll "$tmp/x64/"
  cp "$dxvk/i686"/{d3d9,d3d10core,d3d11,dxgi}.dll "$tmp/x32/"
  cp "$dxvk/arm64ec"/{d3d9,d3d10core,d3d11,dxgi}.dll "$tmp/arm64ec/"
  pack_component "$tmp" "$tmp/$dxvk_zst" arm64ec x32 x64
  pack_component "$STAGE/opt/p26/wine11" "$tmp/$wine_zst" bin lib share
  for archive in "$wine_zst" "$dxvk_zst"; do
    mv -fT "$tmp/$archive" "$WORK/out/$archive"
    log "component: $(sha256sum "$WORK/out/$archive") size=$(stat -c%s "$WORK/out/$archive")"
  done
)

# Optional Wine build matched to the submodule of Valve's proton-11.0-3.
# Proton, Steam Runtime and Steam's own client stay in the user's Steam installation.
step_proton_arm64() (
  command -v zstd >/dev/null 2>&1 || die "zstd is required for proton-arm64"
  # The overlay has to match the player's installed Valve Wine revision.
  local rev=957ac7cfa4f533fe995b3cccdddf9646b25f16f0 sha name url
  read -r sha name url < <(awk -v file="wine-$rev.tar.gz" '$2 == file' "$RECIPE/proton/sources.lock") ||
    die "missing Wine source pin for Proton 11.0-3"
  local patch_file="$RECIPE/patches/wine11-lunet-image-read.patch"
  local dest src host arm tmp
  [[ -x "$TOOLS/llvm-mingw/bin/clang" && -f "$SYSROOT/usr/include/stdio.h" ]] ||
    die "proton-arm64 needs the tools and sysroot steps"
  mkdir -p "$DL" "$WORK/build" "$WORK/out"
  fetch_file "$sha" "$name" "$url"
  tmp=$(mktemp -d "$WORK/build/proton-arm64.XXXXXXXX")
  dest="$tmp/proton-lunet-arm64"
  src="$tmp/src"; host="$tmp/host"; arm="$tmp/arm"
  mkdir "$src" "$host" "$arm"
  log "building Valve Wine in $tmp"
  tar -xzf "$DL/$name" -C "$src" --strip-components=1
  patch -p1 --batch --fuzz=0 -d "$src" < "$patch_file"
  patch -p1 --batch --fuzz=0 -d "$src" < "$RECIPE/patches/proton-11-lunet-evdev.patch"
  patch -p1 --batch --fuzz=0 -d "$src" < "$RECIPE/patches/proton-11-lunet-wayland-client.patch"
  (cd "$src" && tools/make_requests && tools/make_specfiles &&
    dlls/winevulkan/make_vulkan -x vk.xml -X video.xml && autoreconf -if) >"$tmp/autogen.log" 2>&1 ||
    die "Wine code generation failed, see $tmp/autogen.log"
  (cd "$host" && ../src/configure --enable-archs=none --without-x --disable-tests &&
    make -j "$JOBS" __tooldeps__) >"$tmp/host.log" 2>&1 || die "see $tmp/host.log"
  local cc="clang --target=aarch64-linux-gnu --sysroot=$SYSROOT -fuse-ld=lld -Qunused-arguments"
  local prefix=/opt/lunet-p11
  cd "$arm"
  { ../src/configure --host=aarch64-linux-gnu --prefix="$prefix" --bindir="$prefix/bin-arm64" \
      --enable-archs=arm64ec,aarch64,i386 --with-wine-tools="$host" --disable-tests --without-x --with-vulkan --with-wayland --with-udev \
      CC="$cc" CFLAGS=-O2 CROSSCFLAGS=-O2 LDFLAGS=-fuse-ld=lld PKG_CONFIG="$TOOLS/bin/aarch64-linux-gnu-pkg-config" &&
    make -j "$JOBS" dlls/ntdll/ntdll.so loader/wine server/wineserver dlls/winebus.sys/winebus.so \
      dlls/winewayland.drv/winewayland.so dlls/winewayland.drv/aarch64-windows/winewayland.drv &&
    # The cross build disables tools/wine. Build the matching ARM64 launcher separately.
    $cc -O2 -Iinclude -I../src/include -DBINDIR="\"$prefix/bin-arm64\"" -DLIBDIR="\"$prefix/lib\"" \
      ../src/tools/wine/wine.c -o wine-stub -ldl
  } >"$tmp/arm.log" 2>&1 || die "see $tmp/arm.log"
  local bin="$dest/files/bin-arm64" unix="$dest/files/lib/wine/aarch64-unix"
  mkdir -p "$bin" "$unix" "$dest/wayland/aarch64-windows"
  llvm-strip --strip-debug wine-stub -o "$bin/wine"
  llvm-strip --strip-debug server/wineserver -o "$bin/wineserver"
  llvm-strip --strip-debug loader/wine -o "$unix/wine"
  llvm-strip --strip-debug dlls/ntdll/ntdll.so -o "$unix/ntdll.so"
  llvm-strip --strip-debug dlls/winebus.sys/winebus.so -o "$unix/winebus.so"
  llvm-strip --strip-debug dlls/winewayland.drv/winewayland.so -o "$unix/winewayland.so"
  llvm-strip --strip-debug dlls/winewayland.drv/aarch64-windows/winewayland.drv -o "$dest/wayland/aarch64-windows/winewayland.drv"
  install -m 755 "$RECIPE/tools/proton-arm64.sh" "$dest/lunet-proton"
  install -m 644 "$RECIPE/tools/proton-prefix.py" "$dest/proton-prefix.py"
  cat > "$dest/compatibilitytool.vdf" <<'VDF'
"compatibilitytools"
{
  "compat_tools"
  {
    "proton-lunet-arm64"
    {
      "install_path" "."
      "display_name" "Lunet Proton 11 (ARM64)"
      "from_oslist" "windows"
      "to_oslist" "linux"
    }
  }
}
VDF
  cat > "$dest/toolmanifest.vdf" <<'VDF'
"manifest"
{
  "version" "2"
  "commandline" "/lunet-proton %verb%"
  "compatmanager_layer_name" "proton"
}
VDF
  local archive="$WORK/out/proton-lunet-arm64.tar.gz"
  tar -C "$tmp" --sort=name --mtime="@$SOURCE_DATE_EPOCH" --owner=0 --group=0 --numeric-owner \
    --format=gnu -czf "$tmp/tool.tar.gz" proton-lunet-arm64
  mv -fT "$tmp/tool.tar.gz" "$archive"
  log "local Proton tool: $(sha256sum "$archive")"
  # ComponentManager extracts into a content-addressed tree. Its entry is
  # lunet-proton at the tree root, without Steam's compatibilitytools.d wrapper.
  local component="$WORK/out/proton-lunet-arm64.tar.zst"
  tar -C "$dest" --sort=name --mtime="@$SOURCE_DATE_EPOCH" --owner=0 --group=0 --numeric-owner \
    --format=gnu -cf - compatibilitytool.vdf files lunet-proton proton-prefix.py toolmanifest.vdf wayland |
    zstd -q -T1 -19 -c > "$tmp/tool.tar.zst"
  zstd -qt -- "$tmp/tool.tar.zst"
  mv -fT "$tmp/tool.tar.zst" "$component"
  log "steamProton component: $(sha256sum "$component")"
)

case "${1:-}" in
  fetch) step_fetch ;;
  tools) step_tools ;;
  dxvk) step_dxvk ;;
  sysroot) step_sysroot ;;
  wine) step_wine ;;
  wine-ntsync) step_wine ntsync ;;
  proton-arm64) step_proton_arm64 ;;
  proton-full|proton-fetch|proton-sdk|proton-media|proton-wine|proton-package|proton-verify)
    source "$RECIPE/proton/build.sh"
    run_proton "$1" ;;
  wine-media) step_wine_media ;;
  wine-media-check) step_wine_media check ;;
  wine-media-package) step_wine_media_package ;;
  tri) step_tri ;;
  package) step_package ;;
  package-components) step_package_components ;;
  all) step_fetch; step_tools; step_dxvk; step_sysroot; step_wine; step_tri; step_package ;;
  *) sed -n '2,10p' "$0"; exit 2 ;;
esac
