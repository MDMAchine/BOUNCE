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
    /// Convert the batches through the queue (else only log them).
    run: bool,
    journal: Option<PathBuf>,
    /// Preset used for the "open" verb in headless mode (there is no UI to pick one).
    open_preset: String,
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
        run: std::env::var("BOUNCE_SERVE_RUN").is_ok_and(|v| v == "1"),
        journal: std::env::var_os("BOUNCE_SERVE_JOURNAL").map(PathBuf::from),
        open_preset: std::env::var("BOUNCE_SERVE_OPEN_PRESET").unwrap_or_else(|_| "flac".into()),
    };
    let mut it = rest.iter();
    let num = |v: Option<&String>, k: &str| -> Result<u64, String> { v.and_then(|s| s.parse().ok()).ok_or(format!("{k} needs milliseconds")) };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--batch-list" => o.list = Some(PathBuf::from(it.next().ok_or("--batch-list needs a file")?)),
            "--log" => o.log = Some(PathBuf::from(it.next().ok_or("--log needs a file")?)),
            "--idle-exit" => o.idle_exit = Some(Duration::from_millis(num(it.next(), "--idle-exit")?)),
            "--coalesce" => o.coalesce = Duration::from_millis(num(it.next(), "--coalesce")?),
            "--run" => o.run = true,
            "--journal" => o.journal = Some(PathBuf::from(it.next().ok_or("--journal needs a file")?)),
            "--open-preset" => o.open_preset = it.next().ok_or("--open-preset needs a preset id")?.clone(),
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
    let queue = if o.run { Some(open_queue(o.journal.clone(), None)?) } else { None };
    let wait = o.idle_exit.unwrap_or(Duration::from_secs(3600 * 24 * 365));
    loop {
        match server.recv_coalesced(wait, o.coalesce) {
            Some(r) => {
                log_line(
                    &o.log,
                    &format!("batch\t{pid}\t{}\t{}\t{}\t{}\t{:016x}", r.id, r.batch.verb, r.parts, r.batch.paths.len(), batch_hash(&r.batch)),
                );
                if let Some(q) = &queue {
                    let verb = if r.batch.verb == "open" { format!("preset:{}", o.open_preset) } else { r.batch.verb.clone() };
                    q.add_batch(&verb, &r.batch.paths, 0);
                }
            }
            // Idle: exit only once nothing is converting either.
            None if queue.as_ref().is_some_and(|q| !q.wait_idle(Duration::ZERO)) => continue,
            None => {
                if let Some(q) = &queue {
                    let s = q.snapshot();
                    let n = |st: &str| s.iter().filter(|i| i.state.name() == st).count();
                    log_line(&o.log, &format!("queue\t{pid}\t{}\t{}\t{}", n("done"), n("failed"), s.len()));
                }
                log_line(&o.log, &format!("exit\t{pid}\tidle"));
                return Ok(0);
            }
        }
    }
}

fn open_queue(journal: Option<PathBuf>, workers: Option<usize>) -> Result<bounce_core::queue::Queue, String> {
    let presets = match std::env::var_os("BOUNCE_PRESETS") {
        Some(f) => bounce_core::preset::PresetStore::load(std::path::Path::new(&f))?,
        None => bounce_core::preset::PresetStore::builtin_only(),
    };
    let mut cfg = bounce_core::queue::QueueConfig { journal, ..Default::default() };
    if let Some(w) = workers {
        cfg.workers = w;
    }
    bounce_core::queue::Queue::open(cfg, presets)
}

/// `bounce-cli queue --journal J [--preset ID] [--priority N] [--workers N] [--json] [files...]`
/// Opens (and resumes) the journalled queue, adds the files, runs until idle. Exit 1 if anything failed.
pub fn cmd_queue(rest: &[String]) -> Result<u8, String> {
    let (mut journal, mut preset, mut prio, mut workers, mut json) = (None, None, 0i32, None, false);
    let mut files = Vec::new();
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--journal" => journal = Some(PathBuf::from(it.next().ok_or("--journal needs a file")?)),
            "--preset" => preset = Some(it.next().ok_or("--preset needs an id")?.clone()),
            "--priority" => prio = it.next().and_then(|s| s.parse().ok()).ok_or("--priority needs an integer")?,
            "--workers" => workers = Some(it.next().and_then(|s| s.parse().ok()).ok_or("--workers needs a number")?),
            "--json" => json = true,
            s if s.starts_with("--") => return Err(format!("unknown queue option '{s}'")),
            s => files.push(s.to_string()),
        }
    }
    if !files.is_empty() && preset.is_none() {
        return Err("--preset is required when adding files".into());
    }
    let q = open_queue(journal, workers)?;
    if q.resumed_count() > 0 {
        eprintln!("resumed {} interrupted item(s)", q.resumed_count());
    }
    if let Some(p) = &preset {
        if q.presets().read().unwrap().get(p).is_none() {
            return Err(format!("unknown preset '{p}'"));
        }
        q.add_batch(&format!("preset:{p}"), &files, prio);
    }
    q.wait_idle(Duration::from_secs(3600 * 24 * 365));
    let items = q.snapshot();
    if json {
        println!("{}", q.snapshot_json());
    } else {
        for i in &items {
            println!("{:>4} {:<9} {:<10} {}  {}", i.id, i.state.name(), i.preset, i.input.display(), i.summary);
        }
    }
    Ok(if items.iter().any(|i| matches!(i.state, bounce_core::queue::ItemState::Failed(_))) { 1 } else { 0 })
}
