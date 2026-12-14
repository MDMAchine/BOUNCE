// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 2a teeth: the Explorer menu turns a 500-file selection into ONE batch and at most ONE process.
//!
//! 1. In-process COM: cascading root -> preset leaf -> Invoke(500 Unicode paths) on a cold start, then
//!    again with BOUNCE running. Exactly one receiver process; two batches of 500; exact path hashes.
//! 2. Cold-start race: 8 simultaneous senders with nothing running -> exactly one owner, nothing lost.
//! 3. Real shell, real registry: the per-user (HKCU) classic verb for a test-only CLSID and a test-only
//!    extension, invoked through the shell's own IContextMenu in a MEDIUM-integrity child (as Explorer
//!    runs), then uninstalled with no keys left behind.
//!
//! Every test uses its own pipe name, list dir and log, so nothing touches a real BOUNCE install.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use bounce_shell::{reg, Guid, CLSID_BOUNCE_MENU, CLSID_BOUNCE_TEST_OPEN, IID_ICLASSFACTORY, IID_IEXPLORERCOMMAND};
use bounce_testkit::scratch_dir;

static ENV: Mutex<()> = Mutex::new(());

const S_OK: i32 = 0;
const BHID_SFUIOBJECT: Guid = Guid::new(0x3981_e225, 0xf559, 0x11d3, [0x8e, 0x3a, 0x00, 0xc0, 0x4f, 0x68, 0x37, 0xd5]);
const IID_ICONTEXTMENU: Guid = Guid::new(0x0002_14e4, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
const TEST_VERB: &str = "BOUNCE_TEST";
const TEST_EXT: &str = ".bouncetest";

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(r: *mut c_void, model: u32) -> i32;
    fn CoTaskMemFree(p: *mut c_void);
}
#[link(name = "shell32")]
extern "system" {
    fn SHParseDisplayName(name: *const u16, bc: *mut c_void, pidl: *mut *mut c_void, sfgao_in: u32, sfgao_out: *mut u32) -> i32;
    fn SHCreateShellItemArrayFromIDLists(n: u32, pidls: *const *mut c_void, out: *mut *mut c_void) -> i32;
}
#[link(name = "user32")]
extern "system" {
    fn CreatePopupMenu() -> isize;
    fn DestroyMenu(m: isize) -> i32;
    fn GetMenuItemCount(m: isize) -> i32;
    fn GetMenuItemID(m: isize, pos: i32) -> u32;
}

/// Calls vtable slot `idx` of a COM object.
unsafe fn vf<T: Copy>(obj: *mut c_void, idx: usize) -> T {
    let vt = *(obj as *const *const usize);
    std::mem::transmute_copy(&*vt.add(idx))
}
type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;
unsafe fn release(o: *mut c_void) {
    vf::<ReleaseFn>(o, 2)(o);
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn backslashed(p: &Path) -> PathBuf {
    PathBuf::from(p.to_string_lossy().replace('/', "\\"))
}

/// `n` real (empty) files with Unicode names, in a stable order.
fn make_files(dir: &Path, n: usize, ext: &str) -> Vec<String> {
    let sel = backslashed(&dir.join("selection"));
    std::fs::create_dir_all(&sel).unwrap();
    (0..n)
        .map(|i| {
            let p = sel.join(format!("{i:03} Björk ジョガ ñ € «x»{ext}"));
            std::fs::write(&p, b"").unwrap();
            p.to_string_lossy().into_owned()
        })
        .collect()
}

unsafe fn shell_array(paths: &[String]) -> *mut c_void {
    let mut pidls = Vec::with_capacity(paths.len());
    for p in paths {
        let mut pidl = std::ptr::null_mut();
        let hr = SHParseDisplayName(wide(p).as_ptr(), std::ptr::null_mut(), &mut pidl, 0, std::ptr::null_mut());
        assert_eq!(hr, S_OK, "SHParseDisplayName({p}) = {hr:#x}");
        pidls.push(pidl);
    }
    let mut arr = std::ptr::null_mut();
    let hr = SHCreateShellItemArrayFromIDLists(pidls.len() as u32, pidls.as_ptr(), &mut arr);
    for p in pidls {
        CoTaskMemFree(p);
    }
    assert_eq!(hr, S_OK, "SHCreateShellItemArrayFromIDLists = {hr:#x}");
    arr
}

/// FNV-1a 64 over `verb \n path \n path ...` (same as `bounce-cli serve` logs).
fn batch_hash(verb: &str, paths: &[String]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |b: &[u8]| {
        for x in b {
            h ^= *x as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    eat(verb.as_bytes());
    for p in paths {
        eat(b"\n");
        eat(p.as_bytes());
    }
    format!("{h:016x}")
}

#[derive(Default, Debug)]
struct ServeLog {
    owners: usize,
    forwarded: usize,
    idle_exits: usize,
    /// (verb, parts, count, hash)
    batches: Vec<(String, u32, usize, String)>,
}

fn read_log(p: &Path) -> ServeLog {
    let mut l = ServeLog::default();
    for line in std::fs::read_to_string(p).unwrap_or_default().lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f.as_slice() {
            ["start", _, "owner"] => l.owners += 1,
            ["start", _, "forwarded", _] => l.forwarded += 1,
            ["exit", _, "idle"] => l.idle_exits += 1,
            ["queue", _, _, _, _] => {} // run-mode summary; checked by the e2e test directly
            ["batch", _, _, verb, parts, count, hash] => l.batches.push((verb.to_string(), parts.parse().unwrap(), count.parse().unwrap(), hash.to_string())),
            _ => panic!("unexpected serve log line: {line}"),
        }
    }
    l
}

fn wait_log(p: &Path, timeout: Duration, done: impl Fn(&ServeLog) -> bool) -> ServeLog {
    let t0 = Instant::now();
    loop {
        let l = read_log(p);
        if done(&l) || t0.elapsed() > timeout {
            return l;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

struct Env {
    vars: Vec<(&'static str, String)>,
}

fn test_env(dir: &Path, tag: &str) -> Env {
    let vars = vec![
        ("BOUNCE_PIPE_NAME", format!(r"\\.\pipe\bounce-shelltest-{tag}-{}", std::process::id())),
        ("BOUNCE_APP_PATH", env!("CARGO_BIN_EXE_bounce-cli").to_string()),
        ("BOUNCE_SERVE_LOG", backslashed(&dir.join("serve.log")).display().to_string()),
        ("BOUNCE_SERVE_IDLE_MS", "2500".to_string()),
        ("BOUNCE_SERVE_COALESCE_MS", "0".to_string()),
        ("BOUNCE_LIST_DIR", backslashed(&dir.join("lists")).display().to_string()),
        ("BOUNCE_MENU_FILE", backslashed(&dir.join("no_menu_file.txt")).display().to_string()),
    ];
    for (k, v) in &vars {
        std::env::set_var(k, v);
    }
    // Log-only receiver unless a test opts into converting.
    std::env::remove_var("BOUNCE_SERVE_RUN");
    std::env::remove_var("BOUNCE_SERVE_JOURNAL");
    Env { vars }
}

impl Env {
    fn get(&self, k: &str) -> &str {
        &self.vars.iter().find(|(n, _)| *n == k).unwrap().1
    }
}

fn list_dir_files(dir: &Path) -> usize {
    std::fs::read_dir(dir.join("lists")).map(|r| r.count()).unwrap_or(0)
}

// ------------------------------------------------------------------------------------------ test 1

#[test]
fn explorer_command_500_items_is_one_batch_one_process() {
    let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let dir = scratch_dir("shell_500");
    let env = test_env(&dir, "inproc");
    let log = PathBuf::from(env.get("BOUNCE_SERVE_LOG"));
    let files = make_files(&dir, 500, ".wav");
    unsafe {
        assert!(CoInitializeEx(std::ptr::null_mut(), 2) >= 0);
        let mut fac = std::ptr::null_mut();
        assert_eq!(bounce_shell::DllGetClassObject(&CLSID_BOUNCE_MENU, &IID_ICLASSFACTORY, &mut fac), S_OK);
        let mut root = std::ptr::null_mut();
        type CreateFn = unsafe extern "system" fn(*mut c_void, *mut c_void, *const Guid, *mut *mut c_void) -> i32;
        assert_eq!(vf::<CreateFn>(fac, 3)(fac, std::ptr::null_mut(), &IID_IEXPLORERCOMMAND, &mut root), S_OK);
        release(fac);

        type FlagsFn = unsafe extern "system" fn(*mut c_void, *mut u32) -> i32;
        let mut flags = 0;
        vf::<FlagsFn>(root, 9)(root, &mut flags);
        assert_eq!(flags, 1, "root must be a cascading menu (ECF_HASSUBCOMMANDS)");

        type EnumFn = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32;
        type NextFn = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut u32) -> i32;
        type TitleFn = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut u16) -> i32;
        let mut en = std::ptr::null_mut();
        assert_eq!(vf::<EnumFn>(root, 10)(root, &mut en), S_OK);
        let mut leaves = Vec::new();
        loop {
            let mut c = std::ptr::null_mut();
            let mut got = 0;
            vf::<NextFn>(en, 3)(en, 1, &mut c, &mut got);
            if got == 0 {
                break;
            }
            let mut t = std::ptr::null_mut();
            assert_eq!(vf::<TitleFn>(c, 3)(c, std::ptr::null_mut(), &mut t), S_OK);
            let mut n = 0;
            while *t.add(n) != 0 {
                n += 1;
            }
            leaves.push((String::from_utf16_lossy(std::slice::from_raw_parts(t, n)), c));
            CoTaskMemFree(t as *mut c_void);
        }
        release(en);
        println!("submenu: {:?}", leaves.iter().map(|l| &l.0).collect::<Vec<_>>());
        let flac = leaves.iter().find(|l| l.0 == "Convert to FLAC (lossless)").expect("FLAC leaf").1;

        let arr = shell_array(&files);
        type InvokeFn = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;
        // Action 1: cold start (nothing listening) -> one launch with a list file.
        let t0 = Instant::now();
        assert_eq!(vf::<InvokeFn>(flac, 8)(flac, arr, std::ptr::null_mut()), S_OK);
        let invoke1_ms = t0.elapsed().as_secs_f64() * 1e3;
        let l1 = wait_log(&log, Duration::from_secs(30), |l| !l.batches.is_empty());
        let first_batch_ms = t0.elapsed().as_secs_f64() * 1e3;
        // Action 2: BOUNCE is running -> straight over the pipe, no new process.
        let t1 = Instant::now();
        assert_eq!(vf::<InvokeFn>(flac, 8)(flac, arr, std::ptr::null_mut()), S_OK);
        let invoke2_ms = t1.elapsed().as_secs_f64() * 1e3;
        let l = wait_log(&log, Duration::from_secs(30), |l| l.idle_exits >= 1);

        release(arr);
        for (_, c) in leaves {
            release(c);
        }
        release(root);

        println!("invoke 1 (cold): {invoke1_ms:.1} ms, first batch logged after {first_batch_ms:.0} ms; invoke 2 (warm): {invoke2_ms:.1} ms");
        println!("serve log: owners {} forwarded {} batches {:?} idle_exits {}", l.owners, l.forwarded, l.batches, l.idle_exits);
        println!("live COM objects after release: {}", bounce_shell::live_objects());
        assert_eq!(l1.batches.len(), 1, "cold start must deliver exactly one batch");
        assert_eq!((l.owners, l.forwarded), (1, 0), "exactly one BOUNCE process");
        let want = batch_hash("preset:flac", &files);
        assert_eq!(l.batches.len(), 2, "two user actions must be two batches");
        for b in &l.batches {
            assert_eq!(b, &("preset:flac".to_string(), 1, 500, want.clone()), "batch content");
        }
        assert_eq!(list_dir_files(&dir), 0, "start-up list file not cleaned up");
        assert_eq!(bounce_shell::live_objects(), 0, "leaked COM objects");
    }
}

// ------------------------------------------------------------------------------------------ test 1b

/// Explorer menu -> pipe -> queue -> engine: the selected WAVs come out as bit-exact FLACs.
#[test]
fn explorer_flac_leaf_produces_bit_exact_files() {
    let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let dir = scratch_dir("shell_e2e");
    let env = test_env(&dir, "e2e");
    std::env::set_var("BOUNCE_SERVE_RUN", "1");
    std::env::set_var("BOUNCE_SERVE_JOURNAL", backslashed(&dir.join("queue.journal")));
    let log = PathBuf::from(env.get("BOUNCE_SERVE_LOG"));
    let sel = backslashed(&dir.join("selection"));
    std::fs::create_dir_all(&sel).unwrap();
    let mut files = Vec::new();
    for i in 0..3u64 {
        let mut b = bounce_testkit::signal::program(44100 * 2, 44100.0, 2, 0.5, 40 + i);
        b.iter_mut().for_each(|p| bounce_testkit::signal::quantize_int(p, 16));
        let p = sel.join(format!("{i} Sigur Rós ñ.wav"));
        bounce_testkit::wav::write_wav_repeat(&p, 44100, &b, 1, 16);
        files.push(p.to_string_lossy().into_owned());
    }
    unsafe {
        assert!(CoInitializeEx(std::ptr::null_mut(), 2) >= 0);
        let mut fac = std::ptr::null_mut();
        assert_eq!(bounce_shell::DllGetClassObject(&CLSID_BOUNCE_MENU, &IID_ICLASSFACTORY, &mut fac), S_OK);
        type CreateFn = unsafe extern "system" fn(*mut c_void, *mut c_void, *const Guid, *mut *mut c_void) -> i32;
        type EnumFn = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32;
        type NextFn = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut u32) -> i32;
        type InvokeFn = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;
        let mut root = std::ptr::null_mut();
        assert_eq!(vf::<CreateFn>(fac, 3)(fac, std::ptr::null_mut(), &IID_IEXPLORERCOMMAND, &mut root), S_OK);
        release(fac);
        let mut en = std::ptr::null_mut();
        assert_eq!(vf::<EnumFn>(root, 10)(root, &mut en), S_OK);
        // Entry 1 of the built-in menu is "Convert to FLAC (lossless)" (preset:flac).
        let mut leaf = std::ptr::null_mut();
        let mut got = 0;
        vf::<NextFn>(en, 3)(en, 1, &mut leaf, &mut got);
        release(leaf);
        vf::<NextFn>(en, 3)(en, 1, &mut leaf, &mut got);
        assert_eq!(got, 1);
        let arr = shell_array(&files);
        let t0 = Instant::now();
        assert_eq!(vf::<InvokeFn>(leaf, 8)(leaf, arr, std::ptr::null_mut()), S_OK);
        let l = wait_log(&log, Duration::from_secs(60), |l| l.idle_exits >= 1);
        println!("explorer -> 3 FLACs in {:.2}s; serve log {:?}", t0.elapsed().as_secs_f64(), l.batches);
        release(arr);
        release(leaf);
        release(en);
        release(root);
        let qline = std::fs::read_to_string(&log).unwrap().lines().find(|x| x.starts_with("queue\t")).map(str::to_string);
        println!("queue summary line: {qline:?}");
        assert_eq!(l.batches.len(), 1);
        assert!(qline.is_some_and(|q| q.ends_with("\t3\t0\t3")), "queue did not report 3 done / 0 failed");
    }
    for f in &files {
        let flac = Path::new(f).with_extension("flac");
        let got = bounce_testkit::oracle::decode(&flac, 2);
        // Reference: the oracle's decode of the source WAV itself.
        let (bad, _) = bounce_testkit::compare_exact(&bounce_testkit::oracle::decode(Path::new(f), 2), &got);
        println!("  {} -> {} frames, mismatches {bad}", flac.file_name().unwrap().to_string_lossy(), got[0].len());
        assert_eq!(bad, 0);
    }
}

// ------------------------------------------------------------------------------------------ test 2

#[test]
fn cold_start_race_leaves_one_owner() {
    let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let dir = scratch_dir("shell_race");
    let env = test_env(&dir, "race");
    let log = PathBuf::from(env.get("BOUNCE_SERVE_LOG"));
    let pipe = env.get("BOUNCE_PIPE_NAME").to_string();
    let app = PathBuf::from(env.get("BOUNCE_APP_PATH"));
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
    let hs: Vec<_> = (0..8)
        .map(|t| {
            let (pipe, app, barrier) = (pipe.clone(), app.clone(), barrier.clone());
            std::thread::spawn(move || {
                let b = bounce_ipc::Batch { verb: "preset:mp3-320".into(), paths: (0..50).map(|i| format!(r"C:\x\t{t}\f{i}.wav")).collect() };
                barrier.wait();
                bounce_ipc::deliver(&pipe, &b, &app).unwrap()
            })
        })
        .collect();
    let launched = hs.into_iter().map(|h| h.join().unwrap()).filter(|d| matches!(d, bounce_ipc::Delivery::Launched { .. })).count();
    let l = wait_log(&log, Duration::from_secs(30), |l| l.idle_exits >= 1 && l.owners + l.forwarded >= launched);
    let parts: u32 = l.batches.iter().map(|b| b.1).sum();
    let items: usize = l.batches.iter().map(|b| b.2).sum();
    println!("8 simultaneous senders: {launched} launched; owners {} forwarded {}; {} received batches = {parts} parts, {items} paths", l.owners, l.forwarded, l.batches.len());
    assert!(launched >= 1);
    assert_eq!(l.owners, 1, "more than one BOUNCE owner");
    assert_eq!(l.forwarded, launched - 1, "a launched process neither owned nor forwarded");
    assert_eq!((parts, items), (8, 400), "lost or duplicated batches");
    assert_eq!(list_dir_files(&dir), 0, "list files not cleaned up");
}

// ------------------------------------------------------------------------------------------ test 3

/// Newest bounce_shell.dll under the profile dir, refusing a stale one.
fn built_shell_dll() -> PathBuf {
    let profile = Path::new(env!("CARGO_BIN_EXE_bounce-cli")).parent().unwrap().to_path_buf();
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    fn walk(d: &Path, depth: u32, out: &mut Vec<(SystemTime, PathBuf)>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() && depth > 0 {
                walk(&p, depth - 1, out);
            } else if p.file_name().is_some_and(|n| n == "bounce_shell.dll") {
                out.push((e.metadata().unwrap().modified().unwrap(), p));
            }
        }
    }
    walk(&profile, 5, &mut found);
    found.sort();
    let (dll_time, dll) = found.pop().expect("bounce_shell.dll not built: run `cargo build -p bounce-shell` first");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let newest_src = ["shell/win/src", "crates/bounce-ipc/src"]
        .iter()
        .flat_map(|d| std::fs::read_dir(root.join(d)).unwrap().flatten())
        .map(|e| e.metadata().unwrap().modified().unwrap())
        .max()
        .unwrap();
    assert!(dll_time >= newest_src, "{} is older than its sources: run `cargo build -p bounce-shell` first", dll.display());
    dll
}

fn test_registration(dll: &Path) -> reg::Registration<'_> {
    reg::Registration { clsid: CLSID_BOUNCE_TEST_OPEN, verb: TEST_VERB, title: "BOUNCE test verb", exts: &[TEST_EXT], dll, icon: None }
}

struct Unregister<'a>(&'a Path);
impl Drop for Unregister<'_> {
    fn drop(&mut self) {
        let _ = reg::unregister(&test_registration(self.0));
    }
}

#[test]
fn hkcu_classic_verb_via_real_shell_one_batch_then_clean_uninstall() {
    let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let dir = scratch_dir("shell_hkcu");
    let env = test_env(&dir, "hkcu");
    let log = PathBuf::from(env.get("BOUNCE_SERVE_LOG"));
    let files = make_files(&dir, 500, TEST_EXT);
    let dll = backslashed(&dir.join("bounce_shell_test.dll"));
    std::fs::copy(built_shell_dll(), &dll).unwrap();

    let clsid_key = reg::clsid_key(&CLSID_BOUNCE_TEST_OPEN);
    let ext_key = format!(r"Software\Classes\SystemFileAssociations\{TEST_EXT}");
    if reg::key_exists(&clsid_key) || reg::key_exists(&ext_key) {
        println!("leftover test registration from an earlier crashed run: removing it first");
        reg::unregister(&test_registration(&dll)).unwrap();
    }
    assert!(!reg::key_exists(&clsid_key) && !reg::key_exists(&ext_key), "test keys present before install");

    reg::register(&test_registration(&dll)).unwrap();
    let guard = Unregister(&dll);
    let vk = reg::verb_key(TEST_EXT, TEST_VERB);
    assert_eq!(reg::get_sz(&vk, Some("ExplorerCommandHandler")).as_deref(), Some(CLSID_BOUNCE_TEST_OPEN.braced().as_str()));
    assert_eq!(reg::get_sz(&format!(r"{clsid_key}\InprocServer32"), None).as_deref(), Some(dll.to_string_lossy().as_ref()));
    assert_eq!(reg::get_sz(&format!(r"{clsid_key}\InprocServer32"), Some("ThreadingModel")).as_deref(), Some("Apartment"));

    let out = dir.join("child.out");
    let mut cenv: Vec<(&str, &str)> = env.vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let sel = backslashed(&dir.join("selection")).display().to_string();
    cenv.push(("BOUNCE_CHILD_DIR", &sel));
    let me = std::env::current_exe().unwrap();
    let t0 = Instant::now();
    let code = bounce_testkit::win::spawn_medium(&me, &["child_invoke_via_shell", "--exact", "--ignored", "--nocapture", "--test-threads=1"], &cenv, &out, Duration::from_secs(120)).unwrap();
    let child_ms = t0.elapsed().as_secs_f64() * 1e3;
    let child_out = std::fs::read_to_string(&out).unwrap_or_default();
    for l in child_out.lines().filter(|l| l.starts_with("child:")) {
        println!("{l}");
    }
    assert_eq!(code, 0, "medium-integrity child failed:\n{child_out}");
    let l = wait_log(&log, Duration::from_secs(30), |l| l.idle_exits >= 1);
    println!("medium child ran in {child_ms:.0} ms; serve log: owners {} forwarded {} batches {:?}", l.owners, l.forwarded, l.batches);

    drop(guard);
    let clean = !reg::key_exists(&clsid_key) && !reg::key_exists(&ext_key);
    println!("after uninstall: CLSID key present {}, {TEST_EXT} key present {}", reg::key_exists(&clsid_key), reg::key_exists(&ext_key));
    assert_eq!((l.owners, l.forwarded), (1, 0), "exactly one BOUNCE process");
    assert_eq!(l.batches, vec![("open".to_string(), 1, 500, batch_hash("open", &files))], "one batch with all 500 paths");
    assert!(clean, "uninstall left keys behind");
}

/// Runs inside the MEDIUM-integrity child: real shell context menu for the 500 test files.
#[test]
#[ignore = "child process of hkcu_classic_verb_via_real_shell_one_batch_then_clean_uninstall"]
fn child_invoke_via_shell() {
    let Ok(dir) = std::env::var("BOUNCE_CHILD_DIR") else { return };
    let rid = bounce_testkit::win::integrity_rid();
    println!("child: integrity RID {rid:#x}");
    assert_eq!(rid, 0x2000, "child is not medium integrity");
    let mut files: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path().to_string_lossy().into_owned()).collect();
    files.sort();
    unsafe {
        assert!(CoInitializeEx(std::ptr::null_mut(), 2) >= 0);
        let arr = shell_array(&files);
        type BindFn = unsafe extern "system" fn(*mut c_void, *mut c_void, *const Guid, *const Guid, *mut *mut c_void) -> i32;
        let mut cm = std::ptr::null_mut();
        let hr = vf::<BindFn>(arr, 3)(arr, std::ptr::null_mut(), &BHID_SFUIOBJECT, &IID_ICONTEXTMENU, &mut cm);
        assert_eq!(hr, S_OK, "BindToHandler(IContextMenu) = {hr:#x}");
        let menu = CreatePopupMenu();
        type QueryFn = unsafe extern "system" fn(*mut c_void, isize, u32, u32, u32, u32) -> i32;
        let hr = vf::<QueryFn>(cm, 3)(cm, menu, 0, 1, 0x7FFF, 0);
        assert!(hr >= 0, "QueryContextMenu = {hr:#x}");
        type VerbFn = unsafe extern "system" fn(*mut c_void, usize, u32, *mut u32, *mut u8, u32) -> i32;
        let mut verbs = Vec::new();
        let mut ours = None;
        for pos in 0..GetMenuItemCount(menu) {
            let id = GetMenuItemID(menu, pos);
            if id == u32::MAX || id == 0 {
                continue;
            }
            let mut buf = [0u16; 256];
            if vf::<VerbFn>(cm, 5)(cm, (id - 1) as usize, 4 /* GCS_VERBW */, std::ptr::null_mut(), buf.as_mut_ptr() as *mut u8, 256) == S_OK {
                let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
                let v = String::from_utf16_lossy(&buf[..n]);
                if v == TEST_VERB {
                    ours = Some(id - 1);
                }
                verbs.push(v);
            }
        }
        println!("child: {} items selected; menu verbs {:?}", files.len(), verbs);
        let off = ours.expect("BOUNCE_TEST verb not in the shell's context menu");
        #[repr(C)]
        struct InvokeEx {
            cb: u32,
            mask: u32,
            hwnd: isize,
            verb: *const u8,
            params: *const u8,
            dir: *const u8,
            show: i32,
            hotkey: u32,
            icon: isize,
            title: *const u8,
            verb_w: *const u16,
            params_w: *const u16,
            dir_w: *const u16,
            title_w: *const u16,
            pt: [i32; 2],
        }
        let ici = InvokeEx {
            cb: std::mem::size_of::<InvokeEx>() as u32,
            mask: 0x4000 | 0x400, // CMIC_MASK_UNICODE | CMIC_MASK_FLAG_NO_UI
            hwnd: 0,
            verb: off as usize as *const u8,
            params: std::ptr::null(),
            dir: std::ptr::null(),
            show: 1,
            hotkey: 0,
            icon: 0,
            title: std::ptr::null(),
            verb_w: off as usize as *const u16,
            params_w: std::ptr::null(),
            dir_w: std::ptr::null(),
            title_w: std::ptr::null(),
            pt: [0, 0],
        };
        type InvokeCmdFn = unsafe extern "system" fn(*mut c_void, *const InvokeEx) -> i32;
        let t0 = Instant::now();
        let hr = vf::<InvokeCmdFn>(cm, 4)(cm, &ici);
        println!("child: InvokeCommand = {hr:#x} in {:.1} ms", t0.elapsed().as_secs_f64() * 1e3);
        assert_eq!(hr, S_OK);
        DestroyMenu(menu);
        release(cm);
        release(arr);
    }
}
