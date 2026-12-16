// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Renderer guard on the REAL app (opt-in: needs `tools/build_app.ps1` output).
//! `cargo test -p bounce-cli --test render_guard -- --ignored --nocapture`
//!
//! Launches dist\bounce.exe under each guard path and checks, from the app's own decision log
//! (BOUNCE_RENDER_LOG) and the real screen, that:
//! - a normal desktop session keeps hardware D3D11;
//! - a Remote Desktop session (SM_REMOTESESSION, simulated by the BOUNCE_TEST_REMOTE_SESSION seam)
//!   selects WARP and ANGLE's D3D11CreateDevice calls are really redirected to WARP;
//! - a failed D3D11 present on both hardware and WARP selects the Flutter software renderer
//!   (every ANGLE D3D11 attempt refused);
//! and that every path paints a non-blank window (a flat white or black frame fails).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use bounce_testkit::scratch_dir;
use bounce_testkit::screen::{capture_window, find_window};

#[link(name = "user32")]
extern "system" {
    fn PostMessageW(w: isize, msg: u32, wp: usize, lp: isize) -> i32;
}

fn wait(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let t0 = Instant::now();
    while !f() {
        assert!(t0.elapsed() < Duration::from_secs(secs), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Value of `"key":<value>` in a one-line JSON object (string quotes stripped).
fn field(line: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\":");
    let rest = &line[line.find(&pat)? + pat.len()..];
    let end = rest.find([',', '}']).unwrap_or(rest.len());
    Some(rest[..end].trim_matches('"').to_string())
}

struct Run {
    decision: String,
    started: String,
    stddev: f64,
    mean: f64,
    white: f64,
    black: f64,
    blank: bool,
}

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn launch(exe: &Path, dir: &Path, name: &str, env: &[(&str, &str)]) -> Run {
    let log = dir.join(format!("{name}_render.jsonl"));
    let data = dir.join(format!("{name}_data"));
    let mut cmd = Command::new(exe);
    for k in ["BOUNCE_RENDERER", "BOUNCE_TEST_REMOTE_SESSION", "BOUNCE_TEST_D3D_FAIL"] {
        cmd.env_remove(k);
    }
    cmd.env("BOUNCE_RENDER_LOG", &log)
        .env("BOUNCE_DATA_DIR", &data)
        .env("BOUNCE_PIPE_NAME", format!(r"\\.\pipe\bounce-render-{}-{name}", std::process::id()))
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = Kill(cmd.spawn().expect("spawn bounce.exe"));
    let pid = child.0.id();
    wait("main window", 30, || find_window(pid, "BOUNCE").is_some());
    let hwnd = find_window(pid, "BOUNCE").unwrap();
    std::thread::sleep(Duration::from_millis(2500));
    let frame = capture_window(hwnd);
    frame.write_bmp(&dir.join(format!("{name}.bmp"))).unwrap();
    let s = frame.stats(40);
    unsafe { PostMessageW(hwnd, 0x0010, 0, 0) }; // WM_CLOSE
    wait("app exit", 30, || child.0.try_wait().ok().flatten().is_some());
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    let pick = |ev: &str| text.lines().find(|l| field(l, "event").as_deref() == Some(ev)).unwrap_or("").to_string();
    Run { decision: pick("decision"), started: pick("started"), stddev: s.stddev, mean: s.mean, white: s.white_frac, black: s.black_frac, blank: s.is_blank() }
}

fn num(line: &str, key: &str) -> i64 {
    field(line, key).and_then(|v| v.parse().ok()).unwrap_or(-1)
}

#[test]
#[ignore = "needs the built app: tools/build_app.ps1"]
fn guard_selects_warp_on_remote_and_software_on_failed_present() {
    let dist = PathBuf::from(std::env::var("BOUNCE_DIST").unwrap_or(r"C:\MD_FastScratch\bounce_build\dist\BOUNCE".into()));
    let exe = dist.join("bounce.exe");
    assert!(exe.is_file(), "no {}", exe.display());
    let dir = scratch_dir("render_guard");

    // (name, env, expected mode, expected reason)
    let cases: [(&str, Vec<(&str, &str)>, &str, &str); 3] = [
        ("desktop", vec![], "hardware", "default"),
        ("remote", vec![("BOUNCE_TEST_REMOTE_SESSION", "1")], "warp", "remote_session"),
        ("present_failed", vec![("BOUNCE_TEST_D3D_FAIL", "all")], "software", "hardware_and_warp_failed"),
    ];
    let mut fails = Vec::new();
    println!("{:<15} {:<9} {:<26} {:>6} {:>6} {:>6} {:>6} {:>6} {:>6} {:>7} {:>6} {:>6}  verdict",
        "case", "mode", "reason", "hook", "calls", "warp", "refuse", "mean", "stddev", "white", "black", "blank");
    for (name, env, want_mode, want_reason) in &cases {
        let r = launch(&exe, &dir, name, env);
        let mode = field(&r.decision, "mode").unwrap_or_else(|| "NO_LOG".into());
        let reason = field(&r.decision, "reason").unwrap_or_default();
        let hook = field(&r.decision, "hook").unwrap_or_default();
        let (calls, warp, refused) = (num(&r.started, "d3d11_create_calls"), num(&r.started, "forced_warp"), num(&r.started, "refused"));
        let mut why = Vec::new();
        if mode != *want_mode {
            why.push(format!("mode {mode} != {want_mode}"));
        }
        if reason != *want_reason {
            why.push(format!("reason {reason:?} != {want_reason}"));
        }
        match *want_mode {
            "hardware" => {
                if warp != 0 || refused != 0 {
                    why.push(format!("hardware path touched D3D11 calls (warp {warp}, refused {refused})"));
                }
            }
            "warp" => {
                if hook != "installed" || warp < 1 || warp != calls {
                    why.push(format!("WARP not enforced: hook {hook}, forced {warp} of {calls} D3D11CreateDevice calls"));
                }
            }
            _ => {
                if hook != "installed" || refused < 1 || refused != calls {
                    why.push(format!("software not enforced: hook {hook}, refused {refused} of {calls}"));
                }
            }
        }
        if r.blank {
            why.push("blank window".into());
        }
        println!("{:<15} {:<9} {:<26} {:>6} {:>6} {:>6} {:>6} {:>6.1} {:>6.1} {:>7.3} {:>6.3} {:>6}  {}",
            name, mode, reason, hook.chars().take(6).collect::<String>(), calls, warp, refused, r.mean, r.stddev, r.white, r.black, r.blank,
            if why.is_empty() { "PASS".to_string() } else { format!("FAIL: {}", why.join("; ")) });
        if !why.is_empty() {
            fails.push(format!("{name}: {}", why.join("; ")));
        }
    }
    println!("screenshots + logs: {}", dir.display());
    assert!(fails.is_empty(), "{fails:#?}");
}
