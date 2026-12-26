// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Evaluates the licence strings and configure line reported by a set of libav* libraries.
//! Packaging/CI: a violation FAILS the build. Runtime (user-swapped DLLs): a violation is only a
//! WARNING, because blocking would undercut the user's LGPL right to relink.

use std::path::Path;

pub const REQUIRED_LICENSE: &str = "LGPL version 2.1 or later";

/// Configure switches that must never appear in a BOUNCE-shipped FFmpeg (hyphen spelling; FFmpeg's
/// configure maps '-' to '_', so tokens are normalised before matching).
pub const BANNED_SWITCHES: &[&str] = &[
    "--enable-gpl",
    "--enable-nonfree",
    "--enable-version3",
    "--enable-libfdk-aac",
    // GPL-only external libraries.
    "--enable-libx264",
    "--enable-libx265",
    "--enable-libxvid",
    "--enable-librubberband",
    "--enable-libvidstab",
    "--enable-frei0r",
    "--enable-libcdio",
    "--enable-libdavs2",
    "--enable-libxavs",
    "--enable-libxavs2",
    // Non-free libraries / SDKs.
    "--enable-decklink",
    "--enable-libtls",
    "--enable-libnpp",
    "--enable-cuda-nvcc",
    "--enable-cuda-sdk",
];

/// Third-party notices a BOUNCE package must carry: (component, SPDX licence, licence text path
/// relative to the notices file). LGPL and BSD both require the notice + licence text to ship.
pub const REQUIRED_NOTICES: &[(&str, &str, &str)] = &[
    ("FFmpeg", "LGPL-2.1-or-later", "LICENSES/FFmpeg-LGPL-2.1.txt"),
    ("LAME", "LGPL-2.0-or-later", "LICENSES/LAME-LGPL-2.0.txt"),
    ("libsoxr", "LGPL-2.1-or-later", "LICENSES/libsoxr-LICENCE.txt"),
    ("libopus", "BSD-3-Clause", "LICENSES/libopus-BSD-3.txt"),
    ("libogg", "BSD-3-Clause", "LICENSES/libogg-BSD-3.txt"),
    ("libvorbis", "BSD-3-Clause", "LICENSES/libvorbis-BSD-3.txt"),
    ("Monkey's Audio", "BSD-3-Clause", "LICENSES/MonkeysAudio-BSD-3.txt"),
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
    Notice(String),
}

impl std::fmt::Display for Violation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Violation::License { lib, found } => write!(f, "{lib} reports licence '{found}', need '{REQUIRED_LICENSE}'"),
            Violation::Switch(s) => write!(f, "configure line contains banned switch {s}"),
            Violation::Notice(s) => write!(f, "third-party notices: {s}"),
        }
    }
}

/// Checks a THIRD_PARTY_NOTICES.md text: every [`REQUIRED_NOTICES`] component needs a table row
/// naming its licence and licence-text path, and no row may declare a GPL or non-free licence.
/// `base` (the notices file's folder) also requires each referenced licence text to exist.
pub fn check_notices(text: &str, base: Option<&Path>) -> Vec<Violation> {
    let rows: Vec<Vec<String>> = text
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with('|') && !l.starts_with("|-") && !l.starts_with("|:"))
        .map(|l| l.trim_matches('|').split('|').map(|c| c.trim().to_string()).collect())
        .collect();
    let mut v = Vec::new();
    for (comp, lic, path) in REQUIRED_NOTICES {
        match rows.iter().find(|r| r.first().is_some_and(|c| c.contains(comp))) {
            None => v.push(Violation::Notice(format!("no row for {comp} ({lic})"))),
            Some(r) => {
                let lic_cell = r.get(1).map(String::as_str).unwrap_or("");
                if lic_cell != *lic {
                    v.push(Violation::Notice(format!("{comp} row licence is '{lic_cell}', need '{lic}'")));
                }
                if !r.iter().any(|c| c.contains(path)) {
                    v.push(Violation::Notice(format!("{comp} row does not reference {path}")));
                }
                if let Some(b) = base {
                    if !b.join(path).is_file() {
                        v.push(Violation::Notice(format!("{comp} licence text {path} is missing")));
                    }
                }
            }
        }
    }
    for r in &rows {
        let lic = r.get(1).map(|c| c.to_ascii_lowercase()).unwrap_or_default();
        let gpl = lic.replace("lgpl", "").contains("gpl");
        let nonfree = lic.contains("non-free") || lic.contains("nonfree") || lic.contains("proprietary");
        if gpl || nonfree {
            v.push(Violation::Notice(format!("row '{}' declares licence '{}'", r[0], r[1])));
        }
    }
    v
}

/// File variant of [`check_notices`]; an unreadable or missing file is itself a violation (fail closed).
pub fn check_notices_file(path: &Path) -> Vec<Violation> {
    match std::fs::read_to_string(path) {
        Ok(t) => check_notices(&t, path.parent()),
        Err(e) => vec![Violation::Notice(format!("{}: {e}", path.display()))],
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
        // FFmpeg's configure treats '_' and '-' alike in option names (--enable-libfdk_aac works).
        if BANNED_SWITCHES.contains(&t.replace('_', "-").as_str()) {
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
    // Cross-compiled ELF libs (e.g. Android aarch64 .so built on Windows) cannot be loaded here,
    // so read the same strings statically from the file bytes.
    if is_elf(&avutil)? {
        return load_report_static(&avutil, &avcodec, &avformat);
    }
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

fn is_elf(p: &Path) -> Result<bool, String> {
    use std::io::Read;
    let mut magic = [0u8; 4];
    let mut f = std::fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(f.read_exact(&mut magic).is_ok() && magic == *b"\x7fELF")
}

/// NUL-terminated string starting at `at` (lossy UTF-8).
fn c_str_at(bytes: &[u8], at: usize) -> String {
    let end = bytes[at..].iter().position(|&b| b == 0).map_or(bytes.len(), |n| at + n);
    String::from_utf8_lossy(&bytes[at..end]).into_owned()
}

/// FFmpeg's `avX_license()` returns a pointer into the literal "libavX license: <licence>",
/// so the licence follows that prefix in the file bytes.
fn static_license(bytes: &[u8], lib: &str, file: &Path) -> Result<String, String> {
    let prefix = format!("lib{lib} license: ");
    let pat = prefix.as_bytes();
    bytes
        .windows(pat.len())
        .position(|w| w == pat)
        .map(|i| c_str_at(bytes, i + pat.len()))
        .ok_or_else(|| format!("{}: no '{prefix}' string (not an FFmpeg {lib} build?)", file.display()))
}

/// `avcodec_configuration()` returns the bare configure line, which has no marker of its own; take
/// the longest printable run (like `strings`) that starts with "--". Empty = configured with no switches.
fn static_configuration(bytes: &[u8]) -> String {
    let mut best = String::new();
    for s in bytes.split(|b| !(0x20..0x7f).contains(b)) {
        if s.starts_with(b"--") && s.len() > best.len() {
            best = String::from_utf8_lossy(s).into_owned();
        }
    }
    best
}

/// Static variant of [`load_report`] for libs the host cannot load (cross-compiled ELF .so).
pub fn load_report_static(avutil: &Path, avcodec: &Path, avformat: &Path) -> Result<Report, String> {
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
    let (bu, bc, bf) = (read(avutil)?, read(avcodec)?, read(avformat)?);
    Ok(Report {
        avutil_license: static_license(&bu, "avutil", avutil)?,
        avcodec_license: static_license(&bc, "avcodec", avcodec)?,
        avformat_license: static_license(&bf, "avformat", avformat)?,
        configuration: static_configuration(&bc),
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
