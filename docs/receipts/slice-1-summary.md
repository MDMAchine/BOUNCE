# Slice 1 summary: `bounce-cli` green (2026-12-13)

Commits (local only, author MDMAchine, nothing pushed):

| Commit | Contents |
|---|---|
| `b45ea23` | Phase 0.5: toolchain + LGPL stack + licence gate |
| `14cb259` | 1a: codec core, atomic writer, CLI |
| `7084a78` | 1b: lossy, gapless, stream copy, fan-out |
| `157f622` | 1c: SRC + dither |
| `4e7bfaf` | 1d: loudness, true peak, limiter, RG2 |
| this commit | 1e: diagnostics, guard, DSD, perf pass |

Full suite: **17 suites, 41 tests passed, 0 failed**, plus 1 opt-in (4.6 GB RF64) run separately and passed.
Every test was seen failing first (stub, sabotage or pre-wiring run); the per-slice receipts have the red/green numbers.
Oracle = the dev box's separate GPL ffmpeg.exe (child process, never linked or shipped), plus the
Monkey's Audio SDK reference decoder for APE.

## Test receipt
| Area | Key result |
|---|---|
| Licence gate | GPL build: 5 violations, build fails; ours: pure LGPL-2.1+. `os-aac-only` vs native-aac DLLs mismatch fails the build |
| Lossless matrix | **28/28 cells bit-exact** (WAV/W64/AIFF/FLAC/ALAC/WavPack/APE x 16/24/32-int/32-float, stereo and 5.1); 32-bit ALAC refused up front |
| Atomic writes | hard kill mid-encode: in-place source byte-identical; no partial target; re-run bit-exact |
| Gapless | MP3 (CBR/VBR), Opus, Vorbis: **0 samples slack, 0 lag**. AAC native and Media Foundation: elst = exact length, iTunSMPB present, BOUNCE decoder exact |
| Stream copy | packet-identical sha256 (AAC->M4A/MKA, FLAC->FLAC); stream picker lists codecs and languages |
| Fan-out memory | 3 outputs from 1 decode: **24.1 MB peak on 1 GB** (sabotage red: 2751 MB); **25.6 MB on the 4.6 GB RF64 job** |
| SRC (soxr 32-bit) | alias residual **-217 to -220 dB**; passband +/-0.0015 dB to 19 kHz; exact length; min-phase pre-echo -82.3 dB vs linear -29.2 dB (threshold change disclosed in 1c) |
| Dither | TPDF floor -96.36 dB vs theory -96.33; -100 dBFS tone survives; shaping -18.4 dB in 2-5 kHz; deterministic reruns |
| Loudness | K-weighting = ITU table (9e-16); EBU 3341-style cases within 0.031 LU; TP within 0.044 dB (8x) |
| Normalisation (oracle-measured) | track -14.04 LUFS; static cap -1.11 dBTP with shortfall warning; limit mode -14.06 / -1.14 dBTP; album keeps 6.00 -> 6.04 LU |
| Fake-320 detector | 5/5 (two fakes flagged at 16.1 / 16.6 kHz; full-band, dark ambient and Nyquist-wide all Clean) |
| Clip / ISP | 800 runs exact; 88,176 inter-sample overs at +1.64 dBTP; clean 0/0 |
| DSD64 | exact length, 0.000 dB level, THD+N -101.4 dB (= FFmpeg's), noise hump -156 dB |

## Throughput receipt
10-minute stereo pink-noise fixtures. Release build. Both tools ran under `run_heavy.ps1` (BelowNormal,
affinity 0xFF00, 8 threads). `tools/bench_slice1.ps1` reproduces it.

| Case | BOUNCE | ffmpeg CLI (8.0.1 GPL build) |
|---|---|---|
| WAV 44.1/16 -> FLAC L8 | 2.36 s (**254x**); 2.81 s with bit-exact verify | 0.95 s (633x) |
| WAV 44.1/16 -> MP3 CBR 320 | 3.76 s (**160x**) | 3.76 s (160x) |
| 96k/24 -> FLAC 24 + FLAC 16/44.1 (SRC+TPDF) + MP3 320/44.1, one decode | 5.25 s (**114x**); 9.17 s with verify | 3.84 s (156x; soxr 28-bit, no dither) |
| 2-pass -14 LUFS -> FLAC | 7.73 s (**78x**) | (no like-for-like) |
| `analyze` 96k/24 (LUFS + 8x TP + fake-320 + clip) | 11.30 s (**53x**) | n/a |

**Speed is not yet ahead of ffmpeg on FLAC (2.5x behind) or on the 3-way fan-out (1.4x behind); MP3 is at
parity.**
- The first perf pass (inline rounding via x86-64-v2, exact magic-number rounding in the shim) took the
  fan-out from 93x to 114x and MP3 from 134x to 160x, with the lossless matrix still 28/28 bit-exact.
- The remaining FLAC gap is inside the encoder. Both tools run FFmpeg's FLAC encoder, but ours is
  compiled with MSVC and the oracle's with GCC -O3; the encoder's LPC/rice loops are plain C. That is a
  hypothesis, not a measured cause.
- Next step: profile, then try clang-cl for the codec DLLs and frame-parallel FLAC encoding.
- The fan-out also does more work by design: 32-bit-precision soxr vs 28-bit, plus TPDF dither.
