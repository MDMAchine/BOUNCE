// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Atomic output files. Every output renders to `<target>.bounce.tmp` in the target's directory.
//! Only after the encoder is finished, the data is flushed to disk and verification passes does the
//! tmp file replace the target in one rename. A cancel, error or crash never truncates or zero-bytes
//! an existing file (including the source itself during an in-place conversion).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const TMP_SUFFIX: &str = ".bounce.tmp";

pub fn tmp_path_for(final_path: &Path) -> PathBuf {
    let mut s = final_path.as_os_str().to_owned();
    s.push(TMP_SUFFIX);
    PathBuf::from(s)
}

#[derive(Debug)]
pub struct AtomicOutput {
    final_path: PathBuf,
    tmp_path: PathBuf,
    committed: bool,
}

impl AtomicOutput {
    /// Reserves the tmp name. A stale `<target>.bounce.tmp` (ours by name, e.g. from a killed run)
    /// is removed first.
    pub fn new(final_path: &Path) -> io::Result<Self> {
        let tmp_path = tmp_path_for(final_path);
        if tmp_path.exists() {
            fs::remove_file(&tmp_path)?;
        }
        if let Some(dir) = final_path.parent() {
            if !dir.as_os_str().is_empty() {
                fs::create_dir_all(dir)?;
            }
        }
        Ok(Self { final_path: final_path.to_path_buf(), tmp_path, committed: false })
    }

    pub fn tmp(&self) -> &Path {
        &self.tmp_path
    }

    pub fn final_path(&self) -> &Path {
        &self.final_path
    }

    /// Flushes the finished tmp file to stable storage and atomically replaces the target.
    pub fn commit(mut self) -> io::Result<PathBuf> {
        {
            let f = fs::OpenOptions::new().read(true).write(true).open(&self.tmp_path)?;
            f.sync_all()?; // FlushFileBuffers
        }
        // std::fs::rename on Windows = MoveFileExW(MOVEFILE_REPLACE_EXISTING) / POSIX-semantics rename:
        // the target is replaced in one step; there is never a moment with a truncated target.
        fs::rename(&self.tmp_path, &self.final_path)?;
        self.committed = true;
        Ok(self.final_path.clone())
    }
}

impl Drop for AtomicOutput {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.tmp_path);
        }
    }
}

/// True if `a` and `b` name the same file (b may not exist yet). Case-insensitive on Windows.
pub fn same_file(a: &Path, b: &Path) -> bool {
    let ca = match fs::canonicalize(a) {
        Ok(p) => p,
        Err(_) => return false,
    };
    let cb = match fs::canonicalize(b) {
        Ok(p) => p,
        Err(_) => match (b.parent().and_then(|p| fs::canonicalize(if p.as_os_str().is_empty() { Path::new(".") } else { p }).ok()), b.file_name()) {
            (Some(dir), Some(name)) => dir.join(name),
            _ => return false,
        },
    };
    if cfg!(windows) {
        ca.to_string_lossy().to_lowercase() == cb.to_string_lossy().to_lowercase()
    } else {
        ca == cb
    }
}
