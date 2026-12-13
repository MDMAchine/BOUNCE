# BOUNCE: Phase 0 Spec

Offline, open-source audio converter for **Windows and Android**. No ads, no telemetry, no paywalls, no network calls at runtime. Dark machined studio UI. It also sends traffic to `mdmachine.audio` (a single About screen; BALANCE and HOT-STEP LINK are its siblings).

Status: **Phase 0, waiting for GO on the stack.** No app code exists yet.

---

## 1. Toolchain probe (2026-12-13, read-only)

| Tool | State | Notes |
|---|---|---|
| Rust (`rustc`/`cargo`) | **MISSING** | `~/.rustup` holds settings only, with no toolchain and no `~/.cargo/bin`. Needs `rustup-init` (one download). |
| Flutter / Dart | 3.32.2 / 3.8.1 | `C:\dev\flutter`, user branch (2025-06). Shared SDK: leave it alone and don't upgrade it without asking. |
| MSVC | Build Tools 2022 17.14, MSVC 14.44 | Windows SDK 10.0.22621. Enough for Flutter Windows, Rust msvc and COM shell code. |
| CMake / Ninja | 4.0.2 / present | Ninja comes from the Python 3.11 scripts dir. |
| JDK | Temurin 17.0.20 | `JAVA_HOME` set, and Flutter's `jdk-dir` points to it. |
| Android SDK | `%LOCALAPPDATA%\Android\Sdk` | platforms 35 and 37, build-tools 35 and 36, **NDK 27.0.12077973**, cmdline-tools, emulator, platform-tools (adb 1.0.41). The SDK is not on PATH, which is fine. |
| Gradle | not on PATH | Fine, because the Flutter Android project ships its own Gradle wrapper. |
| Node | 22.14 | Only needed if the Tauri route is picked. |
| Docker | present (docker-desktop WSL) | **The planned build host for the LGPL FFmpeg** (see section 3). |
| WSL | present | `docker-desktop` plus one unrelated distro, which we won't touch. |
| MSYS2 / make | missing | Not needed if FFmpeg builds in Docker. |
| ffmpeg / ffprobe | 8.0.1 gyan "full_build" | **GPL build** (`--enable-gpl --enable-version3`, x264/x265). **We never link it or ship it.** It is used only on this dev box as an independent reference decoder in tests. |
| Python | 3.13.0 | Helper scripts only. |
| CPU | 16 logical | Helpers are pinned to `0xFF00` (threads 8 to 15). Docker builds use `--cpuset-cpus=8-15`. |

**Works today with no installs:** Flutter (Windows and Android), MSVC/CMake C++, Android NDK, Docker.
**One install blocks the recommended stack:** Rust (`rustup` plus targets plus `cargo-ndk`).

---

## 2. Stack comparison and recommendation

| | **A. Rust core + Flutter UI** (recommended) | B. Rust core + Tauri (Win) + Kotlin/Compose (Android) | C. C++ core + Flutter (or Qt) UI |
|---|---|---|---|
| UI codebases | **1** (Win + Android) | 2 (web stack + Compose) | 1 |
| Installed today | Flutter, MSVC, NDK, JDK yes; Rust no | Node, NDK yes; Rust, Tauri CLI, Kotlin/Compose setup no | **Everything** |
| Core safety on hostile media files | Memory-safe parsing, glue, DSP | Same | Manual, so the fuzzing burden is high |
| Parallel queue | `rayon` work-stealing, trivial | Same | Hand-rolled thread pool |
| Android FGS + Share Sheet | Kotlin in the Flutter `android/` host (first-class) | Native Kotlin (best) | Kotlin host (same as A) |
| Explorer context menu | Separate small Rust exe/DLL (`windows` crate) | Same | Native C++ (easiest) |
| CLI (`bounce-cli`) | Same core crate, `clap` | Same | Same core |
| Dark custom "machined" UI | Full pixel control, one design system | CSS on Win, Compose on Android, so it drifts | Flutter: same as A. Qt: weak on Android |
| Bridge cost | `flutter_rust_bridge` v2 (MIT), codegen | Tauri IPC + JNI, two bridges | `dart:ffi` C ABI (hand-written) |
| Main risk | Rust install; FRB codegen step | Two UIs for a solo builder means half the speed and spec drift | Memory bugs in a file parser that reads untrusted input |

**Recommendation: A, Rust core + Flutter UI.** It is the only option with one UI for both platforms *and* a memory-safe core. Everything Android-specific (Foreground Service, `ACTION_SEND`/`SEND_MULTIPLE`, SAF, MediaCodec AAC) lives in Kotlin inside Flutter's Android host project, so we lose nothing versus B. The Explorer shell menu is a separate tiny Rust binary in every option, so C's only real edge (zero installs) costs us memory safety on a tool whose whole job is opening strangers' files.

### Workspace layout (option A)

```
BOUNCE/
  crates/
    bounce-codec/    FFmpeg FFI boundary (the ONLY crate touching libav*); licence gate lives here
    bounce-dsp/      resample (soxr), dither (TPDF + noise-shaped), gain, fades, trim, M/S, TP limiter
    bounce-analyze/  BS.1770-4 loudness, true-peak/ISP, clip count, bandwidth / fake-320 detector
    bounce-meta/     tag model + transfer (lofty) + BWF bext/iXML + CUE parser + art resize
    bounce-core/     job graph: decode once -> per-output DSP branch -> N encoders; templates; queue; resume
    bounce-cli/      `bounce-cli` (clap), JSON progress on stdout for scripting
    bounce-bridge/   flutter_rust_bridge API surface
  app/               Flutter app (windows/ + android/ hosts; Kotlin FGS + share target in android/)
  shell/win/         Explorer verb installer + multi-select aggregator (named pipe -> one batch)
  third_party/ffmpeg/  Dockerfiles + exact configure scripts + source tarball hashes (LGPL compliance)
  tests/fixtures/    deterministic generator + small committed real files
  tools/             build wrappers (BelowNormal, affinity 0xFF00, run_heavy.ps1)
```

---

## 3. LGPL-safe codec strategy

**Backbone: our own FFmpeg build, LGPL v2.1+, shared libs only, dynamically loaded.** No other single dependency covers WMA, APE, DSD/DSF, AC3, MKV/MP4/WebM/MOV/AVI demux and audio stream-copy remux. The installed gyan build is GPL and is **never** linked or shipped.

### 3.1 FFmpeg configure (both targets; release pinned when Slice 1 starts)

```
--disable-gpl --disable-nonfree --disable-version3      # LGPL 2.1+ only (defaults, stated explicitly)
--enable-shared --disable-static --disable-programs --disable-doc
--disable-autodetect                                     # nothing gets pulled in by accident
--disable-network --disable-avdevice --disable-postproc --disable-swscale --disable-hwaccels
--disable-everything
--enable-protocol=file,pipe
--enable-demuxer=wav,w64,aiff,flac,ogg,mp3,mov,matroska,avi,asf,ape,wv,dsf,iff,ac3,eac3,aac,dts,caf,tta
--enable-muxer=wav,w64,aiff,flac,ipod,mp4,mp3,ogg,opus,ac3,adts,wv,matroska,caf
--enable-decoder=pcm_*,flac,alac,mp3*,aac,aac_latm,vorbis,opus,ac3,eac3,wmav1,wmav2,wmapro,wmalossless,ape,wavpack,dsd_lsbf,dsd_msbf,dsd_lsbf_planar,dsd_msbf_planar,dca,tta,truehd,mlp
--enable-encoder=pcm_*,flac,alac,wavpack,ac3,aac
--enable-parser=aac,ac3,flac,mpegaudio,opus,vorbis,dca
--enable-libmp3lame    # LAME: LGPL-2.0+   (allowed without --enable-gpl)
--enable-libopus       # BSD-3
--enable-libvorbis     # BSD-3 (libogg BSD-3)
--enable-libsoxr       # LGPL-2.1+ (resampler engine for swresample)
--enable-encoder=libmp3lame,libopus,libvorbis
--enable-swresample --enable-avfilter (only: aresample, volume, afade)  # optional, may drop
Windows only: --enable-mediafoundation --enable-encoder=aac_mf  # OS-licensed AAC encoder
```

Built in **Docker** (`--cpus=8 --cpuset-cpus=8-15`), from pinned source tarballs with SHA-256 hashes:
- Windows x64: mingw-w64 cross-compile to `.dll`, plus MSVC import `.lib` generated with `lib /def` (the Rust target stays `x86_64-pc-windows-msvc`).
- Android: Linux NDK r27 for `arm64-v8a` and `x86_64` (emulator), giving `.so` files in `jniLibs`.

### 3.2 Licence gate (an automated test, fail-first)

`bounce-codec` checks at startup and in the test suite that `avcodec_license()` and `avformat_license()` return `LGPL version 2.1 or later` and that the configuration string contains no `--enable-gpl`, `--enable-nonfree` or `--enable-version3`. **The red half of the test** loads the local gyan GPL build and must fail. **The green half** loads our build and passes. A release build refuses to run on a GPL libav.

### 3.3 Distribution compliance checklist

- Dynamic linking only (`.dll`/`.so`). We never hash-lock the libs, so users can swap them (LGPL section 6).
- Ship `LICENSES/` with LGPL-2.1, LAME (LGPL), libopus/libvorbis/libogg (BSD), libsoxr (LGPL), and the Rust crate licences generated by `cargo about`.
- Ship the exact configure lines, Dockerfiles and source tarball hashes in `third_party/ffmpeg/`. A GitHub release attaches the matching source tarball (**HELD_FOR_ALEX**, like every release).
- The About screen gets an "Open-source licences" page.
- **CI deny-list** (`cargo deny`): any GPL/AGPL crate fails the build. Allowed: MIT, Apache-2.0, BSD-2/3, ISC, Zlib, MPL-2.0, LGPL (dynamic FFmpeg only).

### 3.4 Pure-Rust crates (all permissive)

`rayon` (MIT/Apache), `ebur128` (MIT, a BS.1770-4 port with true-peak), `realfft`/`rustfft` (MIT/Apache, for the bandwidth detector), `lofty` (MIT/Apache, for ID3v2.4, Vorbis comments, MP4 atoms, APE and RIFF INFO), `image` (MIT/Apache, for art resize), `clap`, `notify` (CC0/Artistic, for watch folders), `windows` (MIT/Apache), `flutter_rust_bridge` (MIT). Dither, noise shaping, the TP limiter, the CUE parser and the BWF `bext` writer are our own code.

### 3.5 Codec-by-codec notes

| Format | Path | Note |
|---|---|---|
| WAV/RF64/BWF/W64, AIFF | FFmpeg PCM + our `bext`/iXML writer | 16/24/32 int, 32/64 float; RF64 switches on automatically above 4 GB |
| FLAC 0 to 8 | FFmpeg native (LGPL) | STREAMINFO MD5 verified on every encode |
| ALAC | FFmpeg native | |
| WavPack | FFmpeg native encoder | Lossless; hybrid mode later |
| **APE encode** | **Open question** | FFmpeg decodes APE only. Encoding needs the Monkey's Audio SDK; I believe it is BSD-3 in recent versions, but I have to verify that before wiring it. Decode-only until then. |
| DSD (DSF/DFF) | FFmpeg `dsd_*` decoders, then soxr | Decode only, as the brief says |
| MP3 | LAME via FFmpeg (CBR/VBR/ABR) | Patents expired; writes the LAME/Xing gapless tag |
| AAC/M4A | **Win: Media Foundation `aac_mf`; Android: MediaCodec**; fallback: FFmpeg native `aac` | OS encoders carry their own patent licences |
| Opus / Vorbis | libopus / libvorbis | Pre-skip kept for gapless |
| AC3 | FFmpeg native | Patents expired |
| WMA | Decode only (FFmpeg native) | |
| Video to audio | FFmpeg demux, stream-copy remux to a matching container (AAC to m4a, Opus to opus, AC3 to ac3, and so on) or transcode | User picks the stream when a file has several |

---

## 4. Engine design rules (what makes it beat the field)

- **Decode once, fan out.** A single decoder feeds float64 planar into N per-output branches (resample, then gain, then dither, then encode). Example: a 24/96 WAV master plus a 16/44.1 FLAC archive plus a 320k MP3 promo in one pass.
- **Two-pass loudness without decoding twice:** pass 1 analyses; pass 2 replays from a RAM cache (desktop) or a temporary float file (Android, or any file above the RAM cap). Gain-only normalisation is the default. If the target LUFS would break the TP ceiling, BOUNCE **caps the gain and says so**. The oversampled TP limiter is opt-in.
- **Dither only when it is needed:** TPDF on every word-length reduction, with noise shaping optional. None on float output or same-depth copies.
- **Gapless and sample-exact:** encoder delay and padding are written to the LAME tag, `iTunSMPB` or Opus pre-skip. Tests check that the decoded length equals the source length.
- **Queue:** `rayon` pool = physical cores minus a reserve; BelowNormal priority on Windows. On Android, the thermal API cuts concurrency at MODERATE and above. Skip-if-exists, resume from a journal, and atomic writes (`.part` then rename).
- **Lossy-to-lossless warning:** fires when the source codec is lossy *or* the bandwidth detector reports a cutoff under 19.5 kHz on a "lossless" source.

---

## 5. Zero-fake-green test policy

- Every slice is red first, then green. A test is committed failing against a stub, and the log shows the real numbers before it goes green.
- Tests run on **real encoded files on disk**. A seeded Rust generator writes the fixtures (sweeps, multitone, EBU Tech 3341/3342-style signals, ISP sines, noise with known spectrum). They go through real codecs, and the **local GPL ffmpeg serves as an independent oracle decoder** (dev box only, never shipped). A small CC-licensed real-music corpus comes later (that download is held for GO).
- Magnitude thresholds, never "differs":
  - Lossless round trips: bit-exact (sample hash equal) for WAV, FLAC, ALAC, WavPack and AIFF, at 16/24/32 bits.
  - Loudness: a 1 kHz sine at -23 dBFS stereo reads -23.0 LUFS +/- 0.1. True peak is within +/- 0.2 dB on EBU ISP cases.
  - Resampling 96k to 44.1k: alias products below -120 dBFS, passband ripple under 0.01 dB to 20 kHz.
  - Fake-320 detector: a 16 kHz-lowpassed source encoded at 320k is flagged (cutoff 16 kHz +/- 0.5). A full-band 320k source is not flagged.
  - Dither: the noise floor of a 24 to 16 conversion is within 1 dB of the theoretical TPDF level, and the result is not truncation (spectral check on a -100 dBFS tone).
- Heavy runs (builds, Docker FFmpeg, bench ladders) go through `run_heavy.ps1` at BelowNormal, with helpers pinned to `0xFF00`. GPU is never used.

---

## 6. Phased slices

| Slice | Scope | Exit criteria (all automated) |
|---|---|---|
| **0.5 Bootstrap** | Install Rust (rustup, msvc + android targets, `cargo-ndk`, `cargo-deny`, `cargo-about`). Docker LGPL FFmpeg for win64. | Licence gate goes red on gyan and green on ours; `cargo deny` is clean |
| **1 Core + CLI** | `bounce-codec`, `bounce-core`, `bounce-cli`; WAV/FLAC/ALAC/AIFF/WavPack/MP3/Opus/Vorbis/AAC(mf)/AC3; decode-once multi-encoder; templates; skip/resume; parallel queue | Bit-exact lossless matrix, gapless length tests, multi-output in one decode, the oracle cross-check, and a throughput benchmark against the gyan `ffmpeg` CLI baseline |
| **2 Windows UI** | Flutter Windows app (dark machined UI, drag-drop, queue, presets), Explorer verbs (classic HKCU verbs, no admin; multi-select batches over a named pipe), watch folders, tree mirroring | Widget plus integration tests; the shell verb installs and uninstalls cleanly from HKCU; a 1,000-file batch finishes with zero dropped files |
| **3 Mastering + metadata** | soxr linear/minimum phase, TPDF/noise-shaped dither, BS.1770-4 normalisation + TP ceiling, RG2 scan/write, fake-320 detector, clip/ISP counter, silence trim, fades, M/S, CUE split, tag transfer, art, strip-metadata | The DSP thresholds in section 5, a tag round-trip matrix across all containers, and CUE splits that are sample-accurate |
| **4 Android** | Android FFmpeg `.so`, Flutter Android, Kotlin FGS (`mediaProcessing` on API 35+, `dataSync` below), live notification, Share Sheet (`SEND`/`SEND_MULTIPLE`, `audio/*` + `video/*`), SAF tree output, MediaCodec AAC, waveform trim/cut/merge, speed/pitch, ringtone export, OLED theme | Instrumented tests on the emulator (x86_64) running the same fixture matrix; the share intent queues a job |
| **2b (optional)** | Win11 top-level menu via `IExplorerCommand` + sparse MSIX package | Needs a code-signing certificate, so **HELD_FOR_ALEX** |

Order: 0.5, 1, 2, 3, 4. Each slice ends with local commits only.

---

## 7. Decisions needed from Alex

1. **GO on stack A** (Rust core + Flutter UI).
2. **GO to download toolchain and sources** (inbound only): `rustup-init`, cargo tools, and FFmpeg/LAME/opus/vorbis/soxr source tarballs plus Docker base images for the LGPL build. Nothing is pushed or published.
3. **BOUNCE's own licence:** I recommend **MPL-2.0**. Forks of BOUNCE's own files must stay open, without GPL's whole-app reach, and it is compatible with dynamic LGPL FFmpeg. Alternatives: Apache-2.0 (most permissive) or GPL-3.0 (strongest copyleft, but it complicates any future closed sibling reusing the core).
4. **Committer email:** the repo uses `MDMAchine <noreply@mdmachine.audio>`. Change it before any push if you want another address.

## 8. Fences (restated)

Work only inside `C:\Projects\BOUNCE\`. No pushes, repos, releases or deploys without written GO. No sub-agents. No proprietary MDMAchine headers or internal terms. No GPU.
