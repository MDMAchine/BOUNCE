// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 1a teeth: atomic writes survive a hard kill (TerminateProcess) mid-encode.
//! A) In-place: `x.flac -> x.flac --overwrite`, killed mid-run: the source must be byte-identical.
//! B) New target: `x.wav -> y.flac`, killed mid-run: y.flac must not exist at all.
//! C) A clean re-run afterwards succeeds, is bit-exact, and leaves no tmp file behind.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use bounce_testkit::{file_hash, scratch_dir, signal, wav};

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_bounce-cli"))
}

/// Waits until any watched file (the tmp name, and the final name in case a broken writer goes direct)
/// has grown by at least `min_bytes` past its starting size, then kills `child`. Returns bytes seen.
fn kill_mid_write(mut child: Child, watch: &[&Path], min_bytes: u64) -> u64 {
    let t0 = Instant::now();
    let base: Vec<u64> = watch.iter().map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)).collect();
    loop {
        for (p, b) in watch.iter().zip(&base) {
            if let Ok(m) = std::fs::metadata(p) {
                let grew = m.len() != *b && (m.len() >= min_bytes || m.len() < *b);
                if grew && (m.len() >= min_bytes || *b > 0) {
                    child.kill().expect("kill");
                    let _ = child.wait();
                    return m.len();
                }
            }
        }
        if let Ok(Some(st)) = child.try_wait() {
            panic!("converter finished ({st}) before it could be killed; make the fixture longer");
        }
        assert!(t0.elapsed() < Duration::from_secs(60), "no output file ever grew: {watch:?}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn make_source(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    // 180 s, 96 kHz, 24-bit stereo program material (~104 MB WAV): long enough to kill mid-run.
    let sr = 96000;
    let frames = sr as usize * 180;
    let mut t = signal::program(frames, sr as f64, 2, 0.9, 77);
    for p in t.iter_mut() {
        signal::quantize_int(p, 24);
    }
    let wav_path = dir.join("long.wav");
    wav::write_wav(&wav_path, sr, &t, wav::WavSample::Int(24));
    let flac_path = dir.join("long.flac");
    let st = cli().args(["convert"]).arg(&wav_path).args(["-o"]).arg(&flac_path).args(["--level", "5"]).stdout(Stdio::null()).status().unwrap();
    assert!(st.success(), "fixture flac conversion failed");
    (wav_path, flac_path)
}

#[test]
fn hard_kill_never_damages_source_or_leaves_partial_target() {
    let dir = scratch_dir("atomic_kill");
    // Guard: the spawned CLI must load BOUNCE's own LGPL libav.
    let libs = cli().arg("libs").output().unwrap();
    let libs_txt = String::from_utf8_lossy(&libs.stdout);
    assert!(libs_txt.contains("licence check: pure LGPL-2.1+"), "CLI loaded a foreign libav:\n{libs_txt}");
    let (wav_path, flac_path) = make_source(&dir);

    // B) new target, killed mid-run
    let target_b = dir.join("fresh.flac");
    let child = cli().args(["convert"]).arg(&wav_path).args(["-o"]).arg(&target_b).args(["--level", "8"]).stdout(Stdio::null()).spawn().unwrap();
    let tmp_b = dir.join("fresh.flac.bounce.tmp");
    let seen_b = kill_mid_write(child, &[&tmp_b, &target_b], 4 << 20);
    println!("B new target: killed with {seen_b} bytes in tmp; final exists = {}", target_b.exists());
    assert!(!target_b.exists(), "a partial file appeared at the final target path");

    // A) in-place, killed mid-run
    let before = file_hash(&flac_path);
    let size_before = std::fs::metadata(&flac_path).unwrap().len();
    let child = cli()
        .args(["convert"])
        .arg(&flac_path)
        .args(["-o"])
        .arg(&flac_path)
        .args(["--level", "8", "--overwrite"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let tmp_a = dir.join("long.flac.bounce.tmp");
    let seen = kill_mid_write(child, &[&tmp_a, &flac_path], 4 << 20);
    let after = file_hash(&flac_path);
    let size_after = std::fs::metadata(&flac_path).unwrap().len();
    println!("A in-place: killed with {seen} bytes in tmp; source {size_before} -> {size_after} bytes, hash {before:016x} -> {after:016x}");
    assert_eq!(after, before, "source master changed after a killed in-place conversion");

    // C) clean re-run of A: succeeds, bit-exact, no tmp left behind
    let out = cli().args(["convert"]).arg(&flac_path).args(["-o"]).arg(&flac_path).args(["--level", "8", "--overwrite"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    println!("C re-run:\n{text}");
    assert!(out.status.success(), "re-run failed: {}", String::from_utf8_lossy(&out.stderr));
    assert!(text.contains("verified bit-exact"), "in-place re-encode must verify bit-exact");
    assert!(!tmp_a.exists(), "stale tmp file was not cleaned up");
}
