// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Single-instance batch IPC.
//!
//! One BOUNCE process per user owns the named pipe `\\.\pipe\bounce-<user>`. Everything that wants
//! files converted (the Explorer menu DLL, a second app launch, `bounce-cli serve`) sends ONE framed
//! batch per user action. If nobody owns the pipe, the sender writes a list file and launches the app
//! with `--batch-list <file>`; the launched process either becomes the owner or, when it loses a
//! start-up race, forwards its list to the winner and exits.
//!
//! The pipe accepts local clients only, is ACL'd to the current user's SID (+ SYSTEM), and carries a
//! Medium mandatory label so an elevated owner still accepts batches from a normal Explorer.
//!
//! This crate is deliberately tiny and dependency-free: it is linked into the Explorer shell DLL.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAGIC: &[u8; 4] = b"BNC1";
const ACK: &[u8; 4] = b"BACK";
/// Hard cap on one frame (a 100k-file selection of long paths is still far below this).
pub const MAX_FRAME: usize = 64 << 20;

/// One user action: a verb (preset id, or "open") and the selected paths, in selection order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Batch {
    pub verb: String,
    pub paths: Vec<String>,
}

/// A batch as received by the owner: its id, and how many wire batches were coalesced into it.
#[derive(Clone, Debug)]
pub struct Received {
    pub id: u64,
    pub batch: Batch,
    pub parts: u32,
}

// ---------------------------------------------------------------- framing

pub fn encode(b: &Batch) -> Vec<u8> {
    let mut body = Vec::with_capacity(16 + b.paths.iter().map(|p| p.len() + 4).sum::<usize>());
    body.extend_from_slice(MAGIC);
    put_str(&mut body, &b.verb);
    body.extend_from_slice(&(b.paths.len() as u32).to_le_bytes());
    for p in &b.paths {
        put_str(&mut body, p);
    }
    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn put_str(v: &mut Vec<u8>, s: &str) {
    v.extend_from_slice(&(s.len() as u32).to_le_bytes());
    v.extend_from_slice(s.as_bytes());
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

/// Decodes a frame body (without the 4-byte length prefix). Rejects anything malformed.
pub fn decode(body: &[u8]) -> io::Result<Batch> {
    let mut c = Cursor { buf: body, pos: 0 };
    if c.take(4)? != MAGIC {
        return Err(bad("not a BOUNCE batch frame"));
    }
    let verb = c.string()?;
    let n = c.u32()? as usize;
    if n > MAX_FRAME / 4 {
        return Err(bad("batch path count is implausible"));
    }
    let mut paths = Vec::with_capacity(n);
    for _ in 0..n {
        paths.push(c.string()?);
    }
    if c.pos != body.len() {
        return Err(bad("trailing bytes after batch frame"));
    }
    Ok(Batch { verb, paths })
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl Cursor<'_> {
    fn take(&mut self, n: usize) -> io::Result<&[u8]> {
        let end = self.pos.checked_add(n).ok_or_else(|| bad("length overflow"))?;
        if end > self.buf.len() {
            return Err(bad("truncated batch frame"));
        }
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn string(&mut self) -> io::Result<String> {
        let n = self.u32()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| bad("batch string is not UTF-8"))
    }
}

fn read_frame(r: &mut impl Read) -> io::Result<Batch> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let n = u32::from_le_bytes(len) as usize;
    if n > MAX_FRAME {
        return Err(bad("batch frame too large"));
    }
    let mut body = vec![0u8; n];
    r.read_exact(&mut body)?;
    decode(&body)
}

// ---------------------------------------------------------------- list files (cold-start hand-off)

/// Writes a batch to a UTF-8 list file (`BNC-LIST 1`, `verb\t<verb>`, then one path per line).
pub fn write_list(dir: &Path, b: &Batch) -> io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let p = dir.join(format!("batch-{}-{nanos}.lst", std::process::id()));
    let mut s = String::with_capacity(32 + b.paths.iter().map(|x| x.len() + 1).sum::<usize>());
    s.push_str("BNC-LIST 1\n");
    s.push_str("verb\t");
    s.push_str(&b.verb);
    s.push('\n');
    for x in &b.paths {
        if x.contains('\n') || x.contains('\r') {
            return Err(bad("path contains a line break"));
        }
        s.push_str(x);
        s.push('\n');
    }
    let tmp = p.with_extension("lst.tmp");
    std::fs::write(&tmp, s)?;
    std::fs::rename(&tmp, &p)?;
    Ok(p)
}

pub fn read_list(p: &Path) -> io::Result<Batch> {
    let s = std::fs::read_to_string(p)?;
    let mut lines = s.lines();
    if lines.next() != Some("BNC-LIST 1") {
        return Err(bad("not a BOUNCE list file"));
    }
    let verb = lines.next().and_then(|l| l.strip_prefix("verb\t")).ok_or_else(|| bad("list file has no verb"))?.to_string();
    Ok(Batch { verb, paths: lines.filter(|l| !l.is_empty()).map(str::to_string).collect() })
}

/// Where list files go: %TEMP%\BOUNCE (or BOUNCE_LIST_DIR).
pub fn list_dir() -> PathBuf {
    std::env::var_os("BOUNCE_LIST_DIR").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("BOUNCE"))
}

// ---------------------------------------------------------------- client

/// Result of handing a batch to BOUNCE.
#[derive(Debug)]
pub enum Delivery {
    /// A running owner acknowledged it with this id.
    Sent { id: u64 },
    /// Nobody was listening: the app was launched with a list file.
    Launched { pid: u32, list: PathBuf },
}

/// Sends one batch to the running owner. `Err(NotFound)` means no owner is running.
pub fn send(pipe: &str, b: &Batch, timeout: Duration) -> io::Result<u64> {
    let frame = encode(b);
    if frame.len() > MAX_FRAME + 4 {
        return Err(bad("batch too large for one frame"));
    }
    let deadline = Instant::now() + timeout;
    let mut f = loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(pipe) {
            Ok(f) => break f,
            Err(e) if e.raw_os_error() == Some(sys::ERROR_PIPE_BUSY) => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "BOUNCE pipe busy"));
                }
                sys::wait_pipe(pipe, left.as_millis().min(u32::MAX as u128 - 1) as u32);
            }
            Err(e) => return Err(e),
        }
    };
    f.write_all(&frame)?;
    f.flush()?;
    let mut ack = [0u8; 12];
    f.read_exact(&mut ack)?;
    if &ack[..4] != ACK {
        return Err(bad("bad acknowledgement from BOUNCE"));
    }
    Ok(u64::from_le_bytes(ack[4..].try_into().unwrap()))
}

/// Hands a batch to BOUNCE: over the pipe if an owner runs, else by launching `app --batch-list <file>`.
/// Never loses the batch: any pipe failure falls back to the list-file launch.
pub fn deliver(pipe: &str, b: &Batch, app: &Path) -> io::Result<Delivery> {
    if let Ok(id) = send(pipe, b, Duration::from_secs(5)) {
        return Ok(Delivery::Sent { id });
    }
    let list = write_list(&list_dir(), b)?;
    let child = launch(app, &list)?;
    Ok(Delivery::Launched { pid: child, list })
}

fn launch(app: &Path, list: &Path) -> io::Result<u32> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let c = std::process::Command::new(app)
        .arg("--batch-list")
        .arg(list)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    Ok(c.id())
}

/// The default per-user pipe name (`BOUNCE_PIPE_NAME` overrides it, for tests and side-by-side builds).
pub fn pipe_name() -> String {
    if let Ok(p) = std::env::var("BOUNCE_PIPE_NAME") {
        if !p.is_empty() {
            return p;
        }
    }
    let user: String = sys::user_name().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    format!(r"\\.\pipe\bounce-{user}")
}

// ---------------------------------------------------------------- server (the single owner)

#[derive(Debug)]
pub enum StartError {
    /// Another process already owns the pipe.
    AlreadyRunning,
    Io(io::Error),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartError::AlreadyRunning => write!(f, "another BOUNCE instance owns the pipe"),
            StartError::Io(e) => write!(f, "{e}"),
        }
    }
}

pub struct Server {
    pipe: String,
    rx: Mutex<Receiver<Received>>,
    tx: Sender<Received>,
    pending: Mutex<Option<Received>>,
    next_id: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    listener: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    /// Becomes the single owner of `pipe`, or reports `AlreadyRunning`.
    pub fn start(pipe: &str) -> Result<Server, StartError> {
        let sa = sys::PipeSecurity::new();
        let first = sys::create_instance(pipe, true, &sa).map_err(|e| {
            if e.raw_os_error() == Some(sys::ERROR_ACCESS_DENIED) || e.raw_os_error() == Some(sys::ERROR_PIPE_BUSY) {
                StartError::AlreadyRunning
            } else {
                StartError::Io(e)
            }
        })?;
        let (tx, rx) = mpsc::channel();
        let next_id = Arc::new(AtomicU64::new(1));
        let stop = Arc::new(AtomicBool::new(false));
        let (pipe_s, tx2, ids, stop2) = (pipe.to_string(), tx.clone(), next_id.clone(), stop.clone());
        let listener = std::thread::Builder::new()
            .name("bounce-ipc-listen".into())
            .spawn(move || {
                let mut cur = first;
                loop {
                    let connected = sys::connect(&cur);
                    if stop2.load(Ordering::SeqCst) {
                        break;
                    }
                    // Keep one instance listening at all times so senders never see "not found".
                    let next = match sys::create_instance(&pipe_s, false, &sa) {
                        Ok(h) => h,
                        Err(_) => {
                            std::thread::sleep(Duration::from_millis(20));
                            continue;
                        }
                    };
                    let this = std::mem::replace(&mut cur, next);
                    if connected {
                        let (tx3, ids3) = (tx2.clone(), ids.clone());
                        let _ = std::thread::Builder::new().name("bounce-ipc-conn".into()).spawn(move || serve_conn(this, tx3, ids3));
                    }
                }
            })
            .map_err(StartError::Io)?;
        Ok(Server { pipe: pipe.to_string(), rx: Mutex::new(rx), tx, pending: Mutex::new(None), next_id, stop, listener: Some(listener) })
    }

    pub fn pipe(&self) -> &str {
        &self.pipe
    }

    /// Queues a batch that arrived by another route (the start-up list file) as if it came over the pipe.
    pub fn inject(&self, batch: Batch) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let _ = self.tx.send(Received { id, batch, parts: 1 });
        id
    }

    /// Next batch, waiting up to `timeout`. Batches with the same verb that arrive within `window` of
    /// each other are merged into one (several quick Explorer actions become one queue entry).
    pub fn recv_coalesced(&self, timeout: Duration, window: Duration) -> Option<Received> {
        let rx = self.rx.lock().unwrap();
        let mut pending = self.pending.lock().unwrap();
        let mut cur = match pending.take() {
            Some(p) => p,
            None => match rx.recv_timeout(timeout) {
                Ok(r) => r,
                Err(_) => return None,
            },
        };
        loop {
            match rx.recv_timeout(window) {
                Ok(next) if next.batch.verb == cur.batch.verb => {
                    cur.batch.paths.extend(next.batch.paths);
                    cur.parts += next.parts;
                }
                Ok(next) => {
                    *pending = Some(next);
                    return Some(cur);
                }
                Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => return Some(cur),
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Unblock the listener's ConnectNamedPipe: cancel its synchronous I/O and poke the pipe with a
        // throw-away connection, retrying because either can race the listener re-entering the wait.
        // Bounded: a wedged listener is detached rather than hanging the owner's shutdown.
        if let Some(h) = self.listener.take() {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !h.is_finished() && Instant::now() < deadline {
                sys::cancel_sync_io(&h);
                let _ = std::fs::OpenOptions::new().read(true).write(true).open(&self.pipe);
                std::thread::sleep(Duration::from_millis(2));
            }
            if h.is_finished() {
                let _ = h.join();
            }
        }
    }
}

fn serve_conn(h: sys::Pipe, tx: Sender<Received>, ids: Arc<AtomicU64>) {
    let mut f = h.into_file();
    let Ok(batch) = read_frame(&mut f) else { return };
    let id = ids.fetch_add(1, Ordering::SeqCst);
    let _ = tx.send(Received { id, batch, parts: 1 });
    let mut ack = [0u8; 12];
    ack[..4].copy_from_slice(ACK);
    ack[4..].copy_from_slice(&id.to_le_bytes());
    let _ = f.write_all(&ack);
    // FlushFileBuffers waits until the client has read the ack; DisconnectNamedPipe would otherwise
    // discard it, and a sender that misses its ack falls back to a launch (a duplicate batch).
    let _ = f.sync_all();
    sys::disconnect(&f);
}

/// What a freshly launched BOUNCE process should do with its start-up list file.
pub enum Role {
    /// This process owns the pipe; the list (if any) is already injected into its queue.
    Owner(Server),
    /// Another owner was running; the list was forwarded to it (id) and this process should exit.
    Forwarded(u64),
}

/// Start-up arbitration: become the owner, or forward `initial` to the existing owner.
/// Retries around the race where an owner is exiting just as we start.
pub fn claim_or_forward(pipe: &str, initial: Option<Batch>) -> io::Result<Role> {
    for _ in 0..50 {
        match Server::start(pipe) {
            Ok(s) => {
                if let Some(b) = initial {
                    s.inject(b);
                }
                return Ok(Role::Owner(s));
            }
            Err(StartError::Io(e)) => return Err(e),
            Err(StartError::AlreadyRunning) => {
                let b = initial.clone().unwrap_or(Batch { verb: "open".into(), paths: vec![] });
                match send(pipe, &b, Duration::from_secs(5)) {
                    Ok(id) => return Ok(Role::Forwarded(id)),
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        }
    }
    Err(io::Error::new(io::ErrorKind::TimedOut, "could not claim or reach the BOUNCE pipe"))
}

// ---------------------------------------------------------------- Win32

#[cfg(windows)]
mod sys {
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};

    pub const ERROR_ACCESS_DENIED: i32 = 5;
    pub const ERROR_PIPE_BUSY: i32 = 231;
    const ERROR_PIPE_CONNECTED: u32 = 535;
    const PIPE_ACCESS_DUPLEX: u32 = 3;
    const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
    const PIPE_TYPE_BYTE: u32 = 0;
    const PIPE_WAIT: u32 = 0;
    const PIPE_REJECT_REMOTE_CLIENTS: u32 = 8;
    const PIPE_UNLIMITED_INSTANCES: u32 = 255;
    const INVALID_HANDLE_VALUE: isize = -1;
    const TOKEN_QUERY: u32 = 8;
    const TOKEN_USER_CLASS: u32 = 1;

    #[repr(C)]
    struct SecurityAttributes {
        n_length: u32,
        sd: *mut c_void,
        inherit: i32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateNamedPipeW(name: *const u16, open: u32, mode: u32, max: u32, out_b: u32, in_b: u32, timeout: u32, sa: *const SecurityAttributes) -> isize;
        fn ConnectNamedPipe(h: isize, ov: *mut c_void) -> i32;
        fn DisconnectNamedPipe(h: isize) -> i32;
        fn WaitNamedPipeW(name: *const u16, timeout: u32) -> i32;
        fn GetLastError() -> u32;
        fn GetCurrentProcess() -> isize;
        fn CloseHandle(h: isize) -> i32;
        fn LocalFree(p: *mut c_void) -> *mut c_void;
    }
    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(p: isize, access: u32, tok: *mut isize) -> i32;
        fn GetTokenInformation(t: isize, class: u32, buf: *mut c_void, len: u32, ret: *mut u32) -> i32;
        fn ConvertSidToStringSidW(sid: *mut c_void, out: *mut *mut u16) -> i32;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(s: *const u16, rev: u32, sd: *mut *mut c_void, len: *mut u32) -> i32;
        fn GetUserNameW(buf: *mut u16, len: *mut u32) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    unsafe fn from_wide(p: *const u16) -> String {
        let mut n = 0;
        while *p.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }

    pub fn user_name() -> String {
        let mut buf = [0u16; 260];
        let mut n = buf.len() as u32;
        if unsafe { GetUserNameW(buf.as_mut_ptr(), &mut n) } == 0 || n == 0 {
            return "user".into();
        }
        String::from_utf16_lossy(&buf[..(n as usize - 1)])
    }

    /// The current user's SID as a string, e.g. S-1-5-21-...
    pub fn user_sid() -> Option<String> {
        unsafe {
            let mut tok = 0isize;
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 {
                return None;
            }
            let mut buf = vec![0u64; 64];
            let mut ret = 0u32;
            let ok = GetTokenInformation(tok, TOKEN_USER_CLASS, buf.as_mut_ptr() as *mut c_void, (buf.len() * 8) as u32, &mut ret);
            CloseHandle(tok);
            if ok == 0 {
                return None;
            }
            let sid = *(buf.as_ptr() as *const *mut c_void); // TOKEN_USER.User.Sid
            let mut s: *mut u16 = std::ptr::null_mut();
            if ConvertSidToStringSidW(sid, &mut s) == 0 {
                return None;
            }
            let out = from_wide(s);
            LocalFree(s as *mut c_void);
            Some(out)
        }
    }

    /// Security for every pipe instance: owner SID + SYSTEM only, Medium label (no-write-up) so a normal
    /// Explorer can reach an elevated owner and low-integrity sandboxes cannot.
    pub struct PipeSecurity {
        sd: *mut c_void,
        pub sddl: String,
    }
    unsafe impl Send for PipeSecurity {}
    unsafe impl Sync for PipeSecurity {}

    impl PipeSecurity {
        pub fn new() -> PipeSecurity {
            let sid = user_sid().unwrap_or_else(|| "OW".into());
            for sddl in [format!("D:P(A;;GA;;;{sid})(A;;GA;;;SY)S:(ML;;NW;;;ME)"), format!("D:P(A;;GA;;;{sid})(A;;GA;;;SY)")] {
                let w = wide(&sddl);
                let mut sd = std::ptr::null_mut();
                if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(w.as_ptr(), 1, &mut sd, std::ptr::null_mut()) } != 0 {
                    return PipeSecurity { sd, sddl };
                }
            }
            PipeSecurity { sd: std::ptr::null_mut(), sddl: String::new() }
        }
    }

    impl Drop for PipeSecurity {
        fn drop(&mut self) {
            if !self.sd.is_null() {
                unsafe { LocalFree(self.sd) };
            }
        }
    }

    pub struct Pipe(isize);
    unsafe impl Send for Pipe {}

    impl Pipe {
        pub fn into_file(self) -> std::fs::File {
            let h = self.0;
            std::mem::forget(self);
            unsafe { std::fs::File::from_raw_handle(h as *mut c_void) }
        }
    }

    impl Drop for Pipe {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    pub fn create_instance(name: &str, first: bool, sec: &PipeSecurity) -> io::Result<Pipe> {
        let w = wide(name);
        let sa = SecurityAttributes { n_length: std::mem::size_of::<SecurityAttributes>() as u32, sd: sec.sd, inherit: 0 };
        let open = PIPE_ACCESS_DUPLEX | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
        let h = unsafe {
            CreateNamedPipeW(
                w.as_ptr(),
                open,
                PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                64 << 10,
                64 << 10,
                0,
                if sec.sd.is_null() { std::ptr::null() } else { &sa },
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Pipe(h))
    }

    /// Blocks until a client connects. true = a client is connected.
    pub fn connect(p: &Pipe) -> bool {
        unsafe { ConnectNamedPipe(p.0, std::ptr::null_mut()) != 0 || GetLastError() == ERROR_PIPE_CONNECTED }
    }

    pub fn disconnect(f: &std::fs::File) {
        unsafe { DisconnectNamedPipe(f.as_raw_handle() as isize) };
    }

    pub fn cancel_sync_io<T>(h: &std::thread::JoinHandle<T>) {
        #[link(name = "kernel32")]
        extern "system" {
            fn CancelSynchronousIo(thread: isize) -> i32;
        }
        unsafe { CancelSynchronousIo(h.as_raw_handle() as isize) };
    }

    pub fn wait_pipe(name: &str, ms: u32) {
        let w = wide(name);
        if unsafe { WaitNamedPipeW(w.as_ptr(), ms.max(1)) } == 0 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

/// The SDDL applied to the pipe (exposed so tests can assert the ACL actually used).
pub fn pipe_sddl() -> String {
    sys::PipeSecurity::new().sddl.clone()
}

/// The current user's SID string.
pub fn user_sid() -> Option<String> {
    sys::user_sid()
}
