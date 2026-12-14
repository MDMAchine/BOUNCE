// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 2c teeth for the UI bridge, driven ONLY through the C ABI (raw C strings, as dart:ffi does).

use std::ffi::{c_char, CStr, CString};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bounce_core::json::{self, Value};
use bounce_core_ffi::{bounce_call, bounce_close, bounce_free, bounce_open, live_strings, Bridge};
use bounce_testkit::{scratch_dir, signal, wav};

/// Strings are global; serialise tests so the leak counter is meaningful.
static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn take(p: *mut c_char) -> Value {
    assert!(!p.is_null());
    let s = unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_string();
    unsafe { bounce_free(p) };
    json::parse(&s).unwrap_or_else(|e| panic!("reply is not JSON ({e}): {s}"))
}

fn open(cfg: &str) -> (*mut Bridge, Value) {
    let c = CString::new(cfg).unwrap();
    let mut reply: *mut c_char = std::ptr::null_mut();
    let h = unsafe { bounce_open(c.as_ptr(), &mut reply) };
    (h, take(reply))
}

fn call(h: *mut Bridge, req: &str) -> Value {
    let c = CString::new(req).unwrap();
    take(unsafe { bounce_call(h, c.as_ptr()) })
}

fn esc(p: &Path) -> String {
    let mut s = String::new();
    json::escape_into(&mut s, &p.to_string_lossy());
    s
}

fn wav2s(dir: &Path, name: &str, seed: u64) -> PathBuf {
    let mut b = signal::program(48000, 48000.0, 2, 0.5, seed);
    b.iter_mut().for_each(|p| signal::quantize_int(p, 24));
    let p = dir.join(name);
    wav::write_wav_repeat(&p, 48000, &b, 2, 24);
    p
}

fn wait_done(h: *mut Bridge, n: usize) -> Value {
    let t0 = Instant::now();
    loop {
        let s = call(h, r#"{"op":"snapshot"}"#);
        let items = s.get("items").unwrap().as_arr().unwrap();
        if items.len() >= n && items.iter().all(|i| i.str_of("state") == Some("done")) {
            return s;
        }
        assert!(t0.elapsed() < Duration::from_secs(60), "items did not finish: {s}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn bridge_runs_the_queue_and_reports_errors_as_json() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = scratch_dir("ffi_queue");
    let before = live_strings();
    let menu = dir.join("shell_menu.txt");
    let cfg = format!(r#"{{"journal":{},"presets":{},"workers":2,"shell_menu_file":{}}}"#, esc(&dir.join("q.journal")), esc(&dir.join("presets.json")), esc(&menu));
    let (h, r) = open(&cfg);
    assert!(!h.is_null(), "open failed: {r}");
    assert_eq!(r.get("ok").and_then(Value::as_bool), Some(true));

    let a = wav2s(&dir, "a é.wav", 1);
    let b = wav2s(&dir, "b ジ.wav", 2);
    let r = call(h, &format!(r#"{{"op":"add","paths":[{},{}],"preset":"flac","priority":3}}"#, esc(&a), esc(&b)));
    println!("add -> {r}");
    assert_eq!(r.get("ids").unwrap().as_arr().unwrap().len(), 2);
    let s = wait_done(h, 2);
    for i in s.get("items").unwrap().as_arr().unwrap() {
        println!("  {} {} {}", i.str_of("input").unwrap(), i.str_of("state").unwrap(), i.str_of("summary").unwrap());
        assert!(Path::new(i.get("outputs").unwrap().as_arr().unwrap()[0].as_str().unwrap()).is_file());
    }

    // Errors come back as {"ok":false,"error":...}, never a crash.
    for (req, want) in [
        (r#"{"op":"frobnicate"}"#, "unknown op"),
        (r#"{"op":"add","paths":["x"],"preset":"nope"}"#, "unknown preset"),
        (r#"{"op":"skip","id":999}"#, "no such item"),
        (r#"{"op":"save_preset","preset":{"id":"bad","outputs":[{"format":"xyz"}]}}"#, "unknown format"),
        (r#"{"op": "#, "JSON error"),
    ] {
        let r = call(h, req);
        println!("  {req} -> {r}");
        assert_eq!(r.get("ok").and_then(Value::as_bool), Some(false));
        assert!(r.str_of("error").unwrap().contains(want), "expected '{want}' in {r}");
    }
    let null_h = take(unsafe { bounce_call(std::ptr::null_mut(), CString::new("{}").unwrap().as_ptr()) });
    assert!(null_h.str_of("error").unwrap().contains("null handle"));

    // Presets: save a user preset, see it listed, publish the Explorer menu file.
    let r = call(h, r#"{"op":"save_preset","preset":{"id":"opus-96","name":"Opus 96k voice","outputs":[{"format":"opus","bitrate":96000}]}}"#);
    assert_eq!(r.get("ok").and_then(Value::as_bool), Some(true), "{r}");
    let list = call(h, r#"{"op":"presets"}"#);
    assert!(list.get("presets").unwrap().as_arr().unwrap().iter().any(|p| p.str_of("id") == Some("opus-96")));
    assert!(dir.join("presets.json").is_file(), "user preset not persisted");
    let r = call(h, r#"{"op":"write_shell_menu"}"#);
    let text = std::fs::read_to_string(&menu).unwrap();
    println!("shell menu file ({r}):\n{text}");
    assert!(text.contains("preset:opus-96\tConvert: Opus 96k voice\n") && text.starts_with("open\t") && text.contains("analyze\t"));

    let v = call(h, r#"{"op":"version"}"#);
    println!("version: {v}");
    assert!(v.str_of("avcodec_license").unwrap().contains("LGPL"));
    unsafe { bounce_close(h) };
    println!("live strings: before {before}, after {}", live_strings());
    assert_eq!(live_strings(), before, "a reply string leaked");
}

#[test]
fn file_dialog_buffer_parsing() {
    let w = |s: &str| -> Vec<u16> { s.encode_utf16().collect() };
    let single = w("C:\\Music\\Björk.flac\0\0");
    assert_eq!(bounce_core_ffi::parse_multiselect(&single), ["C:\\Music\\Björk.flac"]);
    let multi = w("C:\\Music\0a.wav\0ジ b.flac\0\0");
    assert_eq!(bounce_core_ffi::parse_multiselect(&multi), ["C:\\Music\\a.wav", "C:\\Music\\ジ b.flac"]);
    let root = w("C:\\\0a.wav\0b.wav\0\0");
    assert_eq!(bounce_core_ffi::parse_multiselect(&root), ["C:\\a.wav", "C:\\b.wav"]);
    assert!(bounce_core_ffi::parse_multiselect(&w("\0\0")).is_empty());
}

#[test]
fn bridge_owns_the_pipe_and_a_second_launch_forwards() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = scratch_dir("ffi_pipe");
    let pipe = format!(r"\\.\pipe\bounce-ffitest-{}", std::process::id());
    let mut pj = String::new();
    json::escape_into(&mut pj, &pipe);
    let (h, r) = open(&format!(r#"{{"pipe":true,"pipe_name":{pj},"workers":1}}"#));
    assert!(!h.is_null(), "owner open failed: {r}");
    assert_eq!(r.get("forwarded").and_then(Value::as_bool), Some(false));

    // An Explorer batch over the pipe lands in the queue and converts.
    let x = wav2s(&dir, "x.wav", 3);
    let id = bounce_ipc::send(&pipe, &bounce_ipc::Batch { verb: "preset:mp3-320".into(), paths: vec![x.to_string_lossy().into_owned()] }, Duration::from_secs(5)).unwrap();
    println!("explorer batch acked as {id}");
    // A second app launch with a list file must forward, not open a second queue.
    let y = wav2s(&dir, "y.wav", 4);
    let (h2, r2) = open(&format!(r#"{{"pipe":true,"pipe_name":{pj},"initial":{{"verb":"preset:flac","paths":[{}]}}}}"#, esc(&y)));
    println!("second launch -> {r2}");
    assert!(h2.is_null(), "second launch opened its own queue");
    assert_eq!(r2.get("forwarded").and_then(Value::as_bool), Some(true));
    let s = wait_done(h, 2);
    let items = s.get("items").unwrap().as_arr().unwrap();
    println!("owner queue: {:?}", items.iter().map(|i| (i.str_of("preset").unwrap().to_string(), i.str_of("state").unwrap().to_string())).collect::<Vec<_>>());
    assert_eq!(items.len(), 2);
    assert!(x.with_extension("mp3").is_file() && y.with_extension("flac").is_file());
    unsafe { bounce_close(h) };
    // After close the name is free again.
    let (h3, r3) = open(&format!(r#"{{"pipe":true,"pipe_name":{pj}}}"#));
    assert!(!h3.is_null(), "pipe not released by bounce_close: {r3}");
    unsafe { bounce_close(h3) };
}
