# Slice 2 summary: Windows app, Explorer menu, queue (2026-12-13)

Local commits only (author MDMAchine), nothing pushed.

| Commit | Contents |
|---|---|
| `8fafe16` | 2a: dev cert script, single-instance batch pipe, Explorer menu DLL |
| `82cc412` | 2b: sparse MSIX package for the Win11 top-level menu |
| `7cda0b1` | 2c: queue, presets, crash-safe journal, dart:ffi bridge |
| this commit | 2d: Flutter app, drag-and-drop, app build + licence gate, real-app tests |

## Exit gate (SPEC section 7, Slice 2)
| Gate | Result |
|---|---|
| 500-item selection = 1 batch, 1 process | **PASS**: in-proc COM (2 x 500 paths, 1 process) and the real shell `IContextMenu` at medium integrity (1 x 500); 8-way cold-start race → 1 owner, 7 forwarded |
| Clean install/uninstall of verbs | **PASS** (HKCU classic verb: no keys left) |
| Clean install/uninstall of the package | **INFORMATIONAL**: package builds and validates (makeappx + consistency checks); signed install waits for Alex's `tools\dev_cert_setup.ps1 -Install` |
| Batch queue (priority, skip/resume) | **PASS**: priority + FIFO; cancel settles in 15 ms; hard-kill resume re-runs only the interrupted item, 6/6 oracle bit-exact |
| Presets | **PASS**: built-ins match the Explorer menu; user presets validated, persisted, published to the menu |
| GUI + drag-drop (widget / integration tests) | **PASS**: 6/6 widget tests on the real engine; the real `bounce.exe` from the Explorer menu: conversions, forwarding, shutdown |
| GUI renders on screen | **OPEN**: rendered on 3 earlier launches; blank on the current display state (0/5); see slice-2d.md |

## Totals
- Rust workspace: **64 passed, 0 failed** (+5 opt-in: the RF64 test, the shell child, and the 3 real-app tests).
- Flutter: **6/6**. Real-app functional e2e: **PASS**. Real-app render check: **FAIL 0/5 (open)**.

## Needs Alex
1. Elevated: `& C:\Projects\BOUNCE\tools\dev_cert_setup.ps1 -Install`. This unlocks the signed sparse-package test and the Win11 top-level menu.
2. A look at the desk: does `dist\BOUNCE\bounce.exe` render when you double-click it, with and without the remote session?
3. Optional: add "C++ CMake tools for Windows" to VS Build Tools 2022. Optional: `flutter --disable-analytics`.
