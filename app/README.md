# BOUNCE app (Flutter)

The desktop UI. All audio work happens in the Rust engine (`bounce_core_ffi.dll`, crate
`crates/bounce-ffi`), reached through `dart:ffi` with JSON requests (`lib/engine.dart`).
No plugins, no network packages, no analytics.

- `lib/engine.dart`: FFI binding, native file dialog, `--batch-list` reader
- `lib/controller.dart`: queue/preset state polled from the engine
- `lib/home.dart`, `lib/preset_editor.dart`, `lib/theme.dart`: UI
- `windows/runner/flutter_window.cpp`: Explorer drag-and-drop (`bounce/drop` channel), minimum size

Build the whole app (Rust + Flutter + bundled DLLs + licence gate): `tools/build_app.ps1`.
Widget tests drive the real engine: set `BOUNCE_FFI_DIR` to the cargo target dir, then
`flutter test`. Always pass `--suppress-analytics` (or set `FLUTTER_SUPPRESS_ANALYTICS=true`).

Local diagnostics: `bounce.log` next to the queue journal (`%LOCALAPPDATA%\BOUNCE`). Nothing is
ever sent anywhere.
