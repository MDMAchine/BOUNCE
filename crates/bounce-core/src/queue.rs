// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The batch queue: priority + FIFO ordering, N workers, skip/cancel, retry, and a crash-safe journal.
//!
//! Journal: an append-only text file, one tab-separated record per line, written as each change
//! happens. Replay on open rebuilds the queue; an item that was `running` when the process died goes
//! back to `pending` (its half-written outputs were only ever `.bounce.tmp` files, which the atomic
//! writer removes on the re-run). A torn last line is ignored. After replay the journal is compacted.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

use crate::engine::{run, JobControl, OutputStatus};
use crate::json::Value;
use crate::preset::{PresetStore, ANALYZE};

#[derive(Debug, Clone, PartialEq)]
pub enum ItemState {
    /// Added by "Open in BOUNCE": waits for the user to pick a preset.
    Staged,
    Pending,
    Running,
    Done,
    Skipped,
    Failed(String),
    Cancelled,
}

impl ItemState {
    pub fn name(&self) -> &'static str {
        match self {
            ItemState::Staged => "staged",
            ItemState::Pending => "pending",
            ItemState::Running => "running",
            ItemState::Done => "done",
            ItemState::Skipped => "skipped",
            ItemState::Failed(_) => "failed",
            ItemState::Cancelled => "cancelled",
        }
    }
    fn parse(s: &str, msg: &str) -> Option<ItemState> {
        Some(match s {
            "staged" => ItemState::Staged,
            "pending" => ItemState::Pending,
            "running" => ItemState::Running,
            "done" => ItemState::Done,
            "skipped" => ItemState::Skipped,
            "failed" => ItemState::Failed(msg.to_string()),
            "cancelled" => ItemState::Cancelled,
            _ => return None,
        })
    }
    pub fn finished(&self) -> bool {
        matches!(self, ItemState::Done | ItemState::Skipped | ItemState::Failed(_) | ItemState::Cancelled)
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    pub id: u64,
    pub seq: u64,
    pub input: PathBuf,
    pub preset: String,
    pub priority: i32,
    pub state: ItemState,
    /// Output files written (or found existing) by the last run.
    pub outputs: Vec<String>,
    pub summary: String,
    /// Order in which items were started in THIS process (1, 2, ...).
    pub started_order: Option<u64>,
    /// Times this item has been started, across restarts (journal-backed).
    pub runs: u32,
    /// (frames done, frames total) while running.
    pub progress: (u64, u64),
}

struct Shared {
    items: Vec<Item>,
    paused: bool,
    shutdown: bool,
    controls: HashMap<u64, Arc<JobControl>>,
    next_id: u64,
    next_seq: u64,
    next_start: u64,
    generation: u64,
    /// Items that were running when the previous process died, re-queued by replay.
    resumed: usize,
}

struct Journal {
    path: PathBuf,
    file: std::fs::File,
}

fn clean(s: &str) -> String {
    s.chars().map(|c| if c == '\t' || c == '\n' || c == '\r' { ' ' } else { c }).collect()
}

impl Journal {
    fn line(&mut self, fields: &[&str]) {
        let mut s = fields.iter().map(|f| clean(f)).collect::<Vec<_>>().join("\t");
        s.push('\n');
        // One write per record: a crash can only tear the last line, which replay ignores.
        let _ = self.file.write_all(s.as_bytes());
    }
}

pub struct QueueConfig {
    pub journal: Option<PathBuf>,
    pub workers: usize,
}

impl Default for QueueConfig {
    fn default() -> Self {
        let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        Self { journal: None, workers: (n / 2).clamp(1, 4) }
    }
}

pub struct Queue {
    sh: Arc<(Mutex<Shared>, Condvar)>,
    presets: Arc<RwLock<PresetStore>>,
    journal: Option<Arc<Mutex<Journal>>>,
    workers: Vec<std::thread::JoinHandle<()>>,
}

fn replay(text: &str) -> (Vec<Item>, usize) {
    let mut items: Vec<Item> = Vec::new();
    let complete = match text.rfind('\n') {
        Some(i) => &text[..=i],
        None => "",
    };
    for line in complete.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let find = |items: &mut Vec<Item>, id: &str| -> Option<usize> {
            let id: u64 = id.parse().ok()?;
            items.iter().position(|x| x.id == id)
        };
        match f.as_slice() {
            ["add", id, seq, prio, runs, state, preset, path] => {
                let (Ok(id), Ok(seq), Ok(priority), Ok(runs)) = (id.parse(), seq.parse(), prio.parse(), runs.parse()) else { continue };
                let Some(state) = ItemState::parse(state, "") else { continue };
                items.push(Item {
                    id,
                    seq,
                    input: PathBuf::from(path),
                    preset: preset.to_string(),
                    priority,
                    state,
                    outputs: vec![],
                    summary: String::new(),
                    started_order: None,
                    runs,
                    progress: (0, 0),
                });
            }
            ["prio", id, p] => {
                if let (Some(i), Ok(p)) = (find(&mut items, id), p.parse()) {
                    items[i].priority = p;
                }
            }
            ["preset", id, p] => {
                if let Some(i) = find(&mut items, id) {
                    items[i].preset = p.to_string();
                }
            }
            ["state", id, s, msg] => {
                if let (Some(i), Some(st)) = (find(&mut items, id), ItemState::parse(s, msg)) {
                    if st == ItemState::Running {
                        items[i].runs += 1;
                    }
                    items[i].state = st;
                }
            }
            ["summary", id, s] => {
                if let Some(i) = find(&mut items, id) {
                    items[i].summary = s.to_string();
                }
            }
            ["outputs", id, rest @ ..] => {
                if let Some(i) = find(&mut items, id) {
                    items[i].outputs = rest.iter().map(|s| s.to_string()).collect();
                }
            }
            ["remove", id] => {
                if let Some(i) = find(&mut items, id) {
                    items.remove(i);
                }
            }
            _ => {}
        }
    }
    let mut resumed = 0;
    for it in &mut items {
        if it.state == ItemState::Running {
            it.state = ItemState::Pending;
            resumed += 1;
        }
    }
    (items, resumed)
}

fn add_record(it: &Item) -> Vec<String> {
    vec![
        "add".into(),
        it.id.to_string(),
        it.seq.to_string(),
        it.priority.to_string(),
        it.runs.to_string(),
        it.state.name().into(),
        it.preset.clone(),
        it.input.to_string_lossy().into_owned(),
    ]
}

impl Queue {
    pub fn open(cfg: QueueConfig, presets: PresetStore) -> Result<Queue, String> {
        let (mut items, resumed) = (Vec::new(), 0usize);
        let mut journal = None;
        let mut resumed_n = resumed;
        if let Some(path) = &cfg.journal {
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
            }
            if let Ok(text) = std::fs::read_to_string(path) {
                let (it, r) = replay(&text);
                items = it;
                resumed_n = r;
            }
            // Compact: rewrite the current state atomically, then keep appending.
            let mut s = String::new();
            for it in &items {
                s.push_str(&add_record(it).iter().map(|f| clean(f)).collect::<Vec<_>>().join("\t"));
                s.push('\n');
                if let ItemState::Failed(m) = &it.state {
                    s.push_str(&format!("state\t{}\tfailed\t{}\n", it.id, clean(m)));
                }
                if !it.summary.is_empty() {
                    s.push_str(&format!("summary\t{}\t{}\n", it.id, clean(&it.summary)));
                }
                if !it.outputs.is_empty() {
                    s.push_str(&format!("outputs\t{}\t{}\n", it.id, it.outputs.iter().map(|o| clean(o)).collect::<Vec<_>>().join("\t")));
                }
            }
            let tmp = crate::atomic::tmp_path_for(path);
            std::fs::write(&tmp, s).map_err(|e| format!("{}: {e}", tmp.display()))?;
            std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))?;
            let file = std::fs::OpenOptions::new().append(true).open(path).map_err(|e| format!("{}: {e}", path.display()))?;
            journal = Some(Arc::new(Mutex::new(Journal { path: path.clone(), file })));
        }
        let next_id = items.iter().map(|i| i.id).max().unwrap_or(0) + 1;
        let next_seq = items.iter().map(|i| i.seq).max().unwrap_or(0) + 1;
        let sh = Arc::new((
            Mutex::new(Shared { items, paused: false, shutdown: false, controls: HashMap::new(), next_id, next_seq, next_start: 1, generation: 1, resumed: resumed_n }),
            Condvar::new(),
        ));
        let presets = Arc::new(RwLock::new(presets));
        let mut q = Queue { sh, presets, journal, workers: Vec::new() };
        for w in 0..cfg.workers.max(1) {
            let (sh, presets, journal) = (q.sh.clone(), q.presets.clone(), q.journal.clone());
            q.workers.push(std::thread::Builder::new().name(format!("bounce-queue-{w}")).spawn(move || worker(sh, presets, journal)).map_err(|e| e.to_string())?);
        }
        Ok(q)
    }

    fn log(&self, fields: &[&str]) {
        if let Some(j) = &self.journal {
            j.lock().unwrap().line(fields);
        }
    }

    pub fn journal_path(&self) -> Option<PathBuf> {
        self.journal.as_ref().map(|j| j.lock().unwrap().path.clone())
    }

    pub fn presets(&self) -> Arc<RwLock<PresetStore>> {
        self.presets.clone()
    }

    /// Adds one item. `preset` None = staged (waits for `start`).
    pub fn add(&self, input: &Path, preset: Option<&str>, priority: i32) -> u64 {
        let (m, cv) = &*self.sh;
        let mut s = m.lock().unwrap();
        let it = Item {
            id: s.next_id,
            seq: s.next_seq,
            input: input.to_path_buf(),
            preset: preset.unwrap_or("").to_string(),
            priority,
            state: if preset.is_some() { ItemState::Pending } else { ItemState::Staged },
            outputs: vec![],
            summary: String::new(),
            started_order: None,
            runs: 0,
            progress: (0, 0),
        };
        s.next_id += 1;
        s.next_seq += 1;
        s.generation += 1;
        let rec = add_record(&it);
        self.log(&rec.iter().map(String::as_str).collect::<Vec<_>>());
        let id = it.id;
        s.items.push(it);
        cv.notify_all();
        id
    }

    /// Maps an IPC batch verb onto the queue: `preset:<id>` and `analyze` run, `open` stages.
    pub fn add_batch(&self, verb: &str, paths: &[String], priority: i32) -> Vec<u64> {
        let preset = if let Some(p) = verb.strip_prefix("preset:") {
            Some(p)
        } else if verb == ANALYZE {
            Some(ANALYZE)
        } else {
            None
        };
        paths.iter().map(|p| self.add(Path::new(p), preset, priority)).collect()
    }

    fn edit(&self, id: u64, f: impl FnOnce(&mut Item, &mut Vec<Vec<String>>) -> bool) -> bool {
        let (m, cv) = &*self.sh;
        let mut s = m.lock().unwrap();
        let mut recs = Vec::new();
        let ok = match s.items.iter_mut().find(|x| x.id == id) {
            Some(it) => f(it, &mut recs),
            None => false,
        };
        if ok {
            s.generation += 1;
            for r in recs {
                self.log(&r.iter().map(String::as_str).collect::<Vec<_>>());
            }
            cv.notify_all();
        }
        ok
    }

    pub fn set_priority(&self, id: u64, p: i32) -> bool {
        self.edit(id, |it, r| {
            it.priority = p;
            r.push(vec!["prio".into(), id.to_string(), p.to_string()]);
            true
        })
    }

    /// Staged -> pending with the chosen preset.
    pub fn start(&self, id: u64, preset: &str) -> bool {
        self.edit(id, |it, r| {
            if it.state != ItemState::Staged {
                return false;
            }
            it.preset = preset.to_string();
            it.state = ItemState::Pending;
            r.push(vec!["preset".into(), id.to_string(), preset.into()]);
            r.push(vec!["state".into(), id.to_string(), "pending".into(), String::new()]);
            true
        })
    }

    /// Pending/staged -> skipped now; running -> cancelled as soon as the engine sees the flag.
    pub fn skip(&self, id: u64) -> bool {
        let ctl = {
            let s = self.sh.0.lock().unwrap();
            s.controls.get(&id).cloned()
        };
        if let Some(c) = ctl {
            c.cancel.store(true, Ordering::SeqCst);
            return true;
        }
        self.edit(id, |it, r| {
            if !matches!(it.state, ItemState::Pending | ItemState::Staged) {
                return false;
            }
            it.state = ItemState::Skipped;
            r.push(vec!["state".into(), id.to_string(), "skipped".into(), String::new()]);
            true
        })
    }

    /// Finished (failed / skipped / cancelled / done) -> pending again.
    pub fn retry(&self, id: u64) -> bool {
        self.edit(id, |it, r| {
            if !it.state.finished() || it.preset.is_empty() {
                return false;
            }
            it.state = ItemState::Pending;
            r.push(vec!["state".into(), id.to_string(), "pending".into(), String::new()]);
            true
        })
    }

    /// Removes finished items from the list.
    pub fn clear_finished(&self) -> usize {
        let (m, _) = &*self.sh;
        let mut s = m.lock().unwrap();
        let gone: Vec<u64> = s.items.iter().filter(|i| i.state.finished()).map(|i| i.id).collect();
        s.items.retain(|i| !i.state.finished());
        for id in &gone {
            self.log(&["remove", &id.to_string()]);
        }
        s.generation += 1;
        gone.len()
    }

    pub fn pause(&self, paused: bool) {
        let (m, cv) = &*self.sh;
        let mut s = m.lock().unwrap();
        s.paused = paused;
        s.generation += 1;
        cv.notify_all();
    }

    pub fn is_paused(&self) -> bool {
        self.sh.0.lock().unwrap().paused
    }

    pub fn resumed_count(&self) -> usize {
        self.sh.0.lock().unwrap().resumed
    }

    /// Bumped on every change: the UI only re-renders when it moves.
    pub fn generation(&self) -> u64 {
        self.sh.0.lock().unwrap().generation
    }

    pub fn snapshot(&self) -> Vec<Item> {
        let s = self.sh.0.lock().unwrap();
        s.items
            .iter()
            .map(|it| {
                let mut c = it.clone();
                if let Some(ctl) = s.controls.get(&it.id) {
                    c.progress = (ctl.frames_done.load(Ordering::Relaxed), ctl.frames_total.load(Ordering::Relaxed));
                }
                c
            })
            .collect()
    }

    /// Waits until nothing is pending or running (staged items do not count). false = timed out.
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let (m, cv) = &*self.sh;
        let deadline = Instant::now() + timeout;
        let mut s = m.lock().unwrap();
        loop {
            let busy = s.items.iter().any(|i| matches!(i.state, ItemState::Pending | ItemState::Running));
            if !busy || (s.paused && !s.items.iter().any(|i| i.state == ItemState::Running)) {
                return !busy;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            s = cv.wait_timeout(s, left.min(Duration::from_millis(200))).unwrap().0;
        }
    }

    pub fn snapshot_json(&self) -> Value {
        let items: Vec<Value> = self
            .snapshot()
            .iter()
            .map(|i| {
                let mut v = Value::obj([
                    ("id", i.id.into()),
                    ("input", i.input.to_string_lossy().into_owned().into()),
                    ("preset", i.preset.as_str().into()),
                    ("priority", i.priority.into()),
                    ("state", i.state.name().into()),
                    ("runs", i.runs.into()),
                    ("done_frames", i.progress.0.into()),
                    ("total_frames", i.progress.1.into()),
                    ("summary", i.summary.as_str().into()),
                    ("outputs", Value::Arr(i.outputs.iter().map(|o| o.as_str().into()).collect())),
                ]);
                if let ItemState::Failed(m) = &i.state {
                    v.push("error", m.as_str().into());
                }
                v
            })
            .collect();
        let s = self.sh.0.lock().unwrap();
        Value::obj([("generation", s.generation.into()), ("paused", s.paused.into()), ("resumed", (s.resumed as u64).into()), ("items", Value::Arr(items))])
    }
}

impl Drop for Queue {
    /// Shutdown: running jobs are interrupted and stay `pending` in the journal, so the next start
    /// resumes them (never marked cancelled by an app exit).
    fn drop(&mut self) {
        {
            let (m, cv) = &*self.sh;
            let mut s = m.lock().unwrap();
            s.shutdown = true;
            for c in s.controls.values() {
                c.cancel.store(true, Ordering::SeqCst);
            }
            cv.notify_all();
        }
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
    }
}

fn worker(sh: Arc<(Mutex<Shared>, Condvar)>, presets: Arc<RwLock<PresetStore>>, journal: Option<Arc<Mutex<Journal>>>) {
    let log = |fields: &[&str]| {
        if let Some(j) = &journal {
            j.lock().unwrap().line(fields);
        }
    };
    let (m, cv) = &*sh;
    loop {
        let (id, input, preset_id, ctl) = {
            let mut s = m.lock().unwrap();
            loop {
                if s.shutdown {
                    return;
                }
                if !s.paused {
                    let pick = s
                        .items
                        .iter()
                        .enumerate()
                        .filter(|(_, i)| i.state == ItemState::Pending)
                        .max_by(|(_, a), (_, b)| a.priority.cmp(&b.priority).then(b.seq.cmp(&a.seq)))
                        .map(|(k, _)| k);
                    if let Some(k) = pick {
                        let order = s.next_start;
                        s.next_start += 1;
                        s.generation += 1;
                        let ctl = Arc::new(JobControl::default());
                        let it = &mut s.items[k];
                        it.state = ItemState::Running;
                        it.started_order = Some(order);
                        it.runs += 1;
                        it.summary.clear();
                        let (id, input, preset) = (it.id, it.input.clone(), it.preset.clone());
                        log(&["state", &id.to_string(), "running", ""]);
                        s.controls.insert(id, ctl.clone());
                        break (id, input, preset, ctl);
                    }
                }
                s = cv.wait(s).unwrap();
            }
        };

        let preset = presets.read().unwrap().get(&preset_id).cloned();
        let (state, summary, outputs) = match preset {
            None => (ItemState::Failed(format!("unknown preset '{preset_id}'")), String::new(), vec![]),
            Some(p) if p.id == ANALYZE => match crate::diagnose::diagnose(&input, None, &ctl) {
                Ok(d) => (
                    ItemState::Done,
                    format!(
                        "{:.1} LUFS, {:.1} dBTP, {} clipped runs, {} inter-sample overs, bandwidth {:?}",
                        d.integrated_lufs, d.true_peak_dbtp, d.clip.clipped_runs, d.clip.isp_events, d.bandwidth.verdict
                    ),
                    vec![],
                ),
                Err(e) if ctl.cancelled() => (ItemState::Cancelled, e, vec![]),
                Err(e) => (ItemState::Failed(e), String::new(), vec![]),
            },
            Some(p) => match run(&p.job_for(&input), &ctl) {
                Err(e) if ctl.cancelled() => (ItemState::Cancelled, e.to_string(), vec![]),
                Err(e) => (ItemState::Failed(e.to_string()), String::new(), vec![]),
                Ok(rep) => {
                    let outs: Vec<String> = rep.outputs.iter().map(|o| o.path.to_string_lossy().into_owned()).collect();
                    let written = rep.outputs.iter().filter(|o| o.status == OutputStatus::Written).count();
                    let skipped = rep.outputs.iter().filter(|o| matches!(o.status, OutputStatus::Skipped(_))).count();
                    let exact = rep.outputs.iter().filter(|o| o.bit_exact == Some(true)).count();
                    let length_only = rep.outputs.iter().filter(|o| o.bit_exact.is_none() && o.frames_verified.is_some()).count();
                    let mut parts = vec![format!("{written} written")];
                    if skipped > 0 {
                        parts.push(format!("{skipped} skipped (already there)"));
                    }
                    if exact > 0 {
                        parts.push(format!("{exact} verified bit-exact"));
                    }
                    if length_only > 0 {
                        parts.push(format!("{length_only} length verified"));
                    }
                    parts.push(format!("{:.0}x realtime", rep.realtime_factor()));
                    let summary = parts.join(", ");
                    if ctl.cancelled() || rep.outputs.iter().any(|o| o.status == OutputStatus::Cancelled) {
                        (ItemState::Cancelled, summary, vec![])
                    } else if let Some(e) = rep.outputs.iter().find_map(|o| if let OutputStatus::Failed(e) = &o.status { Some(e.clone()) } else { None }) {
                        (ItemState::Failed(e), summary, outs)
                    } else {
                        (ItemState::Done, summary, outs)
                    }
                }
            },
        };

        let mut s = m.lock().unwrap();
        s.controls.remove(&id);
        // An app exit interrupts the job: keep it pending so the next start resumes it.
        let state = if s.shutdown && state == ItemState::Cancelled { ItemState::Pending } else { state };
        if let Some(it) = s.items.iter_mut().find(|x| x.id == id) {
            let msg = if let ItemState::Failed(m) = &state { m.clone() } else { String::new() };
            log(&["state", &id.to_string(), state.name(), &msg]);
            if !summary.is_empty() {
                log(&["summary", &id.to_string(), &summary]);
            }
            if !outputs.is_empty() {
                let mut rec = vec!["outputs".to_string(), id.to_string()];
                rec.extend(outputs.iter().cloned());
                log(&rec.iter().map(String::as_str).collect::<Vec<_>>());
            }
            it.state = state;
            it.summary = summary;
            it.outputs = outputs;
            it.progress = (0, 0);
        }
        s.generation += 1;
        cv.notify_all();
    }
}
