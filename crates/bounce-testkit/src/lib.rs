// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! BOUNCE test kit. Everything a teeth test needs, with NO dependence on BOUNCE's own codec path:
//! - deterministic signal generators (seeded),
//! - an independent WAV writer (fixtures never touch our FFmpeg),
//! - the oracle decoder (the dev box's separate GPL ffmpeg.exe, run as a child process; never shipped),
//! - measurements (FFT, RMS, THD+N, band energy) and file hashing.

pub mod dsd;
pub mod fft;
pub mod measure;
pub mod oracle;
pub mod screen;
pub mod signal;
pub mod wav;
#[cfg(windows)]
pub mod win;

use std::path::{Path, PathBuf};

/// A fresh, unique scratch directory for one test (under BOUNCE_TEST_SCRATCH).
pub fn scratch_dir(test: &str) -> PathBuf {
    let root = PathBuf::from(option_env!("BOUNCE_TEST_SCRATCH").unwrap_or("C:/MD_FastScratch/bounce_build/testdata"));
    let dir = root.join(format!("{}_{}", test, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

/// FNV-1a 64 over file bytes. Used to prove a file is byte-identical before/after (not adversarial).
pub fn file_hash(p: &Path) -> u64 {
    let bytes = std::fs::read(p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()));
    fnv1a(&bytes)
}

pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Compares two planar signals sample-for-sample. Returns (mismatching samples, max |diff|).
pub fn compare_exact(a: &[Vec<f64>], b: &[Vec<f64>]) -> (usize, f64) {
    assert_eq!(a.len(), b.len(), "channel count differs: {} vs {}", a.len(), b.len());
    let mut bad = 0;
    let mut maxd = 0.0f64;
    for (x, y) in a.iter().zip(b) {
        assert_eq!(x.len(), y.len(), "length differs: {} vs {}", x.len(), y.len());
        for (p, q) in x.iter().zip(y) {
            if p.to_bits() != q.to_bits() && p != q {
                bad += 1;
                maxd = maxd.max((p - q).abs());
            }
        }
    }
    (bad, maxd)
}

pub fn db(x: f64) -> f64 {
    20.0 * x.max(1e-300).log10()
}
