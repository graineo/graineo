//! Journal of an import (`<data>/import-journal/<id>.jsonl`), one file per order of the import service
//! ([`crate::import_service`]), written from the moment the order is queued. It is the only record of the queue: the
//! order of the queue is the time of the `order` lines, nothing else is stored next to it.
//!
//! Format 2 (written since 1.9.0), one JSON object per line, key `kind`:
//!
//! | `kind` | content |
//! |---|---|
//! | `order` | `version: 2`, options, identity of source and target, the plan (files relative to the source root) and the photos as groups of plan indices |
//! | `run` | the run of the library ("Zuletzt importiert"), once |
//! | `collection` | the collection created for the order, once |
//! | `copied` | a photo (group) copied and verified: per file plan index, copy, SHA-256, whether the copy was made by this order |
//! | `skipped` | photos found in the library when the order started (not copied, they get the details) |
//! | `registered` | photos entered in the library (one line per batch) |
//! | `disposed` | "move": photos whose originals are in the Trash (one line per batch) |
//! | `error` | a photo that failed, with the reason |
//! | `resume` | the order starts working (process id, photos copied so far) |
//! | `pause` | the order stopped without ending (reason: `user`, `quit`, `target_full` …) |
//! | `end` | `finished` / `cancelled` / `dismissed` |
//!
//! Each photo moves on `planned → copied → registered → (move) disposed`, or `failed`/`skipped` ([`fold`]). Files are
//! named by their index in the plan, never by an absolute path: a card mounted under another name is still the same
//! card. Lines are appended and flushed; a torn last line (crash while writing) is ignored. `fsync` only where it
//! matters: before a batch is entered and before originals are disposed of ([`Writer::sync`]).
//!
//! Format 1 (journals of 1.8: `start`, `done`, `disposed` with absolute paths) is still read and offered as "Rest
//! importieren" ([`unfinished`]); it is no longer written.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use serde_json::{json, Value};

/// Finished journals kept (the newest ones; older ones are removed).
const KEEP_FINISHED: usize = 20;

pub fn folder() -> PathBuf {
    crate::data_dir().join("import-journal")
}

// ───────────────────────────────────────────── format 2: writing

/// The journal of one order (the import service is its only writer).
pub struct Writer {
    path: PathBuf,
    file: Mutex<Option<std::fs::File>>,
    /// test aid: the writer "dies" before its n-th line (counted from 0 for this writer), as if the process ended there
    die_before: Option<usize>,
    lines: AtomicUsize,
    dead: AtomicBool,
}

impl Writer {
    /// A new journal `<dir>/<id>.jsonl` with its `order` line (written and synced before the order counts as queued).
    pub fn create(dir: &Path, id: &str, order: Value) -> Result<Writer, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = dir.join(format!("{id}.jsonl"));
        let file = std::fs::OpenOptions::new().create_new(true).append(true).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let w = Writer { path, file: Mutex::new(Some(file)), die_before: None, lines: AtomicUsize::new(0), dead: AtomicBool::new(false) };
        let mut o = order;
        o["kind"] = json!("order");
        o["version"] = json!(2);
        if o["time"].is_null() {
            o["time"] = json!(crate::now());
        }
        w.line(o);
        w.sync();
        if w.file.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
            return Err(format!("{}: nicht schreibbar", w.path.display()));
        }
        Ok(w)
    }

    /// Continue an existing journal (resuming after a restart). A leading line break: the last line may be torn.
    pub fn append(path: &Path) -> Writer {
        let file = std::fs::OpenOptions::new().append(true).open(path).ok();
        if let Some(mut f) = file.as_ref() {
            let _ = f.write_all(b"\n");
        }
        Writer { path: path.to_path_buf(), file: Mutex::new(file), die_before: None, lines: AtomicUsize::new(0), dead: AtomicBool::new(false) }
    }

    /// Test aid: stop writing before this writer's line `n` (counted from 0) and count as dead from then on.
    pub fn die_before(mut self, n: Option<usize>) -> Writer {
        self.die_before = n;
        self
    }

    /// The test aid [`Writer::die_before`] struck: the order must stop at once, without any further step.
    pub fn dead(&self) -> bool {
        self.dead.load(Ordering::SeqCst)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn line(&self, v: Value) {
        if self.dead() {
            return;
        }
        let n = self.lines.fetch_add(1, Ordering::SeqCst);
        if self.die_before.is_some_and(|d| n >= d) {
            self.dead.store(true, Ordering::SeqCst);
            return;
        }
        let mut g = self.file.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(f) = g.as_mut() {
            let mut s = v.to_string();
            s.push('\n');
            if f.write_all(s.as_bytes()).and_then(|_| f.flush()).is_err() {
                *g = None;
            }
        }
    }

    /// Make the lines so far durable (before a batch is entered and before originals are disposed of).
    pub fn sync(&self) {
        if let Some(f) = self.file.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = f.sync_data();
        }
    }

    pub fn run(&self, run: i64) {
        self.line(json!({"kind": "run", "run": run}));
    }

    pub fn collection(&self, id: i64) {
        self.line(json!({"kind": "collection", "id": id}));
    }

    /// Files of a photo are copied and verified; `complete`: all of it (both halves, sidecars, second copy) – only a
    /// complete photo may lead to disposing of its originals.
    pub fn copied(&self, group: usize, files: &[CopyRecord], complete: bool) {
        let f: Vec<Value> = files.iter().map(|c| json!([c.index, c.dst.to_string_lossy(), c.sha256, c.created])).collect();
        self.line(json!({"kind": "copied", "g": group, "files": f, "ok": complete}));
    }

    pub fn skipped(&self, groups: &[usize]) {
        if !groups.is_empty() {
            self.line(json!({"kind": "skipped", "groups": groups}));
        }
    }

    pub fn registered(&self, groups: &[usize]) {
        if !groups.is_empty() {
            self.line(json!({"kind": "registered", "groups": groups}));
        }
    }

    pub fn disposed(&self, groups: &[usize]) {
        if !groups.is_empty() {
            self.line(json!({"kind": "disposed", "groups": groups}));
        }
    }

    /// A photo failed (`what`: `file`, `gone` – no longer on the source –, `crash` – skipped after repeated crashes).
    pub fn error(&self, group: usize, why: &str, what: &str) {
        self.line(json!({"kind": "error", "g": group, "why": why, "what": what}));
    }

    /// The order starts working (first start or resuming); `copied`: photos copied so far.
    pub fn resume(&self, copied: usize) {
        self.line(json!({"kind": "resume", "pid": std::process::id(), "time": crate::now(), "copied": copied}));
    }

    pub fn pause(&self, why: &str) {
        self.line(json!({"kind": "pause", "why": why, "time": crate::now()}));
        self.sync();
    }

    pub fn end(&self, how: &str) {
        self.line(json!({"kind": "end", "how": how, "time": crate::now()}));
        self.sync();
        *self.file.lock().unwrap_or_else(|e| e.into_inner()) = None;
        tidy(self.path.parent().unwrap_or(Path::new(".")));
    }
}

// ───────────────────────────────────────────── format 2: reading

/// One copied file of a photo.
#[derive(Clone, Debug, PartialEq)]
pub struct CopyRecord {
    /// index in the plan
    pub index: usize,
    pub dst: PathBuf,
    pub sha256: String,
    /// made by this order (`false`: an identical file was found in the target)
    pub created: bool,
}

/// Where a photo of an order stands.
#[derive(Clone, Debug, PartialEq)]
pub enum GroupState {
    Planned,
    Copied(Vec<CopyRecord>),
    Registered(Vec<CopyRecord>),
    Disposed(Vec<CopyRecord>),
    Failed(String),
    /// in the library already when the order started
    Skipped,
}

impl GroupState {
    pub fn copies(&self) -> &[CopyRecord] {
        match self {
            GroupState::Copied(c) | GroupState::Registered(c) | GroupState::Disposed(c) => c,
            _ => &[],
        }
    }
}

/// How the order last stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    /// never started (waiting in the queue)
    Fresh,
    /// the process ended while it was working (crash, power cut, a quit that could not be held)
    Crash,
    /// stopped on purpose (`user`, `quit`, `target_full` …)
    Paused(String),
}

/// An order of format 2 as its journal tells it.
#[derive(Clone, Debug)]
pub struct Folded {
    pub path: PathBuf,
    /// the journal's name without extension
    pub id: String,
    /// the `order` line as written
    pub order: Value,
    pub groups: Vec<GroupState>,
    pub run: Option<i64>,
    pub collection: Option<i64>,
    pub stop: Stop,
    /// crashes in a row without a photo copied in between (a photo that crashes the app is skipped after two)
    pub crash_streak: usize,
    /// `finished` / `cancelled` / `dismissed`
    pub ended: Option<String>,
    /// photos copied only in part (an error on another file of the photo): their originals are never disposed of
    pub incomplete: HashSet<usize>,
}

impl Folded {
    pub fn count(&self, f: impl Fn(&GroupState) -> bool) -> usize {
        self.groups.iter().filter(|g| f(g)).count()
    }
}

/// Read a journal of format 2 (`None`: not one, or no readable `order` line).
pub fn fold(path: &Path) -> Option<Folded> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut it = text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok());
    let order = it.next()?;
    if order["kind"] != "order" || order["version"].as_u64() != Some(2) {
        return None;
    }
    let n = order["groups"].as_array().map_or(0, |a| a.len());
    let mut groups = vec![GroupState::Planned; n];
    let (mut run, mut collection, mut ended) = (None, None, None);
    // stop events in order: Some(copied at resume) for a resume, None for a pause
    let mut events: Vec<Option<usize>> = Vec::new();
    let mut last_pause = String::new();
    let mut copied_lines = 0usize;
    let mut incomplete: HashSet<usize> = HashSet::new();
    let idx = |v: &Value| v.as_u64().map(|x| x as usize).filter(|x| *x < n);
    let list = |v: &Value| -> Vec<usize> { v.as_array().map(|a| a.iter().filter_map(idx).collect()).unwrap_or_default() };
    for l in it {
        match l["kind"].as_str() {
            Some("run") => run = l["run"].as_i64(),
            Some("collection") => collection = l["id"].as_i64(),
            Some("copied") => {
                let Some(g) = idx(&l["g"]) else { continue };
                let files: Vec<CopyRecord> = l["files"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|f| Some(CopyRecord { index: f[0].as_u64()? as usize, dst: PathBuf::from(f[1].as_str()?), sha256: f[2].as_str()?.to_string(), created: f[3].as_bool().unwrap_or(true) })).collect())
                    .unwrap_or_default();
                copied_lines += 1;
                if l["ok"].as_bool() == Some(false) {
                    incomplete.insert(g);
                } else {
                    incomplete.remove(&g);
                }
                groups[g] = GroupState::Copied(files);
            }
            Some("skipped") => list(&l["groups"]).into_iter().for_each(|g| groups[g] = GroupState::Skipped),
            Some("registered") => {
                for g in list(&l["groups"]) {
                    if let GroupState::Copied(c) = &groups[g] {
                        groups[g] = GroupState::Registered(c.clone());
                    }
                }
            }
            Some("disposed") => {
                for g in list(&l["groups"]) {
                    if let GroupState::Registered(c) | GroupState::Copied(c) = &groups[g] {
                        groups[g] = GroupState::Disposed(c.clone());
                    }
                }
            }
            Some("error") => {
                if let Some(g) = idx(&l["g"]) {
                    if groups[g] == GroupState::Planned {
                        groups[g] = GroupState::Failed(l["why"].as_str().unwrap_or("").to_string());
                    }
                }
            }
            Some("resume") => events.push(Some(l["copied"].as_u64().unwrap_or(0) as usize)),
            Some("pause") => {
                events.push(None);
                last_pause = l["why"].as_str().unwrap_or("").to_string();
            }
            Some("end") => ended = Some(l["how"].as_str().unwrap_or("finished").to_string()),
            _ => {}
        }
    }
    let stop = match events.last() {
        None => Stop::Fresh,
        Some(Some(_)) => Stop::Crash,
        Some(None) => Stop::Paused(last_pause),
    };
    // crashes in a row without progress: resumes (each not followed by a pause) whose count of copied photos equals
    // the count at the next resume (or now)
    let mut crash_streak = 0;
    let mut next = copied_lines;
    for e in events.iter().rev() {
        match e {
            Some(c) if *c == next => {
                crash_streak += 1;
                next = *c;
            }
            _ => break,
        }
    }
    let id = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    Some(Folded { path: path.to_path_buf(), id, order, groups, run, collection, stop, crash_streak, ended, incomplete })
}

/// Open orders of format 2 in `dir` (no end line), oldest first: the queue.
pub fn open_orders(dir: &Path) -> Vec<Folded> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<Folded> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "jsonl")).filter_map(|p| fold(&p)).filter(|f| f.ended.is_none()).collect();
    v.sort_by(|a, b| a.order["time"].as_i64().cmp(&b.order["time"].as_i64()).then_with(|| a.id.cmp(&b.id)));
    v
}

// ───────────────────────────────────────────── format 1 (1.8): reading only

/// A planned file of a run of format 1.
#[derive(Clone, Debug, PartialEq)]
pub struct Planned {
    pub path: PathBuf,
    pub size: u64,
    pub format: String,
    pub tag: String,
}

/// An interrupted import of format 1 (journal without end line).
#[derive(Clone, Debug)]
pub struct Unfinished {
    pub path: PathBuf,
    pub started: i64,
    pub settings: Value,
    pub planned: Vec<Planned>,
    /// copied and verified
    pub done: HashSet<PathBuf>,
    /// "move": originals in the Trash
    pub disposed: HashSet<PathBuf>,
}

impl Unfinished {
    fn moving(&self) -> bool {
        self.settings["mode"] == "move"
    }

    fn finished_file(&self, p: &Path) -> bool {
        if self.moving() {
            self.disposed.contains(p)
        } else {
            self.done.contains(p)
        }
    }

    /// Planned files that are not finished yet ("move": whose original is still in the source).
    pub fn rest(&self) -> Vec<Planned> {
        self.planned.iter().filter(|p| !self.finished_file(&p.path)).cloned().collect()
    }

    /// How many planned files are finished.
    pub fn finished(&self) -> usize {
        self.planned.iter().filter(|p| self.finished_file(&p.path)).count()
    }
}

/// A journal of format 1 and whether it has an end line.
fn read_v1(path: &Path) -> Option<(Unfinished, bool)> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut lines = text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok());
    let first = lines.next()?;
    if first["kind"] != "start" {
        return None;
    }
    let planned = first["files"]
        .as_array()
        .map(|v| {
            v.iter()
                .filter_map(|e| Some(Planned { path: PathBuf::from(e[0].as_str()?), size: e[1].as_u64()?, format: e[2].as_str()?.to_string(), tag: e[3].as_str()?.to_string() }))
                .collect()
        })
        .unwrap_or_default();
    let mut u = Unfinished { path: path.to_path_buf(), started: first["time"].as_i64().unwrap_or(0), settings: first["settings"].clone(), planned, done: HashSet::new(), disposed: HashSet::new() };
    let mut ended = false;
    for l in lines {
        match l["kind"].as_str() {
            Some("done") => {
                if let Some(s) = l["src"].as_str() {
                    u.done.insert(PathBuf::from(s));
                }
            }
            Some("disposed") => {
                if let Some(s) = l["src"].as_str() {
                    u.disposed.insert(PathBuf::from(s));
                }
            }
            Some("end") => ended = true,
            _ => {}
        }
    }
    Some((u, ended))
}

/// Interrupted imports of format 1 in `dir`, newest first (only those with something left to do).
pub fn unfinished_in(dir: &Path) -> Vec<Unfinished> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<Unfinished> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .filter_map(|p| read_v1(&p))
        .filter(|(u, ended)| !ended && u.finished() < u.planned.len())
        .map(|(u, _)| u)
        .collect();
    v.sort_by(|a, b| b.started.cmp(&a.started));
    v
}

pub fn unfinished() -> Vec<Unfinished> {
    unfinished_in(&folder())
}

/// Do not offer an interrupted import of format 1 again (the user declined, or its rest was started anew).
pub fn dismiss(u: &Unfinished) {
    if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(&u.path) {
        // a leading line break: the last line may be torn (crash while writing)
        let _ = write!(f, "\n{}\n", json!({"kind": "end", "time": crate::now(), "dismissed": true}));
    }
}

/// Keep only the newest finished journals of both formats (own files of the app).
fn tidy(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut finished: Vec<(i64, PathBuf)> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .filter_map(|p| {
            if let Some(f) = fold(&p) {
                return f.ended.is_some().then(|| (f.order["time"].as_i64().unwrap_or(0), p));
            }
            read_v1(&p).filter(|(_, ended)| *ended).map(|(u, _)| (u.started, p))
        })
        .collect();
    finished.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, p) in finished.into_iter().skip(KEEP_FINISHED) {
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("graineo-import-journal-{name}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Format 1 journals of 1.8 are still offered ("Rest importieren"), a torn last line is ignored.
    #[test]
    fn format_1_is_still_read() {
        let dir = tmp("v1");
        let planned: Vec<Value> = ["a", "b", "c"].iter().map(|n| json!([format!("/karte/{n}.JPG"), 3, "JPG", "2026-05-02"])).collect();
        let text = format!(
            "{}\n{}\n{}\n{{\"kind\":\"do",
            json!({"kind": "start", "time": 5, "settings": {"mode": "move"}, "files": planned}),
            json!({"kind": "done", "src": "/karte/a.JPG", "dst": "/ziel/a.JPG"}),
            json!({"kind": "disposed", "src": "/karte/a.JPG"}),
        );
        std::fs::write(dir.join("1-1.jsonl"), text).unwrap();
        let u = unfinished_in(&dir);
        assert_eq!(u.len(), 1);
        assert_eq!(u[0].finished(), 1);
        assert_eq!(u[0].rest().len(), 2);
        assert!(open_orders(&dir).is_empty(), "format 1 is no order of the service");
        dismiss(&u[0]);
        assert!(unfinished_in(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Every kind of line folds into the state of the photos; a torn line is ignored; how the order stopped.
    #[test]
    fn lines_fold_into_states() {
        let dir = tmp("fold");
        let order = json!({"groups": [[0], [1, 2], [3], [4]], "plan": []});
        let w = Writer::create(&dir, "100-1-1", order).unwrap();
        let rec = |i: usize| CopyRecord { index: i, dst: PathBuf::from(format!("/z/{i}")), sha256: format!("s{i}"), created: true };
        let f = fold(w.path()).unwrap();
        assert_eq!((f.stop.clone(), f.groups.len()), (Stop::Fresh, 4));
        w.resume(0);
        w.run(7);
        w.copied(0, &[rec(0)], true);
        w.copied(1, &[rec(1), rec(2)], true);
        w.registered(&[0, 1]);
        w.disposed(&[0]);
        w.error(2, "Lesefehler", "file");
        w.skipped(&[3]);
        w.collection(9);
        let f = fold(w.path()).unwrap();
        assert_eq!(f.groups[0], GroupState::Disposed(vec![rec(0)]));
        assert_eq!(f.groups[1], GroupState::Registered(vec![rec(1), rec(2)]));
        assert_eq!(f.groups[2], GroupState::Failed("Lesefehler".into()));
        assert_eq!(f.groups[3], GroupState::Skipped);
        assert_eq!((f.run, f.collection, f.stop.clone()), (Some(7), Some(9), Stop::Crash));
        assert_eq!(f.crash_streak, 0, "photos were copied after the resume");
        w.pause("quit");
        assert_eq!(fold(w.path()).unwrap().stop, Stop::Paused("quit".into()));
        // crash loop: two resumes without a photo copied
        drop(w);
        let p = dir.join("100-1-1.jsonl");
        Writer::append(&p).resume(2);
        Writer::append(&p).resume(2);
        std::fs::OpenOptions::new().append(true).open(&p).unwrap().write_all(b"{\"kind\":\"cop").unwrap();
        let f = fold(&p).unwrap();
        assert_eq!((f.stop.clone(), f.crash_streak), (Stop::Crash, 2));
        assert_eq!(open_orders(&dir).len(), 1);
        Writer::append(&p).end("finished");
        assert!(open_orders(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The test aid stops the journal before a given line: nothing after it is written.
    #[test]
    fn writer_dies_before_a_line() {
        let dir = tmp("die");
        let w = Writer::create(&dir, "1-1-1", json!({"groups": [[0]]})).unwrap();
        let w = Writer::append(w.path()).die_before(Some(1));
        w.resume(0);
        assert!(!w.dead());
        w.run(3);
        assert!(w.dead());
        w.pause("user");
        let f = fold(&dir.join("1-1-1.jsonl")).unwrap();
        assert_eq!((f.run, f.stop), (None, Stop::Crash));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
