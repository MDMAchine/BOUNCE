# BOUNCE

Offline, open-source audio converter for Windows (Android planned). Built by
**MDMAchine Audio**: <https://mdmachine.audio>

**Zero telemetry. Zero bloat.** No ads, no accounts, no paywalls, no network calls at runtime.
BOUNCE converts your files on your machine and sends nothing anywhere. The only link out is
the footer credit, and it opens only when you click it.

## What it does

- Batch queue with pause, priority and skip, and a crash-safe journal that resumes
  interrupted items after a crash or reboot
- Built-in and custom presets (FLAC, MP3 and more), with a preset editor
- Explorer integration: drag and drop, plus an "Open in BOUNCE" entry in the Windows 11
  context menu
- Honest analysis: LUFS loudness, clip and inter-sample-peak counts, a fake-lossless detector,
  and a guard against "upconverting" lossy files to lossless
- DSD decoding
- Small: a Rust engine (`crates/`) behind a Flutter desktop UI (`app/`), with no plugins and no
  network packages

## Build

See `app/README.md` for the app and `tools/build_app.ps1` for the full build
(Rust engine, Flutter app, bundled DLLs, licence gate). Design notes live in `SPEC.md`.

## Licence

BOUNCE is licensed under the Mozilla Public License 2.0 (`LICENSE`). Bundled codec libraries
are LGPL; see `THIRD_PARTY_NOTICES.md` and `LICENSES/`.

## Support

Questions, bugs or feedback: <support@mdmachine.audio>
Website: <https://mdmachine.audio>
