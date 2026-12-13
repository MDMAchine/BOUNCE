// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 1d at the CLI surface: `convert --lufs --limit` and `album`.

use std::process::Command;

use bounce_testkit::{oracle, scratch_dir, signal, wav};

fn src(dir: &std::path::Path, name: &str, gain: f64) -> std::path::PathBuf {
    let mut t = signal::program(48000 * 15, 48000.0, 2, 0.5, name.len() as u64);
    for p in t.iter_mut() {
        p.iter_mut().for_each(|v| *v *= gain);
        signal::quantize_int(p, 24);
    }
    let p = dir.join(format!("{name}.wav"));
    wav::write_wav(&p, 48000, &t, wav::WavSample::Int(24));
    p
}

#[test]
fn cli_album_and_limit() {
    let dir = scratch_dir("cli_loud");
    let a = src(&dir, "alpha", 0.3);
    let b = src(&dir, "beta_track", 0.1);
    let out = dir.join("album_out");
    let o = Command::new(env!("CARGO_BIN_EXE_bounce-cli"))
        .arg("album")
        .arg(&a)
        .arg(&b)
        .arg("--out-dir")
        .arg(&out)
        .args(["--format", "flac", "--bits", "24", "--lufs", "-16", "--overwrite"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&o.stdout);
    println!("{text}{}", String::from_utf8_lossy(&o.stderr));
    assert!(o.status.success());
    let (ia, _) = oracle::loudness(&a);
    let (ib, _) = oracle::loudness(&b);
    let (oa, _) = oracle::loudness(&out.join("alpha.flac"));
    let (ob, _) = oracle::loudness(&out.join("beta_track.flac"));
    println!("album via CLI: in diff {:.2} LU, out diff {:.2} LU", ia - ib, oa - ob);
    assert!(((ia - ib) - (oa - ob)).abs() <= 0.1);

    let lim = dir.join("limited.flac");
    let o = Command::new(env!("CARGO_BIN_EXE_bounce-cli"))
        .arg("convert")
        .arg(&b)
        // fixture PLR is ~6.8 dB, so -6 LUFS puts peaks near +0.8 dBTP: the limiter must engage
        .args(["--lufs", "-6", "--limit", "--tp", "-1", "--overwrite", "--json", "-o"])
        .arg(&lim)
        .output()
        .unwrap();
    let js = String::from_utf8_lossy(&o.stdout);
    let (il, tpl) = oracle::loudness(&lim);
    println!("convert --lufs -6 --limit: oracle {il:.2} LUFS / {tpl:.2} dBTP; json loudness: {}", &js[js.find("\"loudness\"").unwrap_or(0)..].chars().take(200).collect::<String>());
    assert!(o.status.success());
    assert!(js.contains("\"limited\":true"));
    assert!((il - -6.0).abs() <= 0.3 && tpl <= -0.9);
}
