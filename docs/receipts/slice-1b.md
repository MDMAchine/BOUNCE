# Slice 1b receipt: streaming fan-out, lossy encoders, gapless, video stream copy (2026-12-13)

## Fail-first evidence
| Test | RED | GREEN |
|---|---|---|
| `gapless_exact_length_and_alignment` | before the MP4 fix-up: `aac_native_256: slack 349`, `no iTunSMPB atom` (same for aac_mf) | all 6 formats exact (table below) |
| `teeth_mp3_without_lame_tag_is_not_gapless` | (teeth) MP3 without the LAME tag decodes 101376 for 100003 frames (slack 1373) | proves the length check bites |
| `stream_copy_is_packet_identical` | copy not implemented (re-encoded): source sha256 `cae211ec...` vs output `94933485...` | identical sha256 for AAC->M4A, AAC->MKA, FLAC->FLAC |
| `fanout_decodes_once_with_bounded_memory` | engine sabotaged to keep decoded chunks: **peak WS 2751.2 MB**, then `peak working set over 64 MB` | **24.1 MB peak on a 1 GB source**, 1 decode pass |
| `stream_picker_lists_tracks`, `transcode_picked_stream_exact`, `lossy_tone_fidelity_and_bitrate` | feature-complete from the 1a shim; these are guards | green |

## Gapless (100,003-frame odd-length program material; oracle = separate ffmpeg.exe)
| Case | Oracle decoded | Lag | Notes |
|---|---|---|---|
| MP3 CBR 320 | 100003 | 0 | LAME/Xing tag (delay+padding) |
| MP3 VBR V0 | 100003 | 0 | |
| Opus 160k | 100003 | 0 | OpusHead pre-skip + end granule |
| Vorbis q6 | 100003 | 0 | end granule |
| AAC native 256k | 100352 = 100003 + 349 pad | 0 | iTunSMPB (1024, 349, 100003); elst (100003, 1024); **BOUNCE decoder: 100003, lag 0** |
| AAC Media Foundation 192k | 100352 = 100003 + 349 pad | 0 | iTunSMPB (0, 349, 100003); elst (100003, 0); **BOUNCE decoder: 100003, lag 0** |

**FFmpeg limitation found (not a BOUNCE defect):** FFmpeg's MP4 demuxer trims the AAC *priming* from the
edit list / iTunSMPB but never the *end padding* (mov.c has `start_pad` only). BOUNCE therefore:
- writes a sample-exact edit list (`movie_timescale` = sample rate; elst duration patched to the exact
  length) plus `iTunSMPB`, which Apple, foobar2000 and others honour;
- caps its OWN decoder at the edit-list length (`open_input`), so BOUNCE->BOUNCE round trips are exact.

The test proves the metadata is true: the oracle decodes exactly source + the iTunSMPB padding value.

## Lossy encoder fidelity (1 kHz, -6 dBFS tone, oracle decode)
| Encoder | Level error | THD+N (20 Hz-16 kHz) | Rate |
|---|---|---|---|
| LAME CBR 320 | 0.000 dB | -81.9 dB | 326.1 kb/s |
| LAME VBR V2 | 0.001 dB | -55.8 dB | 39.7 kb/s (pure tone) |
| AAC native 256k | -0.001 dB | -67.0 dB | 202.3 kb/s |
| AAC Media Foundation 192k | -0.002 dB | -63.6 dB | 196.2 kb/s |
| Opus 160k | 0.002 dB | -46.9 dB | 213.0 kb/s |
| Vorbis q6 | 0.063 dB | -46.1 dB | 32.4 kb/s |
| AC3 384k | 0.000 dB | -88.7 dB | 384.0 kb/s |

## Fan-out throughput (1 GB, 48 kHz/24-bit, 62 min)
One decode feeds three outputs: a 24-bit WAV master, a 16-bit FLAC and a 320k MP3, each re-decoded for length
verification. That took 93.9 s = **39.6x realtime for the whole 3-output job** at BelowNormal priority,
affinity 0xFF00 (8 threads), peak working set 24.1 MB.

## Video stream copy
Fixture MKV: mpeg4 video + FLAC "eng" + AAC "jpn". `probe_streams` lists all three with languages.
`--copy` remuxes packet-for-packet, and the copy-verify decodes both the source track and the copy raw
(no container trims) and compares sample hashes. Copy verify uses raw decodes on purpose: the M4A edit
list carries an end trim the MKV source could not express (221161 vs 221184 frames). The tests caught
that interaction.
