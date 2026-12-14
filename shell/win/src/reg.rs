// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Per-user (HKCU, no admin) registration of the classic context-menu verb.
//!
//! Layout written by `register`:
//! ```text
//! HKCU\Software\Classes\CLSID\{clsid}                       (default) = title
//! HKCU\Software\Classes\CLSID\{clsid}\InprocServer32        (default) = dll, ThreadingModel = Apartment
//! HKCU\Software\Classes\SystemFileAssociations\<ext>\shell\<verb>
//!        MUIVerb = title, ExplorerCommandHandler = {clsid}, MultiSelectModel = Player [, Icon = app,0]
//! ```
//! `unregister` removes exactly those keys, then prunes `shell` / `<ext>` parents only if they are now
//! completely empty (no subkeys and no values), so pre-existing associations are never disturbed.

use std::ffi::c_void;
use std::io;
use std::path::{Path, PathBuf};

use crate::com::{Guid, CLSID_BOUNCE_MENU, CLSID_BOUNCE_OPEN};

type Hkey = isize;
const HKCU: Hkey = 0x8000_0001u32 as i32 as isize;
const KEY_READ: u32 = 0x2_0019;
const KEY_ALL_ACCESS: u32 = 0xF_003F;
const REG_SZ: u32 = 1;
const ERROR_FILE_NOT_FOUND: i32 = 2;

#[link(name = "advapi32")]
extern "system" {
    fn RegCreateKeyExW(k: Hkey, sub: *const u16, r: u32, class: *const u16, opt: u32, sam: u32, sa: *const c_void, out: *mut Hkey, disp: *mut u32) -> i32;
    fn RegOpenKeyExW(k: Hkey, sub: *const u16, opt: u32, sam: u32, out: *mut Hkey) -> i32;
    fn RegSetValueExW(k: Hkey, name: *const u16, r: u32, ty: u32, data: *const u8, len: u32) -> i32;
    fn RegQueryValueExW(k: Hkey, name: *const u16, r: *mut u32, ty: *mut u32, data: *mut u8, len: *mut u32) -> i32;
    fn RegQueryInfoKeyW(
        k: Hkey,
        class: *mut u16,
        class_len: *mut u32,
        r: *mut u32,
        subkeys: *mut u32,
        max_sub: *mut u32,
        max_class: *mut u32,
        values: *mut u32,
        max_vname: *mut u32,
        max_vlen: *mut u32,
        sd: *mut u32,
        ft: *mut u64,
    ) -> i32;
    fn RegDeleteTreeW(k: Hkey, sub: *const u16) -> i32;
    fn RegDeleteKeyW(k: Hkey, sub: *const u16) -> i32;
    fn RegCloseKey(k: Hkey) -> i32;
}
#[link(name = "shell32")]
extern "system" {
    fn SHChangeNotify(event: i32, flags: u32, a: *const c_void, b: *const c_void);
}
#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleExW(flags: u32, name: *const u16, out: *mut isize) -> i32;
    fn GetModuleFileNameW(m: isize, buf: *mut u16, n: u32) -> u32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn check(code: i32) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code))
    }
}

struct Key(Hkey);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

fn create(path: &str) -> io::Result<Key> {
    let mut k = 0;
    check(unsafe { RegCreateKeyExW(HKCU, wide(path).as_ptr(), 0, std::ptr::null(), 0, KEY_ALL_ACCESS, std::ptr::null(), &mut k, std::ptr::null_mut()) })?;
    Ok(Key(k))
}

fn open(path: &str) -> Option<Key> {
    let mut k = 0;
    (unsafe { RegOpenKeyExW(HKCU, wide(path).as_ptr(), 0, KEY_READ, &mut k) } == 0).then_some(Key(k))
}

fn set_sz(k: &Key, name: Option<&str>, val: &str) -> io::Result<()> {
    let n = name.map(wide);
    let v = wide(val);
    check(unsafe { RegSetValueExW(k.0, n.as_ref().map_or(std::ptr::null(), |x| x.as_ptr()), 0, REG_SZ, v.as_ptr() as *const u8, (v.len() * 2) as u32) })
}

/// Reads a REG_SZ value under HKCU (None if absent).
pub fn get_sz(path: &str, name: Option<&str>) -> Option<String> {
    let k = open(path)?;
    let n = name.map(wide);
    let np = n.as_ref().map_or(std::ptr::null(), |x| x.as_ptr());
    let mut len = 0u32;
    let mut ty = 0u32;
    if unsafe { RegQueryValueExW(k.0, np, std::ptr::null_mut(), &mut ty, std::ptr::null_mut(), &mut len) } != 0 || ty != REG_SZ {
        return None;
    }
    let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
    if unsafe { RegQueryValueExW(k.0, np, std::ptr::null_mut(), &mut ty, buf.as_mut_ptr() as *mut u8, &mut len) } != 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

pub fn key_exists(path: &str) -> bool {
    open(path).is_some()
}

/// (subkeys, values) of an HKCU key, or None if it does not exist.
pub fn key_counts(path: &str) -> Option<(u32, u32)> {
    let k = open(path)?;
    let (mut s, mut v) = (0u32, 0u32);
    let n = std::ptr::null_mut();
    let rc = unsafe { RegQueryInfoKeyW(k.0, std::ptr::null_mut(), n, n, &mut s, n, n, &mut v, n, n, n, std::ptr::null_mut()) };
    (rc == 0).then_some((s, v))
}

fn delete_tree(path: &str) -> io::Result<()> {
    match unsafe { RegDeleteTreeW(HKCU, wide(path).as_ptr()) } {
        0 | ERROR_FILE_NOT_FOUND => {}
        e => return Err(io::Error::from_raw_os_error(e)),
    }
    match unsafe { RegDeleteKeyW(HKCU, wide(path).as_ptr()) } {
        0 | ERROR_FILE_NOT_FOUND => Ok(()),
        e => Err(io::Error::from_raw_os_error(e)),
    }
}

/// Deletes `path` only if it exists and is completely empty.
fn prune_if_empty(path: &str) {
    if key_counts(path) == Some((0, 0)) {
        unsafe { RegDeleteKeyW(HKCU, wide(path).as_ptr()) };
    }
}

fn notify_assoc_changed() {
    const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, 0, std::ptr::null(), std::ptr::null()) };
}

/// One classic-menu registration.
pub struct Registration<'a> {
    pub clsid: Guid,
    /// Registry verb key name (e.g. "BOUNCE").
    pub verb: &'a str,
    pub title: &'a str,
    /// Extensions with the leading dot.
    pub exts: &'a [&'a str],
    pub dll: &'a Path,
    pub icon: Option<&'a Path>,
}

pub fn clsid_key(c: &Guid) -> String {
    format!(r"Software\Classes\CLSID\{}", c.braced())
}

pub fn verb_key(ext: &str, verb: &str) -> String {
    format!(r"Software\Classes\SystemFileAssociations\{ext}\shell\{verb}")
}

/// Registers only the COM class (InprocServer32), no verbs.
pub fn register_class(clsid: &Guid, title: &str, dll: &Path) -> io::Result<()> {
    let k = create(&clsid_key(clsid))?;
    set_sz(&k, None, title)?;
    let ip = create(&format!(r"{}\InprocServer32", clsid_key(clsid)))?;
    set_sz(&ip, None, &dll.display().to_string())?;
    set_sz(&ip, Some("ThreadingModel"), "Apartment")
}

pub fn register(r: &Registration) -> io::Result<()> {
    register_class(&r.clsid, r.title, r.dll)?;
    for ext in r.exts {
        let k = create(&verb_key(ext, r.verb))?;
        set_sz(&k, Some("MUIVerb"), r.title)?;
        set_sz(&k, Some("ExplorerCommandHandler"), &r.clsid.braced())?;
        set_sz(&k, Some("MultiSelectModel"), "Player")?;
        if let Some(i) = r.icon {
            set_sz(&k, Some("Icon"), &format!("{},0", i.display()))?;
        }
    }
    notify_assoc_changed();
    Ok(())
}

pub fn unregister(r: &Registration) -> io::Result<()> {
    for ext in r.exts {
        delete_tree(&verb_key(ext, r.verb))?;
        prune_if_empty(&format!(r"Software\Classes\SystemFileAssociations\{ext}\shell"));
        prune_if_empty(&format!(r"Software\Classes\SystemFileAssociations\{ext}"));
    }
    delete_tree(&clsid_key(&r.clsid))?;
    notify_assoc_changed();
    Ok(())
}

/// Audio and video extensions that get the classic "Convert with BOUNCE" verb.
pub const PRODUCT_EXTS: &[&str] = &[
    ".wav", ".w64", ".rf64", ".bwf", ".aif", ".aiff", ".aifc", ".caf", ".flac", ".alac", ".m4a", ".m4b", ".mp4", ".mov", ".mkv", ".mka", ".webm", ".avi",
    ".wmv", ".wma", ".asf", ".mp3", ".mp2", ".aac", ".ac3", ".eac3", ".dts", ".thd", ".ogg", ".oga", ".opus", ".wv", ".ape", ".tta", ".dsf", ".dff", ".mpc",
];

pub const PRODUCT_VERB: &str = "BOUNCE";
pub const PRODUCT_TITLE: &str = "Convert with BOUNCE";
const APP_KEY: &str = r"Software\MDMAchine\BOUNCE";

/// Full path of this module (the DLL when loaded by COM, the exe when linked as an rlib).
pub fn module_path() -> Option<PathBuf> {
    const FROM_ADDRESS: u32 = 4;
    const UNCHANGED_REFCOUNT: u32 = 2;
    let mut m = 0isize;
    let addr = module_path as *const u16;
    if unsafe { GetModuleHandleExW(FROM_ADDRESS | UNCHANGED_REFCOUNT, addr, &mut m) } == 0 {
        return None;
    }
    let mut buf = vec![0u16; 32768];
    let n = unsafe { GetModuleFileNameW(m, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    (n > 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

pub fn read_app_path() -> Option<PathBuf> {
    get_sz(APP_KEY, Some("AppPath")).map(PathBuf::from)
}

fn product_registration<'a>(dll: &'a Path, icon: Option<&'a Path>) -> Registration<'a> {
    Registration { clsid: CLSID_BOUNCE_OPEN, verb: PRODUCT_VERB, title: PRODUCT_TITLE, exts: PRODUCT_EXTS, dll, icon }
}

/// The real per-user install: classic verb + cascading class + AppPath (bounce.exe next to the DLL).
pub fn register_product() -> io::Result<()> {
    let dll = module_path().ok_or_else(|| io::Error::other("cannot resolve own module path"))?;
    let app = dll.parent().map(|d| d.join("bounce.exe")).ok_or_else(|| io::Error::other("no parent dir"))?;
    let icon = app.is_file().then_some(app.as_path());
    register_class(&CLSID_BOUNCE_MENU, "BOUNCE", &dll)?;
    register(&product_registration(&dll, icon))?;
    let k = create(APP_KEY)?;
    set_sz(&k, Some("AppPath"), &app.display().to_string())
}

pub fn unregister_product() -> io::Result<()> {
    let dll = module_path().unwrap_or_default();
    unregister(&product_registration(&dll, None))?;
    delete_tree(&clsid_key(&CLSID_BOUNCE_MENU))?;
    delete_tree(APP_KEY)?;
    prune_if_empty(r"Software\MDMAchine");
    Ok(())
}
