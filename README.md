<p align="center">
  <img src="assets/bounce_header_animated.svg" alt="BOUNCE - Offline Studio Audio Converter by MDMAchine Audio" width="100%" />
</p>

# BOUNCE

**Offline, open-source pro-audio converter for Windows** *(Android in progress)*, built by [**MDMAchine Audio**](https://mdmachine.audio).

**Zero telemetry. Zero bloat.** No ads, no accounts, no paywalls, and no network calls at runtime. BOUNCE converts and analyzes your audio locally on your machine and sends nothing anywhere. The only outbound link in the app is the footer credit, which opens only when you click it.

![BOUNCE Batch Queue](docs/screenshots/01_explorer_batch_queue.png)

---

## Why BOUNCE?

Most free audio converters bundle adware, silently truncate bit-depth, ignore gapless padding, or happily transcode a 128 kbps MP3 into a 24-bit FLAC without telling you. BOUNCE is a fast, honest, studio-grade desktop converter backed by a memory-safe **Rust** engine (`crates/`) and a dark-studio **Flutter** UI (`app/`) with zero third-party UI plugins and zero network packages.

| Category | Capabilities |
|---|---|
| **Formats & Codecs** | **Lossless:** WAV, RF64, BWF, W64, AIFF, CAF, FLAC, ALAC, WavPack, APE (Monkey's Audio SDK), **DSD** (DSF/DFF native Rust decimator)<br>**Lossy:** MP3 (LAME), AAC (Windows Media Foundation + FFmpeg), Opus, Vorbis, AC3 |
| **Honest Analysis** | **BS.1770-4** integrated LUFS + 8x-oversampled True Peak (track & album normalization), clip & inter-sample-peak (ISP) counters, **slope-aware fake-lossless detector**, and an **anti-upconvert guard** that warns before converting lossy sources to lossless |
| **Studio DSP** | **libsoxr** linear-phase & minimum-phase sample-rate conversion, TPDF & noise-shaped dither, 4x-oversampled look-ahead true-peak limiter, sample-accurate gapless metadata (LAME/Xing, MP4 `elst` + `iTunSMPB`, Opus/Vorbis granule trim) |
| **Batch Queue & Safety** | Multi-job queue with pause, priority, and skip; **crash-safe journal** that resumes interrupted work after a crash or reboot; **atomic temp-file writes** so in-place conversions never corrupt masters |
| **Windows Integration** | Native Explorer drag-and-drop plus a **Windows 11 top-level context menu** ("Open in BOUNCE" + preset submenu) via `IExplorerCommand` and single-instance named-pipe coalescing |

<details>
<summary>More screenshots (conversion progress &amp; custom preset editor)</summary>

![Conversion Progress & LUFS Analysis](docs/screenshots/02_conversion_progress.png)
![Custom Preset Editor](docs/screenshots/03_custom_preset.png)

</details>

---

## Download & Quickstart

### Portable Windows x64 Release
1. Download `BOUNCE-v0.1.0-win-x64-portable.zip` (and `SHA256SUMS.txt`) from [GitHub Releases](https://github.com/MDMAchine/BOUNCE/releases).
2. Verify the archive checksum if desired (`Get-FileHash BOUNCE-v0.1.0-win-x64-portable.zip -Algorithm SHA256`).
3. Extract the zip to any folder and run `bounce.exe` (no installer required).

### Using BOUNCE (Desktop & CLI)
- **Desktop App:** Launch `bounce.exe`, drag files or folders from Explorer, pick a built-in or custom preset (FLAC, MP3, WAV, Opus, AAC, etc.), and click **Start**.
- **Explorer Context Menu:** Right-click any audio files in Windows Explorer and choose **Open in BOUNCE** to queue them as a single batch.
- **CLI:** `bounce-cli.exe` shares the exact same Rust engine (`bounce-cli --help`, `bounce-cli libs` to inspect loaded LGPL codec versions and licenses).

---

## Building from Source (Windows)

BOUNCE's Rust workspace has **zero third-party runtime crates** (all DSP, BS.1770 metering, FFT, and DSD decoding are original MPL-2.0 Rust code). Codec libraries (FFmpeg, LAME, libsoxr) are dynamically linked as separate LGPL DLLs.

### Prerequisites
- **Rust** (`x86_64-pc-windows-msvc`)
- **Visual Studio 2022 Build Tools** (MSVC) + **Windows SDK** + **CMake** + **Ninja** + **NASM** + minimal **MSYS2** (`make diffutils pkgconf`, used only for FFmpeg's `configure` shell)
- **Flutter** (Windows desktop)

### 1. Build the LGPL codec stack
See [`third_party/README.md`](third_party/README.md) and [`third_party/SOURCES.lock`](third_party/SOURCES.lock) for pinned archives and SHA-256 checksums:

```powershell
.\third_party\build_windows.ps1 -Root C:\path\to\bounce_build
```

### 2. Build & verify the app
[`tools/build_app.ps1`](tools/build_app.ps1) compiles the Rust engine (`bounce-ffi`), Explorer shell extension (`bounce-shell`), CLI (`bounce-cli`), and license gate (`bounce-licgate`), builds the Flutter Windows release app, bundles the LGPL DLLs and license notices, and runs the automated LGPL license gate:

```powershell
.\tools\build_app.ps1 -Scratch C:\path\to\bounce_build
```

### 3. Run tests
```powershell
# Rust engine, DSP, loudness, IPC, and license gate tests
cargo test --workspace

# Flutter widget tests (drives the real Rust engine DLL)
$env:BOUNCE_FFI_DIR = "C:\path\to\bounce_build\target\release"
cd app
flutter --suppress-analytics test
```

See [`app/README.md`](app/README.md) for Flutter runner details and [`SPEC.md`](SPEC.md) for architecture notes.

---

## License & LGPL Compliance

- **BOUNCE** is licensed under the **Mozilla Public License 2.0** ([`LICENSE`](LICENSE)).
- Bundled codec libraries (**FFmpeg**, **LAME**, **libsoxr**) are **LGPL** and are **dynamically linked** as separate shared libraries so you can rebuild and replace them at any time.
- Full third-party license texts live in [`LICENSES/`](LICENSES/) and [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md). Relinking instructions are in [`third_party/README.md`](third_party/README.md).
- No GPL, AGPL, or non-free components (`--disable-gpl --disable-nonfree --disable-version3`). Enforced at build and packaging time by `bounce-licgate`.

---

## More from MDMAchine Audio

If BOUNCE saves you time in the studio, check out our other audio tools and plugins:

- **[MDMAchine Audio](https://mdmachine.audio)** - Flagship audio plugins and studio tools
- **[BALANCE](https://github.com/MDMAchine/BALANCE)** - Free, open-source studio loudness and balance meter
- **[HOT-Step LINK](https://github.com/MDMAchine/hs-link)** - Open-source MIDI/step-sequencer link utility
- **Support & Feedback:** <support@mdmachine.audio>
