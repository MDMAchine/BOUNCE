// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Teeth: the gate must REJECT the GPL FFmpeg on this dev box and ACCEPT BOUNCE's own build.
//! Each check runs the gate binary in a fresh process so two libav builds never share a process.

use std::process::Command;

fn run_gate(dir: &str) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_bounce-licgate")).arg(dir).output().expect("spawn licgate");
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    println!("--- gate on {dir}\n{text}");
    (out.status.code().unwrap_or(-1), text)
}

#[test]
fn gate_rejects_gpl_oracle_build() {
    let dir = env!("BOUNCE_ORACLE_FFMPEG_DIR");
    let (code, text) = run_gate(dir);
    assert_eq!(code, 1, "GPL build must fail the gate");
    assert!(text.contains("--enable-gpl"), "violation must name --enable-gpl");
    assert!(text.contains("VIOLATION: avcodec reports licence 'GPL"), "avcodec licence must be flagged");
}

#[test]
fn gate_accepts_bounce_lgpl_build() {
    let dir = format!("{}/bin", env!("BOUNCE_DEPS_DIR"));
    let (code, text) = run_gate(&dir);
    assert_eq!(code, 0, "BOUNCE build must pass the gate");
    assert!(text.contains("avcodec  : LGPL version 2.1 or later"));
}

#[test]
fn unit_rules() {
    use bounce_licgate::*;
    let good = Report {
        avutil_license: REQUIRED_LICENSE.into(),
        avcodec_license: REQUIRED_LICENSE.into(),
        avformat_license: REQUIRED_LICENSE.into(),
        configuration: "--disable-gpl --enable-libmp3lame".into(),
    };
    assert!(evaluate(&good).is_empty(), "--disable-gpl must not be confused with --enable-gpl");
    let mut bad = good.clone();
    bad.configuration.push_str(" --enable-version3");
    assert_eq!(evaluate(&bad), vec![Violation::Switch("--enable-version3".into())]);
    let mut bad2 = good.clone();
    bad2.avformat_license = "nonfree and unredistributable".into();
    assert_eq!(evaluate(&bad2).len(), 1);
}
