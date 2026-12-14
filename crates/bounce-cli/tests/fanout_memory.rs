// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 1b teeth: decode ONCE, fan out to 3 formats, bounded memory.
//! The same 3-output job (24-bit WAV master + 16-bit FLAC + 320k MP3) runs on a ~100 MB and a ~1 GB
//! source. Requirements: one decode pass with frames_decoded == source frames; peak working set of the
//! CLI process < 64 MB in both runs, and the 1 GB run uses < 16 MB more than the 100 MB run.
//! The 4.3 GB (RF64) size is opt-in: `cargo test -- --ignored fanout_rf64`.

use std::process::Command;

use bounce_testkit::{scratch_dir, signal, wav};

#[cfg(windows)]
fn peak_working_set(child: &std::process::Child) -> u64 {
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    #[derive(Default)]
    struct Pmc {
        cb: u32,
        page_faults: u32,
        peak_ws: usize,
        ws: usize,
        a: usize,
        b: usize,
        c: usize,
        d: usize,
        pagefile: usize,
        peak_pagefile: usize,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn K32GetProcessMemoryInfo(h: *mut std::ffi::c_void, pmc: *mut Pmc, cb: u32) -> i32;
    }
    let mut p = Pmc { cb: std::mem::size_of::<Pmc>() as u32, ..Default::default() };
    let ok = unsafe { K32GetProcessMemoryInfo(child.as_raw_handle() as _, &mut p, p.cb) };
    assert!(ok != 0, "GetProcessMemoryInfo failed");
    p.peak_ws as u64
}

fn json_u64(s: &str, key: &str) -> u64 {
    let k = format!("\"{key}\":");
    let i = s.find(&k).unwrap_or_else(|| panic!("{key} missing in {s}")) + k.len();
    s[i..].chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap()
}

/// Runs the 3-output job; returns (frames_decoded, decode_passes, peak working set bytes, stdout json).
fn run_fanout(dir: &std::path::Path, src: &std::path::Path, tag: &str) -> (u64, u64, u64, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_bounce-cli"))
        .arg("convert")
        .arg(src)
        .args(["--overwrite", "--json", "--verify", "length", "-o"])
        .arg(dir.join(format!("{tag}_master.wav")))
        .args(["--bits", "24", "-o"])
        .arg(dir.join(format!("{tag}_archive.flac")))
        .args(["--bits", "16", "-o"])
        .arg(dir.join(format!("{tag}_promo.mp3")))
        .args(["--bitrate", "320k"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = String::new();
    use std::io::Read;
    child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    let st = child.wait().unwrap();
    let peak = peak_working_set(&child);
    assert!(st.success(), "fan-out job failed: {out}");
    (json_u64(&out, "frames_decoded"), json_u64(&out, "decode_passes"), peak, out)
}

fn make_source(dir: &std::path::Path, name: &str, target_bytes: u64) -> (std::path::PathBuf, u64) {
    let sr = 48000u32;
    let block_frames = sr as usize * 10;
    let mut block = signal::program(block_frames, sr as f64, 2, 0.9, 99);
    block.iter_mut().for_each(|p| signal::quantize_int(p, 24));
    let repeats = (target_bytes / (block_frames as u64 * 6)).max(1) as usize;
    let p = dir.join(name);
    let frames = wav::write_wav_repeat(&p, sr, &block, repeats, 24);
    (p, frames)
}

#[test]
fn fanout_decodes_once_with_bounded_memory() {
    let dir = scratch_dir("fanout_mem");
    let (small, small_frames) = make_source(&dir, "small.wav", 100 << 20);
    let (large, large_frames) = make_source(&dir, "large.wav", 1 << 30);
    let (fd_s, passes_s, peak_s, _) = run_fanout(&dir, &small, "s");
    let (fd_l, passes_l, peak_l, json_l) = run_fanout(&dir, &large, "l");
    println!("small: {small_frames} frames -> decoded {fd_s} in {passes_s} pass, peak WS {:.1} MB", peak_s as f64 / 1048576.0);
    println!("large: {large_frames} frames -> decoded {fd_l} in {passes_l} pass, peak WS {:.1} MB", peak_l as f64 / 1048576.0);
    println!("large job report: {}", &json_l[..json_l.len().min(600)]);
    assert_eq!((fd_s, passes_s), (small_frames, 1));
    assert_eq!((fd_l, passes_l), (large_frames, 1));
    assert!(peak_s < 64 << 20 && peak_l < 64 << 20, "peak working set over 64 MB");
    assert!(peak_l < peak_s + (16 << 20), "memory grew with file length: {peak_s} -> {peak_l}");
}

#[test]
#[ignore = "opt-in: writes ~13 GB of scratch (4.3 GB source + RF64 master)"]
fn fanout_rf64() {
    let dir = scratch_dir("fanout_rf64");
    let sr = 48000u32;
    let block_frames = sr as usize * 10;
    let mut block = signal::program(block_frames, sr as f64, 2, 0.9, 7);
    block.iter_mut().for_each(|p| signal::quantize_int(p, 24));
    // Source stays under 4 GB (plain RIFF); the 32-bit-float master (8 B/frame) passes 4 GB -> RF64.
    // 1200 x 10 s @ 48k = 576M frames: 3.46 GB of 24-bit source -> 4.61 GB float master.
    let src = dir.join("big.wav");
    let frames = wav::write_wav_repeat(&src, sr, &block, 1200, 24);
    let master = dir.join("big_master.wav");
    let mut child = Command::new(env!("CARGO_BIN_EXE_bounce-cli"))
        .arg("convert")
        .arg(&src)
        .args(["--overwrite", "--json", "--verify", "length", "-o"])
        .arg(&master)
        .args(["--bits", "f32", "-o"])
        .arg(dir.join("big.flac"))
        .args(["-o"])
        .arg(dir.join("big.mp3"))
        .args(["--bitrate", "320k"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = String::new();
    use std::io::Read;
    child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    let st = child.wait().unwrap();
    let peak = peak_working_set(&child);
    let head = std::fs::read(&master).map(|b| b[..4].to_vec()).unwrap_or_default();
    let size = std::fs::metadata(&master).map(|m| m.len()).unwrap_or(0);
    println!("rf64: {frames} frames, master {size} bytes, magic {:?}, peak WS {:.1} MB", String::from_utf8_lossy(&head), peak as f64 / 1048576.0);
    assert!(st.success(), "{out}");
    assert!(size > u32::MAX as u64);
    assert_eq!(&head, b"RF64");
    assert_eq!(json_u64(&out, "frames_decoded"), frames);
    assert!(peak < 64 << 20);
}
