// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 2c teeth: a journalled queue survives a hard kill.
//! `bounce-cli queue` converts 6 files; it is killed (TerminateProcess) right after the 2nd finishes,
//! while the 3rd is mid-encode. A second run of the same journal must:
//! - re-run exactly the interrupted item(s), never a finished one (output mtimes unchanged);
//! - leave no partial final file at kill time and no `.bounce.tmp` after the resume;
//! - produce every output bit-exact to its source (checked by the independent oracle decoder).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use bounce_testkit::{compare_exact, oracle, scratch_dir, signal, wav};

fn last_states(journal: &Path) -> std::collections::BTreeMap<u64, String> {
    let mut m = std::collections::BTreeMap::new();
    let text = std::fs::read_to_string(journal).unwrap_or_default();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f.as_slice() {
            ["add", id, _, _, _, state, ..] => {
                m.insert(id.parse().unwrap(), state.to_string());
            }
            ["state", id, s, ..] => {
                m.insert(id.parse().unwrap(), s.to_string());
            }
            _ => {}
        }
    }
    m
}

fn run_with_deadline(mut c: Command, secs: u64) -> (i32, String, String) {
    let mut child = c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let t0 = Instant::now();
    loop {
        if let Some(st) = child.try_wait().unwrap() {
            let mut out = String::new();
            let mut err = String::new();
            use std::io::Read;
            child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
            child.stderr.take().unwrap().read_to_string(&mut err).unwrap();
            return (st.code().unwrap_or(-1), out, err);
        }
        if t0.elapsed() > Duration::from_secs(secs) {
            let _ = child.kill();
            panic!("bounce-cli queue did not finish within {secs}s (stuck item?)");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
// The poll loop's only exits are the kill+wait branch and the timeout branch (also kill+wait); the lint
// cannot see through the loop.
#[allow(clippy::zombie_processes)]
fn queue_resumes_after_hard_kill_without_redoing_work() {
    let dir = scratch_dir("queue_resume");
    let journal = dir.join("queue.journal");
    let sr = 96000u32;
    let mut sources: Vec<(PathBuf, Vec<Vec<f64>>)> = Vec::new();
    for i in 0..6 {
        let mut block = signal::program(sr as usize * 10, sr as f64, 2, 0.6, 100 + i);
        block.iter_mut().for_each(|p| signal::quantize_int(p, 24));
        let p = dir.join(format!("track {i} é.wav"));
        wav::write_wav_repeat(&p, sr, &block, 12, 24); // 2 min each, ~69 MB
        sources.push((p, block));
    }
    let exe = env!("CARGO_BIN_EXE_bounce-cli");
    let mut first = Command::new(exe);
    first.args(["queue", "--journal"]).arg(&journal).args(["--preset", "flac", "--workers", "1"]);
    for (p, _) in &sources {
        first.arg(p);
    }
    let mut child = first.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let t0 = Instant::now();
    let at_kill = loop {
        let st = last_states(&journal);
        if st.values().filter(|s| *s == "done").count() >= 2 {
            child.kill().unwrap();
            child.wait().unwrap();
            break last_states(&journal);
        }
        if t0.elapsed() > Duration::from_secs(300) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("first run never finished two items");
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let done_before: Vec<u64> = at_kill.iter().filter(|(_, s)| *s == "done").map(|(i, _)| *i).collect();
    let running: Vec<u64> = at_kill.iter().filter(|(_, s)| *s == "running").map(|(i, _)| *i).collect();
    println!("killed after {:.1}s: done {done_before:?}, running {running:?}", t0.elapsed().as_secs_f64());
    let flac = |id: u64| sources[(id - 1) as usize].0.with_extension("flac");
    for id in &running {
        assert!(!flac(*id).exists(), "interrupted item {id} left a final file");
    }
    let mtimes: Vec<_> = done_before.iter().map(|id| std::fs::metadata(flac(*id)).unwrap().modified().unwrap()).collect();

    let mut second = Command::new(exe);
    second.args(["queue", "--journal"]).arg(&journal).arg("--json");
    let (code, out, err) = run_with_deadline(second, 600);
    println!("resume run: exit {code}; stderr: {}", err.trim());
    assert_eq!(code, 0, "resume run failed: {out}");
    let snap = bounce_core::json::parse(out.trim()).unwrap();
    let items = snap.get("items").unwrap().as_arr().unwrap();
    for it in items {
        let id = it.get("id").unwrap().as_i64().unwrap() as u64;
        println!("  item {id}: {} runs={} {}", it.str_of("state").unwrap(), it.get("runs").unwrap().as_i64().unwrap(), it.str_of("summary").unwrap());
        assert_eq!(it.str_of("state"), Some("done"));
        let want_runs = if running.contains(&id) { 2 } else { 1 };
        assert_eq!(it.get("runs").unwrap().as_i64(), Some(want_runs), "item {id} run count");
        assert!(it.str_of("summary").unwrap().contains("1 verified bit-exact"), "engine verify missing for {id}");
    }
    assert_eq!(items.len(), 6);
    assert!(err.contains(&format!("resumed {} interrupted", running.len())) || running.is_empty(), "resume count not reported");
    for (id, t) in done_before.iter().zip(&mtimes) {
        assert_eq!(&std::fs::metadata(flac(*id)).unwrap().modified().unwrap(), t, "finished item {id} was rewritten");
    }
    let tmps = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".bounce.tmp")).count();
    assert_eq!(tmps, 0, ".bounce.tmp files left behind");
    // Reference = the oracle's own decode of the source WAV (write_wav_repeat applies per-repeat gain,
    // so the generator block is not the file content).
    for (id, (src, _)) in sources.iter().enumerate() {
        let got = oracle::decode(&src.with_extension("flac"), 2);
        let want = oracle::decode(src, 2);
        let (bad, maxd) = compare_exact(&want, &got);
        println!("  oracle: item {} {} frames, mismatches {bad} (max {maxd:e})", id + 1, got[0].len());
        assert_eq!(bad, 0, "item {} not bit-exact", id + 1);
    }
}
