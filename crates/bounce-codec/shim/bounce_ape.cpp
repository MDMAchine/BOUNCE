/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

/* BOUNCE <-> Monkey's Audio SDK (BSD-3-Clause) encoder boundary. Interleaved little-endian PCM in,
 * .ape file out. Decoding APE goes through FFmpeg's LGPL `ape` decoder like every other format. */

#include "All.h"
#include "MACLib.h"
#include "IAPEIO.h"

using namespace APE;

extern "C" {

void *bape_open(const wchar_t *path, int sample_rate, int channels, int bits, int level, int *err)
{
    int e = 0;
    IAPECompress *c = CreateIAPECompress(&e);
    if (!c) {
        *err = e ? e : -1;
        return nullptr;
    }
    WAVEFORMATEX wfe;
    FillWaveFormatEx(&wfe, WAVE_FORMAT_PCM, sample_rate, bits, channels);
    e = c->Start(path, &wfe, false, APE_MAX_AUDIO_BYTES_UNKNOWN, level, APE_NULL,
                 APE_CREATE_WAV_HEADER_ON_DECOMPRESSION);
    if (e != APE_ERROR_SUCCESS) {
        delete c;
        *err = e;
        return nullptr;
    }
    *err = 0;
    return c;
}

int bape_add(void *h, const unsigned char *data, long long nbytes)
{
    IAPECompress *c = static_cast<IAPECompress *>(h);
    int64 r = c->AddData(const_cast<unsigned char *>(data), static_cast<int64>(nbytes));
    return r == APE_ERROR_SUCCESS ? 0 : static_cast<int>(r);
}

int bape_finish(void *h)
{
    IAPECompress *c = static_cast<IAPECompress *>(h);
    return c->Finish(APE_NULL, 0, 0);
}

void bape_free(void *h)
{
    delete static_cast<IAPECompress *>(h);
}

/* ---- decoding with the SDK's reference decoder (FFmpeg's `ape` decoder cannot read every file the
 * current SDK writes: 24/32-bit and multichannel files from Monkey's Audio 10+ fail or mis-decode). */

struct BapeDec {
    IAPEIO *io;           /* owned here: CAPEInfo borrows it (Assign(pIO, false, false)) */
    IAPEDecompress *dec;
};

/* info[0] sample rate, [1] channels, [2] bits per sample, [3] format flags, [4] block align, [5] version
 * Opened through an explicit IAPEIO because CreateIAPEDecompress(path) only accepts .ape/.mac/.apl
 * names, and BOUNCE verifies outputs while they are still named <target>.bounce.tmp. */
void *bape_dec_open(const wchar_t *path, int *err, int *info, long long *total_blocks)
{
    int e = 0;
    IAPEIO *io = CreateIAPEIO();
    if (!io) {
        *err = -1;
        return nullptr;
    }
    if ((e = io->Open(path, true)) != APE_ERROR_SUCCESS) {
        delete io;
        *err = e;
        return nullptr;
    }
    IAPEDecompress *d = CreateIAPEDecompressEx(io, &e);
    if (!d || e != APE_ERROR_SUCCESS) {
        delete d;
        delete io;
        *err = e ? e : -1;
        return nullptr;
    }
    info[0] = static_cast<int>(d->GetInfo(IAPEDecompress::APE_INFO_SAMPLE_RATE));
    info[1] = static_cast<int>(d->GetInfo(IAPEDecompress::APE_INFO_CHANNELS));
    info[2] = static_cast<int>(d->GetInfo(IAPEDecompress::APE_INFO_BITS_PER_SAMPLE));
    info[3] = static_cast<int>(d->GetInfo(IAPEDecompress::APE_INFO_FORMAT_FLAGS));
    info[4] = static_cast<int>(d->GetInfo(IAPEDecompress::APE_INFO_BLOCK_ALIGN));
    info[5] = static_cast<int>(d->GetInfo(IAPEDecompress::APE_INFO_FILE_VERSION));
    *total_blocks = static_cast<long long>(d->GetInfo(IAPEDecompress::APE_DECOMPRESS_TOTAL_BLOCKS));
    *err = 0;
    return new BapeDec{io, d};
}

/* Returns blocks (frames) read into `buf` (interleaved), 0 at end, < 0 on error. */
int bape_dec_read(void *h, unsigned char *buf, int blocks)
{
    IAPEDecompress *d = static_cast<BapeDec *>(h)->dec;
    int64 got = 0;
    int r = d->GetData(buf, blocks, &got);
    if (r != APE_ERROR_SUCCESS)
        return r > 0 ? -r : (r == 0 ? -1 : r);
    return static_cast<int>(got);
}

void bape_dec_free(void *h)
{
    BapeDec *b = static_cast<BapeDec *>(h);
    delete b->dec;
    delete b->io;
    delete b;
}

} /* extern "C" */
