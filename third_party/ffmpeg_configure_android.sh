#!/usr/bin/env bash
# Called by build_android_arm64.ps1 under MSYS2 bash (-l, CHERE_INVOKING=1) with BA_* env vars set.
# Builds lame (autotools, static PIC) or FFmpeg (configure, shared .so) for aarch64-linux-android with
# the NDK clang. Paths are mixed-style (C:/...) so both MSYS tools and the native clang.exe accept them.
# NEVER add --enable-gpl, --enable-nonfree or --enable-version3: the bounce-licgate gate fails if you do.
set -euo pipefail
: "${BA_LIB:?}" "${BA_SRC:?}" "${BA_BLD:?}" "${BA_PREFIX:?}" "${BA_TC:?}" "${BA_API:?}" "${BA_JOBS:?}"
TARGET="aarch64-linux-android${BA_API}"
CLANG="$BA_TC/clang.exe"
rm -rf "$BA_BLD"; mkdir -p "$BA_BLD/tc"; cd "$BA_BLD"
# FFmpeg's early probes run the bare $cc without --extra-cflags, so the target triple must live in the
# compiler command itself. Host cc probes use the NDK x86_64 sysroot (no host program is ever built/run).
printf '#!/bin/sh\nexec "%s" --target=%s "$@"\n' "$CLANG" "$TARGET" > tc/aarch64-cc
printf '#!/bin/sh\nexec "%s" --target=%s "$@"\n' "$BA_TC/clang++.exe" "$TARGET" > tc/aarch64-cxx
printf '#!/bin/sh\nexec "%s" --target=x86_64-linux-android%s "$@"\n' "$CLANG" "$BA_API" > tc/host-cc
chmod +x tc/*
TCW="$BA_BLD/tc"

case "$BA_LIB" in
lame)
  CC="$CLANG --target=$TARGET" AR="$BA_TC/llvm-ar.exe" RANLIB="$BA_TC/llvm-ranlib.exe" \
  STRIP="$BA_TC/llvm-strip.exe" CFLAGS="-O2 -fPIC" \
  "$BA_SRC/configure" --host=aarch64-linux-android --prefix="$BA_PREFIX" \
    --disable-shared --enable-static --with-pic --disable-frontend --disable-gtktest --disable-dependency-tracking
  make -j"$BA_JOBS"
  make install
  ;;
ffmpeg)
  DEMUXERS=wav,w64,aiff,caf,flac,ogg,mp3,mov,matroska,avi,asf,ape,wv,ac3,eac3,aac,dts,truehd,tta,mpegts,mpegps
  MUXERS=wav,w64,aiff,caf,flac,ipod,mp4,mov,mp3,ogg,opus,ac3,adts,wv,matroska,webm
  DECODERS=pcm_s8,pcm_u8,pcm_s16le,pcm_s16be,pcm_s24le,pcm_s24be,pcm_s32le,pcm_s32be,pcm_f32le,pcm_f32be,pcm_f64le,pcm_f64be,flac,alac,wavpack,ape,mp3float,mp2float,aac,aac_latm,opus,vorbis,ac3,eac3,dca,truehd,mlp,wmav1,wmav2,wmapro,wmalossless,tta
  ENCODERS=pcm_s16le,pcm_s16be,pcm_s24le,pcm_s24be,pcm_s32le,pcm_s32be,pcm_f32le,pcm_f32be,pcm_f64le,flac,alac,wavpack,ac3,aac,libmp3lame,libopus,libvorbis
  PARSERS=aac,ac3,flac,mpegaudio,opus,vorbis,dca,mlp,av1
  # MSYS2 pkg-config splits these on ':', so a mixed 'C:/...' path becomes 'C' + '/MD_FastScratch/...' and
  # finds nothing ("opus not found using pkg-config"). Hand it a POSIX path; LIBDIR replaces the host default
  # search dirs and PATH stays empty, so only the Android prefix's .pc files are ever seen.
  export PKG_CONFIG_LIBDIR="$(cygpath -u "$BA_PREFIX/lib/pkgconfig")"
  export PKG_CONFIG_PATH=""
  # The codec libs are static .a files, so ask pkg-config for --static: vorbis.pc only lists ogg under
  # Requires.private, and without it lld misses oggpack_* and configure reports "vorbis not found".
  "$BA_SRC/configure" \
    --prefix="$BA_PREFIX" \
    --enable-cross-compile --target-os=android --arch=aarch64 --cpu=armv8-a \
    --cc="$TCW/aarch64-cc" --cxx="$TCW/aarch64-cxx" --ld="$TCW/aarch64-cc" --host-cc="$TCW/host-cc" --host-ld="$TCW/host-cc" \
    --ar="$BA_TC/llvm-ar.exe" --nm="$BA_TC/llvm-nm.exe" --ranlib="$BA_TC/llvm-ranlib.exe" \
    --strip="$BA_TC/llvm-strip.exe" --pkg-config=pkg-config --pkg-config-flags=--static \
    --extra-cflags="--target=$TARGET -fPIC -I$BA_PREFIX/include" \
    --extra-ldflags="--target=$TARGET -L$BA_PREFIX/lib" \
    --extra-libs="-lm" \
    --disable-gpl --disable-nonfree --disable-version3 --disable-autodetect \
    --enable-shared --disable-static --enable-pic --disable-programs --disable-doc \
    --disable-network --disable-avdevice --disable-avfilter --disable-swscale --disable-hwaccels \
    --disable-everything \
    --enable-swresample \
    --enable-protocol=file,pipe \
    --enable-demuxer=$DEMUXERS --enable-muxer=$MUXERS \
    --enable-decoder=$DECODERS --enable-encoder=$ENCODERS \
    --enable-parser=$PARSERS --enable-bsf=aac_adtstoasc,null \
    --enable-libmp3lame --enable-libopus --enable-libvorbis --enable-libsoxr \
    --enable-neon \
    || { tail -40 ffbuild/config.log; exit 1; }
  make -j"$BA_JOBS"
  make install
  ;;
*) echo "unknown BA_LIB=$BA_LIB" >&2; exit 2 ;;
esac
