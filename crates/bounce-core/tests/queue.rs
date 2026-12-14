// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 2c teeth: queue ordering, skip/cancel, journal replay, presets and the JSON reader.
//! Every conversion here is real (real WAV fixtures through the real engine).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bounce_core::json::{self, Value};
use bounce_core::preset::{builtin, Preset, PresetStore, ANALYZE};
use bounce_core::queue::{ItemState, Queue, QueueConfig};
use bounce_testkit::{scratch_dir, signal, wav};

fn wav_secs(dir: &Path, name: &str, secs: usize, seed: u64) -> PathBuf {
    let sr = 48000u32;
    let mut block = signal::program(sr as usize, sr as f64, 2, 0.5, seed);
    block.iter_mut().for_each(|p| signal::quantize_int(p, 24));
    let p = dir.join(name);
    wav::write_wav_repeat(&p, sr, &block, secs, 24);
    p
}

fn queue(workers: usize, journal: Option<PathBuf>) -> Queue {
    Queue::open(QueueConfig { journal, workers }, PresetStore::builtin_only()).unwrap()
}

fn name_of(i: &bounce_core::queue::Item) -> String {
    i.input.file_stem().unwrap().to_string_lossy().into_owned()
}

#[test]
fn priority_then_fifo_with_live_bump() {
    let dir = scratch_dir("queue_prio");
    let q = queue(1, None);
    q.pause(true);
    let mut ids = std::collections::HashMap::new();
    for (n, p) in [("a", 0), ("b", 5), ("c", 0), ("d", 5), ("e", 9)] {
        let f = wav_secs(&dir, &format!("{n}.wav"), 1, n.as_bytes()[0] as u64);
        ids.insert(n, q.add(&f, Some("flac"), p));
    }
    assert!(q.set_priority(ids["c"], 10), "priority change on a pending item");
    q.pause(false);
    assert!(q.wait_idle(Duration::from_secs(120)), "queue did not finish");
    let mut s = q.snapshot();
    s.sort_by_key(|i| i.started_order);
    let order: Vec<String> = s.iter().map(name_of).collect();
    println!("start order: {order:?} (priorities a0 b5 c0->10 d5 e9)");
    for i in &s {
        println!("  {} {:?} runs={} {}", name_of(i), i.state, i.runs, i.summary);
        assert_eq!(i.state, ItemState::Done);
        assert!(Path::new(&i.outputs[0]).is_file());
    }
    assert_eq!(order, ["c", "e", "b", "d", "a"]);
}

#[test]
fn skip_pending_and_cancel_running() {
    let dir = scratch_dir("queue_cancel");
    let long = wav_secs(&dir, "long.wav", 600, 1); // 10 min, ~172 MB
    let x = wav_secs(&dir, "x.wav", 1, 2);
    let y = wav_secs(&dir, "y.wav", 1, 3);
    let q = queue(1, None);
    q.pause(true);
    let (il, ix, iy) = (q.add(&long, Some("flac"), 5), q.add(&x, Some("flac"), 0), q.add(&y, Some("flac"), 0));
    assert!(q.skip(ix), "skip of a pending item");
    q.pause(false);
    let t0 = Instant::now();
    let progressed = loop {
        let s = q.snapshot();
        let l = s.iter().find(|i| i.id == il).unwrap();
        if l.state == ItemState::Running && l.progress.0 > 48000 * 10 {
            break l.progress;
        }
        assert!(t0.elapsed() < Duration::from_secs(60), "long item never progressed: {:?}", l.state);
        std::thread::sleep(Duration::from_millis(5));
    };
    let t_cancel = Instant::now();
    assert!(q.skip(il), "cancel of the running item");
    let cancel_ms = loop {
        let s = q.snapshot();
        if s.iter().find(|i| i.id == il).unwrap().state != ItemState::Running {
            break t_cancel.elapsed().as_secs_f64() * 1e3;
        }
        assert!(t_cancel.elapsed() < Duration::from_secs(10), "cancel ignored");
        std::thread::sleep(Duration::from_millis(2));
    };
    assert!(q.wait_idle(Duration::from_secs(60)));
    let s = q.snapshot();
    let st = |id| s.iter().find(|i| i.id == id).unwrap().clone();
    let out_long = dir.join("long.flac");
    let tmp_long = bounce_core::atomic::tmp_path_for(&out_long);
    println!(
        "long: cancelled at {}/{} frames, state settled {cancel_ms:.0} ms after skip -> {:?}; x {:?}; y {:?} ({})",
        progressed.0,
        progressed.1,
        st(il).state,
        st(ix).state,
        st(iy).state,
        st(iy).summary
    );
    println!("long.flac exists {}, long.flac.bounce.tmp exists {}, x.flac exists {}", out_long.exists(), tmp_long.exists(), dir.join("x.flac").exists());
    assert_eq!(st(il).state, ItemState::Cancelled);
    assert!(cancel_ms < 2000.0, "cancel took {cancel_ms:.0} ms");
    assert!(!out_long.exists() && !tmp_long.exists(), "cancelled job left a file behind");
    assert_eq!(st(ix).state, ItemState::Skipped);
    assert!(!dir.join("x.flac").exists(), "skipped item was converted");
    assert_eq!(st(iy).state, ItemState::Done);
    assert!(dir.join("y.flac").is_file());
}

#[test]
fn journal_replay_requeues_interrupted_and_ignores_torn_tail() {
    let dir = scratch_dir("queue_journal");
    let j = dir.join("queue.journal");
    let files: Vec<PathBuf> = (0..3).map(|i| wav_secs(&dir, &format!("t{i}.wav"), 1, 10 + i)).collect();
    {
        let q = queue(1, Some(j.clone()));
        q.pause(true);
        for f in &files {
            q.add(f, Some("flac"), 0);
        }
    }
    // Simulate a crash: item 1 was running, and the write of item 2's next record was torn.
    let mut text = std::fs::read_to_string(&j).unwrap();
    text.push_str("state\t1\trunning\t\nstate\t2\tdo");
    std::fs::write(&j, &text).unwrap();
    {
        let q = queue(1, Some(j.clone()));
        q.pause(true);
        let s = q.snapshot();
        println!("after replay: resumed {} | {:?}", q.resumed_count(), s.iter().map(|i| (i.id, i.state.name(), i.runs)).collect::<Vec<_>>());
        assert_eq!(q.resumed_count(), 1, "the interrupted item was not re-queued");
        assert_eq!((s[0].state.clone(), s[0].runs), (ItemState::Pending, 1));
        assert!(s.iter().all(|i| i.state == ItemState::Pending), "torn line changed state");
        q.pause(false);
        assert!(q.wait_idle(Duration::from_secs(60)));
    }
    let q = queue(1, Some(j.clone()));
    assert!(q.wait_idle(Duration::from_secs(5)));
    let s = q.snapshot();
    println!("reopened: {:?}", s.iter().map(|i| (i.id, i.state.name(), i.runs)).collect::<Vec<_>>());
    assert!(s.iter().all(|i| i.state == ItemState::Done), "not all done");
    assert_eq!(s.iter().map(|i| i.runs).collect::<Vec<_>>(), [2, 1, 1], "a finished item was run again");
    assert_eq!(q.resumed_count(), 0);
    for f in &files {
        assert!(f.with_extension("flac").is_file());
    }
}

#[test]
fn staged_open_waits_for_a_preset_and_analyze_runs() {
    let dir = scratch_dir("queue_staged");
    let f = wav_secs(&dir, "s.wav", 2, 5);
    let q = queue(1, None);
    let ids = q.add_batch("open", &[f.to_string_lossy().into_owned()], 0);
    let an = q.add_batch("analyze", &[f.to_string_lossy().into_owned()], 0);
    assert!(q.wait_idle(Duration::from_secs(60)));
    let s = q.snapshot();
    assert_eq!(s.iter().find(|i| i.id == ids[0]).unwrap().state, ItemState::Staged, "open must wait for the user");
    let a = s.iter().find(|i| i.id == an[0]).unwrap();
    println!("analyze: {:?} {}", a.state, a.summary);
    assert_eq!(a.state, ItemState::Done);
    assert!(a.summary.contains("LUFS") && a.summary.contains("dBTP"));
    assert!(q.start(ids[0], "mp3-320"));
    assert!(q.wait_idle(Duration::from_secs(60)));
    assert!(dir.join("s.mp3").is_file());
}

#[test]
fn presets_round_trip_validate_and_match_the_shell_menu() {
    for p in builtin() {
        let back = Preset::from_json(&json::parse(&p.to_json().to_string()).unwrap()).unwrap();
        assert_eq!(Preset { builtin: true, ..back }, p, "round trip of {}", p.id);
    }
    let store = PresetStore::builtin_only();
    let mut menu_ids = Vec::new();
    for e in bounce_shell::default_menu() {
        let id = match e.verb.strip_prefix("preset:") {
            Some(id) => id.to_string(),
            None if e.verb == "analyze" => ANALYZE.to_string(),
            None => continue,
        };
        assert!(store.get(&id).is_some(), "Explorer menu verb {} has no built-in preset", e.verb);
        menu_ids.push(id);
    }
    println!("menu presets all built in: {menu_ids:?}");

    let dir = scratch_dir("presets");
    let file = dir.join("presets.json");
    std::fs::write(
        &file,
        r#"{"presets":[
          {"id":"flac","name":"FLAC fast","outputs":[{"format":"flac","level":5}]},
          {"id":"stems","name":"Master + promo","outputs":[
             {"format":"wav","bits":24,"subfolder":"masters","suffix":" (master)"},
             {"format":"mp3","bitrate":320000,"rate":44100,"dither":"shaped","phase":"minimum"}],
           "loudness":{"lufs":-16,"tp":-1.5,"limit":true},"overwrite":"replace"}]}"#,
    )
    .unwrap();
    let mut s = PresetStore::load(&file).unwrap();
    assert_eq!(s.get("flac").unwrap().outputs[0].compression, Some(5), "user preset must override the built-in");
    let stems = s.get("stems").unwrap().clone();
    let music = dir.join("music");
    let job = stems.job_for(&music.join("song.flac"));
    let paths: Vec<PathBuf> = job.outputs.iter().map(|o| o.path.clone()).collect();
    println!("stems job outputs: {paths:?}");
    assert_eq!(paths, [music.join("masters").join("song (master).wav"), music.join("song.mp3")]);
    assert_eq!(job.loudness.as_ref().unwrap().target_lufs, Some(-16.0));
    s.save().unwrap();
    let again = PresetStore::load(&file).unwrap();
    assert_eq!(again.get("stems"), s.get("stems"));
    assert!(s.remove("flac"));
    assert_eq!(s.get("flac").unwrap().outputs[0].compression, Some(8), "removing an override must restore the built-in");

    // A preset can never overwrite (or 'skip as existing') its own source.
    let src = dir.join("x.flac");
    std::fs::write(&src, b"x").unwrap();
    let p = store.get("flac").unwrap().outputs[0].path_for(&src);
    assert_eq!(p.file_name().unwrap(), "x (BOUNCE).flac");

    for (bad, want) in [
        (r#"{"presets":[{"id":"a","outputs":[{"format":"xyz"}]}]}"#, "unknown format"),
        (r#"{"presets":[{"id":"a","outputs":[{"format":"flac","subfolder":"..\\up"}]}]}"#, "plain folder name"),
        (r#"{"presets":[{"id":"a","outputs":[]}]}"#, "at least one output"),
        (r#"{"presets":[{"id":"a","outputs":[{"format":"flac"}],}]}"#, "JSON error"),
    ] {
        std::fs::write(&file, bad).unwrap();
        let e = PresetStore::load(&file).unwrap_err();
        println!("rejected: {e}");
        assert!(e.contains(want), "expected '{want}' in: {e}");
    }
}

#[test]
fn json_reader_is_strict() {
    let v = json::parse(r#" {"a":[1,-2.5e3,true,null,"x\"\\\/\n\u00e9\ud83d\ude00"],"b":{}} "#).unwrap();
    assert_eq!(v.get("a").unwrap().as_arr().unwrap()[4].as_str(), Some("x\"\\/\né😀"));
    assert_eq!(json::parse(&v.to_string()).unwrap(), v, "writer/reader round trip");
    let deep = format!("{}{}", "[".repeat(100), "]".repeat(100));
    let mut rejected = 0;
    for bad in ["[1,]", "{\"a\":1,}", "01", "1.", "\"\\ud800\"", "\"a\u{1}\"", "tru", "{1:2}", "[1] x", deep.as_str(), "\"\\x\""] {
        let e = json::parse(bad);
        assert!(e.is_err(), "accepted invalid JSON: {bad}");
        rejected += 1;
    }
    println!("rejected {rejected}/11 invalid documents");
    assert_eq!(Value::obj([("n", f64::NAN.into())]).to_string(), r#"{"n":null}"#);
}
