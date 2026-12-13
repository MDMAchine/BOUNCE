# Phase 0.5 receipt: toolchain and LGPL codec stack (2026-12-13)

## Toolchain installed
- Rust 1.100.1 (`x86_64-pc-windows-msvc`), with targets `aarch64-linux-android` and `x86_64-linux-android`, plus clippy and rustfmt.
- Minimal MSYS2 (base 2026-11-20 + make 4.4.1, diffutils, pkgconf 3.0.11) in `C:\MD_FastScratch\bounce_build\msys64`. It is used only as FFmpeg's configure shell.
- NASM 3.01 in scratch.
- No Docker and no WSL were used.

## Native MSVC 14.44 build (`third_party/build_windows.ps1`, BelowNormal, affinity 0xFF00, 8 threads)
| Output | Size |
|---|---|
| avcodec-62.dll | 4,110,336 |
| avformat-62.dll | 1,395,200 |
| avutil-60.dll | 1,191,936 |
| swresample-6.dll | 191,488 |
| libmp3lame.dll | 543,232 |
| soxr.dll | 221,696 |

FFmpeg configure summary: `License: LGPL version 2.1 or later`; external libraries `libmp3lame
libopus libvorbis libsoxr mediafoundation`; 18 encoders including `aac`, `aac_mf`, `libmp3lame`,
`libopus`, `libvorbis`, `flac`, `alac`, `wavpack` and `ac3`.

## Licence gate: fail-first evidence
**RED** (stub `evaluate()` accepted everything). The GPL oracle passed when it should have failed:
```
--- gate on C:/ffmpeg/bin
avcodec  : GPL version 3 or later
LICGATE PASS: pure LGPL version 2.1 or later
thread 'gate_rejects_gpl_oracle_build' panicked at crates\bounce-licgate\tests\gate.rs:21:5:
  left: 0
 right: 1
test result: FAILED. 1 passed; 2 failed
```
**GREEN** (real rules):
```
--- gate on C:/ffmpeg/bin
VIOLATION: avutil reports licence 'GPL version 3 or later', need 'LGPL version 2.1 or later'
VIOLATION: avcodec reports licence 'GPL version 3 or later', need 'LGPL version 2.1 or later'
VIOLATION: avformat reports licence 'GPL version 3 or later', need 'LGPL version 2.1 or later'
VIOLATION: configure line contains banned switch --enable-gpl
VIOLATION: configure line contains banned switch --enable-version3
LICGATE FAIL: 5 violation(s)
--- gate on C:/MD_FastScratch/bounce_build/prefix/bin
avcodec  : LGPL version 2.1 or later
LICGATE PASS: pure LGPL version 2.1 or later
test result: ok. 3 passed; 0 failed
```

## Build-time gate (bounce-codec/build.rs)
| Case | Result |
|---|---|
| `BOUNCE_DEPS_DIR=C:/ffmpeg` (GPL) | build **fails** (exit 101) with `LICENCE GATE FAILED` and 5 violations |
| `--no-default-features --features os-aac-only` against the default DLLs | build **fails**: "contains FFmpeg's native `aac` encoder" |
| default (`ffmpeg-aac`) | builds: `licence gate: LGPL version 2.1 or later (native aac: true)` |

## Notes
- **The workstation firewall's default outbound action is Block and it has no allow rule for `cargo.exe`**, so cargo cannot reach crates.io. I didn't change or work around the firewall. The only crates BOUNCE needs (`cc` 1.14.0,
  `find-msvc-tools` 0.1.18 and `shlex` 2.0.1, all build-time only) were fetched with the allowed `curl.exe`, checked
  against the crates.io index SHA-256, and supplied to cargo as a local directory source (scratch only;
  nothing in the repo).
- As a result, BOUNCE has **zero third-party runtime crates**: FFT, BS.1770, threading, CLI parsing and the dynamic
  loader are all our own code.
