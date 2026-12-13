// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Evaluates the licence strings and configure line reported by a set of libav* libraries.
//! Packaging/CI: a violation FAILS the build. Runtime (user-swapped DLLs): a violation is only a
//! WARNING, because blocking would undercut the user's LGPL right to relink.

use std::path::Path;

pub const REQUIRED_LICENSE: &str = "LGPL version 2.1 or later";

/// Configure switches that must never appear in a BOUNCE-shipped FFmpeg.
pub const BANNED_SWITCHES: &[&str] = &[
    "--enable-gpl",
    "--enable-nonfree",
    "--enable-version3",
    "--enable-libfdk-aac",
];

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub avutil_license: String,
    pub avcodec_license: String,
    pub avformat_license: String,
    pub configuration: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Violation {
    License { lib: &'static str, found: String },
    Switch(String),
}

impl std::fmt::Display for Violation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Violation::License { lib, found } => write!(f, "{lib} reports licence '{found}', need '{REQUIRED_LICENSE}'"),
            Violation::Switch(s) => write!(f, "configure line contains banned switch {s}"),
        }
    }
}

/// Returns every violation found; empty = pure LGPL-2.1+.
pub fn evaluate(r: &Report) -> Vec<Violation> {
    let mut v = Vec::new();
    for (lib, lic) in [("avutil", &r.avutil_license), ("avcodec", &r.avcodec_license), ("avformat", &r.avformat_license)] {
        if lic.trim() != REQUIRED_LICENSE {
            v.push(Violation::License { lib, found: lic.trim().to_string() });
        }
    }
    // Token match, so "--disable-gpl" never trips "--enable-gpl".
    for tok in r.configuration.split_whitespace() {
        let t = tok.trim_matches(|c| c == '"' || c == '\'');
        if BANNED_SWITCHES.contains(&t) {
            v.push(Violation::Switch(t.to_string()));
        }
    }
    v
}

/// Loads avutil/avcodec/avformat from `dir` (dynamic, never via import libs) and reads their
/// licence + configuration strings. Run this in a process that has NOT loaded other libav DLLs.
pub fn load_report(dir: &Path) -> Result<Report, String> {
    let find = |prefix: &str| -> Result<std::path::PathBuf, String> {
        let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        rd.flatten()
            .map(|e| e.path())
            .find(|p| {
                let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
                n.starts_with(&format!("{prefix}-")) && n.ends_with(".dll") || n == format!("lib{prefix}.so")
            })
            .ok_or_else(|| format!("no {prefix}-*.dll in {}", dir.display()))
    };
    let avutil = find("avutil")?;
    let avcodec = find("avcodec")?;
    let avformat = find("avformat")?;
    let lu = dl::Lib::open(&avutil)?;
    let lc = dl::Lib::open(&avcodec)?;
    let lf = dl::Lib::open(&avformat)?;
    Ok(Report {
        avutil_license: lu.call_str("avutil_license")?,
        avcodec_license: lc.call_str("avcodec_license")?,
        avformat_license: lf.call_str("avformat_license")?,
        configuration: lc.call_str("avcodec_configuration")?,
    })
}

/// Asks the avcodec DLL in `dir` whether it contains encoder `name` (avcodec_find_encoder_by_name).
pub fn dir_has_encoder(dir: &Path, name: &str) -> Result<bool, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let avcodec = rd
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
            n.starts_with("avcodec-") && n.ends_with(".dll")
        })
        .ok_or_else(|| format!("no avcodec-*.dll in {}", dir.display()))?;
    let lib = dl::Lib::open(&avcodec)?;
    lib.find_encoder(name)
}

/// Minimal dynamic loader (no third-party crates).
mod dl {
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::path::Path;

    type StrFn = unsafe extern "C" fn() -> *const c_char;

    pub struct Lib(*mut c_void);

    #[cfg(windows)]
    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(h: *mut c_void, name: *const c_char) -> *mut c_void;
        fn FreeLibrary(h: *mut c_void) -> i32;
    }

    impl Lib {
        #[cfg(windows)]
        pub fn open(p: &Path) -> Result<Lib, String> {
            use std::os::windows::ffi::OsStrExt;
            let wide: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
            // LOAD_WITH_ALTERED_SEARCH_PATH: resolve the DLL's own dependencies from its directory.
            let h = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), 0x0000_0008) };
            if h.is_null() {
                return Err(format!("load {}: {}", p.display(), std::io::Error::last_os_error()));
            }
            Ok(Lib(h))
        }

        #[cfg(not(windows))]
        pub fn open(p: &Path) -> Result<Lib, String> {
            Err(format!("dynamic load not implemented on this OS yet: {}", p.display()))
        }

        fn sym(&self, sym: &str) -> Result<*mut c_void, String> {
            let c = CString::new(sym).unwrap();
            #[cfg(windows)]
            let f = unsafe { GetProcAddress(self.0, c.as_ptr()) };
            #[cfg(not(windows))]
            let f: *mut c_void = {
                let _ = c;
                std::ptr::null_mut()
            };
            if f.is_null() {
                return Err(format!("symbol {sym} not found"));
            }
            Ok(f)
        }

        pub fn find_encoder(&self, name: &str) -> Result<bool, String> {
            type FindFn = unsafe extern "C" fn(*const c_char) -> *const c_void;
            let f: FindFn = unsafe { std::mem::transmute(self.sym("avcodec_find_encoder_by_name")?) };
            let c = CString::new(name).unwrap();
            Ok(!unsafe { f(c.as_ptr()) }.is_null())
        }

        pub fn call_str(&self, sym: &str) -> Result<String, String> {
            let f: StrFn = unsafe { std::mem::transmute(self.sym(sym)?) };
            let p = unsafe { f() };
            if p.is_null() {
                return Ok(String::new());
            }
            Ok(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
        }
    }

    impl Drop for Lib {
        fn drop(&mut self) {
            #[cfg(windows)]
            unsafe {
                FreeLibrary(self.0);
            }
        }
    }
}
