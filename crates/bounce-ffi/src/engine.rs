// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! C ABI used by the Flutter UI through `dart:ffi`. Four functions, JSON in and out:
//!
//! ```c
//! void* bounce_open(const char* config_json, char** reply);   // NULL when forwarded or on error
//! char* bounce_call(void* h, const char* request_json);       // always returns a JSON reply
//! void  bounce_free(char* s);                                 // frees every string BOUNCE returns
//! void  bounce_close(void* h);
//! ```
//! Replies are `{"ok":true,...}` or `{"ok":false,"error":"..."}`. No panic ever crosses the boundary.
//!
//! `bounce_open` config: `journal`, `presets` (file), `workers`, `pipe` (bool: become the single
//! instance that receives Explorer batches), `pipe_name` (override), `initial` ({verb, paths}: the
//! `--batch-list` the app was launched with), `shell_menu_file` (where `write_shell_menu` writes).
//! When another instance already owns the pipe, the initial batch is forwarded to it, NULL is
//! returned and the reply says `"forwarded":true`: the app should exit.

use std::ffi::{c_char, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use bounce_core::json::{self, Value};
use bounce_core::preset::{Preset, PresetStore, ANALYZE};
use bounce_core::queue::{Queue, QueueConfig};

/// Strings handed out and not yet freed (tests assert this returns to zero).
static LIVE_STRINGS: AtomicI64 = AtomicI64::new(0);

pub struct Bridge {
    queue: Arc<Queue>,
    shell_menu_file: Option<PathBuf>,
    stop: Arc<AtomicBool>,
    server: Option<std::thread::JoinHandle<()>>,
}

fn out(v: Value) -> *mut c_char {
    let s = CString::new(v.to_string().replace('\0', "")).unwrap_or_default();
    LIVE_STRINGS.fetch_add(1, Ordering::SeqCst);
    s.into_raw()
}

fn ok(mut extra: Value) -> Value {
    match &mut extra {
        Value::Obj(kv) => {
            kv.insert(0, ("ok".into(), true.into()));
            extra
        }
        _ => Value::obj([("ok", true.into())]),
    }
}

fn err(msg: impl Into<String>) -> Value {
    Value::obj([("ok", false.into()), ("error", Value::Str(msg.into()))])
}

unsafe fn input(p: *const c_char) -> Result<Value, String> {
    if p.is_null() {
        return Err("null request".into());
    }
    let s = CStr::from_ptr(p).to_str().map_err(|_| "request is not UTF-8".to_string())?;
    json::parse(s)
}

pub fn live_strings() -> i64 {
    LIVE_STRINGS.load(Ordering::SeqCst)
}

fn open_impl(cfg: &Value) -> Result<(Option<Bridge>, Value), String> {
    let presets = match cfg.str_of("presets") {
        Some(f) => PresetStore::load(Path::new(f))?,
        None => PresetStore::builtin_only(),
    };
    let mut qc = QueueConfig { journal: cfg.str_of("journal").map(PathBuf::from), ..Default::default() };
    if let Some(w) = cfg.get("workers").and_then(Value::as_i64) {
        qc.workers = w.clamp(1, 16) as usize;
    }
    let initial = cfg.get("initial").map(|b| bounce_ipc::Batch {
        verb: b.str_of("verb").unwrap_or("open").to_string(),
        paths: b.get("paths").and_then(Value::as_arr).unwrap_or(&[]).iter().filter_map(|p| p.as_str().map(str::to_string)).collect(),
    });
    let stop = Arc::new(AtomicBool::new(false));
    let mut server_thread = None;
    let queue;
    if cfg.get("pipe").and_then(Value::as_bool).unwrap_or(false) {
        let pipe = cfg.str_of("pipe_name").map(str::to_string).unwrap_or_else(bounce_ipc::pipe_name);
        match bounce_ipc::claim_or_forward(&pipe, initial).map_err(|e| e.to_string())? {
            bounce_ipc::Role::Forwarded(id) => return Ok((None, Value::obj([("forwarded", true.into()), ("batch_id", id.into())]))),
            bounce_ipc::Role::Owner(server) => {
                queue = Arc::new(Queue::open(qc, presets)?);
                let (q, st) = (queue.clone(), stop.clone());
                server_thread = Some(
                    std::thread::Builder::new()
                        .name("bounce-ffi-pipe".into())
                        .spawn(move || {
                            while !st.load(Ordering::SeqCst) {
                                if let Some(r) = server.recv_coalesced(Duration::from_millis(200), Duration::from_millis(250)) {
                                    q.add_batch(&r.batch.verb, &r.batch.paths, 0);
                                }
                            }
                        })
                        .map_err(|e| e.to_string())?,
                );
            }
        }
    } else {
        queue = Arc::new(Queue::open(qc, presets)?);
        if let Some(b) = initial {
            queue.add_batch(&b.verb, &b.paths, 0);
        }
    }
    let resumed = queue.resumed_count();
    let b = Bridge { queue, shell_menu_file: cfg.str_of("shell_menu_file").map(PathBuf::from), stop, server: server_thread };
    Ok((Some(b), Value::obj([("forwarded", false.into()), ("resumed", (resumed as u64).into())])))
}

/// # Safety
/// `config` is a NUL-terminated UTF-8 JSON string (or NULL for defaults); `reply` is NULL or writable.
#[no_mangle]
pub unsafe extern "C" fn bounce_open(config: *const c_char, reply: *mut *mut c_char) -> *mut Bridge {
    let r = catch_unwind(AssertUnwindSafe(|| {
        let cfg = if config.is_null() { Value::Obj(vec![]) } else { input(config)? };
        open_impl(&cfg)
    }));
    let (h, v) = match r {
        Ok(Ok((Some(b), v))) => (Box::into_raw(Box::new(b)), ok(v)),
        Ok(Ok((None, v))) => (std::ptr::null_mut(), ok(v)),
        Ok(Err(e)) => (std::ptr::null_mut(), err(e)),
        Err(_) => (std::ptr::null_mut(), err("internal error (panic) in bounce_open")),
    };
    if !reply.is_null() {
        *reply = out(v);
    }
    h
}

fn menu_text(store: &PresetStore) -> String {
    let mut s = String::from("open\tOpen in BOUNCE...\n");
    for p in store.all().iter().filter(|p| p.id != ANALYZE) {
        s.push_str(&format!("preset:{}\tConvert: {}\n", p.id, p.name.replace(['\t', '\n', '\r'], " ")));
    }
    s.push_str("analyze\tAnalyze loudness and quality\n");
    s
}

fn call_impl(b: &Bridge, req: &Value) -> Result<Value, String> {
    let q = &b.queue;
    let id = || req.get("id").and_then(Value::as_i64).map(|i| i as u64).ok_or("request needs an integer id");
    let changed = |done: bool, what: &str| if done { Ok(Value::Obj(vec![])) } else { Err(format!("{what}: no such item, or not allowed in its current state")) };
    match req.str_of("op").ok_or("request needs an op")? {
        "snapshot" => Ok(q.snapshot_json()),
        "generation" => Ok(Value::obj([("generation", q.generation().into())])),
        "add" => {
            let paths: Vec<String> = req.get("paths").and_then(Value::as_arr).ok_or("add needs paths")?.iter().filter_map(|p| p.as_str().map(str::to_string)).collect();
            let prio = req.get("priority").and_then(Value::as_i64).unwrap_or(0) as i32;
            let ids: Vec<Value> = match req.str_of("preset") {
                Some(p) => {
                    if q.presets().read().unwrap().get(p).is_none() {
                        return Err(format!("unknown preset '{p}'"));
                    }
                    q.add_batch(&format!("preset:{p}"), &paths, prio)
                }
                None => q.add_batch("open", &paths, prio),
            }
            .into_iter()
            .map(Value::from)
            .collect();
            Ok(Value::obj([("ids", Value::Arr(ids))]))
        }
        "set_priority" => changed(q.set_priority(id()?, req.get("priority").and_then(Value::as_i64).ok_or("needs priority")? as i32), "set_priority"),
        "skip" => changed(q.skip(id()?), "skip"),
        "retry" => changed(q.retry(id()?), "retry"),
        "start" => {
            let p = req.str_of("preset").ok_or("start needs a preset")?;
            if q.presets().read().unwrap().get(p).is_none() {
                return Err(format!("unknown preset '{p}'"));
            }
            changed(q.start(id()?, p), "start")
        }
        "pause" => {
            q.pause(req.get("paused").and_then(Value::as_bool).unwrap_or(true));
            Ok(Value::obj([("paused", q.is_paused().into())]))
        }
        "clear_finished" => Ok(Value::obj([("removed", (q.clear_finished() as u64).into())])),
        "presets" => {
            let list: Vec<Value> = q.presets().read().unwrap().all().iter().map(Preset::to_json).collect();
            Ok(Value::obj([("presets", Value::Arr(list))]))
        }
        "save_preset" => {
            let p = Preset::from_json(req.get("preset").ok_or("save_preset needs a preset")?)?;
            let store = q.presets();
            let mut s = store.write().unwrap();
            s.upsert(p);
            s.save()?;
            Ok(Value::Obj(vec![]))
        }
        "delete_preset" => {
            let pid = req.str_of("id").ok_or("delete_preset needs an id")?;
            let store = q.presets();
            let mut s = store.write().unwrap();
            if !s.remove(pid) {
                return Err(format!("no preset '{pid}'"));
            }
            s.save()?;
            Ok(Value::Obj(vec![]))
        }
        "write_shell_menu" => {
            let file = b.shell_menu_file.clone().ok_or("no shell_menu_file configured")?;
            let text = menu_text(&q.presets().read().unwrap());
            if let Some(d) = file.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
            Ok(Value::obj([("file", file.to_string_lossy().into_owned().into())]))
        }
        "version" => {
            let r = bounce_codec::lib_report();
            Ok(Value::obj([
                ("bounce", env!("CARGO_PKG_VERSION").into()),
                ("avcodec", bounce_codec::version_string(r.avcodec_version).into()),
                ("avcodec_license", r.avcodec_license.as_str().into()),
                ("native_aac", bounce_codec::NATIVE_AAC.into()),
                ("licence_warnings", Value::Arr(bounce_codec::runtime_licence_warnings().into_iter().map(Value::from).collect())),
            ]))
        }
        other => Err(format!("unknown op '{other}'")),
    }
}

/// # Safety
/// `h` comes from `bounce_open` and is not closed; `req` is a NUL-terminated UTF-8 JSON string.
#[no_mangle]
pub unsafe extern "C" fn bounce_call(h: *mut Bridge, req: *const c_char) -> *mut c_char {
    let r = catch_unwind(AssertUnwindSafe(|| {
        if h.is_null() {
            return Err("null handle".to_string());
        }
        call_impl(&*h, &input(req)?)
    }));
    out(match r {
        Ok(Ok(v)) => ok(v),
        Ok(Err(e)) => err(e),
        Err(_) => err("internal error (panic) in bounce_call"),
    })
}

/// # Safety
/// `s` is NULL or a string returned by BOUNCE that has not been freed yet.
#[no_mangle]
pub unsafe extern "C" fn bounce_free(s: *mut c_char) {
    if !s.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| drop(CString::from_raw(s))));
        LIVE_STRINGS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Parses a GetOpenFileNameW multi-select buffer: `dir\0file1\0file2\0\0`, or `fullpath\0\0`.
pub fn parse_multiselect(buf: &[u16]) -> Vec<String> {
    let parts: Vec<String> = buf.split(|&c| c == 0).take_while(|s| !s.is_empty()).map(String::from_utf16_lossy).collect();
    match parts.len() {
        0 => vec![],
        1 => parts,
        _ => parts[1..].iter().map(|f| format!("{}\\{f}", parts[0].trim_end_matches('\\'))).collect(),
    }
}

#[cfg(windows)]
fn pick_files_impl(title: &str) -> Result<Vec<String>, String> {
    #[repr(C)]
    struct OpenFileNameW {
        struct_size: u32,
        owner: isize,
        instance: isize,
        filter: *const u16,
        custom_filter: *mut u16,
        max_cust_filter: u32,
        filter_index: u32,
        file: *mut u16,
        max_file: u32,
        file_title: *mut u16,
        max_file_title: u32,
        initial_dir: *const u16,
        title: *const u16,
        flags: u32,
        file_offset: u16,
        file_extension: u16,
        def_ext: *const u16,
        cust_data: isize,
        hook: isize,
        template_name: *const u16,
        reserved_ptr: isize,
        reserved: u32,
        flags_ex: u32,
    }
    #[link(name = "comdlg32")]
    extern "system" {
        fn GetOpenFileNameW(ofn: *mut OpenFileNameW) -> i32;
        fn CommDlgExtendedError() -> u32;
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(r: *mut std::ffi::c_void, model: u32) -> i32;
    }
    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> isize;
    }
    const OFN_EXPLORER: u32 = 0x0008_0000;
    const OFN_ALLOWMULTISELECT: u32 = 0x200;
    const OFN_FILEMUSTEXIST: u32 = 0x1000;
    const OFN_PATHMUSTEXIST: u32 = 0x800;
    let exts = "*.wav;*.w64;*.rf64;*.bwf;*.aif;*.aiff;*.caf;*.flac;*.m4a;*.m4b;*.mp4;*.mov;*.mkv;*.mka;*.webm;*.avi;*.wmv;*.wma;*.mp3;*.mp2;*.aac;*.ac3;*.eac3;*.dts;*.ogg;*.oga;*.opus;*.wv;*.ape;*.tta;*.dsf;*.dff;*.mpc";
    let filter: Vec<u16> = format!("Audio and video\0{exts}\0All files\0*.*\0\0").encode_utf16().collect();
    let title_w: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
    let mut buf = vec![0u16; 1 << 17];
    unsafe {
        CoInitializeEx(std::ptr::null_mut(), 2); // apartment; harmless if already initialised
        let mut ofn: OpenFileNameW = std::mem::zeroed();
        ofn.struct_size = std::mem::size_of::<OpenFileNameW>() as u32;
        ofn.owner = GetForegroundWindow();
        ofn.filter = filter.as_ptr();
        ofn.filter_index = 1;
        ofn.file = buf.as_mut_ptr();
        ofn.max_file = buf.len() as u32;
        ofn.title = title_w.as_ptr();
        ofn.flags = OFN_EXPLORER | OFN_ALLOWMULTISELECT | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST;
        if GetOpenFileNameW(&mut ofn) == 0 {
            let e = CommDlgExtendedError();
            return if e == 0 { Ok(vec![]) } else { Err(format!("file dialog error {e:#x}")) };
        }
    }
    Ok(parse_multiselect(&buf))
}

/// Native multi-select "Add files" dialog. Returns `{"ok":true,"paths":[...]}` (empty when cancelled).
/// Standalone (no handle) so the UI can call it from a background isolate.
///
/// # Safety
/// `title` is NULL or a NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn bounce_pick_files(title: *const c_char) -> *mut c_char {
    let t = if title.is_null() { "Add audio or video files".to_string() } else { CStr::from_ptr(title).to_string_lossy().into_owned() };
    let r = catch_unwind(AssertUnwindSafe(|| {
        #[cfg(windows)]
        {
            pick_files_impl(&t)
        }
        #[cfg(not(windows))]
        {
            let _ = t;
            Err::<Vec<String>, String>("file dialog not available on this platform".into())
        }
    }));
    out(match r {
        Ok(Ok(p)) => Value::obj([("ok", true.into()), ("paths", Value::Arr(p.into_iter().map(Value::from).collect()))]),
        Ok(Err(e)) => err(e),
        Err(_) => err("internal error (panic) in bounce_pick_files"),
    })
}

/// Stops the pipe listener and the queue. Running jobs stay `pending` in the journal (resumed next time).
///
/// # Safety
/// `h` is NULL or a handle from `bounce_open` that has not been closed.
#[no_mangle]
pub unsafe extern "C" fn bounce_close(h: *mut Bridge) {
    if h.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let mut b = Box::from_raw(h);
        b.stop.store(true, Ordering::SeqCst);
        // Join the listener (it holds the pipe and a queue reference) so close is complete on return.
        if let Some(t) = b.server.take() {
            let _ = t.join();
        }
        drop(b);
    }));
}
