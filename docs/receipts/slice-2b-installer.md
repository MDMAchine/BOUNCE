# Slice 2b follow-on receipt: end-user setup bundle for the Win11 Explorer menu (2026-12-16)

## Deliverables
- `tools/build_installer.ps1`: builds `BOUNCE-Setup-<ver>.zip` (`Install.cmd`, `install.ps1`, `uninstall.ps1`, `bundle.json`, `payload\`, signed `BOUNCE.msix`).
  - Release identity `MDMAchine.BOUNCE`. The publisher is a parameter and must equal the code-signing cert subject.
  - Signing takes either `-PfxPath` (password in `$env:BOUNCE_PFX_PASSWORD`) or `-CertThumbprint` (a token or HSM cert in CurrentUser\My). Release signatures get an RFC 3161 timestamp.
  - Release guards refuse the dev publisher, a `.Dev` name, a missing cert and a non-four-part version.
  - `-Dev` builds with the dev identity and dev cert. `-Unsigned` is for the test harness only; `install.ps1` refuses to register an unsigned bundle's package.
- `tools/package_sparse.ps1`: Name, Publisher, MSIX name, PFX/thumbprint and timestamp are now parameters. The defaults are still the dev identity, so the slice 2b flow is unchanged. The manifest template uses `@@NAME@@` and `@@PUBLISHER@@`.
- `packaging/win/installer/install.ps1`: per-user install, no admin. Exit codes: 0 ok, 2 bad bundle or OS, 3 downgrade refused, 4 package registration failed.
  - Installs to `%LOCALAPPDATA%\Programs\MDMAchine\BOUNCE\app-<version>\` and registers the sparse package with `Add-AppxPackage -ExternalLocation`.
  - Adds a Start menu shortcut and an HKCU Add/Remove Programs entry (with UninstallString and QuietUninstallString).
  - **Upgrade:** a higher version goes into a NEW versioned folder and the package is updated in place (same identity, higher version), so a `bounce_shell.dll` that Explorer's COM surrogate still holds is never overwritten. Old `app-*` folders are swept afterwards; a locked one is retried on the next run.
  - Same version = repair. Older version = refused unless `-AllowDowngrade`.
  - Untrusted certs (0x800B0109/010A) get a clear message.
- `packaging/win/installer/uninstall.ps1`: removes the package first, then the shortcut, the registry entry and the root. It only deletes a folder that holds both `uninstall.ps1` and `bundle.json`.
- `tools/test_installer.ps1`: the test (exit 0 = PASS).

## Fail-first evidence (`tools/test_installer.ps1`)
| Run | Result |
|---|---|
| main (d63e9ea), test copied in | **3 passed, 17 failed**. The 3 guard checks pass trivially because there is no builder, and "builder exists" fails. |
| branch, first run | 19/1: uninstall got an empty root. On PS 5.1, `$PSScriptRoot` is empty in a param default under `-File`. Fixed. |
| branch | **20 passed, 0 failed** |
| `tools/test_sparse_package.ps1` (slice 2b regression) | PASS (10 ok; signed half INFORMATIONAL as before) |

What the 20 checks cover:
- the release guards
- the zip's 7 entries, the bundle.json identity and SHA-256
- the packed manifest Name/Publisher/Version (`MDMAchine.BOUNCE | CN=BOUNCE Test Publisher, O=Test | 1.1.0.0`)
- the full cycle: install 1.0, upgrade to 1.1 (old folder swept, shortcut retargeted), downgrade refused (rc=3), repair, `-AllowDowngrade`, uninstall
- uninstall leaving a non-BOUNCE folder alone

## Not done / needs Alex
- **Real signing cert**: buy or choose an EV/OV code-signing cert, or Azure Trusted Signing. Its subject becomes `-Publisher`, and must never change afterwards, because the package identity and upgrade chain depend on it. Signed registration is INFORMATIONAL until a trusted cert exists.
- The top-level menu still needs a human right-click check on Win11 after a signed install.
- Not yet verified on hardware: whether an in-place package update re-points `ExternalLocation` to the new folder. If it does not, the fallback is to remove the package and add it again.
- Win10 classic menu (`DllRegisterServer`, HKCU) is not wired into setup. Proposed next card.
- A single-exe wrapper (Inno Setup or WiX) is not on this machine; the zip + `Install.cmd` is the current shipping form.
