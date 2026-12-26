// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! SPEC 4.3 negative fixtures: the gate must FAIL CLOSED when handed a GPL / non-free codec flag or a
//! missing / broken third-party notice fixture, and still pass BOUNCE's real notices (positive control).
//! Everything here goes through the public `evaluate` API or the gate binary, so a gate that silently
//! ignores a case shows up as a wrong count / exit code, never as a compile error.

use std::path::{Path, PathBuf};
use std::process::Command;

const LGPL: &str = "LGPL version 2.1 or later";
const GOOD_CFG: &str = "--enable-shared --disable-static --disable-programs --enable-libmp3lame --enable-libopus --enable-libsoxr --enable-libvorbis";

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bounce_licgate_neg_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn fake_elf(dir: &Path, name: &str, strings: &[&str]) {
    let mut b = vec![0x7f, b'E', b'L', b'F', 2, 1, 1, 0];
    b.resize(18, 0);
    b.extend_from_slice(&183u16.to_le_bytes());
    b.resize(256, 0);
    for s in strings {
        b.extend_from_slice(s.as_bytes());
        b.push(0);
        b.extend_from_slice(&[0xff, 0x00, 0x13]);
    }
    std::fs::write(dir.join(name), b).unwrap();
}

/// A libav*.so set whose licence strings all claim LGPL; only the configure line varies.
fn lgpl_so_set(dir: &Path, config: &str) {
    fake_elf(dir, "libavutil.so", &[&format!("libavutil license: {LGPL}")]);
    fake_elf(dir, "libavcodec.so", &[&format!("libavcodec license: {LGPL}"), config]);
    fake_elf(dir, "libavformat.so", &[&format!("libavformat license: {LGPL}")]);
}

fn gate(args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_bounce-licgate")).args(args).output().expect("spawn licgate");
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    (out.status.code().unwrap_or(-1), text)
}

fn lgpl_report(cfg: &str) -> bounce_licgate::Report {
    bounce_licgate::Report {
        avutil_license: LGPL.into(),
        avcodec_license: LGPL.into(),
        avformat_license: LGPL.into(),
        configuration: cfg.into(),
    }
}

/// Every one of these would put GPL or non-free code into an FFmpeg build. FFmpeg's configure maps
/// '-' to '_' in option names, so `--enable-libfdk_aac` is the same switch as `--enable-libfdk-aac`.
const BAD_FLAGS: &[&str] = &[
    "--enable-gpl",
    "--enable-nonfree",
    "--enable-version3",
    "--enable-libfdk-aac",
    "--enable-libfdk_aac",
    "--enable_nonfree",
    "\"--enable-gpl\"",
    "--enable-libx264",
    "--enable-libx265",
    "--enable-libxvid",
    "--enable-librubberband",
    "--enable-libvidstab",
    "--enable-frei0r",
    "--enable-decklink",
    "--enable-libnpp",
    "--enable-cuda-nvcc",
];

#[test]
fn gpl_and_nonfree_codec_flags_fail_closed() {
    assert!(bounce_licgate::evaluate(&lgpl_report(GOOD_CFG)).is_empty(), "clean LGPL config must pass");
    // Look-alikes that must NOT trip the gate (no false positives on BOUNCE's own switches).
    for ok in ["--disable-gpl", "--disable-nonfree", "--disable-libx264", "--enable-libmp3lame"] {
        let v = bounce_licgate::evaluate(&lgpl_report(&format!("{GOOD_CFG} {ok}")));
        println!("{ok:<26} violations={}", v.len());
        assert!(v.is_empty(), "{ok} must not be flagged: {v:?}");
    }
    let mut rejected = 0;
    println!("{:<26} {:>10}  result", "flag", "violations");
    for f in BAD_FLAGS {
        let v = bounce_licgate::evaluate(&lgpl_report(&format!("{GOOD_CFG} {f}")));
        let ok = !v.is_empty();
        rejected += ok as usize;
        println!("{f:<26} {:>10}  {}", v.len(), if ok { "REJECTED" } else { "MISSED" });
    }
    println!("rejected {rejected}/{} bad flags", BAD_FLAGS.len());
    assert_eq!(rejected, BAD_FLAGS.len(), "every GPL/non-free flag must fail the gate");
}

#[test]
fn gate_binary_rejects_gpl_codec_lib_without_enable_gpl() {
    // A doctored build: licence strings say LGPL but a GPL-only encoder library was linked in.
    let d = scratch("x264");
    lgpl_so_set(&d, &format!("{GOOD_CFG} --enable-libx264"));
    let (code, text) = gate(&[d.to_str().unwrap()]);
    println!("gate exit={code}\n{text}");
    let _ = std::fs::remove_dir_all(&d);
    assert_eq!(code, 1, "GPL codec library must fail the gate with exit 1");
    assert!(text.contains("--enable-libx264"), "violation must name the flag");
}

/// Copies the real notices file + LICENSES/ into `dir`, then lets `edit` break one thing.
fn notice_fixture(tag: &str, edit: impl FnOnce(&Path, String) -> Option<String>) -> PathBuf {
    let d = scratch(tag);
    let root = repo_root();
    std::fs::create_dir_all(d.join("LICENSES")).unwrap();
    for e in std::fs::read_dir(root.join("LICENSES")).unwrap().flatten() {
        std::fs::copy(e.path(), d.join("LICENSES").join(e.file_name())).unwrap();
    }
    let text = std::fs::read_to_string(root.join("THIRD_PARTY_NOTICES.md")).unwrap();
    if let Some(t) = edit(&d, text) {
        std::fs::write(d.join("THIRD_PARTY_NOTICES.md"), t).unwrap();
    }
    d
}

fn drop_row(text: &str, component: &str) -> String {
    text.lines().filter(|l| !(l.starts_with('|') && l.contains(component))).collect::<Vec<_>>().join("\n")
}

#[test]
fn notice_fixtures_fail_closed() {
    let lib_dir = scratch("notice_libs");
    lgpl_so_set(&lib_dir, GOOD_CFG);
    let lib = lib_dir.to_str().unwrap().to_string();
    let real = repo_root().join("THIRD_PARTY_NOTICES.md");

    let cases: Vec<(&str, PathBuf, i32)> = vec![
        ("real THIRD_PARTY_NOTICES.md (control)", real.clone(), 0),
        ("notices file missing", notice_fixture("missing", |_, _| None).join("THIRD_PARTY_NOTICES.md"), 1),
        ("FFmpeg row removed", notice_fixture("noffmpeg", |_, t| Some(drop_row(&t, "FFmpeg"))).join("THIRD_PARTY_NOTICES.md"), 1),
        ("LAME row removed", notice_fixture("nolame", |_, t| Some(drop_row(&t, "LAME"))).join("THIRD_PARTY_NOTICES.md"), 1),
        (
            "FFmpeg row says GPL",
            notice_fixture("gplrow", |_, t| Some(t.replacen("| LGPL-2.1-or-later | `LICENSES/FFmpeg", "| GPL-2.0-or-later | `LICENSES/FFmpeg", 1)))
                .join("THIRD_PARTY_NOTICES.md"),
            1,
        ),
        (
            "non-free component row added",
            notice_fixture("nonfree", |_, t| Some(format!("{t}\n| libfdk-aac 2.0 | Fraunhofer FDK AAC (non-free) | `LICENSES/fdk.txt` | x |\n")))
                .join("THIRD_PARTY_NOTICES.md"),
            1,
        ),
        (
            "FFmpeg licence text missing",
            notice_fixture("notext", |d, t| {
                std::fs::remove_file(d.join("LICENSES/FFmpeg-LGPL-2.1.txt")).unwrap();
                Some(t)
            })
            .join("THIRD_PARTY_NOTICES.md"),
            1,
        ),
        ("empty notices file", notice_fixture("empty", |_, _| Some(String::new())).join("THIRD_PARTY_NOTICES.md"), 1),
    ];

    let mut good = 0;
    println!("{:<40} {:>6} {:>6}  result", "notice fixture", "want", "got");
    for (name, path, want) in &cases {
        let (got, text) = gate(&[&lib, "--notices", path.to_str().unwrap()]);
        let ok = got == *want;
        good += ok as usize;
        println!("{name:<40} {want:>6} {got:>6}  {}", if ok { "PASS" } else { "FAIL" });
        if !ok || *want != 0 {
            for l in text.lines().filter(|l| l.contains("VIOLATION") || l.contains("LICGATE")) {
                println!("    {l}");
            }
        }
    }
    println!("notice fixtures {good}/{} as expected", cases.len());
    for (_, p, _) in &cases {
        if p != &real {
            let _ = std::fs::remove_dir_all(p.parent().unwrap());
        }
    }
    let _ = std::fs::remove_dir_all(&lib_dir);
    assert_eq!(good, cases.len(), "every broken notice fixture must fail the gate (exit 1)");
}
