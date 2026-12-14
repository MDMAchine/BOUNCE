// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Windows test helpers.
//!
//! `spawn_medium` runs a child with a copy of the desktop shell's (Explorer's) own token: same user,
//! MEDIUM integrity, admin group filtered, exactly how code launched from Explorer runs. That matters:
//! an elevated process, and also a SAFER-restricted one, ignores per-user (HKCU) COM registrations, so
//! shell-integration tests must run as the shell does. This lowers privilege only; it never raises it.

use std::ffi::c_void;
use std::io;
use std::path::Path;
use std::time::Duration;

const TOKEN_INTEGRITY_LEVEL: u32 = 25;
const CREATE_UNICODE_ENVIRONMENT: u32 = 0x400;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const TOKEN_ASSIGN_PRIMARY: u32 = 1;
const TOKEN_DUPLICATE: u32 = 2;
const TOKEN_QUERY: u32 = 8;
const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const SECURITY_IMPERSONATION: u32 = 2;
const TOKEN_PRIMARY: u32 = 1;
const WAIT_TIMEOUT: u32 = 0x102;

#[repr(C)]
struct SidAndAttributes {
    sid: *mut c_void,
    attributes: u32,
}

#[repr(C)]
struct StartupInfoW {
    cb: u32,
    reserved: *mut u16,
    desktop: *mut u16,
    title: *mut u16,
    x: u32,
    y: u32,
    x_size: u32,
    y_size: u32,
    x_chars: u32,
    y_chars: u32,
    fill: u32,
    flags: u32,
    show_window: u16,
    cb_reserved2: u16,
    reserved2: *mut u8,
    std_input: isize,
    std_output: isize,
    std_error: isize,
}

#[repr(C)]
#[derive(Default)]
struct ProcessInformation {
    process: isize,
    thread: isize,
    pid: u32,
    tid: u32,
}

#[link(name = "advapi32")]
extern "system" {
    fn GetTokenInformation(t: isize, class: u32, buf: *mut c_void, len: u32, ret: *mut u32) -> i32;
    fn OpenProcessToken(p: isize, access: u32, tok: *mut isize) -> i32;
    fn DuplicateTokenEx(t: isize, access: u32, sa: *const c_void, level: u32, ty: u32, out: *mut isize) -> i32;
    fn GetSidSubAuthorityCount(sid: *mut c_void) -> *mut u8;
    fn GetSidSubAuthority(sid: *mut c_void, n: u32) -> *mut u32;
    fn CreateProcessWithTokenW(
        tok: isize,
        logon: u32,
        app: *const u16,
        cmd: *mut u16,
        flags: u32,
        env: *const c_void,
        cwd: *const u16,
        si: *const StartupInfoW,
        pi: *mut ProcessInformation,
    ) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn CloseHandle(h: isize) -> i32;
    fn WaitForSingleObject(h: isize, ms: u32) -> u32;
    fn GetExitCodeProcess(h: isize, code: *mut u32) -> i32;
    fn TerminateProcess(h: isize, code: u32) -> i32;
    fn GetCurrentProcess() -> isize;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
}
#[link(name = "user32")]
extern "system" {
    fn GetShellWindow() -> isize;
    fn GetWindowThreadProcessId(w: isize, pid: *mut u32) -> u32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn last() -> io::Error {
    io::Error::last_os_error()
}

unsafe fn token_rid(tok: isize) -> u32 {
    let mut buf = vec![0u64; 16];
    let mut ret = 0;
    if GetTokenInformation(tok, TOKEN_INTEGRITY_LEVEL, buf.as_mut_ptr() as *mut c_void, 128, &mut ret) == 0 {
        return 0;
    }
    let sid = (*(buf.as_ptr() as *const SidAndAttributes)).sid;
    let n = *GetSidSubAuthorityCount(sid) as u32;
    *GetSidSubAuthority(sid, n - 1)
}

/// Integrity RID of this process's token: 0x2000 medium, 0x3000 high, 0x4000 system.
pub fn integrity_rid() -> u32 {
    unsafe {
        let mut tok = 0isize;
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 {
            return 0;
        }
        let r = token_rid(tok);
        CloseHandle(tok);
        r
    }
}

fn quote(a: &str) -> String {
    if !a.is_empty() && !a.contains([' ', '\t', '"']) {
        return a.to_string();
    }
    format!("\"{}\"", a.replace('"', "\\\""))
}

/// Primary-token copy of the desktop shell's token.
unsafe fn shell_token() -> io::Result<isize> {
    let w = GetShellWindow();
    if w == 0 {
        return Err(io::Error::other("no desktop shell window (Explorer not running)"));
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(w, &mut pid);
    let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if p == 0 {
        return Err(last());
    }
    let mut tok = 0isize;
    let ok = OpenProcessToken(p, TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY, &mut tok);
    CloseHandle(p);
    if ok == 0 {
        return Err(last());
    }
    let mut dup = 0isize;
    let ok = DuplicateTokenEx(tok, MAXIMUM_ALLOWED, std::ptr::null(), SECURITY_IMPERSONATION, TOKEN_PRIMARY, &mut dup);
    CloseHandle(tok);
    if ok == 0 {
        return Err(last());
    }
    Ok(dup)
}

/// Runs `exe args` with the desktop shell's (medium-integrity) token, this process's environment plus
/// `env`, stdout+stderr redirected to `out_file` (through cmd.exe). Waits up to `timeout`; returns the
/// exit code (kills and errors on timeout). Refuses to run if the shell token is not medium.
pub fn spawn_medium(exe: &Path, args: &[&str], env: &[(&str, &str)], out_file: &Path, timeout: Duration) -> io::Result<u32> {
    unsafe {
        let tok = shell_token()?;
        let rid = token_rid(tok);
        if rid != 0x2000 {
            CloseHandle(tok);
            return Err(io::Error::other(format!("shell token integrity is {rid:#x}, expected medium (0x2000)")));
        }
        let mut vars: Vec<(String, String)> = std::env::vars().filter(|(k, _)| !env.iter().any(|(o, _)| o.eq_ignore_ascii_case(k))).collect();
        vars.extend(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        vars.sort_by_key(|(k, _)| k.to_uppercase());
        let mut block: Vec<u16> = Vec::new();
        for (k, v) in &vars {
            block.extend(format!("{k}={v}").encode_utf16());
            block.push(0);
        }
        block.push(0);

        let mut inner = quote(&exe.display().to_string());
        for a in args {
            inner.push(' ');
            inner.push_str(&quote(a));
        }
        // cmd /s /c "<inner> > "out" 2>&1": the outer quotes are stripped by /s.
        let cmd = format!("cmd.exe /d /s /c \"{inner} > \"{}\" 2>&1\"", out_file.display());
        let mut cmdw = wide(&cmd);
        let si = StartupInfoW {
            cb: std::mem::size_of::<StartupInfoW>() as u32,
            reserved: std::ptr::null_mut(),
            desktop: std::ptr::null_mut(),
            title: std::ptr::null_mut(),
            x: 0,
            y: 0,
            x_size: 0,
            y_size: 0,
            x_chars: 0,
            y_chars: 0,
            fill: 0,
            flags: 0,
            show_window: 0,
            cb_reserved2: 0,
            reserved2: std::ptr::null_mut(),
            std_input: 0,
            std_output: 0,
            std_error: 0,
        };
        let mut pi = ProcessInformation::default();
        let ok = CreateProcessWithTokenW(
            tok,
            0,
            std::ptr::null(),
            cmdw.as_mut_ptr(),
            CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
            block.as_ptr() as *const c_void,
            std::ptr::null(),
            &si,
            &mut pi,
        );
        let err = last();
        CloseHandle(tok);
        if ok == 0 {
            return Err(err);
        }
        CloseHandle(pi.thread);
        let w = WaitForSingleObject(pi.process, timeout.as_millis().min(u32::MAX as u128 - 1) as u32);
        if w == WAIT_TIMEOUT {
            TerminateProcess(pi.process, 999);
            CloseHandle(pi.process);
            return Err(io::Error::new(io::ErrorKind::TimedOut, "medium-integrity child timed out"));
        }
        let mut code = 0u32;
        GetExitCodeProcess(pi.process, &mut code);
        CloseHandle(pi.process);
        Ok(code)
    }
}
