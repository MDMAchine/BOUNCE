# Slice 1a receipt: codec core, atomic writer, `bounce-cli convert` (2026-12-13)

## Fail-first evidence
| Test | RED (how) | GREEN |
|---|---|---|
| `lossless_matrix_bit_exact` | engine stubbed: `job runs: Usage("STUB: engine not connected")` | 28/28 cells bit-exact via oracle |
| `comparison_detects_one_lsb` | (teeth for the comparator itself) | 1 mismatch, max diff 1.19e-7 = 1 LSB @ 24-bit |
| `hard_kill_never_damages_source_or_leaves_partial_target` | writer sabotaged to write the final path directly: `B new target: killed with 4194304 bytes ...; final exists = true` and then `a partial file appeared at the final target path` | B: no final file; A: source hash `a69ffbb15109fde8` unchanged after the kill; C: re-run verified bit-exact, stale tmp cleaned |
| `refuses_lossy_word_length` | n/a (guard) | 32-bit ALAC refused up front: `alac cannot store 32-bit int` |

## Lossless matrix (truth: own WAV writer; decoded by the oracle ffmpeg.exe, or by the Monkey's Audio SDK for APE)
132,301 frames (odd length on purpose). Every cell: 0 mismatching samples, max |diff| = 0, and the engine's own
re-decode verify reports `bit_exact=true`. Each source fans out to all its targets in ONE decode.

| Source | WAV | W64 | AIFF | FLAC | ALAC | WavPack | APE |
|---|---|---|---|---|---|---|---|
| 16-bit 44.1k stereo | PASS | PASS | PASS | PASS | PASS | PASS | PASS |
| 24-bit 96k stereo | PASS | PASS | PASS | PASS | PASS | PASS | PASS |
| 32-bit int 48k stereo | PASS | PASS | PASS | PASS (FLAC 1.4) | refused | PASS | PASS |
| 32-bit float 48k stereo | PASS | PASS | PASS | n/a | n/a | PASS | n/a |
| 24-bit 48k 5.1 | PASS | | | PASS | | PASS | PASS |

## Real defects the tests caught (all fixed)
1. **FFmpeg FLAC encoder silently truncated 32-bit to 24-bit** unless `strict=experimental`. BOUNCE now requests
   it explicitly for 32-bit FLAC (valid per FLAC 1.4) and warns about older decoders. The shim also **refuses any
   encoder that lowers the requested word length** (generic guard).
2. **ALAC stores only 16/24-bit** (alacenc.c:516). 32-bit ALAC is now refused before anything is written.
3. **FFmpeg 8.1 W64 muxer writes the data-chunk size including alignment padding**, so readers decode one extra
   frame when the payload isn't a multiple of 8 bytes. BOUNCE patches the size to the true value (`w64.rs`).
4. **FFmpeg's `ape` decoder cannot read current Monkey's Audio files reliably.** 24-bit decoded wrong samples,
   and 32-bit and 5.1 failed to open ("0 channels"). BOUNCE now decodes APE with the SDK's reference decoder for
   input *and* verification. The SDK only opens `.ape/.mac/.apl` names, so the shim opens through an explicit
   `IAPEIO` to read `<target>.bounce.tmp`.
5. **Cargo 1.100's build-dir layout** put the runtime-DLL copy one level off, so a hand-run `bounce-cli.exe`
   picked up the GPL ffmpeg DLLs on PATH. The runtime licence warning flagged it as designed. Fixed: DLLs now
   land next to the exe, and both test suites now **assert that the process under test loaded BOUNCE's own LGPL libav**.

## Monkey's Audio SDK build notes
The static `MAC.lib` is built by `build_windows.ps1 -Stages mac` from a scratch copy with two documented patches:
- `-Wall -Wextra` is guarded with `if(NOT MSVC)`.
- The MFC-based `MACDll.cpp` wrapper is dropped (we call `IAPECompress`/`IAPEDecompress` directly).
