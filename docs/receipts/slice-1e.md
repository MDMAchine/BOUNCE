# Slice 1e receipt: diagnostics, lossy->lossless guard, DSD (2026-12-13)

## Fail-first evidence
| Test | RED (stub / before wiring) | GREEN |
|---|---|---|
| `fake_lossless_detector_five_cases` | every case "Clean" | 5/5 (table below) |
| `clip_and_isp_counter` | 0 runs, 0 events | clipped sine **800 runs** (200 cycles x 2 tops x 2 ch); ISP sine **88,176 events, +1.64 dBTP**; clean 0/0 |
| `conversion_warns_on_fake_lossless_source` | no warning | fake FLAC -> WAV warns "lossy transcode ... brickwall at 16.6 kHz, 217 dB/oct, ~160 kb/s"; genuine FLAC: no warning; still **1 decode pass** |
| `dsd64_decimation_is_clean` | BOUNCE's FFmpeg could not open DSF ("Invalid data") | criteria below |

## Slope-aware fake-lossless detector
| Case | Verdict | Cutoff | Slope | Depth | Floor | Alive | Consistency |
|---|---|---|---|---|---|---|---|
| 16 kHz brickwall -> MP3 320 -> FLAC | **LikelyTranscode** | 16,107 Hz | 216 dB/oct | 72.5 dB | yes | 1.4 dB | 100% |
| MP3 128k -> FLAC | **LikelyTranscode** | 16,634 Hz | 215 dB/oct | 72.6 dB | yes | 1.9 dB | 100% |
| full-band lossless | Clean | - | 3 dB/oct | 1.8 dB | | | 0% |
| dark ambient (12 dB/oct @ 4 kHz) | Clean | - | 112 dB/oct | 33.7 dB | **no** (plunging) | 20.1 dB | 0% |
| white noise to Nyquist | Clean | - | 0 | 0 | | | 0% |

**Algorithm change made because of the test (disclosed):** the first green-run attempt rated dark ambient
**Suspicious**. The cause was real: a digital (bilinear) low-pass has a zero at Nyquist, so it plunges at
~200 dB/oct just below 22 kHz and fakes a "cliff" near 19.7 kHz. DAW filters on real dark mixes would
do the same. A codec cliff lands on a flat noise floor, while the bilinear plunge keeps falling. Condition 3
now also requires the region above the edge to be flat (fitted slope within +/-24 dB/oct), and
"Suspicious" requires cliff + depth + flat floor. The test expectations did not change.

## DSD (BOUNCE's own DSF/DFF parser + multistage decimator)
The criteria were set **a priori** (in `tests/dsd.rs` before the first run):
- exact length;
- level within 0.05 dB;
- in-band THD+N within 1 dB of the 1-bit stream's own and below -95 dB;
- 30-44 kHz residual below -100 dB.

| Measure | Result |
|---|---|
| DSD64 (2.8224 MHz) -> 88.2 kHz, frames | **131,072 = 4,194,304 / 32 (exact)** |
| 1 kHz level error | **0.000 dB** |
| in-band THD+N (20 Hz-20 kHz) | **-101.4 dB**; the oracle's FFmpeg DSD decoder gives **-101.4 dB** on the same file, so both are limited by the test modulator |
| 30-44 kHz residual vs the tone | **-156.0 dB** (FFmpeg's decoder outputs 352.8 kHz and keeps the SDM noise hump) |

Honest note: the "1-bit stream itself" reference measured -95.6 dB. It is pessimistic because the huge
out-of-band noise leaks through the FFT window's -92 dB sidelobes at the DSD rate. The independent
FFmpeg figure is the better reference, and it agrees with BOUNCE's to 0.1 dB.

Decimator: a /8 byte-LUT FIR (128 taps), then /2 FIRs (33 taps) down to 176.4/192 kHz, then a 255-tap /2 to 88.2/96 kHz
(flat to ~22 kHz, about 130 dB from ~28 kHz). Latency is compensated and the tail flushed with DSD silence. DFF supports
uncompressed DSDIFF only; DST-compressed files are refused with a clear message.

## CLI
`bounce-cli analyze <file> [--json]` reports:
- integrated and momentary-max LUFS;
- 8x true peak;
- clipped runs and samples, and inter-sample overs;
- the detector verdict with every piece of evidence.
