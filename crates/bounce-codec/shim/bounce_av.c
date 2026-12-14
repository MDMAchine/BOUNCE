/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

#include "bounce_av.h"

#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/audio_fifo.h>
#include <libavutil/avutil.h>
#include <libavutil/channel_layout.h>
#include <libavutil/dict.h>
#include <libavutil/error.h>
#include <libavutil/mem.h>
#include <libavutil/opt.h>

#include <math.h>
#include <stdio.h>
#include <string.h>

/* ------------------------------------------------------------------ helpers */

static void set_err(char *err, int errlen, const char *what, int code)
{
    char buf[AV_ERROR_MAX_STRING_SIZE] = {0};
    if (!err || errlen <= 0)
        return;
    if (code)
        av_strerror(code, buf, sizeof buf);
    snprintf(err, (size_t)errlen, "%s%s%s", what, code ? ": " : "", buf);
}

void bav_strerror(int code, char *buf, int buflen)
{
    if (buf && buflen > 0)
        av_strerror(code, buf, (size_t)buflen);
}

static void copy_str(char *dst, size_t cap, const char *src)
{
    if (!dst || cap == 0)
        return;
    if (!src)
        src = "";
    snprintf(dst, cap, "%s", src);
}

/* Round-half-to-even without a CRT call (nearbyint is a library call on MSVC). Exact for |v| < 2^51,
 * which covers every integer sample format we write. Requires strict FP (no /fp:fast). */
static inline double fast_round(double v)
{
    const double magic = 6755399441055744.0; /* 1.5 * 2^52 */
    return (v + magic) - magic;
}

/* Converts nb samples of one channel from an AVFrame-style buffer to double. Exact for every
 * integer and float format: int16/2^15, int32/2^31, u8 via (v-128)/2^7, float widened. The scale
 * factors are exact powers of two, so multiplying by the reciprocal is bit-identical to dividing. */
static void to_double(enum AVSampleFormat fmt, const uint8_t *const *data, int ch, int channels, int nb,
                      double *dst)
{
    int planar = av_sample_fmt_is_planar(fmt);
    enum AVSampleFormat pf = av_get_packed_sample_fmt(fmt);
    int i;
    for (i = 0; i < nb; i++) {
        const uint8_t *base = planar ? data[ch] : data[0];
        size_t idx = planar ? (size_t)i : (size_t)i * (size_t)channels + (size_t)ch;
        switch (pf) {
        case AV_SAMPLE_FMT_U8:  dst[i] = ((double)base[idx] - 128.0) * (1.0 / 128.0); break;
        case AV_SAMPLE_FMT_S16: dst[i] = (double)((const int16_t *)base)[idx] * (1.0 / 32768.0); break;
        case AV_SAMPLE_FMT_S32: dst[i] = (double)((const int32_t *)base)[idx] * (1.0 / 2147483648.0); break;
        case AV_SAMPLE_FMT_S64: dst[i] = (double)((const int64_t *)base)[idx] * (1.0 / 9223372036854775808.0); break;
        case AV_SAMPLE_FMT_FLT: dst[i] = (double)((const float *)base)[idx]; break;
        case AV_SAMPLE_FMT_DBL: dst[i] = ((const double *)base)[idx]; break;
        default: dst[i] = 0.0; break;
        }
    }
}

/* Converts double to the encoder's sample format. Integer paths round-to-nearest and clamp; the
 * Rust side has already quantised (and dithered) onto the target grid, so this is exact there. */
static void from_double(enum AVSampleFormat fmt, uint8_t **data, int ch, int channels, int nb,
                        const double *src)
{
    int planar = av_sample_fmt_is_planar(fmt);
    enum AVSampleFormat pf = av_get_packed_sample_fmt(fmt);
    int i;
    for (i = 0; i < nb; i++) {
        uint8_t *base = planar ? data[ch] : data[0];
        size_t idx = planar ? (size_t)i : (size_t)i * (size_t)channels + (size_t)ch;
        double x = src[i];
        switch (pf) {
        case AV_SAMPLE_FMT_U8: {
            double v = fast_round(x * 128.0) + 128.0;
            base[idx] = (uint8_t)(v < 0 ? 0 : v > 255 ? 255 : v);
            break;
        }
        case AV_SAMPLE_FMT_S16: {
            double v = fast_round(x * 32768.0);
            ((int16_t *)base)[idx] = (int16_t)(v < -32768.0 ? -32768.0 : v > 32767.0 ? 32767.0 : v);
            break;
        }
        case AV_SAMPLE_FMT_S32: {
            double v = fast_round(x * 2147483648.0);
            ((int32_t *)base)[idx] =
                (int32_t)(v < -2147483648.0 ? -2147483648.0 : v > 2147483647.0 ? 2147483647.0 : v);
            break;
        }
        case AV_SAMPLE_FMT_FLT: ((float *)base)[idx] = (float)x; break;
        case AV_SAMPLE_FMT_DBL: ((double *)base)[idx] = x; break;
        default: break;
        }
    }
}

static int sample_kind_of(enum AVSampleFormat fmt)
{
    enum AVSampleFormat pf = av_get_packed_sample_fmt(fmt);
    if (pf == AV_SAMPLE_FMT_FLT)
        return 1;
    if (pf == AV_SAMPLE_FMT_DBL)
        return 2;
    return 0;
}

/* ------------------------------------------------------------------ decoder */

struct BavDecoder {
    AVFormatContext *fmt;
    AVCodecContext *ctx;
    AVPacket *pkt;
    AVFrame *frame;
    AVAudioFifo *fifo;
    double **scratch;
    int scratch_cap;
    int stream_index;
    int audio_count;
    int channels;
    int eof_demux;
    int eof_dec;
    int64_t frames_out;
    int64_t decode_errors;
};

static int ensure_scratch(double ***scratch, int *cap, int channels, int nb)
{
    int c;
    if (*scratch && *cap >= nb)
        return 0;
    if (*scratch) {
        for (c = 0; c < channels; c++)
            av_free((*scratch)[c]);
        av_free(*scratch);
    }
    *scratch = av_calloc((size_t)channels, sizeof(double *));
    if (!*scratch)
        return AVERROR(ENOMEM);
    for (c = 0; c < channels; c++) {
        (*scratch)[c] = av_malloc_array((size_t)nb, sizeof(double));
        if (!(*scratch)[c])
            return AVERROR(ENOMEM);
    }
    *cap = nb;
    return 0;
}

static void free_scratch(double **scratch, int channels)
{
    int c;
    if (!scratch)
        return;
    for (c = 0; c < channels; c++)
        av_free(scratch[c]);
    av_free(scratch);
}

int bav_dec_open(const char *path, int audio_ordinal, BavDecoder **out, char *err, int errlen)
{
    BavDecoder *d;
    const AVCodec *codec = NULL;
    AVStream *st;
    unsigned i;
    int ret, seen = 0;

    *out = NULL;
    d = av_mallocz(sizeof *d);
    if (!d)
        return AVERROR(ENOMEM);
    d->stream_index = -1;

    if ((ret = avformat_open_input(&d->fmt, path, NULL, NULL)) < 0) {
        set_err(err, errlen, "open input", ret);
        goto fail;
    }
    if ((ret = avformat_find_stream_info(d->fmt, NULL)) < 0) {
        set_err(err, errlen, "find stream info", ret);
        goto fail;
    }
    for (i = 0; i < d->fmt->nb_streams; i++) {
        if (d->fmt->streams[i]->codecpar->codec_type == AVMEDIA_TYPE_AUDIO) {
            if (audio_ordinal >= 0 && seen == audio_ordinal)
                d->stream_index = (int)i;
            seen++;
        }
    }
    d->audio_count = seen;
    if (audio_ordinal < 0) {
        ret = av_find_best_stream(d->fmt, AVMEDIA_TYPE_AUDIO, -1, -1, NULL, 0);
        d->stream_index = ret;
    }
    if (d->stream_index < 0) {
        ret = AVERROR_STREAM_NOT_FOUND;
        set_err(err, errlen, "no such audio stream", ret);
        goto fail;
    }
    for (i = 0; i < d->fmt->nb_streams; i++)
        if ((int)i != d->stream_index)
            d->fmt->streams[i]->discard = AVDISCARD_ALL;
    st = d->fmt->streams[d->stream_index];
    codec = avcodec_find_decoder(st->codecpar->codec_id);
    if (!codec) {
        ret = AVERROR_DECODER_NOT_FOUND;
        set_err(err, errlen, "no decoder for this codec in BOUNCE's FFmpeg build", ret);
        goto fail;
    }
    d->ctx = avcodec_alloc_context3(codec);
    if (!d->ctx) {
        ret = AVERROR(ENOMEM);
        goto fail;
    }
    if ((ret = avcodec_parameters_to_context(d->ctx, st->codecpar)) < 0) {
        set_err(err, errlen, "codec parameters", ret);
        goto fail;
    }
    d->ctx->pkt_timebase = st->time_base; /* needed for gapless skip-samples handling */
    if ((ret = avcodec_open2(d->ctx, codec, NULL)) < 0) {
        set_err(err, errlen, "open decoder", ret);
        goto fail;
    }
    d->channels = d->ctx->ch_layout.nb_channels;
    if (d->channels <= 0 || d->ctx->sample_rate <= 0) {
        ret = AVERROR_INVALIDDATA;
        set_err(err, errlen, "stream has no channels or sample rate", ret);
        goto fail;
    }
    d->pkt = av_packet_alloc();
    d->frame = av_frame_alloc();
    d->fifo = av_audio_fifo_alloc(AV_SAMPLE_FMT_DBLP, d->channels, 16384);
    if (!d->pkt || !d->frame || !d->fifo) {
        ret = AVERROR(ENOMEM);
        goto fail;
    }
    *out = d;
    return 0;
fail:
    bav_dec_close(d);
    return ret < 0 ? ret : AVERROR_UNKNOWN;
}

int bav_dec_info(const BavDecoder *d, BavStreamInfo *info)
{
    const AVStream *st;
    const AVCodecDescriptor *desc;
    memset(info, 0, sizeof *info);
    if (!d)
        return AVERROR(EINVAL);
    st = d->fmt->streams[d->stream_index];
    info->sample_rate = d->ctx->sample_rate;
    info->channels = d->channels;
    info->channel_mask =
        d->ctx->ch_layout.order == AV_CHANNEL_ORDER_NATIVE ? d->ctx->ch_layout.u.mask : 0;
    info->total_frames_est = -1;
    if (st->duration != AV_NOPTS_VALUE && st->duration > 0)
        info->total_frames_est = av_rescale_q(st->duration, st->time_base, (AVRational){1, d->ctx->sample_rate});
    else if (d->fmt->duration != AV_NOPTS_VALUE && d->fmt->duration > 0)
        info->total_frames_est = av_rescale(d->fmt->duration, d->ctx->sample_rate, AV_TIME_BASE);
    info->bits_per_raw = d->ctx->bits_per_raw_sample;
    if (info->bits_per_raw == 0)
        info->bits_per_raw = st->codecpar->bits_per_raw_sample;
    if (info->bits_per_raw == 0)
        info->bits_per_raw = st->codecpar->bits_per_coded_sample;
    info->sample_kind = sample_kind_of(d->ctx->sample_fmt);
    desc = avcodec_descriptor_get(d->ctx->codec_id);
    if (desc) {
        info->is_lossless = (desc->props & AV_CODEC_PROP_LOSSLESS) ? 1 : 0;
        info->is_lossy = (desc->props & AV_CODEC_PROP_LOSSY) ? 1 : 0;
    }
    info->stream_index = d->stream_index;
    info->audio_stream_count = d->audio_count;
    info->bit_rate = st->codecpar->bit_rate ? st->codecpar->bit_rate : d->fmt->bit_rate;
    copy_str(info->codec_name, sizeof info->codec_name, d->ctx->codec ? d->ctx->codec->name : "");
    copy_str(info->format_name, sizeof info->format_name, d->fmt->iformat ? d->fmt->iformat->name : "");
    return 0;
}

static int dec_push_frame(BavDecoder *d)
{
    int c, ret, nb = d->frame->nb_samples;
    if (d->frame->ch_layout.nb_channels != d->channels)
        return AVERROR_INPUT_CHANGED;
    if (nb <= 0)
        return 0;
    if ((ret = ensure_scratch(&d->scratch, &d->scratch_cap, d->channels, nb)) < 0)
        return ret;
    for (c = 0; c < d->channels; c++)
        to_double((enum AVSampleFormat)d->frame->format, (const uint8_t *const *)d->frame->extended_data, c,
                  d->channels, nb, d->scratch[c]);
    ret = av_audio_fifo_write(d->fifo, (void **)d->scratch, nb);
    return ret < 0 ? ret : 0;
}

/* One step of the decode state machine: produces >= 0 frames into the FIFO or sets eof_dec. */
static int dec_pump(BavDecoder *d)
{
    int ret;
    for (;;) {
        ret = avcodec_receive_frame(d->ctx, d->frame);
        if (ret >= 0) {
            ret = dec_push_frame(d);
            av_frame_unref(d->frame);
            return ret;
        }
        if (ret == AVERROR_EOF) {
            d->eof_dec = 1;
            return 0;
        }
        if (ret != AVERROR(EAGAIN)) {
            /* Corrupt frame: count it and keep going (tolerant decode, reported to caller). */
            d->decode_errors++;
            if (d->decode_errors > 1000)
                return ret;
            continue;
        }
        if (d->eof_demux)
            return AVERROR_BUG;
        for (;;) {
            ret = av_read_frame(d->fmt, d->pkt);
            if (ret == AVERROR_EOF) {
                d->eof_demux = 1;
                avcodec_send_packet(d->ctx, NULL);
                break;
            }
            if (ret < 0)
                return ret;
            if (d->pkt->stream_index != d->stream_index) {
                av_packet_unref(d->pkt);
                continue;
            }
            ret = avcodec_send_packet(d->ctx, d->pkt);
            av_packet_unref(d->pkt);
            if (ret < 0 && ret != AVERROR(EAGAIN)) {
                d->decode_errors++;
                if (d->decode_errors > 1000)
                    return ret;
                continue;
            }
            break;
        }
    }
}

int bav_dec_read(BavDecoder *d, double **planes, int max_frames)
{
    int ret, n;
    if (!d || max_frames <= 0)
        return AVERROR(EINVAL);
    while (av_audio_fifo_size(d->fifo) < max_frames && !d->eof_dec) {
        if ((ret = dec_pump(d)) < 0)
            return ret;
    }
    n = av_audio_fifo_size(d->fifo);
    if (n > max_frames)
        n = max_frames;
    if (n <= 0)
        return 0;
    ret = av_audio_fifo_read(d->fifo, (void **)planes, n);
    if (ret < 0)
        return ret;
    d->frames_out += ret;
    return ret;
}

int64_t bav_dec_frames_out(const BavDecoder *d) { return d ? d->frames_out : 0; }
int64_t bav_dec_decode_errors(const BavDecoder *d) { return d ? d->decode_errors : 0; }

void bav_dec_close(BavDecoder *d)
{
    if (!d)
        return;
    free_scratch(d->scratch, d->channels);
    av_audio_fifo_free(d->fifo);
    av_frame_free(&d->frame);
    av_packet_free(&d->pkt);
    avcodec_free_context(&d->ctx);
    avformat_close_input(&d->fmt);
    av_free(d);
}

/* ------------------------------------------------------------------ probing */

int bav_probe_streams(const char *path, BavStreamEntry *entries, int max_entries, char *err, int errlen)
{
    AVFormatContext *fmt = NULL;
    unsigned i;
    int ret, n = 0;
    if ((ret = avformat_open_input(&fmt, path, NULL, NULL)) < 0) {
        set_err(err, errlen, "open input", ret);
        return ret;
    }
    if ((ret = avformat_find_stream_info(fmt, NULL)) < 0) {
        set_err(err, errlen, "find stream info", ret);
        avformat_close_input(&fmt);
        return ret;
    }
    for (i = 0; i < fmt->nb_streams && n < max_entries; i++) {
        const AVStream *st = fmt->streams[i];
        const AVDictionaryEntry *t;
        BavStreamEntry *e = &entries[n++];
        memset(e, 0, sizeof *e);
        e->stream_index = (int)i;
        e->is_audio = st->codecpar->codec_type == AVMEDIA_TYPE_AUDIO;
        e->sample_rate = st->codecpar->sample_rate;
        e->channels = st->codecpar->ch_layout.nb_channels;
        e->bit_rate = st->codecpar->bit_rate;
        copy_str(e->codec_name, sizeof e->codec_name, avcodec_get_name(st->codecpar->codec_id));
        if ((t = av_dict_get(st->metadata, "language", NULL, 0)))
            copy_str(e->language, sizeof e->language, t->value);
        if ((t = av_dict_get(st->metadata, "title", NULL, 0)))
            copy_str(e->title, sizeof e->title, t->value);
    }
    ret = (int)fmt->nb_streams;
    avformat_close_input(&fmt);
    return n < ret ? n : ret;
}

/* ------------------------------------------------------------------ encoder */

struct BavEncoder {
    AVFormatContext *fmt;
    AVCodecContext *ctx;
    AVStream *st;
    AVFrame *frame;
    AVPacket *pkt;
    AVAudioFifo *fifo;
    double **scratch;
    int scratch_cap;
    int frame_size;
    int fixed_frame;
    int small_last_ok;
    int channels;
    int64_t pts;
    int64_t frames_in;
    int header_written;
};

/* Ranks the encoder's supported sample formats against what the job asked for. Lower is better. */
static int fmt_rank(enum AVSampleFormat f, int kind, int bits)
{
    enum AVSampleFormat p = av_get_packed_sample_fmt(f);
    if (kind == 0) { /* integer of `bits` */
        if (bits <= 16) {
            if (p == AV_SAMPLE_FMT_S16) return 0;
            if (p == AV_SAMPLE_FMT_S32) return 1;
        } else {
            if (p == AV_SAMPLE_FMT_S32) return 0;
        }
        if (p == AV_SAMPLE_FMT_FLT) return 5;
        if (p == AV_SAMPLE_FMT_DBL) return 6;
        return 100;
    }
    if (kind == 1) {
        if (p == AV_SAMPLE_FMT_FLT) return 0;
        if (p == AV_SAMPLE_FMT_DBL) return 1;
        return 100;
    }
    if (kind == 2) {
        if (p == AV_SAMPLE_FMT_DBL) return 0;
        return 100;
    }
    /* encoder's choice: prefer float, then the widest int */
    if (p == AV_SAMPLE_FMT_FLT) return 0;
    if (p == AV_SAMPLE_FMT_DBL) return 1;
    if (p == AV_SAMPLE_FMT_S32) return 2;
    if (p == AV_SAMPLE_FMT_S16) return 3;
    return 50;
}

static int choose_sample_fmt(AVCodecContext *ctx, const AVCodec *codec, int kind, int bits,
                             enum AVSampleFormat *out)
{
    const void *cfg = NULL;
    int n = 0, i, best = 1000, ret;
    ret = avcodec_get_supported_config(ctx, codec, AV_CODEC_CONFIG_SAMPLE_FORMAT, 0, &cfg, &n);
    if (ret < 0)
        return ret;
    if (!cfg || n <= 0) { /* "any" */
        *out = kind == 1 ? AV_SAMPLE_FMT_FLT : kind == 2 ? AV_SAMPLE_FMT_DBL
             : bits <= 16 ? AV_SAMPLE_FMT_S16 : AV_SAMPLE_FMT_S32;
        return 0;
    }
    for (i = 0; i < n; i++) {
        enum AVSampleFormat f = ((const enum AVSampleFormat *)cfg)[i];
        int r = fmt_rank(f, kind, bits);
        if (r < best) {
            best = r;
            *out = f;
        }
    }
    return best >= 100 ? AVERROR(EINVAL) : 0;
}

static int parse_metadata(AVDictionary **dict, const char *md)
{
    const char *p = md;
    while (p && *p) {
        const char *ks = p, *ke = strchr(p, '\x1f'), *ve;
        char *k, *v;
        if (!ke)
            return AVERROR(EINVAL);
        ve = strchr(ke + 1, '\x1e');
        if (!ve)
            ve = ke + 1 + strlen(ke + 1);
        k = av_strndup(ks, (size_t)(ke - ks));
        v = av_strndup(ke + 1, (size_t)(ve - ke - 1));
        if (!k || !v) {
            av_free(k);
            av_free(v);
            return AVERROR(ENOMEM);
        }
        av_dict_set(dict, k, v, AV_DICT_DONT_STRDUP_KEY | AV_DICT_DONT_STRDUP_VAL);
        p = *ve ? ve + 1 : ve;
    }
    return 0;
}

static int leftover_opts(AVDictionary *d, const char *what, char *err, int errlen)
{
    const AVDictionaryEntry *t = av_dict_iterate(d, NULL);
    if (t) {
        char buf[256];
        snprintf(buf, sizeof buf, "unknown %s option '%s'", what, t->key);
        set_err(err, errlen, buf, 0);
        return AVERROR_OPTION_NOT_FOUND;
    }
    return 0;
}

int bav_enc_open(const BavEncParams *p, BavEncoder **out, char *err, int errlen)
{
    BavEncoder *e;
    const AVOutputFormat *of;
    const AVCodec *codec;
    AVDictionary *copts = NULL, *fopts = NULL;
    enum AVSampleFormat sf = AV_SAMPLE_FMT_NONE;
    int ret;

    *out = NULL;
    e = av_mallocz(sizeof *e);
    if (!e)
        return AVERROR(ENOMEM);
    e->channels = p->channels;

    of = av_guess_format(p->format, NULL, NULL);
    if (!of) {
        ret = AVERROR_MUXER_NOT_FOUND;
        set_err(err, errlen, "muxer not in BOUNCE's FFmpeg build", ret);
        goto fail;
    }
    if ((ret = avformat_alloc_output_context2(&e->fmt, of, NULL, p->path)) < 0) {
        set_err(err, errlen, "alloc output", ret);
        goto fail;
    }
    codec = avcodec_find_encoder_by_name(p->codec);
    if (!codec) {
        ret = AVERROR_ENCODER_NOT_FOUND;
        set_err(err, errlen, "encoder not in BOUNCE's FFmpeg build", ret);
        goto fail;
    }
    e->ctx = avcodec_alloc_context3(codec);
    if (!e->ctx) {
        ret = AVERROR(ENOMEM);
        goto fail;
    }
    e->ctx->sample_rate = p->sample_rate;
    if (p->channel_mask)
        ret = av_channel_layout_from_mask(&e->ctx->ch_layout, p->channel_mask);
    else {
        av_channel_layout_default(&e->ctx->ch_layout, p->channels);
        ret = 0;
    }
    if (ret < 0 || e->ctx->ch_layout.nb_channels != p->channels) {
        ret = AVERROR(EINVAL);
        set_err(err, errlen, "channel layout", ret);
        goto fail;
    }
    if ((ret = choose_sample_fmt(e->ctx, codec, p->sample_kind, p->bits, &sf)) < 0) {
        set_err(err, errlen, "encoder cannot take the requested sample format", ret);
        goto fail;
    }
    e->ctx->sample_fmt = sf;
    if (p->sample_kind == 0 && av_get_packed_sample_fmt(sf) == AV_SAMPLE_FMT_S32)
        e->ctx->bits_per_raw_sample = p->bits;
    e->ctx->time_base = (AVRational){1, p->sample_rate};
    if (p->bit_rate > 0)
        e->ctx->bit_rate = p->bit_rate;
    if (p->vbr_quality >= 0) {
        e->ctx->flags |= AV_CODEC_FLAG_QSCALE;
        e->ctx->global_quality = (int)lrint(p->vbr_quality * FF_QP2LAMBDA);
    }
    if (p->compression_level >= 0)
        e->ctx->compression_level = p->compression_level;
    if (e->fmt->oformat->flags & AVFMT_GLOBALHEADER)
        e->ctx->flags |= AV_CODEC_FLAG_GLOBAL_HEADER;

    if (p->codec_opts && *p->codec_opts &&
        (ret = av_dict_parse_string(&copts, p->codec_opts, "=", ":", 0)) < 0) {
        set_err(err, errlen, "codec options", ret);
        goto fail;
    }
    if ((ret = avcodec_open2(e->ctx, codec, &copts)) < 0) {
        set_err(err, errlen, "open encoder", ret);
        goto fail;
    }
    if ((ret = leftover_opts(copts, "codec", err, errlen)) < 0)
        goto fail;
    /* Never let an encoder silently lower the word length we asked for (FFmpeg's FLAC encoder drops
     * 32-bit to 24-bit unless strict=experimental; ALAC only does 16/24). */
    if (p->sample_kind == 0 && e->ctx->bits_per_raw_sample > 0 && e->ctx->bits_per_raw_sample < p->bits) {
        char buf[160];
        snprintf(buf, sizeof buf, "%s would store only %d of the requested %d bits", codec->name,
                 e->ctx->bits_per_raw_sample, p->bits);
        ret = AVERROR(EINVAL);
        set_err(err, errlen, buf, 0);
        goto fail;
    }

    e->st = avformat_new_stream(e->fmt, NULL);
    if (!e->st) {
        ret = AVERROR(ENOMEM);
        goto fail;
    }
    if ((ret = avcodec_parameters_from_context(e->st->codecpar, e->ctx)) < 0)
        goto fail;
    e->st->time_base = e->ctx->time_base;
    if (p->metadata && (ret = parse_metadata(&e->fmt->metadata, p->metadata)) < 0) {
        set_err(err, errlen, "metadata", ret);
        goto fail;
    }
    if ((ret = avio_open(&e->fmt->pb, p->path, AVIO_FLAG_WRITE)) < 0) {
        set_err(err, errlen, "open output file", ret);
        goto fail;
    }
    if (p->format_opts && *p->format_opts &&
        (ret = av_dict_parse_string(&fopts, p->format_opts, "=", ":", 0)) < 0) {
        set_err(err, errlen, "format options", ret);
        goto fail;
    }
    if ((ret = avformat_write_header(e->fmt, &fopts)) < 0) {
        set_err(err, errlen, "write header", ret);
        goto fail;
    }
    e->header_written = 1;
    if ((ret = leftover_opts(fopts, "format", err, errlen)) < 0)
        goto fail;

    e->fixed_frame = !(codec->capabilities & AV_CODEC_CAP_VARIABLE_FRAME_SIZE) && e->ctx->frame_size > 0;
    e->small_last_ok = (codec->capabilities & AV_CODEC_CAP_SMALL_LAST_FRAME) != 0;
    e->frame_size = e->fixed_frame ? e->ctx->frame_size : 4096;
    e->fifo = av_audio_fifo_alloc(AV_SAMPLE_FMT_DBLP, e->channels, e->frame_size * 4);
    e->frame = av_frame_alloc();
    e->pkt = av_packet_alloc();
    if (!e->fifo || !e->frame || !e->pkt) {
        ret = AVERROR(ENOMEM);
        goto fail;
    }
    e->frame->nb_samples = e->frame_size;
    e->frame->format = e->ctx->sample_fmt;
    e->frame->sample_rate = e->ctx->sample_rate;
    if ((ret = av_channel_layout_copy(&e->frame->ch_layout, &e->ctx->ch_layout)) < 0)
        goto fail;
    if ((ret = av_frame_get_buffer(e->frame, 0)) < 0)
        goto fail;
    if ((ret = ensure_scratch(&e->scratch, &e->scratch_cap, e->channels, e->frame_size)) < 0)
        goto fail;

    av_dict_free(&copts);
    av_dict_free(&fopts);
    *out = e;
    return 0;
fail:
    av_dict_free(&copts);
    av_dict_free(&fopts);
    bav_enc_free(e);
    return ret < 0 ? ret : AVERROR_UNKNOWN;
}

int bav_enc_info(const BavEncoder *e, BavEncInfo *info)
{
    memset(info, 0, sizeof *info);
    if (!e)
        return AVERROR(EINVAL);
    info->frame_size = e->frame_size;
    info->initial_padding = e->ctx->initial_padding;
    info->sample_fmt_bits = av_get_bytes_per_sample(e->ctx->sample_fmt) * 8;
    info->sample_fmt_float = sample_kind_of(e->ctx->sample_fmt) != 0;
    copy_str(info->sample_fmt_name, sizeof info->sample_fmt_name, av_get_sample_fmt_name(e->ctx->sample_fmt));
    return 0;
}

static int enc_drain(BavEncoder *e)
{
    int ret;
    for (;;) {
        ret = avcodec_receive_packet(e->ctx, e->pkt);
        if (ret == AVERROR(EAGAIN) || ret == AVERROR_EOF)
            return 0;
        if (ret < 0)
            return ret;
        av_packet_rescale_ts(e->pkt, e->ctx->time_base, e->st->time_base);
        e->pkt->stream_index = e->st->index;
        ret = av_interleaved_write_frame(e->fmt, e->pkt);
        if (ret < 0)
            return ret;
    }
}

static int enc_send(BavEncoder *e, int nb)
{
    int c, ret;
    if ((ret = av_frame_make_writable(e->frame)) < 0)
        return ret;
    if ((ret = av_audio_fifo_read(e->fifo, (void **)e->scratch, nb)) < nb)
        return ret < 0 ? ret : AVERROR_BUG;
    e->frame->nb_samples = nb;
    for (c = 0; c < e->channels; c++)
        from_double((enum AVSampleFormat)e->frame->format, e->frame->extended_data, c, e->channels, nb,
                    e->scratch[c]);
    e->frame->pts = e->pts;
    e->pts += nb;
    if ((ret = avcodec_send_frame(e->ctx, e->frame)) < 0)
        return ret;
    return enc_drain(e);
}

int bav_enc_write(BavEncoder *e, const double *const *planes, int frames)
{
    int ret;
    if (!e || frames < 0)
        return AVERROR(EINVAL);
    if (frames == 0)
        return 0;
    if ((ret = av_audio_fifo_write(e->fifo, (void **)planes, frames)) < frames)
        return ret < 0 ? ret : AVERROR_BUG;
    e->frames_in += frames;
    while (av_audio_fifo_size(e->fifo) >= e->frame_size)
        if ((ret = enc_send(e, e->frame_size)) < 0)
            return ret;
    return 0;
}

int bav_enc_finish(BavEncoder *e, char *err, int errlen)
{
    int ret, rem;
    if (!e)
        return AVERROR(EINVAL);
    rem = av_audio_fifo_size(e->fifo);
    if (rem > 0) {
        if (e->fixed_frame && !e->small_last_ok) {
            /* Encoder needs whole frames: pad with silence. Recorded by frames_in staying unpadded. */
            int c, pad = e->frame_size - rem;
            for (c = 0; c < e->channels; c++)
                memset(e->scratch[c], 0, sizeof(double) * (size_t)pad);
            if ((ret = av_audio_fifo_write(e->fifo, (void **)e->scratch, pad)) < pad) {
                set_err(err, errlen, "pad last frame", ret);
                return ret < 0 ? ret : AVERROR_BUG;
            }
            rem = e->frame_size;
        }
        if ((ret = enc_send(e, rem)) < 0) {
            set_err(err, errlen, "encode last frame", ret);
            return ret;
        }
    }
    if ((ret = avcodec_send_frame(e->ctx, NULL)) < 0 && ret != AVERROR_EOF) {
        set_err(err, errlen, "flush encoder", ret);
        return ret;
    }
    if ((ret = enc_drain(e)) < 0) {
        set_err(err, errlen, "drain encoder", ret);
        return ret;
    }
    if ((ret = av_write_trailer(e->fmt)) < 0) {
        set_err(err, errlen, "write trailer", ret);
        return ret;
    }
    e->header_written = 0;
    if ((ret = avio_closep(&e->fmt->pb)) < 0) {
        set_err(err, errlen, "close output", ret);
        return ret;
    }
    return 0;
}

int64_t bav_enc_frames_in(const BavEncoder *e) { return e ? e->frames_in : 0; }

void bav_enc_free(BavEncoder *e)
{
    if (!e)
        return;
    free_scratch(e->scratch, e->channels);
    av_audio_fifo_free(e->fifo);
    av_frame_free(&e->frame);
    av_packet_free(&e->pkt);
    avcodec_free_context(&e->ctx);
    if (e->fmt) {
        if (e->fmt->pb)
            avio_closep(&e->fmt->pb);
        avformat_free_context(e->fmt);
    }
    av_free(e);
}

/* ------------------------------------------------------------------ remux */

int64_t bav_remux_stream(const char *in_path, int stream_index, const char *out_path, const char *format,
                         char *err, int errlen)
{
    AVFormatContext *in = NULL, *outc = NULL;
    AVStream *ist, *ost;
    AVPacket *pkt = NULL;
    const AVOutputFormat *of;
    int64_t copied = 0;
    unsigned i;
    int ret;

    if ((ret = avformat_open_input(&in, in_path, NULL, NULL)) < 0) {
        set_err(err, errlen, "open input", ret);
        return ret;
    }
    if ((ret = avformat_find_stream_info(in, NULL)) < 0) {
        set_err(err, errlen, "find stream info", ret);
        goto end;
    }
    if (stream_index < 0 || (unsigned)stream_index >= in->nb_streams ||
        in->streams[stream_index]->codecpar->codec_type != AVMEDIA_TYPE_AUDIO) {
        ret = AVERROR_STREAM_NOT_FOUND;
        set_err(err, errlen, "not an audio stream index", ret);
        goto end;
    }
    for (i = 0; i < in->nb_streams; i++)
        if ((int)i != stream_index)
            in->streams[i]->discard = AVDISCARD_ALL;
    ist = in->streams[stream_index];
    of = av_guess_format(format, NULL, NULL);
    if (!of) {
        ret = AVERROR_MUXER_NOT_FOUND;
        set_err(err, errlen, "muxer not in BOUNCE's FFmpeg build", ret);
        goto end;
    }
    if ((ret = avformat_alloc_output_context2(&outc, of, NULL, out_path)) < 0) {
        set_err(err, errlen, "alloc output", ret);
        goto end;
    }
    if (avformat_query_codec(of, ist->codecpar->codec_id, FF_COMPLIANCE_NORMAL) != 1) {
        ret = AVERROR(EINVAL);
        set_err(err, errlen, "this container cannot hold that codec without re-encoding", ret);
        goto end;
    }
    ost = avformat_new_stream(outc, NULL);
    if (!ost) {
        ret = AVERROR(ENOMEM);
        goto end;
    }
    if ((ret = avcodec_parameters_copy(ost->codecpar, ist->codecpar)) < 0)
        goto end;
    ost->codecpar->codec_tag = 0;
    ost->time_base = ist->time_base;
    av_dict_copy(&ost->metadata, ist->metadata, 0);
    av_dict_copy(&outc->metadata, in->metadata, 0);
    if ((ret = avio_open(&outc->pb, out_path, AVIO_FLAG_WRITE)) < 0) {
        set_err(err, errlen, "open output file", ret);
        goto end;
    }
    if ((ret = avformat_write_header(outc, NULL)) < 0) {
        set_err(err, errlen, "write header", ret);
        goto end;
    }
    pkt = av_packet_alloc();
    if (!pkt) {
        ret = AVERROR(ENOMEM);
        goto end;
    }
    while ((ret = av_read_frame(in, pkt)) >= 0) {
        if (pkt->stream_index != stream_index) {
            av_packet_unref(pkt);
            continue;
        }
        av_packet_rescale_ts(pkt, ist->time_base, ost->time_base);
        pkt->stream_index = 0;
        pkt->pos = -1;
        if ((ret = av_interleaved_write_frame(outc, pkt)) < 0) {
            set_err(err, errlen, "write packet", ret);
            goto end;
        }
        copied++;
    }
    if (ret != AVERROR_EOF) {
        set_err(err, errlen, "read packet", ret);
        goto end;
    }
    if ((ret = av_write_trailer(outc)) < 0) {
        set_err(err, errlen, "write trailer", ret);
        goto end;
    }
    ret = 0;
end:
    av_packet_free(&pkt);
    if (outc) {
        if (outc->pb)
            avio_closep(&outc->pb);
        avformat_free_context(outc);
    }
    avformat_close_input(&in);
    return ret < 0 ? ret : copied;
}

/* ------------------------------------------------------------------ licence */

const char *bav_license(int lib)
{
    switch (lib) {
    case 0: return avutil_license();
    case 1: return avcodec_license();
    case 2: return avformat_license();
    default: return "";
    }
}

const char *bav_configuration(void) { return avcodec_configuration(); }

unsigned bav_version(int lib)
{
    switch (lib) {
    case 0: return avutil_version();
    case 1: return avcodec_version();
    case 2: return avformat_version();
    default: return 0;
    }
}

int bav_has_encoder(const char *name) { return avcodec_find_encoder_by_name(name) != NULL; }
