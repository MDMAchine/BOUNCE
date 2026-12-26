# BOUNCE: Phase 0 Spec (v2)

Offline, open-source audio converter for **Windows and Android**. No ads, no telemetry, no paywalls, and no network calls at runtime. Dark machined studio UI. It also sends traffic to `mdmachine.audio` (one About screen; BALANCE and HOT-STEP LINK are its siblings).

Status: **Phase 0, waiting for GO.** No app code exists yet.
Fences: work only in `C:\Projects\BOUNCE\` (disposable build scratch goes in `C:\MD_FastScratch\bounce_build\`). Local commits only, as `MDMAchine`. No push, repo, release or deploy without a written GO. No sub-agents. No GPU. Clean-room: no proprietary MDMAchine headers or internal terms.

---

## 1. Toolchain audit (2026-12-13, read-only)

| Tool | Installed | Notes |
|---|---|---|
| Rust `rustc`/`cargo` | **MISSING** | `~/.rustup` holds only a stale `settings.toml`; there is no toolchain and no `~/.cargo/bin` |
| Flutter / Dart | 3.32.2 / 3.8.1 | `C:\dev\flutter`, user branch, engine from 2025-05. Shared SDK: we don't upgrade it in place |
| MSVC | VS Build Tools 2022 **17.14.37314.3**, MSVC **14.44.35207** | |
| Windows SDK | **10.0.22621.0** | `makeappx`, `signtool` and `midl` are present, so we can build the sparse MSIX + COM shell extension |
| Windows | 11 **26H2, build 26300.9974** | **Developer Mode is ON** (`AllowDevelopmentWithoutDevLicense=1`) |
| CMake | 4.0.2 | Ninja is present (from Python 3.11 scripts) |
| JDK | Temurin **17.0.20.1** | `JAVA_HOME` set; Flutter `jdk-dir` points to it |
| Gradle | not on PATH | Not needed; the Flutter Android host ships the Gradle wrapper |
| Android SDK | `%LOCALAPPDATA%\Android\Sdk` | platforms **35, 37.0**; build-tools **35.0.0, 36.0.0**; **NDK 27.0.12077973**; cmdline-tools **23.0**; platform-tools **37.0.1** (adb 1.0.41); emulator + system images |
| Node | 22.14.0 | Needed only for the Tauri option |
| Docker | Engine **29.7.2** (docker-desktop WSL) | The planned FFmpeg/LAME/soxr build host. Runs pinned with `--cpuset-cpus=8-15` |
| WSL | present | One unrelated distro exists; we never touch it |
| ffmpeg/ffprobe | 8.0.1 gyan `full_build` | **GPL** (`--enable-gpl --enable-version3`, x264/x265). **Never linked or shipped.** Used only on this dev box as an oracle decoder in tests |
| Python | 3.13.0 | Helper scripts only |
| Scratch | `C:\MD_FastScratch` exists | `bounce_build\` is created on first use |
| CPU | 16 logical | Helpers and tests pinned to `0xFF00` (threads 8 to 15). Builds run at BelowNormal through `run_heavy.ps1` |

**Builds today with no installs:** Flutter Win/Android, MSVC C++/COM, MSIX tooling, NDK, Docker.
**Blocks the recommended stack:** Rust (`rustup` + the `x86_64-pc-windows-msvc`, `aarch64-linux-android` and `x86_64-linux-android` targets, plus `cargo-ndk`, `cargo-deny` and `cargo-about`).

---

## 2. Shared-core architecture decision

| | **A. Rust core + Flutter UI (RECOMMENDED)** | B. Rust core + Tauri (Win) + Kotlin Compose (Android) | C. C++ core |
|---|---|---|---|
| UI codebases | **1** | 2, which drift for a solo builder | 1 (Flutter) or Qt (weak on Android) |
| Installed today | All but Rust | All but Rust, Tauri CLI and the Compose setup | **All** |
| Memory safety on hostile media | Yes (the FFI boundary is narrow) | Yes | No, so every parser path has to be fuzzed |
| **Win11 `IExplorerCommand` DLL** | Rust `windows` crate `#[implement]` cdylib. Every COM entry is wrapped in `catch_unwind`, and the DLL has no FFmpeg and no heavy deps | Same as A | C++/WRL is Microsoft's own sample path, so it has slightly less friction |
| Sparse MSIX packaging | `makeappx` + `signtool` (SDK 22621), the same for all three | Same | Same |
| **Android PFD + `mediaProcessing` FGS** | A Kotlin service in the Flutter `android/` host owns the engine through JNI (`jni` crate). Flutter UI only talks to the service, so the queue survives the UI dying | Native Kotlin end-to-end: one less hop (no MethodChannel) | The same Kotlin service plus JNI into C++ |
| Raw fd into the engine | `detachFd()` int passed over JNI to a Rust-owned fd, then a custom `AVIOContext` | Same | Same (C callbacks) |
| CLI | Same core crate + `clap` | Same | Same |

**Pick A.** The shell DLL and the Android service are native code in *every* option (COM in Windows, Kotlin plus JNI on Android), so the only real fork is the UI. A gives one UI for both platforms and a memory-safe core. C's only edge, zero installs and Microsoft-sample C++ for the shell DLL, isn't worth losing memory safety in a tool that opens strangers' files. If the Rust COM DLL fights us in Slice 2, we can swap that one isolated DLL to C++/WRL without touching anything else.

### Binding surfaces
- **Windows:** Flutter UI to `flutter_rust_bridge` v2 to `bounce_core.dll`. The CLI and the shell DLL talk to the running app over a named pipe.
- **Android:** Flutter UI to MethodChannel to `BounceService` (Kotlin FGS) to JNI to `libbounce_core.so`. The UI never calls the engine directly, which avoids lifecycle races.

### Workspace layout
```
crates/bounce-codec    FFmpeg FFI (own bindgen, pinned headers); custom AVIO; licence report
crates/bounce-dsp      soxr SRC, TPDF/noise-shaped dither, gain, TP limiter, fades, trim, M/S, DSD decimator
crates/bounce-analyze  BS.1770-4 LUFS/TP (track + album), slope-aware fake-320, clip/ISP counter
crates/bounce-meta     tag model + transfer (lofty), BWF bext/iXML, iTunSMPB, CUE, art
crates/bounce-core     job graph, streaming fan-out, atomic writer, SQLite journal, queue
crates/bounce-cli      bounce-cli (clap, JSON progress)
crates/bounce-bridge   FRB (Windows) + JNI (Android) surfaces
shell/win              IExplorerCommand cdylib + sparse package manifest + classic fallback reg
app/                   Flutter (windows/, android/ with Kotlin BounceService + ShareActivity)
third_party/           Dockerfiles, pinned tarball SHA-256s, configure lines, RELINK.md
tests/                 deterministic signal generator, committed small fixtures, oracle harness
tools/                 bounce_heavy.ps1 (BelowNormal + 0xFF00 + run_heavy.ps1), env setup
```
Cargo target dir and Docker outputs go in `C:\MD_FastScratch\bounce_build\`, so nothing large lands in the repo.

---

## 3. Codec and licence compliance matrix

Rules: **the app boundary to any LGPL code is always dynamic.** BSD/MIT libraries may be static. Nothing GPL, AGPL or non-free, ever. This is enforced by `cargo deny` plus a packaging gate (section 4).

### 3.1 Decoders / demuxers

| Format | Library | Licence | Windows link | Android link |
|---|---|---|---|---|
| WAV/RF64/BWF/W64/AIFF/CAF PCM 8 to 64-bit | FFmpeg `pcm_*` + demuxers | LGPL-2.1+ | dynamic `avcodec/avformat-*.dll` | dynamic `.so` |
| FLAC | FFmpeg `flac` | LGPL-2.1+ | dynamic | dynamic |
| ALAC | FFmpeg `alac` | LGPL-2.1+ | dynamic | dynamic |
| WavPack | FFmpeg `wavpack` | LGPL-2.1+ | dynamic | dynamic |
| APE | FFmpeg `ape` | LGPL-2.1+ | dynamic | dynamic |
| DSD (DSF/DFF) | **BOUNCE own** container parser + multistage decimator (section 5.6) | BOUNCE licence | static (Rust) | static (Rust) |
| MP3 | FFmpeg `mp3float` | LGPL-2.1+ | dynamic | dynamic |
| AAC/M4A | FFmpeg `aac` | LGPL-2.1+ | dynamic | dynamic |
| Opus | FFmpeg native `opus` | LGPL-2.1+ | dynamic | dynamic |
| Vorbis | FFmpeg native `vorbis` | LGPL-2.1+ | dynamic | dynamic |
| AC3/E-AC3, DTS, TrueHD | FFmpeg `ac3`/`eac3`/`dca`/`truehd` | LGPL-2.1+ | dynamic | dynamic |
| WMA v1/v2/Pro/Lossless | FFmpeg `wmav*`/`wmapro`/`wmalossless` | LGPL-2.1+ | dynamic | dynamic |
| MP4/MOV/MKV/WebM/AVI/ASF demux + stream copy | FFmpeg `libavformat` | LGPL-2.1+ | dynamic | dynamic |
| *Test oracle only* | Symphonia | **MPL-2.0** (not MIT/Apache) | dev-dependency, never shipped | n/a |
| *Test oracle only* | gyan ffmpeg 8.0.1 | **GPL** | dev box only, never shipped | n/a |

### 3.2 Encoders / muxers

| Format | Library | Licence | Windows link | Android link |
|---|---|---|---|---|
| WAV/RF64/BWF/AIFF/W64 | FFmpeg `pcm_*` + muxers; `bext`/iXML chunks by BOUNCE | LGPL-2.1+ / own | dynamic | dynamic |
| FLAC 0 to 8 | FFmpeg `flac` (STREAMINFO MD5 on) | LGPL-2.1+ | dynamic | dynamic |
| ALAC | FFmpeg `alac` | LGPL-2.1+ | dynamic | dynamic |
| WavPack | FFmpeg `wavpack` | LGPL-2.1+ | dynamic | dynamic |
| **APE** | Monkey's Audio SDK (pinned 10.18+) | **BSD-3** since 10.18 (Aug 2023); the LICENSE file is re-checked at download | static into `bounce_core` (permitted) | static |
| MP3 CBR/VBR/ABR | LAME `libmp3lame` through FFmpeg | LGPL-2.0+ | dynamic, **separate** `libmp3lame.dll` | dynamic `libmp3lame.so` |
| AAC (preferred) | **Media Foundation** `aac_mf` (Win) / **MediaCodec** through NDK `AMediaCodec` (Android) | OS component; the OS carries the patent licence | system DLL | system `libmediandk.so` |
| AAC (fallback) | FFmpeg native `aac` | LGPL-2.1+ | dynamic | dynamic |
| Opus | `libopus` through FFmpeg | BSD-3 | static inside the avcodec DLL | static inside the avcodec `.so` |
| Vorbis | `libvorbis` + `libogg` through FFmpeg | BSD-3 | static inside the avcodec DLL | static inside the avcodec `.so` |
| AC3 | FFmpeg `ac3` | LGPL-2.1+ (patents expired) | dynamic | dynamic |
| M4A/MP4/MKV/Ogg/ADTS stream-copy mux | FFmpeg `libavformat` | LGPL-2.1+ | dynamic | dynamic |

Media Foundation AAC is CBR only (96/128/160/192k) and runs at 44.1/48k only. Any other rate or bitrate falls back to FFmpeg `aac`. Section 7 has the patent question for Alex.

### 3.3 DSP, analysis, metadata, UI and platform

| Component | Library | Licence | Windows | Android |
|---|---|---|---|---|
| SRC linear + **minimum phase** | `libsoxr` (used directly *and* as the swresample engine) | LGPL-2.1+ | dynamic **separate** `soxr.dll` | dynamic `libsoxr.so` |
| SRC pure-Rust fallback | `rubato` | MIT | static | static |
| Channel/format plumbing | FFmpeg `libswresample` | LGPL-2.1+ | dynamic | dynamic |
| Dither (TPDF, noise-shaped), TP limiter, fades, trim, M/S | BOUNCE own | BOUNCE | static | static |
| Speed + pitch together (varispeed) | soxr resampling | LGPL (dynamic) | dynamic | dynamic |
| Pitch/tempo independent | **Signalsmith Stretch** (C++ header-only) | MIT | static | static |
| *Avoid* | Rubber Band | **GPL**, banned | | |
| BS.1770-4 LUFS + 4x TP | `ebur128` crate | MIT | static | static |
| FFT (fake-320, waveform peaks) | `realfft` / `rustfft` | MIT/Apache-2.0 | static | static |
| Tags (ID3v2.4, Vorbis, MP4 atoms, APE, RIFF INFO) | `lofty` | MIT/Apache-2.0 | static | static |
| BWF `bext`/iXML, `iTunSMPB`, CUE parser | BOUNCE own | BOUNCE | static | static |
| Cover art resize/convert | `image` | MIT/Apache-2.0 | static | static |
| Queue journal | `rusqlite` (bundled SQLite) | MIT + public domain | static | static |
| Parallelism / channels | `rayon`, `crossbeam` | MIT/Apache-2.0 | static | static |
| Watch folders | `notify` | CC0-1.0 (confirmed by `cargo deny` at lock time) | static | n/a (Android uses SAF and WorkManager triggers later) |
| CLI | `clap` | MIT/Apache-2.0 | static | n/a |
| FFmpeg bindings | own `bindgen` output from pinned headers | BOUNCE (bindgen: BSD-3, build-time) | n/a | n/a |
| Win COM / shell | `windows`, `windows-core` | MIT/Apache-2.0 | static in the shell DLL | n/a |
| Android JNI / NDK | `jni`, `ndk`, `ndk-sys` | MIT/Apache-2.0 | n/a | static |
| Dart to Rust bridge | `flutter_rust_bridge` v2 | MIT | static + generated | not used (JNI) |
| UI runtime | Flutter engine + framework | BSD-3 | dynamic `flutter_windows.dll` | dynamic `libflutter.so` |
| Dart packages | each audited (`flutter pub deps` + licence scan); GPL rejected | per package | | |

---

## 4. LGPL compliance mechanics

### 4.1 FFmpeg configure (both targets; the FFmpeg release is pinned to a SHA-256 at Slice 0.5)
```
--disable-gpl --disable-nonfree --disable-version3 --disable-autodetect
--enable-shared --disable-static --disable-programs --disable-doc
--disable-network --disable-avdevice --disable-postproc --disable-swscale --disable-hwaccels
--disable-everything --enable-swresample
--enable-protocol=file,pipe
--enable-demuxer=wav,w64,aiff,caf,flac,ogg,mp3,mov,matroska,avi,asf,ape,wv,ac3,eac3,aac,dts,truehd,tta
--enable-muxer=wav,w64,aiff,caf,flac,ipod,mp4,mov,mp3,ogg,opus,ac3,adts,wv,matroska,webm
--enable-decoder=pcm_s8,pcm_u8,pcm_s16le,pcm_s16be,pcm_s24le,pcm_s24be,pcm_s32le,pcm_s32be,pcm_f32le,pcm_f32be,pcm_f64le,pcm_f64be,flac,alac,wavpack,ape,mp3float,aac,aac_latm,opus,vorbis,ac3,eac3,dca,truehd,mlp,wmav1,wmav2,wmapro,wmalossless,tta
--enable-encoder=pcm_s16le,pcm_s16be,pcm_s24le,pcm_s24be,pcm_s32le,pcm_s32be,pcm_f32le,pcm_f32be,pcm_f64le,flac,alac,wavpack,ac3,aac,libmp3lame,libopus,libvorbis
--enable-parser=aac,ac3,flac,mpegaudio,opus,vorbis,dca
--enable-libmp3lame --enable-libopus --enable-libvorbis --enable-libsoxr
Windows only:  --enable-mediafoundation --enable-encoder=aac_mf
```
- **Windows:** mingw-w64 cross-build in Docker produces `.dll` files. `lib /def` makes MSVC import libs. The Rust target stays `x86_64-pc-windows-msvc`. Libs are loaded by name, so a user can drop in replacements.
- **Android:** a Linux NDK r27 container builds `arm64-v8a` (ship) and `x86_64` (emulator), which go into `jniLibs/`. LAME and soxr are separate shared objects.
- Every build runs `docker run --cpus=8 --cpuset-cpus=8-15`, inside `run_heavy.ps1`.

### 4.2 User-relinking path (`third_party/RELINK.md`)
- **Windows:** run one script (`third_party/build_ffmpeg.ps1`), which is the same Dockerfile and pinned sources, or point it at a user-modified source tree. Copy the resulting DLLs over the shipped ones. The ABI is pinned to the libav major versions printed in About.
- **Android:** BOUNCE is open source, so the user rebuilds the `.so` files, then runs `flutter build apk` and signs with their own key. That is a complete relink path.
- Releases carry the exact source tarballs and build scripts next to the binaries (a release needs Alex's GO).

### 4.3 Licence gate (an automated fail-first test)
- `bounce-codec` reads `avcodec_license()`, `avformat_license()`, `swresample_license()` and `avcodec_configuration()`.
- **The packaging/CI test fails** unless every one reports `LGPL version 2.1 or later` and contains no `--enable-gpl`, `--enable-nonfree` or `--enable-version3`.
  - **Red:** the test run against the local gyan GPL DLLs (C:\ffmpeg\bin) must fail.
  - **Green:** our build must pass.
- **At runtime** BOUNCE *warns* (it does not block) if a user-swapped lib is non-LGPL. Blocking would undercut the LGPL relink right. The About screen shows the loaded libs and their licences.
- `cargo deny` uses an allow-list: MIT, Apache-2.0, BSD-2/3, ISC, Zlib, Unicode, CC0, MPL-2.0 (dev-deps). Any GPL/AGPL in the tree fails the build.
- `cargo about` + a Dart licence scan generate `LICENSES/THIRD_PARTY.md`, which is shipped in-app.

---

## 5. Engine edge-case designs

### 5.1 Streaming 1-pass decode, N-way fan-out
- One decoder thread emits fixed chunks (16384 frames, f64 planar, `Arc`-shared).
- Each output branch gets a **bounded** channel (capacity 8) and owns a stateful chain: SRC, then gain, then dither, then encoder, then AVIO writer.
- Backpressure means the slowest encoder sets the pace.
- Peak RAM per job is about chunk x channels x 8 B x capacity x branches. For a stereo 3-output job that is about 6 MB, whatever the file size. Multi-GB sources never get buffered.
- The job pool budget is physical cores minus a reserve, so the branch threads of all jobs share it with no oversubscription.

### 5.2 Atomic safe writes and the in-place guard
- Every output renders to `<target>.bounce.tmp` in the target directory.
- **Windows** finish sequence:
  1. Encoder flush, then `FlushFileBuffers`.
  2. **Verify**: reopen and probe; the frame count must equal the expected count, and in verify mode the lossless sample hash must equal the source.
  3. Close the source handle.
  4. `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)`.
- An in-place `track.wav -> track.wav` therefore never truncates the master; on cancel or crash the source is untouched.
- The startup sweep deletes only the `.bounce.tmp` files that the journal recorded creating.
- **Android SAF:**
  1. `createDocument("<name>.bounce.tmp")`, write through a detached fd, verify.
  2. `DocumentsContract.renameDocument` to the final name. If the target exists, delete it only after the verify passes.
  3. If the provider can't rename, the job refuses in-place overwrite and writes the final name directly, with delete-on-failure. The UI shows that weaker guarantee.

### 5.3 True 2-pass BS.1770-4 loudness (track + album)
- **Pass 1** is analysis only: decode, then `ebur128` gives integrated LUFS-I plus per-channel 4x-oversampled TP. The same pass also feeds the fake-320 spectrum and the clip/ISP counters for free.
- **Pass 2** decodes again (FLAC/WAV decode runs at hundreds of times realtime) and fans out. For expensive sources (APE, DSD, video), pass 1 can spill decoded float to a scratch file instead.
- **Track mode:** gain = target minus LUFS-I.
- **Album mode:**
  - Pass 1 covers every track.
  - Album loudness = `loudness_global_multiple` over all the gating blocks.
  - **The same static gain goes on every track**, so relative dynamics are preserved.
  - The TP check uses the album max TP.
- **Policy:**
  - *Static (default):* pure gain. If gain + TP would exceed the ceiling (default -1.0 dBTP), the gain is capped, and the shortfall is reported per file.
  - *Hit target:* the 4x-oversampled look-ahead TP limiter engages, but only on samples whose true peak would cross the ceiling. Otherwise it is bit-transparent gain.
- **Presets:** Spotify -14, Apple -16, YouTube -14, Broadcast EBU R128 -23, ATSC -24, Club -9, Custom.
- **ReplayGain 2.0:** reference -18 LUFS; writes track and album gain/peak.

### 5.4 Slope-aware fake-320 / transcode detector
1. Long-term spectrum: 8192-pt Hann, 50% overlap, power average over frames louder than -60 dBFS RMS, then 1/24-octave smoothing.
2. For each candidate edge `fc` in **15.5 to 20.5 kHz** (and below 0.93 x Nyquist, so the source's own anti-alias edge is never flagged), compute the slope across +/- 1/6 octave in **dB/oct**.
3. It is flagged as a **brickwall** only when *all* of these hold:
   - the slope is over **60 dB/oct**;
   - the drop depth is 25 dB or more;
   - the level above `fc` sits within 6 dB of the noise floor;
   - the band just below `fc` is within 20 dB of the 8 to 12 kHz band level, meaning energy is alive right up to the cliff;
   - in at least 80% of loud frames, the edge falls within +/- 250 Hz of `fc`. Lossy cutoffs are stable frame to frame; natural decay moves with the content.
4. The verdict is Clean, Suspicious or Likely transcode, with the cutoff and an estimated source bitrate class (about 16k means 128k, about 19k means 192k, about 20k means 256/320k).
5. Lossy to lossless warning: it fires when the source codec is lossy (by codec ID) **or** a "lossless" source gets a Likely transcode verdict. The UI warns before the job starts.
6. Unit tests (`crates/bounce-analyze/tests/bandwidth.rs`, no codec in the loop): full-band pink is Clean; pink brickwalled at 16 kHz and 20 kHz reads Likely transcode within +/- 0.5 kHz, with all five thresholds met and the 128k / 256-320k class; dark ambient (bilinear 12 dB/oct at 4 kHz) is Clean. Its slope can read over 60 dB/oct near Nyquist, so gate 3 (flat floor above `fc`) is the guard that rejects it.

### 5.5 Gapless sample accuracy
| Output | Mechanism |
|---|---|
| MP3 | Xing/Info + LAME tag with encoder delay/padding |
| AAC/M4A | MP4 edit list (`elst`) **and** an `iTunSMPB` freeform atom written by BOUNCE |
| Opus | OpusHead pre-skip + final granule trimming |
| Vorbis | end-granule trimming |

The test is that the decoded length equals the source length **exactly** (0 samples of slack), and cross-correlation shows an offset of 0. It uses the independent oracle decoders that honour this metadata.

### 5.6 DSD decimation (own code)
- DSF/DFF is parsed in Rust.
- **Stage 1:** /8 with a byte-LUT FIR (our own implementation).
- **Stage 2:** steep half-band FIR stages down to 88.2k/176.4k. The stopband is at least 120 dB, and the passband is flat to 20k (or 40k). This strips the sigma-delta ultrasonic noise hump.
- soxr then converts to the target rate. The DSD 0 dB reference gain is selectable (0 or -6 dB).
- FFmpeg's `dsd_*` decoders serve only as a cross-check oracle.

### 5.7 Windows shell (Slice 2)
- **Win11 top level:** `bounce_shell.dll` implements `IExplorerCommand` (+ `IEnumExplorerCommand` for the preset submenu). It is registered through a **sparse MSIX package** (`desktop4:FileExplorerContextMenus` + `com:SurrogateServer`/in-proc) whose `ExternalLocation` is the install dir.
  - `Invoke` gets an **`IShellItemArray`**, so 500 selected files arrive in **one** call. The DLL sends them over the `\\.\pipe\bounce-<user>` named pipe as one batch, or launches the app with a list file if it isn't running.
- **Classic and Win10 fallback:** the *same* CLSID is registered under HKCU (no admin) and referenced from `HKCU\Software\Classes\SystemFileAssociations\<ext>\shell\BOUNCE` via `ExplorerCommandHandler`. That gives the same `IShellItemArray` coalescing, no per-file processes, and no `MultiSelectModel` 15-item limit.
- **Signing:** the menu only shows on Win11 if the sparse package is signed. Locally we use a self-signed dev cert trusted on this machine; installing it needs admin, which I'll ask for at Slice 2. A public release needs a real code-signing cert (**HELD_FOR_ALEX**).
- **Explorer safety:** the DLL never panics across FFI, has no FFmpeg, and does no work in Explorer's process beyond packaging paths.

### 5.8 Android 15/16 service and SAF fd streaming (Slice 4)
- **Input:** `contentResolver.openFileDescriptor(uri,"r").detachFd()`. The int goes over JNI and Rust owns it.
  - A custom `AVIOContext` reads and seeks with `pread`/`lseek` and gets the size from `fstat`. There is **no copy to cache**.
  - If the fd is a non-seekable pipe (some cloud providers) and the container needs seeking (MP4 with moov at the end), the job fails fast with a clear message. An opt-in "copy to cache" is offered.
- **Output:** the same pattern over `"rw"` fds. If the fd isn't seekable, MP4 outputs use fragmented MP4.
- **Service:**
  - `foregroundServiceType="mediaProcessing"` on API 35+, `dataSync` on API 34 and below.
  - `onTimeout(int,int)` (API 35+) calls `engine.soft_stop()` (stop at the next chunk, 2 s or less), deletes in-flight tmp files, writes the final journal state, then calls `stopSelf()`.
  - It then posts a "Paused (Android 6 h limit), tap to resume" notification. A tap on a notification is an allowed foreground-service start.
- **Journal:** the SQLite journal is written at every job and chunk-batch boundary, so it survives process death.
- **Notifications:** Android 16 uses `Notification.ProgressStyle` live progress; older versions use a standard progress notification. compileSdk 37 is installed.
- **Share Sheet:** a `ShareActivity` filters `ACTION_SEND` and `ACTION_SEND_MULTIPLE` for `audio/*` and `video/*`. It takes persistable read grants where offered, queues to the service, and finishes immediately.
- **Timeout testing:** shortened through the `adb shell device_config` FGS timeout override.

---

## 6. Zero-fake-green test policy
- **Red first, then green,** every time. A new test is committed failing against a stub or the unfixed code, with the real numbers printed. Then it goes green with the numbers printed again.
- **Fixtures are real files on disk:**
  - A seeded Rust generator makes sweeps, multitones, 1 kHz references, EBU Tech 3341-style loudness cases, ISP sines, pink/white noise, brickwalled noise, and a 5th-order SDM for DSD.
  - These go through the real encoders.
  - Results are decoded by **independent oracles**: Symphonia, plus the local GPL ffmpeg. Both stay on the dev box only.
- **Magnitude thresholds, never "differs":**

| Area | Pass condition |
|---|---|
| Lossless round trip (WAV/FLAC/ALAC/WavPack/AIFF/APE, 16/24/32-bit) | sample hash **bit-exact** |
| Gapless (MP3/AAC/Opus/Vorbis) | decoded length == source length exactly, alignment offset 0 |
| LUFS | 1 kHz sine at -23 dBFS stereo reads -23.0 +/- 0.1 LUFS |
| Album mode | 2 tracks 6 LU apart stay 6.0 +/- 0.1 LU apart after normalisation |
| TP | EBU ISP sines read within +/- 0.2 dB; no output exceeds the ceiling + 0.1 dB in Hit-target mode |
| SRC 96k to 44.1k | alias products below -120 dBFS; passband ripple under 0.01 dB to 20 kHz; min-phase has a measurably lower group delay than linear (above 1 ms) |
| Dither 24 to 16 | noise floor within 1 dB of the TPDF theory; a -100 dBFS tone survives (no truncation) |
| Fake-320 | 16k-brickwalled noise through MP3 to FLAC flags at 16.0 +/- 0.5 kHz. Full-band pink lossless: **not** flagged. Dark ambient (pink through a 4 kHz 12 dB/oct LP): **not** flagged. A 44.1k source at Nyquist: **not** flagged |
| DSD64 1 kHz -6 dB | THD+N at or below -110 dB in 20 Hz to 20 kHz; residual 40 to 80 kHz at or below -100 dB |
| Atomic write | a mid-run kill leaves the source byte-identical (hash) and no final-name file |
| Fan-out | the 3-output job decodes the source once (decoder frame counter); peak RSS stays under 64 MB on a 4 GB source |

- A test that can't fail on this platform is reported as informational, never as PASS.
- **Execution:** tests run through `tools/bounce_heavy.ps1`: BelowNormal, affinity `0xFF00`, and wrapped in `run_heavy.ps1`, with `CARGO_BUILD_JOBS=8` and the target dir in scratch. GPU is never used.

---

## 7. Vertical slice roadmap

| Slice | Scope | Exit gate (automated) |
|---|---|---|
| **0.5 Bootstrap** | rustup + targets + cargo tools; Docker LGPL FFmpeg/LAME/soxr for win64; `bounce_heavy.ps1` | Licence gate red on gyan, green on ours; `cargo deny` clean |
| **1a** Codec core | workspace, FFI, AVIO, PCM/FLAC/ALAC/WavPack/APE en/decode, atomic writer, `bounce-cli convert` | Bit-exact lossless matrix; atomic-write kill test |
| **1b** Fan-out + lossy | streaming N-way fan-out; MP3/AAC(mf + native)/Opus/Vorbis/AC3; gapless metadata; video stream-copy + stream picker | Gapless exact-length; decode-once counter; RSS bound |
| **1c** SRC + dither | soxr linear/min-phase, TPDF + noise-shaped dither, auto-bypass | SRC and dither thresholds |
| **1d** Loudness | 2-pass LUFS/dBTP, track + album, TP limiter, RG2 tags | LUFS/TP/album thresholds |
| **1e** Diagnostics | slope-aware fake-320, lossy to lossless guard, clip/ISP counter, DSD decimator | Fake-320 four-case matrix; DSD thresholds |
| **2** Windows | Flutter dark studio GUI, batch queue (priority, skip/resume), presets, drag-drop; `IExplorerCommand` sparse package + HKCU fallback; named-pipe coalescing | Widget/integration tests; 500-item selection makes 1 batch and 1 process; clean install/uninstall of verbs and the package |
| **3** Metadata + workflow | Tag transfer + batch editor, BWF/iXML, art, privacy strip, CUE split, naming templates + tree mirroring, watch folders, utility DSP (trim, fades, M/S split/merge) | Tag round-trip matrix; CUE splits sample-accurate; watch-folder end-to-end |
| **4** Android | NDK `.so` builds, Kotlin `BounceService` (mediaProcessing/dataSync + `onTimeout`), SAF fd AVIO, Share Sheet, MediaCodec AAC, waveform trim/cut/merge, varispeed + Signalsmith pitch, ringtone export, OLED theme, About | Emulator instrumented tests on the same fixture matrix; forced-timeout test ends with 0 ANRs and a resumable journal; a share of 50 files makes one queue |

Each sub-slice is one or more local commits, each green with printed numbers.

---

## 7b. As-built deviations after Slice 1 (2026-12-13)
- **No Docker.** Alex's ruling. FFmpeg/LAME/soxr/opus/ogg/vorbis are built natively with MSVC 14.44; a
  minimal MSYS2 is used only as FFmpeg's configure shell (`third_party/build_windows.ps1`).
- **Zero third-party runtime crates.** The workstation firewall blocks `cargo.exe`. I didn't touch it; the only
  crates are `cc`/`find-msvc-tools`/`shlex` (build-time), vendored with verified checksums in scratch. This
  replaces the planned `ebur128`, `realfft`, `lofty`, `rayon`, `clap`, `rusqlite` and `notify`. BOUNCE's own MPL code
  now covers:
  - the BS.1770 meter, FFT, threads/channels and CLI parsing;
  - the MP4 atom writer.

  The planned `lofty` (tags), `rusqlite` (journal) and `notify` (watch folders) are still to be decided for
  Slice 3/4: own code or a vendored crate.
- **The FFmpeg boundary is a C shim** (`bounce_av.c`) instead of bindgen (no libclang on the box).
- **APE is decoded with the Monkey's Audio SDK.** FFmpeg's `ape` decoder mis-decodes or cannot open
  current 24/32-bit and multichannel files.
- **True peak at 8x** below 96 kHz (BS.1770-4 asks for at least 4x).
- **DSD output is 88.2/96 kHz**, with the 30-44 kHz noise hump removed (the plan assumed 176.4 kHz); the engine resamples
  from there.
- **AAC-in-MP4 gapless:** BOUNCE writes a sample-exact edit list plus iTunSMPB, and its own decoder applies the end
  trim (FFmpeg trims only the priming).
- **Symphonia** (oracle) was not vendored; the oracle is the separate ffmpeg.exe and the Monkey's Audio SDK.

## 7c. As-built deviations in Slice 2
- **Shell DLL is hand-written COM in Rust** (no `windows` crate, which cargo could not fetch anyway). Two
  product CLSIDs: `{03C495D2-...}` is the cascading preset menu (sparse package, Win11 top level) and
  `{0464E4A5-...}` is the flat "Convert with BOUNCE" classic/Win10 verb (HKCU). A third, `{C73CCF1C-...}`,
  is test-only.
- **The UI bridge will be `dart:ffi` over a C ABI** instead of `flutter_rust_bridge` (its codegen needs
  cargo network access and extra crates).
- The shell tests run their Explorer-side half with **Explorer's own token** (elevated and SAFER-restricted
  processes ignore HKCU COM classes).
- **No Flutter plugins.**
  - Drag-and-drop is native in the runner (`WM_DROPFILES`).
  - The file dialog is `GetOpenFileNameW` in the Rust bridge.
  - Presets and the queue live in the engine. JSON comes from BOUNCE's own strict reader; there is no SQLite.
- **Flutter Windows build without the VS "C++ CMake tools" component:** `tools/build_app.ps1` runs Flutter's
  own CMake configure and build steps with the standalone CMake when `flutter build windows` refuses the
  toolchain.

## 8. Decisions needed from Alex
1. **GO on stack A** (Rust core + Flutter UI).
2. **GO on inbound downloads:** rustup + crates, Flutter pub packages, Docker base images, and pinned source tarballs for FFmpeg, LAME, libopus, libogg, libvorbis, libsoxr and the Monkey's Audio SDK. Nothing goes outbound.
3. **BOUNCE licence:** I recommend **MPL-2.0** (file-level copyleft keeps BOUNCE's own files open in forks, and it is compatible with dynamic LGPL). Alternatives: Apache-2.0 or GPL-3.0.
4. **AAC patent posture:** ship the FFmpeg native `aac` fallback in public binaries (wider rates and bitrates, small patent exposure), or make public builds **OS encoders only** (MF CBR 96 to 192k at 44.1/48k; MediaCodec).
5. **Slice 2 admin step:** install a self-signed dev cert into this machine's Trusted People store so the Win11 top-level menu can be tested. A public signing cert stays held.
6. **Committer email** is currently `noreply@mdmachine.audio`; change it before any push if you want another.
