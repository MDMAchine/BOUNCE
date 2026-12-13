# Slice 1d receipt: 2-pass BS.1770-4 loudness, true peak, limiter, ReplayGain 2.0 (2026-12-13)

The meter is BOUNCE's own code (no third-party crate). The test **outputs are measured by the oracle's
independent `loudnorm` analysis** (FFmpeg's BS.1770 implementation), never by our own meter.

## Fail-first evidence
| Test | RED (stub) | GREEN |
|---|---|---|
| `k_weighting_matches_itu_table_at_48k` | max error 2.69 | **8.9e-16** vs the ITU-R BS.1770 48 kHz table |
| `ebu_3341_style_integrated_loudness` | -inf | cases 1-4 at 44.1/48/96 kHz: worst **0.031 LU** off (spec: 0.1) |
| `true_peak_catches_inter_sample_peaks` | -inf | worst **0.044 dB** (12 kHz @ 45 deg: sample peak -4.01, TP -1.04 for a true -1.00) |
| `album_loudness_gates_over_all_tracks` | -inf | -16.030 vs analytic -16.037 |
| `limiter_holds_ceiling_and_is_transparent_elsewhere` | first build: 36000/262191 far samples identical (asymptotic release) | +6.84 dBTP in -> **-1.10 dBTP** out, **262191/262191** far samples bit-identical, exact length |
| `track_normalise_to_minus_14_with_replaygain` | output stayed at -29.06 | **-14.04 LUFS** (oracle); RG track gain -4.00 dB; 2 decode passes |
| `static_mode_caps_gain_at_the_true_peak_ceiling` | no gain, no warning | -25.69 LUFS / **-1.11 dBTP**; "gain capped by 11.64 dB ..." reported |
| `limit_mode_hits_target_under_the_ceiling` | -30.22 LUFS | first wiring gave -15.03 (limiting cost 1 LU), so a closed loop was added: **-14.06 LUFS / -1.14 dBTP** |
| `album_mode_keeps_relative_loudness` | no tags | 6.00 LU in, **6.04 LU** out; identical album tags (-4.00 dB) |
| CLI `cli_album_and_limit` | n/a | album 9.10 -> 9.10 LU; `--lufs -6 --limit` gives -6.08 LUFS / -1.06 dBTP, `limited:true` |

## Design decisions (with evidence)
- **True peak at 8x** below 96 kHz, 4x up to 192 kHz and 2x above. BS.1770-4 asks for at least 4x, but 4x under-read a 16 kHz
  tone by 0.19 dB in our test; 8x brings it to 0.03 dB. A rigorous skip rule (sum|h| x window max <= current
  peak or ceiling) avoids the convolution wherever it cannot matter, with no accuracy loss.
- **Limiter**: channel-linked, 8x detector, sliding minimum (2W) plus box (W = 1.5 ms) attack and a finite 50 ms
  linear release that lands exactly on unity, so it is bit-transparent away from peaks.
- **Limit mode** closes the loop (gain, limiter, meter, correct; at most 3 extra passes, counted in
  `decode_passes`) so the render hits the target. Album mode does not iterate, because it puts the
  relative loudness between tracks first.
- **Static mode** is pure gain; it caps at the ceiling (0.05 dB margin) and reports the shortfall per output.
- **ReplayGain 2.0** values are post-gain (reference -18 LUFS):
  - FLAC/Vorbis: Vorbis comments;
  - MP3: ID3v2.4 TXXX;
  - WavPack: APEv2;
  - M4A: `----:com.apple.iTunes:` freeform atoms;
  - Opus: `R128_TRACK_GAIN` / `R128_ALBUM_GAIN` (Q7.8 vs -23 LUFS);
  - WAV/AIFF/APE/AC3: a warning (no standard field; APEv2 for APE comes in Slice 3).
- Test-design corrections (not threshold changes): TP test signals got 10 ms fades (an abrupt sine onset has a
  genuinely higher analog peak), and the CLI limit test moved from -9 to -6 LUFS because that fixture never
  needed limiting at -9 (the product correctly reported `limited:false`).
