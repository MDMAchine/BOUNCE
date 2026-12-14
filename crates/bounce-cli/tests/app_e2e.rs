// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Slice 2d end-to-end on the REAL app (opt-in: needs `tools/build_app.ps1` output).
//! `cargo test -p bounce-cli --test app_e2e -- --ignored --nocapture`
//!
//! Explorer menu (in-proc COM) -> cold start of dist\bounce.exe with a list file -> conversions;
//! a second menu action and a second app launch both forward to the same window; outputs are oracle
//! bit-exact; a screenshot is saved; WM_CLOSE shuts the app down cleanly and frees the pipe.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bounce_shell::{Guid, CLSID_BOUNCE_MENU, IID_ICLASSFACTORY, IID_IEXPLORERCOMMAND};
use bounce_testkit::{compare_exact, oracle, scratch_dir, signal, wav};

const S_OK: i32 = 0;

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(r: *mut c_void, model: u32) -> i32;
    fn CoTaskMemFree(p: *mut c_void);
}
#[link(name = "shell32")]
extern "system" {
    fn SHParseDisplayName(name: *const u16, bc: *mut c_void, pidl: *mut *mut c_void, a: u32, b: *mut u32) -> i32;
    fn SHCreateShellItemArrayFromIDLists(n: u32, pidls: *const *mut c_void, out: *mut *mut c_void) -> i32;
}
#[link(name = "user32")]
extern "system" {
    fn EnumWindows(cb: unsafe extern "system" fn(isize, isize) -> i32, lp: isize) -> i32;
    fn GetWindowThreadProcessId(w: isize, pid: *mut u32) -> u32;
    fn IsWindowVisible(w: isize) -> i32;
    fn GetWindowTextW(w: isize, buf: *mut u16, n: i32) -> i32;
    fn GetWindowRect(w: isize, r: *mut [i32; 4]) -> i32;
    fn PrintWindow(w: isize, dc: isize, flags: u32) -> i32;
    fn GetDC(w: isize) -> isize;
    fn ReleaseDC(w: isize, dc: isize) -> i32;
    fn PostMessageW(w: isize, msg: u32, wp: usize, lp: isize) -> i32;
    fn SetForegroundWindow(w: isize) -> i32;
}
#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(dc: isize) -> isize;
    fn CreateCompatibleBitmap(dc: isize, w: i32, h: i32) -> isize;
    fn SelectObject(dc: isize, o: isize) -> isize;
    fn GetDIBits(dc: isize, bmp: isize, start: u32, lines: u32, bits: *mut u8, bi: *mut BitmapInfoHeader, usage: u32) -> i32;
    fn DeleteObject(o: isize) -> i32;
    fn DeleteDC(dc: isize) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
    fn Process32FirstW(s: isize, e: *mut ProcessEntry) -> i32;
    fn Process32NextW(s: isize, e: *mut ProcessEntry) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
    fn QueryFullProcessImageNameW(p: isize, flags: u32, buf: *mut u16, n: *mut u32) -> i32;
    fn CloseHandle(h: isize) -> i32;
}

#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    pid: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    prio: i32,
    flags: u32,
    exe: [u16; 260],
}

#[repr(C)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    xppm: i32,
    yppm: i32,
    clr_used: u32,
    clr_important: u32,
}

unsafe fn vf<T: Copy>(obj: *mut c_void, idx: usize) -> T {
    let vt = *(obj as *const *const usize);
    std::mem::transmute_copy(&*vt.add(idx))
}
unsafe fn release(o: *mut c_void) {
    vf::<unsafe extern "system" fn(*mut c_void) -> u32>(o, 2)(o);
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// PIDs of running processes whose image is exactly `exe`.
fn pids_of(exe: &Path) -> Vec<u32> {
    let want = exe.to_string_lossy().to_lowercase();
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(2, 0);
        let mut e: ProcessEntry = std::mem::zeroed();
        e.size = std::mem::size_of::<ProcessEntry>() as u32;
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            let name = String::from_utf16_lossy(&e.exe[..e.exe.iter().position(|&c| c == 0).unwrap_or(0)]);
            if name.eq_ignore_ascii_case("bounce.exe") {
                let p = OpenProcess(0x1000, 0, e.pid);
                if p != 0 {
                    let mut buf = [0u16; 1024];
                    let mut n = buf.len() as u32;
                    if QueryFullProcessImageNameW(p, 0, buf.as_mut_ptr(), &mut n) != 0 && String::from_utf16_lossy(&buf[..n as usize]).to_lowercase() == want {
                        out.push(e.pid);
                    }
                    CloseHandle(p);
                }
            }
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    out
}

static mut FIND_PID: u32 = 0;
static mut FOUND: isize = 0;
unsafe extern "system" fn enum_cb(w: isize, _: isize) -> i32 {
    let mut pid = 0;
    GetWindowThreadProcessId(w, &mut pid);
    let mut t = [0u16; 64];
    let n = GetWindowTextW(w, t.as_mut_ptr(), 64);
    if pid == FIND_PID && IsWindowVisible(w) != 0 && String::from_utf16_lossy(&t[..n as usize]) == "BOUNCE" {
        FOUND = w;
        return 0;
    }
    1
}
fn main_window(pid: u32) -> Option<isize> {
    unsafe {
        FIND_PID = pid;
        FOUND = 0;
        EnumWindows(enum_cb, 0);
        (FOUND != 0).then_some(FOUND)
    }
}

#[link(name = "gdi32")]
extern "system" {
    fn BitBlt(dst: isize, x: i32, y: i32, w: i32, h: i32, src: isize, sx: i32, sy: i32, rop: u32) -> i32;
}

/// Window capture -> 24-bit BMP. `from_screen`: copy the real screen pixels of the window rect
/// (what the user sees; PrintWindow cannot read a GPU-composited Flutter surface reliably).
/// Returns (width, height, mean luminance 0..255) of the client area below the title bar.
fn screenshot(w: isize, path: &Path, from_screen: bool) -> (i32, i32, f64) {
    unsafe {
        let mut r = [0i32; 4];
        if from_screen {
            SetForegroundWindow(w);
            std::thread::sleep(Duration::from_millis(600));
        }
        GetWindowRect(w, &mut r);
        let (wd, ht) = (r[2] - r[0], r[3] - r[1]);
        let sdc = GetDC(0);
        let mdc = CreateCompatibleDC(sdc);
        let bmp = CreateCompatibleBitmap(sdc, wd, ht);
        let old = SelectObject(mdc, bmp);
        if from_screen {
            BitBlt(mdc, 0, 0, wd, ht, sdc, r[0], r[1], 0x00CC_0020); // SRCCOPY
        } else {
            PrintWindow(w, mdc, 2); // PW_RENDERFULLCONTENT
        }
        let mut bi = BitmapInfoHeader { size: 40, width: wd, height: ht, planes: 1, bit_count: 24, compression: 0, size_image: 0, xppm: 0, yppm: 0, clr_used: 0, clr_important: 0 };
        let stride = ((wd * 3 + 3) & !3) as usize;
        let mut px = vec![0u8; stride * ht as usize];
        GetDIBits(mdc, bmp, 0, ht as u32, px.as_mut_ptr(), &mut bi, 0);
        SelectObject(mdc, old);
        DeleteObject(bmp);
        DeleteDC(mdc);
        ReleaseDC(0, sdc);
        let mut f = Vec::with_capacity(54 + px.len());
        f.extend_from_slice(b"BM");
        f.extend_from_slice(&((54 + px.len()) as u32).to_le_bytes());
        f.extend_from_slice(&[0, 0, 0, 0]);
        f.extend_from_slice(&54u32.to_le_bytes());
        f.extend_from_slice(&40u32.to_le_bytes());
        f.extend_from_slice(&wd.to_le_bytes());
        f.extend_from_slice(&ht.to_le_bytes());
        f.extend_from_slice(&1u16.to_le_bytes());
        f.extend_from_slice(&24u16.to_le_bytes());
        f.extend_from_slice(&[0u8; 24]);
        f.extend_from_slice(&px);
        std::fs::write(path, f).unwrap();
        // Bottom-up DIB: skip the top 40 rows (title bar, which follows the user's accent colour).
        let rows = (ht - 40).max(1) as usize;
        let mut sum = 0f64;
        for y in 0..rows {
            let row = &px[y * stride..y * stride + (wd * 3) as usize];
            sum += row.chunks(3).map(|p| (p[0] as f64 + p[1] as f64 + p[2] as f64) / 3.0).sum::<f64>();
        }
        (wd, ht, sum / (rows * wd as usize) as f64)
    }
}

unsafe fn leaf(n: u32) -> *mut c_void {
    type CreateFn = unsafe extern "system" fn(*mut c_void, *mut c_void, *const Guid, *mut *mut c_void) -> i32;
    type EnumFn = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32;
    type NextFn = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut u32) -> i32;
    let mut fac = std::ptr::null_mut();
    assert_eq!(bounce_shell::DllGetClassObject(&CLSID_BOUNCE_MENU, &IID_ICLASSFACTORY, &mut fac), S_OK);
    let mut root = std::ptr::null_mut();
    vf::<CreateFn>(fac, 3)(fac, std::ptr::null_mut(), &IID_IEXPLORERCOMMAND, &mut root);
    release(fac);
    let mut en = std::ptr::null_mut();
    vf::<EnumFn>(root, 10)(root, &mut en);
    let mut c: *mut c_void = std::ptr::null_mut();
    let mut got = 0;
    for _ in 0..=n {
        if !c.is_null() {
            release(c);
        }
        vf::<NextFn>(en, 3)(en, 1, &mut c, &mut got);
    }
    release(en);
    release(root);
    c
}

unsafe fn invoke(leaf: *mut c_void, files: &[String]) {
    let mut pidls = Vec::new();
    for p in files {
        let mut pidl = std::ptr::null_mut();
        assert_eq!(SHParseDisplayName(wide(p).as_ptr(), std::ptr::null_mut(), &mut pidl, 0, std::ptr::null_mut()), S_OK);
        pidls.push(pidl);
    }
    let mut arr = std::ptr::null_mut();
    assert_eq!(SHCreateShellItemArrayFromIDLists(pidls.len() as u32, pidls.as_ptr(), &mut arr), S_OK);
    pidls.into_iter().for_each(|p| CoTaskMemFree(p));
    assert_eq!(vf::<unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> i32>(leaf, 8)(leaf, arr, std::ptr::null_mut()), S_OK);
    release(arr);
}

fn wait(what: &str, secs: u64, f: impl Fn() -> bool) {
    let t0 = Instant::now();
    while !f() {
        assert!(t0.elapsed() < Duration::from_secs(secs), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Launches the real app 5 times the way a user does (Explorer's medium-integrity token) and checks
/// on the real screen that every launch shows the dark UI; times each WM_CLOSE shutdown.
#[test]
#[ignore = "needs the built app: tools/build_app.ps1"]
fn real_app_renders_at_medium_integrity_and_closes() {
    let dist = PathBuf::from(std::env::var("BOUNCE_DIST").unwrap_or(r"C:\MD_FastScratch\bounce_build\dist\BOUNCE".into()));
    let exe = dist.join("bounce.exe");
    assert!(exe.is_file());
    assert!(pids_of(&exe).is_empty(), "a dist bounce.exe is already running; close it first");
    let _cleanup = CloseApps(exe.clone());
    let dir = scratch_dir("app_medium");
    let exe_s = exe.to_string_lossy().into_owned();
    let mut results = Vec::new();
    for run in 0..5 {
        let data = dir.join(format!("data{run}")).to_string_lossy().replace('/', "\\");
        let pipe = format!(r"\\.\pipe\bounce-appmed-{}-{run}", std::process::id());
        let code = bounce_testkit::win::spawn_medium(
            Path::new(r"C:\Windows\System32\cmd.exe"),
            &["/c", "start", "", &exe_s],
            &[("BOUNCE_DATA_DIR", &data), ("BOUNCE_PIPE_NAME", &pipe)],
            &dir.join(format!("launch{run}.out")),
            Duration::from_secs(20),
        )
        .unwrap();
        assert_eq!(code, 0);
        wait("medium app process", 20, || pids_of(&exe).len() == 1);
        let pid = pids_of(&exe)[0];
        wait("main window", 20, || main_window(pid).is_some());
        let hwnd = main_window(pid).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        let shot = dir.join(format!("medium_window{run}.bmp"));
        let (_, _, lum) = screenshot(hwnd, &shot, true);
        let log = std::fs::read_to_string(PathBuf::from(&data).join("bounce.log")).unwrap_or_default();
        let t = Instant::now();
        unsafe { PostMessageW(hwnd, 0x0010, 0, 0) };
        wait("app exit after WM_CLOSE", 30, || pids_of(&exe).is_empty());
        let close_s = t.elapsed().as_secs_f64();
        println!("run {run}: client luminance {lum:.1} ({}), first frame logged {}, closed in {close_s:.2}s", if lum < 90.0 { "dark UI" } else { "BLANK" }, log.contains("first frame"));
        results.push((lum, log.contains("first frame"), close_s));
    }
    let dark = results.iter().filter(|r| r.0 < 90.0).count();
    println!("rendered the UI on {dark}/5 launches");
    assert!(results.iter().all(|r| r.1), "a launch never rendered a frame");
    assert!(results.iter().all(|r| r.2 < 5.0), "a shutdown took 5 s or more");
    assert_eq!(dark, 5, "blank window on {} of 5 launches", 5 - dark);
}

/// Closes any dist bounce.exe still running when the test ends (pass or fail): apps started from the
/// medium-integrity child live outside this test's job object.
struct CloseApps(PathBuf);
impl Drop for CloseApps {
    fn drop(&mut self) {
        for pid in pids_of(&self.0) {
            if let Some(w) = main_window(pid) {
                unsafe { PostMessageW(w, 0x0010, 0, 0) };
            }
        }
        let t = Instant::now();
        while !pids_of(&self.0).is_empty() && t.elapsed() < Duration::from_secs(15) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Explorer side of the e2e, run in a MEDIUM-integrity child (Explorer's token), so BOUNCE is
/// launched exactly as a real right-click launches it.
#[test]
#[ignore = "child process of real_app_from_explorer_menu"]
fn child_menu_invoke() {
    let Ok(list) = std::env::var("BOUNCE_E2E_FILES") else { return };
    let files: Vec<String> = list.split('|').map(str::to_string).collect();
    let n: u32 = std::env::var("BOUNCE_E2E_LEAF").unwrap().parse().unwrap();
    unsafe {
        assert!(CoInitializeEx(std::ptr::null_mut(), 2) >= 0);
        let l = leaf(n);
        invoke(l, &files);
        release(l);
    }
    println!("child: invoked leaf {n} on {} files at integrity {:#x}", files.len(), bounce_testkit::win::integrity_rid());
}

#[test]
#[ignore = "needs the built app: tools/build_app.ps1"]
fn real_app_from_explorer_menu() {
    let dist = PathBuf::from(std::env::var("BOUNCE_DIST").unwrap_or(r"C:\MD_FastScratch\bounce_build\dist\BOUNCE".into()));
    let exe = dist.join("bounce.exe");
    assert!(exe.is_file(), "{} missing: run tools/build_app.ps1", exe.display());
    assert!(pids_of(&exe).is_empty(), "a dist bounce.exe is already running; close it first");
    let _cleanup = CloseApps(exe.clone());
    let dir = scratch_dir("app_e2e");
    let d = |p: &str| dir.join(p).to_string_lossy().replace('/', "\\");
    let pipe = format!(r"\\.\pipe\bounce-appe2e-{}", std::process::id());
    let env: Vec<(&str, String)> = vec![
        ("BOUNCE_PIPE_NAME", pipe.clone()),
        ("BOUNCE_APP_PATH", exe.to_string_lossy().into_owned()),
        ("BOUNCE_DATA_DIR", d("data")),
        ("BOUNCE_LIST_DIR", d("lists")),
        ("BOUNCE_MENU_FILE", d("no_menu.txt")),
    ];
    for (k, v) in &env {
        std::env::set_var(k, v);
    }
    let me = std::env::current_exe().unwrap();
    let menu_action = |leaf_no: u32, files: &[String]| {
        let joined = files.join("|");
        let leaf_s = leaf_no.to_string();
        let mut e: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        e.push(("BOUNCE_E2E_FILES", &joined));
        e.push(("BOUNCE_E2E_LEAF", &leaf_s));
        let out = dir.join(format!("child{leaf_no}.out"));
        let code = bounce_testkit::win::spawn_medium(&me, &["child_menu_invoke", "--exact", "--ignored", "--nocapture"], &e, &out, Duration::from_secs(60)).unwrap();
        let text = std::fs::read_to_string(&out).unwrap_or_default();
        assert_eq!(code, 0, "menu child failed:\n{text}");
        text.lines().filter(|l| l.contains("child:")).for_each(|l| println!("{}", l.trim()));
    };
    let sel = PathBuf::from(d("sel"));
    std::fs::create_dir_all(&sel).unwrap();
    let files: Vec<String> = (0..3u64)
        .map(|i| {
            let mut b = signal::program(44100 * 3, 44100.0, 2, 0.5, 70 + i);
            b.iter_mut().for_each(|p| signal::quantize_int(p, 16));
            let p = sel.join(format!("{i} Kraftwerk ü «e2e».wav"));
            wav::write_wav_repeat(&p, 44100, &b, 1, 16);
            p.to_string_lossy().into_owned()
        })
        .collect();
    let ext = |f: &str, e: &str| Path::new(f).with_extension(e);

    unsafe {
        // 1) Cold start from the Explorer menu: "Convert to FLAC (lossless)" = leaf 1.
        let t0 = Instant::now();
        menu_action(1, &files);
        wait("3 FLACs", 90, || files.iter().all(|f| ext(f, "flac").is_file()));
        let cold = t0.elapsed().as_secs_f64();
        let pids = pids_of(&exe);
        println!("cold start -> 3 FLACs in {cold:.2}s; bounce.exe processes: {pids:?}");
        assert_eq!(pids.len(), 1, "expected exactly one BOUNCE process");
        let pid = pids[0];
        wait("main window", 30, || main_window(pid).is_some());
        let hwnd = main_window(pid).unwrap();

        // 2) Second menu action while BOUNCE runs: forwarded over the pipe, no new process.
        menu_action(2, &files);
        wait("3 MP3s", 90, || files.iter().all(|f| ext(f, "mp3").is_file()));
        assert_eq!(pids_of(&exe), vec![pid], "second menu action started another process");

        // 3) A second app launch (list file) forwards and exits.
        let list = bounce_ipc::write_list(&dir.join("lists"), &bounce_ipc::Batch { verb: "preset:opus-160".into(), paths: vec![files[0].clone()] }).unwrap();
        let mut second = std::process::Command::new(&exe).arg("--batch-list").arg(&list).spawn().unwrap();
        let t1 = Instant::now();
        let st = loop {
            if let Some(s) = second.try_wait().unwrap() {
                break s;
            }
            assert!(t1.elapsed() < Duration::from_secs(30), "second launch did not exit");
            std::thread::sleep(Duration::from_millis(50));
        };
        println!("second launch exited with {st} after {:.2}s (forwarded)", t1.elapsed().as_secs_f64());
        wait("forwarded Opus", 60, || ext(&files[0], "opus").is_file());
        assert_eq!(pids_of(&exe), vec![pid]);
        assert!(!list.exists(), "forwarded list file not cleaned up");

        // Screenshot for the receipt (rendering itself is asserted by the dedicated render test).
        std::thread::sleep(Duration::from_millis(800));
        let shot = dir.join("bounce_window.bmp");
        let (w, h, lum) = screenshot(hwnd, &shot, true);
        println!("screenshot {} ({w}x{h}, client mean luminance {lum:.1})", shot.display());

        // 4) Outputs are bit-exact to their sources (independent oracle).
        for f in &files {
            let (bad, _) = compare_exact(&oracle::decode(Path::new(f), 2), &oracle::decode(&ext(f, "flac"), 2));
            assert_eq!(bad, 0, "{f}: FLAC not bit-exact");
        }

        // 5) Clean shutdown frees the pipe.
        let tc = Instant::now();
        PostMessageW(hwnd, 0x0010, 0, 0); // WM_CLOSE
        wait("app exit", 30, || pids_of(&exe).is_empty());
        let close_s = tc.elapsed().as_secs_f64();
        println!("app exited {close_s:.2}s after WM_CLOSE");
        assert!(close_s < 5.0, "shutdown took {close_s:.1}s");
        let s = bounce_ipc::Server::start(&pipe);
        assert!(s.is_ok(), "pipe still owned after the app closed");
        let journal = std::fs::read_to_string(dir.join("data").join("queue.journal")).unwrap_or_default();
        let done = journal.lines().filter(|l| l.split('\t').nth(2) == Some("done")).count();
        println!("journal after exit: {done} done records; elapsed total {:.1}s", t0.elapsed().as_secs_f64());
        assert!(done >= 7, "journal does not show the 7 finished jobs");
    }
}
