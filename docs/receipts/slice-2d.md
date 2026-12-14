# Slice 2d receipt: Flutter desktop app (2026-12-13)

## Deliverables
- `app/`: the Flutter Windows app (`bounce.exe`).
  - Dark "machined studio" UI: a preset rail, and a queue table with live progress plus priority up/down, skip/cancel, retry and start-staged buttons.
  - Pause/resume, clear finished, a preset editor that the engine validates, and a live licence line in the status bar.
- Native pieces:
  - The engine is reached through `dart:ffi` (`lib/engine.dart` ↔ `bounce_core_ffi.dll`).
  - Explorer drag-and-drop comes through `WM_DROPFILES` → MethodChannel `bounce/drop` (`windows/runner/flutter_window.cpp`).
  - "Add files" uses `GetOpenFileNameW` in Rust, called from a background isolate.
  - 1100×720 minimum window size and a dark title bar.
- Single instance: when Explorer cold-starts it, the app opens the engine with `pipe:true` and its `--batch-list`. If BOUNCE already runs, the files are forwarded and the process exits before showing a window.
- Saving or deleting a preset republishes `%APPDATA%\BOUNCE\shell_menu.txt`, so the Explorer menu lists your presets.
- `tools/build_app.ps1`:
  - Builds the release Rust crates and stages the native files.
  - Runs the **licence gate before and after** the Flutter build.
  - Assembles `dist\BOUNCE` (35.3 MB) with `LICENSE`, `LICENSES\`, `THIRD_PARTY_NOTICES.md` and `RELINK_LGPL.md`.
- Local diagnostics: `bounce.log` records startup stages and uncaught errors, next to the queue journal. It is never sent anywhere.
- Every Flutter command runs with `--suppress-analytics` and `FLUTTER_SUPPRESS_ANALYTICS=true`, and pub runs `--offline`. Only the SDK and the cached `ffi` 2.1.4 (BSD-3) are used.

## Fail-first evidence (widget tests drive the REAL engine: real WAVs, real conversions)
| Widget test | RED | GREEN |
|---|---|---|
| presets + licence line | failed for a real reason: **the top bar overflowed by 128 px**. Fixed with an adaptive bar (icon-only buttons under 1300 px, scrolling chips, ellipsizing status bar). Tests now run at the 1100×720 minimum. | passes at 1100×720 |
| drag-and-drop | drop handler sabotaged: "drop did not reach the engine" (0 of 2) | 2 files → MP3s on disk, rows show the preset |
| Add files | button sabotaged: timed out, empty queue | FLAC on disk, "1 verified bit-exact" |
| pause / priority / skip / retry | priority sabotaged (alone): "priority button did not reach the engine"; skip sabotaged (alone): engine state `pending`, not `skipped` | priority +2 reaches the engine; skipped file never converted; retry converts it |
| staged "Open in BOUNCE" | start sabotaged: stayed staged (timed out) | does not start on its own; Start with the Opus preset → `.opus` |
| preset editor | menu publish sabotaged: no `shell_menu.txt` | bad sub-folder rejected with the engine's message; saved preset listed and selected; menu file lists it; converts into its sub-folder |

Final: **6/6 widget tests green; `flutter analyze` clean.** Rust workspace: **64 passed, 0 failed**.

## The real app (opt-in tests in `crates/bounce-cli/tests/app_e2e.rs`)
`real_app_from_explorer_menu` **PASS** (run on the final build):
- The Explorer menu runs in a medium-integrity child holding Explorer's own token, so `bounce.exe` is launched exactly as a real right-click launches it.
- Cold start → 3 FLACs in **0.76 s**, exactly **1** `bounce.exe`.
- A second menu action (MP3) is forwarded over the pipe: still 1 process.
- A second app launch with a list file **forwards and exits** (0.20 s) and cleans up its list file.
- All outputs are **oracle bit-exact**.
- `WM_CLOSE` → exit in **0.29 s**; the pipe is free; the journal shows 7/7 done.

## OPEN: blank (white) window on this machine right now
`real_app_renders_at_medium_integrity_and_closes` is **FAILING: 0/5 launches showed the UI** on the current display state. It is reported as failing, not passed.
- On the same code, earlier medium-integrity launches **did** render: client luminance 22.7, 22.7 and 24.3. I viewed those screenshots: the full dark UI, the preset rail, and a queue with 7 done rows.
- **Correction:** my first theory, "only when elevated", was wrong. A later medium-integrity launch was blank too.
- In every blank launch, Dart ran to "first frame" with no errors, the `FLUTTERVIEW` child covers the client area, and a 1 px resize does not recover it. So the GPU surface never presents.
- What changed between the good and bad runs was the environment, not the code. A remote-desktop host (`remoting_desktop.exe`) holds GPU0 and a remote client is attached. That changes the display topology (cross-adapter / virtual display presentation).
- **Hypothesis, not proven.** Needs a look at the physical desk: double-click `C:\MD_FastScratch\bounce_build\dist\BOUNCE\bounce.exe` with and without the remote session attached.

## Other notes
- **Visual Studio Build Tools lacks "C++ CMake tools for Windows"**, so `flutter build windows` stops at its toolchain check.
  - Flutter has already written its generated config by then. `build_app.ps1` runs the same two CMake commands Flutter runs, using the standalone CMake 4.0.2.
  - Adding that one component in the VS Installer (Alex's step) makes the plain Flutter path work. The script prefers it automatically.
- Your global Flutter/Dart telemetry setting is `reporting=1`. I did not change it; every command here suppressed it. `flutter --disable-analytics` would turn it off globally.
- Windows (UIPI) blocks drag-and-drop from a normal Explorer onto an **elevated** BOUNCE window. BOUNCE does not weaken that; it never needs admin.
- The app icon is still Flutter's default (the real icon is pending), and `Runner.rc` now says BOUNCE / MDMAchine / MPL-2.0.
