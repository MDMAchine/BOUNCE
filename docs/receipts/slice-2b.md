# Slice 2b receipt: sparse MSIX package for the Win11 top-level menu (2026-12-13)

## Deliverables
- `packaging/win/AppxManifest.template.xml`: the sparse package `MDMAchine.BOUNCE.Dev`.
  - Declares `AllowExternalContent` and runs medium-IL as a `win32App`.
  - Has `AppListEntry=none`, so the package adds no Start menu entry.
  - Registers `windows.fileExplorerContextMenus` with one `ItemType` per audio/video extension.
  - Registers the `windows.comServer` class `CLSID_BOUNCE_MENU` → `bounce_shell.dll`.
- `tools/package_sparse.ps1`:
  - Generates the manifest from the DLL's own sources of truth: `PRODUCT_EXTS` in `reg.rs` and `CLSID_BOUNCE_MENU` in `com.rs`.
  - Renders placeholder logos, packs with `makeappx`, and signs with the dev cert (`-Sign`).
  - `-Install` installs with `Add-AppxPackage -ExternalLocation`; `-Uninstall` removes the package.
- `tools/test_sparse_package.ps1`: the test (exit 0 = PASS).

## Fail-first evidence
| Check | RED | GREEN |
|---|---|---|
| makeappx schema validation (`/nv` skips only file-presence checks) | `AppListEntry="sometimes"`: **rejected** ("violates enumeration constraint"). It also caught a real omission in my first template, so the fix shipped (below) | 5.3 KB package, 37 file types |
| Publisher == dev cert subject (read from `dev_cert_setup.ps1`) | `CN=MDMAchine BOUNCE`: **FAIL** | `CN=MDMAchine BOUNCE Dev` |
| COM class id == `CLSID_BOUNCE_MENU` (parsed from `com.rs`) | | `03C495D2-4D09-4D4B-ABF0-FA395F9505D9` |
| COM class path == `bounce_shell.dll` | `bounce_shel.dll`: **FAIL** | ok |
| Menu verbs bound to that CLSID | | 37 of 37, 0 mismatched |
| Manifest file types == `PRODUCT_EXTS` | | 37 == 37 |
| AllowExternalContent, 3 logos packed | | ok |
| Signed install, identity, signer, uninstall, gone | **INFORMATIONAL**: gated on the dev cert, not exercised | pending Alex's `dev_cert_setup.ps1 -Install` |

**Fix found by the red run:** `makeappx` requires the `unvirtualizedResources` restricted capability for this sparse-package application layout. My first template had dropped it. It is now included.

## Pending (Alex)
From an elevated PowerShell:
```
& C:\Projects\BOUNCE\tools\dev_cert_setup.ps1 -Install
```
Then `tools\test_sparse_package.ps1` exercises signing, installing, checking the identity and signer, uninstalling, and confirming the package is gone. The Win11 top-level menu itself still needs a human right-click to see; I will ask for that once the app exists (2d).
