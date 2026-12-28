#!/usr/bin/env bash
# Use Valve's generator and Wine's own makedep rules for Steam's PE helpers and
# the Linux bridge. lsteamclient needs the same Wine headers as the running loader.
build_proton_wine() (
  local root="$PROTON_ROOT/wine" sdk="$PROTON_SDK" tmp src arm host
  local prefix=/opt/lunet-proton files patch_file
  [[ -x "$PROTON_ROOT/pkg-config" ]] || die "run proton-sdk before proton-wine"
  check_media
  "$PROTON_ROOT/pkg-config" --exists gstreamer-gl-1.0 libavformat || die "run proton-media before proton-wine"
  mkdir -p "$root"
  tmp=$(mktemp -d "$root/build.XXXXXXXX")
  wine_inputs > "$tmp/inputs"
  src="$tmp/src"; arm="$tmp/arm"; host="$tmp/host"
  log "building ARM64 Proton in $tmp"
  unpack_proton_source Proton "$tmp/proton"
  unpack_proton_source wine "$src"
  mkdir -p "$host" "$arm"
  for patch_file in "${proton_wine_patches[@]}"; do
    patch --batch --forward --fuzz=0 -p1 -d "$src" < "$RECIPE/patches/$patch_file"
  done
  python3 -B "$RECIPE/tools/check-wine-mobile.py" "$src"
  # Generate Wine's own specification files before adding the upstream Steam
  # sources. They already include their own spec and generated interface tables.
  (cd "$src" && tools/make_requests && tools/make_specfiles &&
    dlls/winevulkan/make_vulkan -x vk.xml -X video.xml) >"$tmp/generated.log" 2>&1 ||
    die "code generation failed: $tmp/generated.log"
  cp -a "$tmp/proton/lsteamclient" "$src/dlls/lsteamclient"
  cp -a "$tmp/proton/steam_helper" "$src/programs/steam"
  sed -i -e '/^WINE_CONFIG_MAKEFILE(dlls\/ntdll)$/i WINE_CONFIG_MAKEFILE(dlls/lsteamclient)' \
    -e '/^WINE_CONFIG_MAKEFILE(programs\/start)$/a WINE_CONFIG_MAKEFILE(programs/steam)' "$src/configure.ac"
  (cd "$src" && autoreconf -if) >"$tmp/autoconf.log" 2>&1 || die "autoreconf failed: $tmp/autoconf.log"
  (cd "$host" && ../src/configure --enable-archs=none --without-x --disable-tests &&
    make -j "$JOBS" __tooldeps__ nls/all) >"$tmp/host.log" 2>&1 || die "native tools failed: $tmp/host.log"
  local cc="clang --target=$PROTON_TARGET --sysroot=$sdk -fuse-ld=lld -Qunused-arguments"
  local cxx="clang++ --target=$PROTON_TARGET --sysroot=$sdk -fuse-ld=lld -Qunused-arguments"
  local flags="-O2 -ffile-prefix-map=$tmp=/usr/src/lunet-proton"
  cd "$arm"
  # This build ships no ARM32 PE modules, so disable wineserver's PER_LINUX32 probe for ARMNT.
  ../src/configure --host="$PROTON_TARGET" --prefix="$prefix" --bindir="$prefix/bin-arm64" \
    --enable-archs=arm64ec,aarch64,i386 --with-wine-tools="$host" --disable-tests \
    ac_cv_header_sys_personality_h=no \
    --with-alsa --with-pulse --with-freetype --with-fontconfig --with-udev --with-gnutls \
    --with-wayland --with-vulkan --with-opengl --with-ffmpeg --with-gstreamer --with-x \
    CC="$cc" CXX="$cxx" CFLAGS="$flags" CXXFLAGS="-std=c++17 $flags" CROSSCFLAGS="$flags" \
    LDFLAGS="-fuse-ld=lld" PKG_CONFIG="$PROTON_ROOT/pkg-config" \
    >"$tmp/configure.log" 2>&1 || die "Wine configure failed: $tmp/configure.log"
  for required in HAVE_LINUX_NTSYNC_H HAVE_FFMPEG HAVE_UDEV HAVE_LIBWAYLAND_EGL; do
    grep -qx "#define $required 1" include/config.h || die "Wine lacks $required"
  done
  make -j "$JOBS" >"$tmp/wine.log" 2>&1 || die "Wine compile failed: $tmp/wine.log"
  make -j "$JOBS" install-lib DESTDIR="$tmp/install" >"$tmp/install.log" 2>&1 ||
    die "Wine install failed: $tmp/install.log"
  files="$tmp/install$prefix"
  # Cross Wine disables this stub, which locates the Unix loader relative to argv[0].
  mkdir -p "$files/bin-arm64"
  $cc -O2 -Iinclude -I../src/include -DBINDIR="\"$prefix/bin-arm64\"" -DLIBDIR="\"$prefix/lib\"" \
    ../src/tools/wine/wine.c -o "$files/bin-arm64/wine" -ldl
  for path in bin-arm64/wineserver lib/wine/aarch64-unix/{wine,ntdll.so,winewayland.so,winebus.so,lsteamclient.so,winedmo.so,winegstreamer.so} \
    lib/wine/{aarch64,i386}-windows/{steam.exe,lsteamclient.dll,mfplat.dll,xinput1_3.dll}; do
    [[ -s "$files/$path" ]] || die "Wine missing $path"
  done
  find "$files/bin-arm64" "$files/lib/wine" -type f -print0 | \
    xargs -0 -n 64 llvm-strip --strip-debug >"$tmp/strip.log" 2>&1 || die "strip failed: $tmp/strip.log"
  cmp -s "$tmp/inputs" <(wine_inputs) || die "Wine inputs changed during build"
  tree_digest "$tmp/install" > "$tmp/digest"
  printf '%s\n' "$tmp" > "$root/current"
  log "ARM64 Wine and Steam bridge ready"
)
