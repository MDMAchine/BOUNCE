// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `bounce-cli serve` / `bounce-cli --batch-list FILE`: the headless single-instance receiver.
//!
//! The first process claims the per-user pipe; any later launch forwards its list to it and exits.
//! Each received (coalesced) batch is logged as one line:
//! `batch <TAB> pid <TAB> id <TAB> verb <TAB> parts <TAB> count <TAB> fnv64(verb \n path \n path ...)`.

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use bounce_ipc::{claim_or_forward, read_list, Batch, Role};

struct Opts {
    list: Option<PathBuf>,
    log: Option<PathBuf>,
    idle_exit: Option<Duration>,
    coalesce: Duration,
}

fn env_ms(k: &str) -> Option<u64> {
    std::env::var(k).ok()?.parse().ok()
}

fn parse(rest: &[String], list_first: Option<&String>) -> Result<Opts, String> {
    let mut o = Opts {
        list: list_first.map(PathBuf::from),
        log: std::env::var_os("BOUNCE_SERVE_LOG").map(PathBuf::from),
        idle_exit: env_ms("BOUNCE_SERVE_IDLE_MS").map(Duration::from_millis),
        coalesce: Duration::from_millis(env_ms("BOUNCE_SERVE_COALESCE_MS").unwrap_or(250)),
    };
    let mut it = rest.iter();
    let num = |v: Option<&String>, k: &str| -> Result<u64, String> { v.and_then(|s| s.parse().ok()).ok_or(format!("{k} needs milliseconds")) };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--batch-list" => o.list = Some(PathBuf::from(it.next().ok_or("--batch-list needs a file")?)),
            "--log" => o.log = Some(PathBuf::from(it.next().ok_or("--log needs a file")?)),
            "--idle-exit" => o.idle_exit = Some(Duration::from_millis(num(it.next(), "--idle-exit")?)),
            "--coalesce" => o.coalesce = Duration::from_millis(num(it.next(), "--coalesce")?),
            s => return Err(format!("unknown serve option '{s}'")),
        }
    }
    Ok(o)
}

/// FNV-1a 64 over `verb \n path \n path ...` (what tests recompute to prove exact delivery).
pub fn batch_hash(b: &Batch) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for x in bytes {
            h ^= *x as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    eat(b.verb.as_bytes());
    for p in &b.paths {
        eat(b"\n");
        eat(p.as_bytes());
    }
    h
}

fn log_line(log: &Option<PathBuf>, line: &str) {
    match log {
        Some(p) => {
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
                // One write per line so concurrent processes never interleave inside a line.
                let _ = f.write_all(format!("{line}\n").as_bytes());
            }
        }
        None => println!("{line}"),
    }
}

/// `list_first`: the file given as `bounce-cli --batch-list FILE ...` (the shell's launch form).
pub fn cmd_serve(rest: &[String], list_first: Option<&String>) -> Result<u8, String> {
    let o = parse(rest, list_first)?;
    let initial = match &o.list {
        Some(p) => {
            let b = read_list(p).map_err(|e| format!("{}: {e}", p.display()))?;
            Some(b)
        }
        None => None,
    };
    let pid = std::process::id();
    let pipe = bounce_ipc::pipe_name();
    let role = claim_or_forward(&pipe, initial).map_err(|e| e.to_string())?;
    // The list file has been delivered (injected or forwarded): remove it.
    if let Some(p) = &o.list {
        let _ = std::fs::remove_file(p);
    }
    let server = match role {
        Role::Forwarded(id) => {
            log_line(&o.log, &format!("start\t{pid}\tforwarded\t{id}"));
            return Ok(0);
        }
        Role::Owner(s) => s,
    };
    log_line(&o.log, &format!("start\t{pid}\towner"));
    let wait = o.idle_exit.unwrap_or(Duration::from_secs(3600 * 24 * 365));
    loop {
        match server.recv_coalesced(wait, o.coalesce) {
            Some(r) => log_line(
                &o.log,
                &format!("batch\t{pid}\t{}\t{}\t{}\t{}\t{:016x}", r.id, r.batch.verb, r.parts, r.batch.paths.len(), batch_hash(&r.batch)),
            ),
            None => {
                log_line(&o.log, &format!("exit\t{pid}\tidle"));
                return Ok(0);
            }
        }
    }
}
