#!/usr/bin/env bash
# BOUNCE: LGPL-only FFmpeg build with the MSVC toolchain. Called by build_windows.ps1 from inside
# the build dir, with the MSVC environment already imported. NEVER add --enable-gpl,
# --enable-nonfree or --enable-version3 here: the licence gate test (bounce-codec) fails if you do.
set -euo pipefail

PREFIX_WIN="${BOUNCE_PREFIX:?}"                 # C:/.../prefix (native form, for cl/link)
PREFIX_UNIX="$(cygpath -u "$PREFIX_WIN")"       # /c/.../prefix (for make install / pkgconf)
FFSRC="$(cygpath -u "${BOUNCE_FFSRC:?}")"
JOBS="${BOUNCE_JOBS:-8}"
export PKG_CONFIG_PATH="$PREFIX_UNIX/lib/pkgconfig"

echo "cl: $(command -v cl)  link: $(command -v link)"

DEMUXERS=wav,w64,aiff,caf,flac,ogg,mp3,mov,matroska,avi,asf,ape,wv,ac3,eac3,aac,dts,truehd,tta,mpegts,mpegps
MUXERS=wav,w64,aiff,caf,flac,ipod,mp4,mov,mp3,ogg,opus,ac3,adts,wv,matroska,webm
DECODERS=pcm_s8,pcm_u8,pcm_s16le,pcm_s16be,pcm_s24le,pcm_s24be,pcm_s32le,pcm_s32be,pcm_f32le,pcm_f32be,pcm_f64le,pcm_f64be,flac,alac,wavpack,ape,mp3float,mp2float,aac,aac_latm,opus,vorbis,ac3,eac3,dca,truehd,mlp,wmav1,wmav2,wmapro,wmalossless,tta
ENCODERS=pcm_s16le,pcm_s16be,pcm_s24le,pcm_s24be,pcm_s32le,pcm_s32be,pcm_f32le,pcm_f32be,pcm_f64le,flac,alac,wavpack,ac3,aac,aac_mf,libmp3lame,libopus,libvorbis
# av1 parser: not used for audio, but it selects cbs_av1. Without at least one CBS type, libavformat's
# cbs.c gets an empty type table and MSVC 14.44 hits an internal compiler error (C1001) on it.
if [ "${BOUNCE_OS_AAC_ONLY:-0}" = 1 ]; then
  # Public "os-aac-only" variant: drop FFmpeg's native aac encoder, keep Media Foundation aac_mf.
  ENCODERS="${ENCODERS/,aac,aac_mf,/,aac_mf,}"
  echo "os-aac-only: encoders = $ENCODERS"
fi
PARSERS=aac,ac3,flac,mpegaudio,opus,vorbis,dca,mlp,av1

if [ ! -f config.h ] || [ ! -f ffbuild/config.mak ]; then
  "$FFSRC/configure" \
    --toolchain=msvc --arch=x86_64 --target-os=win64 \
    --prefix="$PREFIX_UNIX" \
    --pkg-config=pkgconf --pkg-config-flags=--static \
    --extra-cflags="-MD -I$PREFIX_WIN/include" \
    --extra-ldflags="-LIBPATH:$PREFIX_WIN/lib" \
    --disable-gpl --disable-nonfree --disable-version3 --disable-autodetect \
    --enable-shared --disable-static --disable-programs --disable-doc \
    --disable-network --disable-avdevice --disable-avfilter --disable-swscale --disable-hwaccels \
    --disable-everything \
    --enable-swresample \
    --enable-protocol=file,pipe \
    --enable-demuxer=$DEMUXERS --enable-muxer=$MUXERS \
    --enable-decoder=$DECODERS --enable-encoder=$ENCODERS \
    --enable-parser=$PARSERS --enable-bsf=aac_adtstoasc,null \
    --enable-libmp3lame --enable-libopus --enable-libvorbis --enable-libsoxr \
    --enable-mediafoundation \
    --enable-d3d11va \
    --enable-x86asm
fi

echo "---- license: $(grep -E '^#define FFMPEG_LICENSE' config.h || true)"
grep -E '^CONFIG_(GPL|NONFREE|VERSION3)=' ffbuild/config.mak || echo "(no GPL/NONFREE/VERSION3 in config.mak)"
[ "${BOUNCE_FF_STEP:-all}" = configure ] && exit 0
make -j"$JOBS"
make install
