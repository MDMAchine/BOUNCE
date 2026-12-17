// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Real screenshots of the compiled app (opt-in: needs `tools/build_app.ps1` output).
//! `cargo test -p bounce-cli --test app_screenshots -- --ignored --nocapture`
//! Output: BMPs + manifest.json in BOUNCE_SCREENSHOT_DIR (default: a scratch dir). docs/screenshots
//! holds PNG copies of an accepted run.
//!
//! Every shot is taken from the real screen of dist\bounce.exe, driven the way a user drives it:
//! - 01: an Explorer batch (the same list file the Explorer menu writes, `--batch-list`) of
//!   -14 LUFS normalisation jobs, plus a second Explorer action (MP3 V0) forwarded over the pipe;
//! - 02: the same queue once it has visibly moved (jobs done, encodes running), conversions in flight;
//! - 03: the real "New preset" button clicked and a preset name typed into the editor.
//! Each shot must be non-blank (a flat white or black frame fails) AND differ from the idle window,
//! so a frozen or never-updated UI fails too.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use bounce_ipc::Batch;
use bounce_testkit::screen::{capture_window, find_window, Frame, PixelStats};
use bounce_testkit::{scratch_dir, signal, wav};

#[repr(C)]
#[derive(Clone, Copy)]
struct KeybdInput {
    vk: u16,
    scan: u16,
    flags: u32,
    time: u32,
    extra: usize,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Input {
    ty: u32,
    ki: KeybdInput,
    _pad: [u8; 8], // INPUT's union is MOUSEINPUT-sized (32 bytes on x64)
}

#[link(name = "user32")]
extern "system" {
    fn PostMessageW(w: isize, msg: u32, wp: usize, lp: isize) -> i32;
    fn SetCursorPos(x: i32, y: i32) -> i32;
    fn mouse_event(flags: u32, dx: u32, dy: u32, data: u32, extra: usize);
    fn SendInput(n: u32, inputs: *const Input, size: i32) -> u32;
    fn GetWindowRect(w: isize, r: *mut [i32; 4]) -> i32;
}

const MIN_DIFF_VS_IDLE: f64 = 1.0; // mean |luminance| change per pixel vs the idle window
const MIN_DIFF_PROGRESS: f64 = 0.2; // 02 vs 01: the queue must have moved (progress, counters, states)

fn wait(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let t0 = Instant::now();
    while !f() {
        assert!(t0.elapsed() < Duration::from_secs(secs), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn key(vk: u16, unicode: u16, up: bool) -> Input {
    let flags = if unicode != 0 { 0x0004 } else { 0 } | if up { 0x0002 } else { 0 }; // UNICODE, KEYUP
    Input { ty: 1, ki: KeybdInput { vk, scan: unicode, flags, time: 0, extra: 0 }, _pad: [0; 8] }
}
fn send(inputs: &[Input]) {
    unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<Input>() as i32) };
}
fn press(vk: u16) {
    send(&[key(vk, 0, false), key(vk, 0, true)]);
}
fn type_text(s: &str) {
    for u in s.encode_utf16() {
        send(&[key(0, u, false), key(0, u, true)]);
        std::thread::sleep(Duration::from_millis(15));
    }
}
/// Left click at (fx, fy) as fractions of the window rect; `from_bottom` = fy is pixels from the bottom.
fn click(hwnd: isize, fx: f64, px_from_bottom: i32) {
    let mut r = [0i32; 4];
    unsafe {
        GetWindowRect(hwnd, &mut r);
        SetCursorPos(r[0] + ((r[2] - r[0]) as f64 * fx) as i32, r[3] - px_from_bottom);
        std::thread::sleep(Duration::from_millis(150));
        mouse_event(0x0002, 0, 0, 0, 0); // LEFTDOWN
        mouse_event(0x0004, 0, 0, 0, 0); // LEFTUP
    }
}

fn diff(a: &Frame, b: &Frame) -> f64 {
    if a.width != b.width || a.height != b.height {
        return 255.0;
    }
    let lum = |p: &[u8]| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
    let n = (a.width * a.height) as f64;
    a.rgb.chunks_exact(3).zip(b.rgb.chunks_exact(3)).map(|(x, y)| (lum(x) - lum(y)).abs()).sum::<f64>() / n
}

struct App(Child);
impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn launch(exe: &Path, data: &Path, pipe: &str, args: &[&str]) -> (App, isize) {
    let mut cmd = Command::new(exe);
    for k in ["BOUNCE_RENDERER", "BOUNCE_TEST_REMOTE_SESSION", "BOUNCE_TEST_D3D_FAIL", "BOUNCE_RENDER_LOG"] {
        cmd.env_remove(k);
    }
    let child = cmd.args(args).env("BOUNCE_DATA_DIR", data).env("BOUNCE_PIPE_NAME", pipe).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("spawn bounce.exe");
    let pid = child.id();
    let app = App(child);
    wait("main window", 30, || find_window(pid, "BOUNCE").is_some());
    let hwnd = find_window(pid, "BOUNCE").unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    (app, hwnd)
}

fn close(mut app: App, hwnd: isize) {
    unsafe { PostMessageW(hwnd, 0x0010, 0, 0) };
    wait("app exit", 30, || app.0.try_wait().ok().flatten().is_some());
}

struct Shot {
    name: &'static str,
    caption: &'static str,
    frame: Frame,
    stats: PixelStats,
    diff_idle: f64,
}

/// 6-minute 24-bit stereo programme fixtures (reused across runs when already present).
fn fixtures(dir: &Path, n: usize) -> Vec<String> {
    let block = signal::program(48_000 * 10, 48_000.0, 2, 0.5, 7);
    (0..n)
        .map(|i| {
            let p = dir.join(format!("Session take {:02}.wav", i + 1));
            if std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0) < 100_000_000 {
                wav::write_wav_repeat(&p, 48_000, &block, 36, 24);
            }
            p.to_string_lossy().replace('/', "\\")
        })
        .collect()
}

#[test]
#[ignore = "needs the built app: tools/build_app.ps1"]
fn real_app_screenshots_queue_progress_and_preset_editor() {
    let dist = PathBuf::from(std::env::var("BOUNCE_DIST").unwrap_or(r"C:\MD_FastScratch\bounce_build\dist\BOUNCE".into()));
    let exe = dist.join("bounce.exe");
    assert!(exe.is_file(), "no {}", exe.display());
    let work = scratch_dir("app_screenshots");
    let out = std::env::var("BOUNCE_SCREENSHOT_DIR").map(PathBuf::from).unwrap_or_else(|_| work.join("shots"));
    std::fs::create_dir_all(&out).unwrap();
    let fix_dir = PathBuf::from(r"C:\MD_FastScratch\bounce_build\testdata\screenshot_fixtures");
    std::fs::create_dir_all(&fix_dir).unwrap();
    let files = fixtures(&fix_dir, 12);
    let pid = std::process::id();
    let mut shots = Vec::new();

    // Session A: idle window, then the preset editor.
    let pipe_a = format!(r"\\.\pipe\bounce-shots-{pid}-a");
    let (app, hwnd) = launch(&exe, &work.join("data_a"), &pipe_a, &[]);
    let idle = capture_window(hwnd);
    idle.write_bmp(&work.join("00_idle.bmp")).unwrap();
    let idle_stats = idle.stats(40);
    click(hwnd, 153.0 / 1320.0, 64); // "New preset" (bottom of the presets column)
    std::thread::sleep(Duration::from_millis(900));
    press(0x09); // Tab -> first field (Name)
    std::thread::sleep(Duration::from_millis(200));
    send(&[key(0x11, 0, false), key(0x41, 0, false), key(0x41, 0, true), key(0x11, 0, true)]); // Ctrl+A replaces "My preset"
    type_text("Club master -9 LUFS");
    std::thread::sleep(Duration::from_millis(600));
    let editor = capture_window(hwnd);
    press(0x1B); // Esc closes the dialog without saving
    std::thread::sleep(Duration::from_millis(300));
    close(app, hwnd);

    // Session B: Explorer batch cold start, then a second Explorer action forwarded over the pipe.
    let pipe_b = format!(r"\\.\pipe\bounce-shots-{pid}-b");
    let lists = work.join("lists");
    let list = bounce_ipc::write_list(&lists, &Batch { verb: "preset:norm-14".into(), paths: files[..6].to_vec() }).unwrap();
    let list_s = list.to_string_lossy().into_owned();
    let (app, hwnd) = launch(&exe, &work.join("data_b"), &pipe_b, &["--batch-list", &list_s]);
    bounce_ipc::send(&pipe_b, &Batch { verb: "preset:mp3-v0".into(), paths: files[6..].to_vec() }, Duration::from_secs(10)).expect("forward second Explorer batch");
    std::thread::sleep(Duration::from_millis(700));
    let queue = capture_window(hwnd);
    // Wait (up to 90 s) until the queue visibly moves: jobs finish, the MP3 encodes start.
    let t0 = Instant::now();
    let progress = loop {
        std::thread::sleep(Duration::from_millis(1000));
        let f = capture_window(hwnd);
        if diff(&f, &queue) >= MIN_DIFF_PROGRESS || t0.elapsed() > Duration::from_secs(90) {
            println!("02 captured {:.1}s after 01", t0.elapsed().as_secs_f64());
            break f;
        }
    };
    close(app, hwnd);

    for (name, caption, frame) in [
        ("01_explorer_batch_queue", "Explorer batch queued: 6 files normalized to -14 LUFS / -1 dBTP plus a second Explorer action (6 files to MP3 V0)", queue),
        ("02_conversion_progress", "Multi-file conversion in flight: LUFS normalization and MP3 encodes running in parallel", progress),
        ("03_custom_preset", "Custom preset editor opened from New preset, name typed", editor),
    ] {
        let stats = frame.stats(40);
        let diff_idle = diff(&frame, &idle);
        frame.write_bmp(&out.join(format!("{name}.bmp"))).unwrap();
        shots.push(Shot { name, caption, frame, stats, diff_idle });
    }

    println!("idle: mean {:.1} stddev {:.1}", idle_stats.mean, idle_stats.stddev);
    println!("{:<26} {:>9} {:>6} {:>6} {:>6} {:>6} {:>9}  verdict", "shot", "size", "mean", "stddev", "white", "black", "diff_idle");
    let mut fails = Vec::new();
    let mut entries = Vec::new();
    let moved = diff(&shots[1].frame, &shots[0].frame);
    println!("02 vs 01 (queue moved): mean |luma diff| {moved:.3} (min {MIN_DIFF_PROGRESS})");
    if moved < MIN_DIFF_PROGRESS {
        fails.push(format!("02_conversion_progress: identical to 01, nothing converted (diff {moved:.3})"));
    }
    for s in &shots {
        let mut why = Vec::new();
        if s.stats.is_blank() {
            why.push("blank frame".to_string());
        }
        if s.diff_idle < MIN_DIFF_VS_IDLE {
            why.push(format!("same as idle (diff {:.2})", s.diff_idle));
        }
        println!("{:<26} {:>4}x{:<4} {:>6.1} {:>6.1} {:>6.3} {:>6.3} {:>9.2}  {}", s.name, s.frame.width, s.frame.height, s.stats.mean, s.stats.stddev, s.stats.white_frac, s.stats.black_frac, s.diff_idle,
            if why.is_empty() { "PASS".into() } else { format!("FAIL: {}", why.join("; ")) });
        if !why.is_empty() {
            fails.push(format!("{}: {}", s.name, why.join("; ")));
        }
        entries.push(format!(
            "    {{\"file\": \"{}.png\", \"caption\": \"{}\", \"width\": {}, \"height\": {}, \"mean_luma\": {:.2}, \"stddev_luma\": {:.2}, \"white_frac\": {:.4}, \"black_frac\": {:.4}, \"mean_abs_diff_vs_idle\": {:.2}}}",
            s.name, s.caption, s.frame.width, s.frame.height, s.stats.mean, s.stats.stddev, s.stats.white_frac, s.stats.black_frac, s.diff_idle
        ));
    }
    let manifest = format!(
        "{{\n  \"source\": \"real screen capture of the compiled dist\\\\bounce.exe (crates/bounce-cli/tests/app_screenshots.rs); no mockups\",\n  \"checks\": \"each frame non-blank (luma stddev >= {}, white/black fraction <= {}) and mean |luma diff| vs the idle window >= {}; 02 differs from 01 by >= {}\",\n  \"shots\": [\n{}\n  ]\n}}\n",
        bounce_testkit::screen::MIN_STDDEV, bounce_testkit::screen::MAX_FLAT_FRAC, MIN_DIFF_VS_IDLE, MIN_DIFF_PROGRESS, entries.join(",\n")
    );
    std::fs::write(out.join("manifest.json"), manifest).unwrap();
    println!("shots + manifest: {}", out.display());
    assert!(fails.is_empty(), "{fails:#?}");
}
