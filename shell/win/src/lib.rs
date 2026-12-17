// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `bounce_shell.dll`: BOUNCE's Explorer context menu.
//!
//! - `CLSID_BOUNCE_MENU`: cascading "BOUNCE" root with one leaf per preset. Registered by the Win11
//!   sparse package (top-level menu).
//! - `CLSID_BOUNCE_OPEN`: flat "Convert with BOUNCE" leaf. Registered per user under HKCU for the
//!   classic menu and Windows 10 (no admin).
//! - `CLSID_BOUNCE_TEST_OPEN`: identical flat leaf used only by automated tests, so a test run can never
//!   overwrite or remove a real installation.
//!
//! Every leaf receives the whole selection as ONE `IShellItemArray` and hands it to BOUNCE as ONE batch
//! (`bounce-ipc`): over the pipe if BOUNCE runs, else by launching it once with a list file.
//!
//! Explorer safety: no FFmpeg, no allocation-heavy work, and every COM entry point is wrapped in
//! `catch_unwind` (a panic unwinding into explorer.exe would abort it).

#![allow(non_snake_case, clippy::missing_safety_doc)]

mod com;
pub mod reg;

pub use com::{item_paths, live_objects, DllCanUnloadNow, DllGetClassObject, Guid, CLSID_BOUNCE_MENU, CLSID_BOUNCE_OPEN, CLSID_BOUNCE_TEST_OPEN, IID_ICLASSFACTORY, IID_IENUMEXPLORERCOMMAND, IID_IEXPLORERCOMMAND, IID_IUNKNOWN};

use std::path::PathBuf;

/// One menu entry: the verb sent with the batch, and its menu title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuEntry {
    pub verb: String,
    pub title: String,
}

/// Built-in preset leaves (the app rewrites `%APPDATA%\BOUNCE\shell_menu.txt` with the user's presets).
pub fn default_menu() -> Vec<MenuEntry> {
    [
        ("open", "Open in BOUNCE..."),
        ("preset:flac", "Convert to FLAC (lossless)"),
        ("preset:mp3-320", "Convert to MP3 320k"),
        ("preset:aac-256", "Convert to AAC 256k (M4A)"),
        ("preset:norm-14", "Normalize to -14 LUFS (FLAC)"),
        ("analyze", "Analyze loudness and quality"),
    ]
    .iter()
    .map(|(v, t)| MenuEntry { verb: v.to_string(), title: t.to_string() })
    .collect()
}

/// Menu entries: `BOUNCE_MENU_FILE` or `%APPDATA%\BOUNCE\shell_menu.txt` (`verb<TAB>title` per line),
/// else the built-in list. At most 32 entries; malformed lines are ignored.
pub fn menu_entries() -> Vec<MenuEntry> {
    let file = std::env::var_os("BOUNCE_MENU_FILE")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("BOUNCE").join("shell_menu.txt")));
    if let Some(Ok(s)) = file.map(std::fs::read_to_string) {
        let v: Vec<MenuEntry> = s
            .lines()
            .filter_map(|l| {
                let (verb, title) = l.split_once('\t')?;
                let (verb, title) = (verb.trim(), title.trim());
                (!verb.is_empty() && !title.is_empty() && verb.len() <= 64 && title.len() <= 128)
                    .then(|| MenuEntry { verb: verb.into(), title: title.into() })
            })
            .take(32)
            .collect();
        if !v.is_empty() {
            return v;
        }
    }
    default_menu()
}

/// The BOUNCE app to launch on a cold start: `BOUNCE_APP_PATH`, else HKCU\Software\MDMAchine\BOUNCE
/// `AppPath`, else `bounce.exe` next to this DLL.
pub fn app_path() -> PathBuf {
    if let Some(p) = std::env::var_os("BOUNCE_APP_PATH") {
        return PathBuf::from(p);
    }
    if let Some(p) = reg::read_app_path() {
        return p;
    }
    reg::module_path().and_then(|d| d.parent().map(|p| p.join("bounce.exe"))).unwrap_or_else(|| PathBuf::from("bounce.exe"))
}

/// Hands one selection to BOUNCE as one batch. Returns the delivery for diagnostics.
pub fn hand_off(verb: &str, paths: Vec<String>) -> std::io::Result<bounce_ipc::Delivery> {
    let b = bounce_ipc::Batch { verb: verb.to_string(), paths };
    bounce_ipc::deliver(&bounce_ipc::pipe_name(), &b, &app_path())
}
