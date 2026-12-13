// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Oracle decoder: the dev box's separately built ffmpeg.exe (a different build from BOUNCE's, GPL,
//! test-only, never linked or shipped), run as a child process. It loads its own DLLs from its own
//! folder, so it shares no code instance with the process under test.

use std::path::Path;
use std::process::{Command, Stdio};

pub fn oracle_exe() -> &'static str {
    option_env!("BOUNCE_ORACLE_FFMPEG").unwrap_or("C:/ffmpeg/bin/ffmpeg.exe")
}

/// Decodes audio stream `ordinal` of `path` to planar f64 with the oracle. `channels` must match.
pub fn decode(path: &Path, channels: usize) -> Vec<Vec<f64>> {
    decode_stream(path, 0, channels)
}

pub fn decode_stream(path: &Path, ordinal: usize, channels: usize) -> Vec<Vec<f64>> {
    let out = Command::new(oracle_exe())
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", &format!("0:a:{ordinal}"), "-f", "f64le", "-acodec", "pcm_f64le", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn oracle ffmpeg");
    assert!(out.status.success(), "oracle failed on {}: {}", path.display(), String::from_utf8_lossy(&out.stderr));
    let bytes = out.stdout;
    assert_eq!(bytes.len() % (8 * channels), 0, "oracle output not a whole number of {channels}-ch frames");
    let frames = bytes.len() / (8 * channels);
    let mut planes = vec![Vec::with_capacity(frames); channels];
    for (i, chunk) in bytes.chunks_exact(8).enumerate() {
        planes[i % channels].push(f64::from_le_bytes(chunk.try_into().unwrap()));
    }
    planes
}

/// Runs the oracle with arbitrary args (fixture generation, e.g. muxing a test video). Panics on failure.
pub fn run(args: &[&str]) {
    let out = Command::new(oracle_exe()).args(["-v", "error", "-nostdin", "-y"]).args(args).output().expect("spawn oracle ffmpeg");
    assert!(out.status.success(), "oracle ffmpeg {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
}

/// Independent BS.1770 measurement with the oracle's `loudnorm` analysis pass:
/// (integrated LUFS, true peak dBTP), each with 2 decimals.
pub fn loudness(path: &Path) -> (f64, f64) {
    let out = Command::new(oracle_exe())
        .args(["-hide_banner", "-nostats", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-af", "loudnorm=print_format=json", "-f", "null", "-"])
        .output()
        .expect("spawn oracle ffmpeg");
    let err = String::from_utf8_lossy(&out.stderr);
    let get = |key: &str| -> f64 {
        let k = format!("\"{key}\" : \"");
        let i = err.find(&k).unwrap_or_else(|| panic!("{key} missing in loudnorm output:\n{err}")) + k.len();
        err[i..].split('"').next().unwrap().trim().parse().unwrap()
    };
    (get("input_i"), get("input_tp"))
}

/// Container tags as the oracle sees them (lower-cased keys).
pub fn tags(path: &Path) -> std::collections::BTreeMap<String, String> {
    let out = Command::new(oracle_exe())
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-f", "ffmetadata", "-"])
        .output()
        .expect("spawn oracle ffmpeg");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect()
}

/// Returns (stdout, stderr) of an oracle run that is allowed to fail.
pub fn run_capture(args: &[&str]) -> (bool, String, String) {
    let out = Command::new(oracle_exe()).args(["-nostdin", "-hide_banner"]).args(args).output().expect("spawn oracle ffmpeg");
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}
