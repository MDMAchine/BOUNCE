/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

/* BOUNCE <-> FFmpeg boundary. All libav* struct access lives on the C side; Rust only sees
 * opaque handles, plain buffers of double (planar, one buffer per channel) and POD structs.
 * FFmpeg is linked dynamically (LGPL-2.1+). */
#ifndef BOUNCE_AV_H
#define BOUNCE_AV_H
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct BavDecoder BavDecoder;
typedef struct BavEncoder BavEncoder;

typedef struct BavStreamInfo {
    int32_t sample_rate;
    int32_t channels;
    uint64_t channel_mask;      /* 0 = unknown / non-native order */
    int64_t total_frames_est;   /* -1 = unknown */
    int32_t bits_per_raw;       /* 0 = unknown */
    int32_t sample_kind;        /* 0 = int, 1 = float32, 2 = float64 (decoder output type) */
    int32_t is_lossless;        /* codec descriptor AV_CODEC_PROP_LOSSLESS */
    int32_t is_lossy;           /* codec descriptor AV_CODEC_PROP_LOSSY */
    int32_t stream_index;       /* container stream index of the chosen audio stream */
    int32_t audio_stream_count; /* number of audio streams in the container */
    int64_t bit_rate;
    char codec_name[64];
    char format_name[64];
} BavStreamInfo;

typedef struct BavStreamEntry {
    int32_t stream_index;
    int32_t is_audio;
    int32_t sample_rate;
    int32_t channels;
    int64_t bit_rate;
    char codec_name[64];
    char language[16];
    char title[128];
} BavStreamEntry;

typedef struct BavEncParams {
    const char *path;          /* UTF-8 output path (may be a .bounce.tmp name) */
    const char *format;        /* muxer short name, e.g. "wav", "flac", "ipod", "mp3", "ogg" */
    const char *codec;         /* encoder name, e.g. "flac", "libmp3lame", "aac_mf" */
    int32_t sample_rate;
    int32_t channels;
    uint64_t channel_mask;     /* 0 = default layout for channel count */
    int32_t sample_kind;       /* 0 = int, 1 = float32, 2 = float64, 3 = encoder's choice (lossy) */
    int32_t bits;              /* for int: 16, 24 or 32 */
    int64_t bit_rate;          /* 0 = unset */
    double vbr_quality;        /* < 0 = unset; otherwise codec-specific qscale */
    int32_t compression_level; /* < 0 = unset */
    const char *codec_opts;    /* "k=v:k=v" or NULL */
    const char *format_opts;   /* "k=v:k=v" or NULL */
    const char *metadata;      /* "k\x1fv\x1ek\x1fv" or NULL */
} BavEncParams;

typedef struct BavEncInfo {
    int32_t frame_size;
    int32_t initial_padding;
    int32_t sample_fmt_bits;   /* container sample size in bits */
    int32_t sample_fmt_float;
    char sample_fmt_name[16];
} BavEncInfo;

/* ---- decoding ---- */
int  bav_dec_open(const char *path, int audio_ordinal, BavDecoder **out, char *err, int errlen);
int  bav_dec_info(const BavDecoder *d, BavStreamInfo *info);
/* Reads up to max_frames frames into planes[ch][0..n). Returns n > 0, 0 at EOF, < 0 on error. */
int  bav_dec_read(BavDecoder *d, double **planes, int max_frames);
int64_t bav_dec_frames_out(const BavDecoder *d);
int64_t bav_dec_decode_errors(const BavDecoder *d);
void bav_dec_close(BavDecoder *d);

/* ---- probing ---- */
int  bav_probe_streams(const char *path, BavStreamEntry *entries, int max_entries, char *err, int errlen);

/* ---- encoding ---- */
int  bav_enc_open(const BavEncParams *p, BavEncoder **out, char *err, int errlen);
int  bav_enc_info(const BavEncoder *e, BavEncInfo *info);
int  bav_enc_write(BavEncoder *e, const double *const *planes, int frames);
int  bav_enc_finish(BavEncoder *e, char *err, int errlen);
int64_t bav_enc_frames_in(const BavEncoder *e);
void bav_enc_free(BavEncoder *e);

/* ---- stream copy (no re-encode) ---- */
/* Copies container stream `stream_index` packet-for-packet into a new container. Returns packets copied
 * (>= 0) or < 0 on error. */
int64_t bav_remux_stream(const char *in_path, int stream_index, const char *out_path, const char *format,
                         char *err, int errlen);

/* ---- licence / version report ---- */
const char *bav_license(int lib);        /* 0 avutil, 1 avcodec, 2 avformat */
const char *bav_configuration(void);
unsigned    bav_version(int lib);
int         bav_has_encoder(const char *name);

void bav_strerror(int code, char *buf, int buflen);

#ifdef __cplusplus
}
#endif
#endif
