#!/usr/bin/env bash
# Build for the glibc guest. Never resolve a host or Android library via pkg-config.
build_proton_media() (
  local root="$PROTON_ROOT/media" sdk="$PROTON_SDK" triplet="$PROTON_TARGET" src build
  [[ -x "$PROTON_ROOT/pkg-config" ]] || die "run proton-sdk before proton-media"
  mkdir -p "$root"
  local workspace
  workspace=$(mktemp -d "$root/build.XXXXXXXX")
  media_inputs > "$workspace/inputs"
  src="$workspace/src"
  build="$workspace/build"
  unpack_proton_source FFmpeg "$src/ffmpeg"
  unpack_proton_source gstreamer "$src/gst"
  local cc="clang --target=$triplet --sysroot=$sdk -fuse-ld=lld -Qunused-arguments"
  local flags="-O2 -ffile-prefix-map=$src=/usr/src/lunet-media -ffile-prefix-map=$build=/usr/build/lunet-media"
  log "building FFmpeg + GStreamer in $build"
  mkdir -p "$build/ffmpeg"
  cd "$build/ffmpeg"
  # winedmo uses libavcodec 58's bitstream filter ABI. Only local game media
  # demuxing and decoding are needed. No network protocols, programs or encoders.
  "$src/ffmpeg/configure" --arch=aarch64 --target-os=linux --enable-cross-compile \
    --cc="$cc" --cxx="clang++ --target=$triplet --sysroot=$sdk -fuse-ld=lld" \
    --ar=llvm-ar --nm=llvm-nm --ranlib=llvm-ranlib --strip=llvm-strip \
    --prefix=/usr --libdir=/usr/lib/"$triplet" --sysroot="$sdk" \
    --pkg-config="$PROTON_ROOT/pkg-config" --enable-shared --disable-static --disable-programs \
    --disable-doc --disable-network --disable-autodetect --disable-debug --disable-everything \
    --extra-cflags="$flags" --extra-ldflags="-Wl,--build-id=sha1" \
    --enable-demuxer=matroska,mov,mpegps,mpegts,avi,asf,flv,wav,mp3,ogg,aac,flac,bink \
    --enable-bsf=aac_adtstoasc,h264_mp4toannexb,hevc_mp4toannexb \
    --enable-parser=aac,aac_latm,ac3,h264,hevc,mpegaudio,mpeg4video,mpegvideo,opus,vc1,vp8,vp9,vorbis \
    --enable-decoder=aac,aac_latm,ac3,mp2,mp3,flac,vorbis,opus,wmav1,wmav2,wmapro,adpcm_ms,pcm_s16le,pcm_s16be,pcm_f32le \
    --enable-decoder=h264,hevc,vp8,vp9,wmv1,wmv2,wmv3,vc1,mpeg1video,mpeg2video,mpeg4,msmpeg4v3,flv,mjpeg,theora,bink,binkaudio_dct,binkaudio_rdft \
    >"$build/ffmpeg-configure.log" 2>&1 || die "FFmpeg configure failed: $build"
  # The configuration string is exported at runtime by every libav* module.
  # Keep the build flags, but do not embed the builder's absolute directories.
  sed -i "/^#define FFMPEG_CONFIGURATION /{s|$src|/usr/src/lunet-media|g;s|$build|/usr/build/lunet-media|g;s|$sdk|/usr/arm64-sysroot|g;s|$PROTON_ROOT/pkg-config|pkg-config|g;}" config.h
  make -j "$JOBS" >"$build/ffmpeg.log" 2>&1 || die "FFmpeg compile failed: $build"
  make install DESTDIR="$sdk" >"$build/ffmpeg-install.log" 2>&1
  cat > "$build/arm64.ini" <<INI
[binaries]
c = ['clang', '--target=$triplet', '--sysroot=$sdk', '-Qunused-arguments', '-fuse-ld=lld']
cpp = ['clang++', '--target=$triplet', '--sysroot=$sdk', '-Qunused-arguments', '-fuse-ld=lld']
ar = 'llvm-ar'
strip = 'llvm-strip'
pkg-config = '$PROTON_ROOT/pkg-config'
[properties]
needs_exe_wrapper = true
[host_machine]
system = 'linux'
cpu_family = 'aarch64'
cpu = 'aarch64'
endian = 'little'
[built-in options]
c_args = ['-ffile-prefix-map=$src=/usr/src/lunet-media', '-ffile-prefix-map=$build=/usr/build/lunet-media']
c_link_args = ['-lm']
INI
  cd "$build"
  local args=() group option
  for group in \
    'base:adder app audioconvert audioresample ogg opus pbtypes playback theora typefind videoconvertscale vorbis gl' \
    'good:apetag audioparsers autodetect avi deinterlace icydemux isomp4 matroska mpg123 videobox videofilter vpx wavparse id3demux' \
    'bad:videoparsers mpegtsdemux audiobuffersplit'; do
    for option in ${group#*:}; do args+=("-Dgst-plugins-${group%%:*}:$option=enabled"); done
  done
  meson setup gst "$src/gst" --cross-file arm64.ini --wrap-mode=nofallback \
    --prefix=/usr --libdir="lib/$triplet" --buildtype=release -Dauto_features=disabled \
    -Dgstreamer:gst_parse=false -Dtools=disabled -Dbase=enabled -Dgood=enabled -Dbad=enabled -Dlibav=enabled \
    -Dgst-plugins-base:gl_api=gles2 -Dgst-plugins-base:gl_platform=egl \
    -Dgst-plugins-base:gl_winsys=wayland \
    "${args[@]}" >"$build/gst-configure.log" 2>&1 || die "GStreamer configure failed: $build"
  ninja -C gst -j "$JOBS" >"$build/gst.log" 2>&1 || die "GStreamer compile failed: $build"
  DESTDIR="$sdk" meson install --no-rebuild -C gst >"$build/gst-install.log" 2>&1
  "$PROTON_ROOT/pkg-config" --modversion libavcodec gstreamer-1.0 gstreamer-gl-1.0
  for plugin in libav playback videoconvertscale isomp4 matroska; do
    test -s "$sdk/usr/lib/$triplet/gstreamer-1.0/libgst$plugin.so" || die "missing GStreamer plugin: $plugin"
  done
  cmp -s "$workspace/inputs" <(media_inputs) || die "media inputs changed during build"
  tree_digest "$sdk/usr" > "$root/digest"
  cp "$workspace/inputs" "$root/inputs"
  printf '%s\n' "$src" > "$root/current"
  log "media ready"
)
