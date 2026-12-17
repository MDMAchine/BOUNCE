// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Cross-compiled (Android aarch64) libav*.so files cannot be loaded on the build host, so the gate
//! must read their licence + configure strings statically from the ELF bytes.
//! The fixtures below mimic what FFmpeg embeds: `avX_license()` returns a pointer into the literal
//! "libavX license: <licence>", and `avcodec_configuration()` returns the bare configure line.

use std::path::{Path, PathBuf};
use std::process::Command;

fn fake_elf(dir: &Path, name: &str, strings: &[&str]) {
    // ELF64 little-endian header ident + e_machine = EM_AARCH64 (183), then padding and strings.
    let mut b = vec![0x7f, b'E', b'L', b'F', 2, 1, 1, 0];
    b.resize(18, 0);
    b.extend_from_slice(&183u16.to_le_bytes());
    b.resize(256, 0);
    b.extend_from_slice(b"\x01\x02junk\x00av_log\x00");
    for s in strings {
        b.extend_from_slice(s.as_bytes());
        b.push(0);
        b.extend_from_slice(&[0xff, 0x00, 0x13]);
    }
    std::fs::write(dir.join(name), b).unwrap();
}

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bounce_licgate_static_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn make_set(dir: &Path, lic: &str, codec_lic: &str, config: &str) {
    fake_elf(dir, "libavutil.so", &[&format!("libavutil license: {lic}"), "--not-the-config"]);
    fake_elf(dir, "libavcodec.so", &[&format!("libavcodec license: {codec_lic}"), config]);
    fake_elf(dir, "libavformat.so", &[&format!("libavformat license: {lic}")]);
}

const LGPL: &str = "LGPL version 2.1 or later";
const GOOD_CFG: &str = "--prefix=/c/MD_FastScratch/bounce_build/prefix_android_arm64 --target-os=android --arch=aarch64 --enable-cross-compile --enable-shared --disable-static --disable-programs --enable-libmp3lame --enable-libopus";

#[test]
fn static_report_reads_lgpl_android_so() {
    let d = scratch("good");
    make_set(&d, LGPL, LGPL, GOOD_CFG);
    let r = bounce_licgate::load_report(&d);
    println!("load_report(lgpl .so set) = {r:?}");
    let r = r.expect("static .so report must load on any host");
    assert_eq!(r.avutil_license, LGPL);
    assert_eq!(r.avcodec_license, LGPL);
    assert_eq!(r.avformat_license, LGPL);
    assert_eq!(r.configuration, GOOD_CFG);
    let v = bounce_licgate::evaluate(&r);
    println!("violations = {}", v.len());
    assert!(v.is_empty(), "{v:?}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn static_gate_rejects_gpl_android_so() {
    let d = scratch("gpl");
    let cfg = format!("{GOOD_CFG} --enable-gpl --enable-libx264");
    make_set(&d, LGPL, "GPL version 2 or later", &cfg);
    let out = Command::new(env!("CARGO_BIN_EXE_bounce-licgate")).arg(&d).output().expect("spawn licgate");
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    let code = out.status.code().unwrap_or(-1);
    println!("gate exit={code}\n{text}");
    assert_eq!(code, 1, "GPL .so set must fail the gate with exit 1");
    assert!(text.contains("VIOLATION: avcodec reports licence 'GPL version 2 or later'"));
    assert!(text.contains("--enable-gpl"));
    let _ = std::fs::remove_dir_all(&d);
}
