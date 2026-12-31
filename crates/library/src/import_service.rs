//! The import service: the one owner of the import queue, the state of each order and its journal
//! ([`crate::import_journal`]). The import window only builds an [`Order`] and queues it; the window may close at once.
//! One worker thread (QoS utility – background would throttle disk and network access many times over) works
//! through the orders one after the other:
//!
//! 1. photo by photo: check that source and target are there and the same drives, enough space, then copy and verify
//!    ([`crate::import_steps::copy_group`]), journal line `copied`;
//! 2. every 200 photos or 10 s (and at the end): enter the batch in the library – the photos appear while the import
//!    runs –, give them the order's run and the details; journal line `registered`;
//! 3. "move": only then the originals of the batch go into the Trash; journal line `disposed`.
//!
//! Every state can be resumed from the journal, idempotently: copies already there are found again (no second copy, no second row), a batch entered again changes nothing,
//! originals of photos entered before a crash are disposed of only after their copies and they are checked again.
//! The interface only reads a [`Snapshot`] (copied values; the lock is never held over a file or database access) and
//! sends commands. Other parts of the library ask only through [`active`] and [`holds`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use sysdirs::clock::Instant;

use serde_json::{json, Value};

use crate::card_import::{self as ci, Candidate, Mode, Options};
use crate::db::Db;
use crate::import_journal::{self as journal, CopyRecord, GroupState, Stop, Writer};
use crate::import_steps as steps;

// ───────────────────────────────────────────── what the interface sees

/// What an order waits for (it goes on by itself once it is there).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wait {
    /// the card, drive or network drive of the source is gone
    Source { camera: bool, network: bool },
    /// another card or drive is mounted where the source was (nothing is copied from it)
    OtherSource,
    /// the target or the second copy's drive is gone, or another drive is mounted there
    Target,
    /// "Verschieben nach …" works on the target right now
    MoveJob,
}

/// Why an order stopped without ending (it is resumed by the user, after quitting by itself).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Halt {
    User,
    TargetFull,
    /// graineo was quit during the import: goes on by itself at the next start
    Quit,
    /// the process ended during the import (crash, power cut): offered, never resumed by itself
    Crash,
    /// crashed twice without progress: offered; the photo it hung at is skipped when resumed
    CrashLoop,
    /// the library could not be written (locked for too long)
    Library,
}

impl Halt {
    fn key(&self) -> &'static str {
        match self {
            Halt::User => "user",
            Halt::TargetFull => "target_full",
            Halt::Quit => "quit",
            Halt::Crash => "crash",
            Halt::CrashLoop => "crash_loop",
            Halt::Library => "library",
        }
    }
    fn from_key(k: &str) -> Halt {
        match k {
            "target_full" => Halt::TargetFull,
            "quit" => Halt::Quit,
            "library" => Halt::Library,
            _ => Halt::User,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Queued,
    Running,
    Waiting(Wait),
    Halted(Halt),
    Finished,
}

/// One order as the interface shows it.
#[derive(Clone, Debug)]
pub struct OrderView {
    pub id: String,
    pub mode: Mode,
    pub status: Status,
    /// name of the source (card or folder name, never a path)
    pub source_name: String,
    /// name of the target folder
    pub target_name: String,
    /// photos to copy (RAW+JPEG = one; without those in the library already); "Hinzufügen": the photos chosen
    pub photos: usize,
    /// photos copied (and verified)
    pub copied: usize,
    /// photos entered in the library
    pub registered: usize,
    pub errors: usize,
    pub bytes: u64,
    pub bytes_total: u64,
    /// since when it works in this process, and the bytes it had then (speed and time still to go)
    pub since: Option<(Instant, u64)>,
    /// name of the file being copied (the progress view shows it)
    pub current: String,
}

/// What the interface reads every frame.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub orders: Vec<OrderView>,
}

impl Snapshot {
    /// The order working or waiting now, else the first halted one.
    pub fn current(&self) -> Option<&OrderView> {
        self.orders.iter().find(|o| matches!(o.status, Status::Running | Status::Waiting(_))).or_else(|| self.orders.iter().find(|o| matches!(o.status, Status::Halted(_))))
    }
    /// Orders waiting for their turn.
    pub fn queued(&self) -> impl Iterator<Item = &OrderView> {
        self.orders.iter().filter(|o| o.status == Status::Queued)
    }
}

/// What happened, for the app (taken with [`Service::take_events`]).
#[derive(Clone, Debug)]
pub enum Event {
    /// a batch is in the library: (copy, original, image) – previews, reloading
    Registered { id: String, files: Vec<(PathBuf, PathBuf, i64)> },
    /// the order is over (finished or cancelled)
    Finished { id: String, outcome: Box<ci::Outcome>, extra: Value, source: Option<PathBuf>, source_name: String },
    /// the order stopped (target full, library locked …)
    Halted { id: String, why: Halt },
}

/// An import as the window hands it in.
#[derive(Clone, Debug)]
pub struct Order {
    pub options: Options,
    /// the chosen photos; those marked `duplicate` are not copied, they only get the details
    pub candidates: Vec<Candidate>,
    /// data of the app carried along (develop preset …), given back with [`Event::Finished`]
    pub extra: Value,
}

// ───────────────────────────────────────────── configuration

/// Test aids (the app sets them from `GRAINEO_IMPORT_*` only with `GRAINEO_DATA_DIR`).
#[derive(Clone, Debug, Default)]
pub struct Hooks {
    /// pause per photo (time for clicks and screenshots); "Hinzufügen": once before adding
    pub slow_ms: u64,
    /// from this photo on the target behaves as if full
    pub full_after: Option<usize>,
    /// end the process (`abort`, no panic) at phase `copying` / `copied` / `registered` / `disposed` of photo n
    pub crash: Option<(String, usize)>,
    /// after photo n the source counts as gone for s seconds; `true`: it comes back as another card first
    pub source_gone: Option<(usize, f64, bool)>,
    /// unit tests: the journal of each run stops before this line, the worker stops right there (a crash)
    pub die_before_line: Option<usize>,
}

/// Disposes of originals: (files, source root) → Trash of the system, of the card, or the network drive's folder.
pub type Dispose = Arc<dyn Fn(&[PathBuf], Option<&Path>) -> Result<(), String> + Send + Sync>;

pub struct Config {
    /// where the journals are (`<data>/import-journal`)
    pub dir: PathBuf,
    pub open_db: Arc<dyn Fn() -> Result<Db, String> + Send + Sync>,
    pub dispose: Dispose,
    /// called after every change of the snapshot or a new event (repaint)
    pub wake: Arc<dyn Fn() + Send + Sync>,
    pub hooks: Hooks,
    /// free space kept on the target (`None`: 1 GB, 5 GB on the startup disk)
    pub reserve: Option<u64>,
    /// photos per batch entered at once, and the longest time between two batches
    pub batch: usize,
    pub batch_time: Duration,
    /// keep the computer awake while copying (off in unit tests)
    pub keep_awake: bool,
}

impl Config {
    pub fn new(dir: PathBuf, open_db: Arc<dyn Fn() -> Result<Db, String> + Send + Sync>, dispose: Dispose, wake: Arc<dyn Fn() + Send + Sync>) -> Config {
        Config { dir, open_db, dispose, wake, hooks: Hooks::default(), reserve: None, batch: 200, batch_time: Duration::from_secs(10), keep_awake: true }
    }
}

// ───────────────────────────────────────────── process-wide questions

/// Folders of the running orders' targets and second copies, per order (the sync takes in no new file below them,
/// see [`holds`]).
static HELD: Mutex<Vec<(String, Vec<String>)>> = Mutex::new(Vec::new());
/// Services with an order running or waiting for its turn (one in the app; tests run several).
static ACTIVE: Mutex<Vec<(usize, crate::upkeep::Job)>> = Mutex::new(Vec::new());

/// Is an import running or queued? (Series, faces and quitting wait or ask meanwhile.)
pub fn active() -> bool {
    !ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

/// Drives the running imports copy to ([`crate::relink::volume_root`]; `None` = the startup volume). Upkeep work that
/// reads photos keeps off them meanwhile (`crate::upkeep`).
pub fn target_volumes() -> Vec<Option<std::path::PathBuf>> {
    let g = HELD.lock().unwrap_or_else(|e| e.into_inner());
    let mut v: Vec<Option<std::path::PathBuf>> = g.iter().flat_map(|(_, f)| f).map(|h| crate::relink::volume_root(std::path::Path::new(h))).collect();
    v.dedup();
    v
}

/// Does the running import write into this folder (absolute path)? The sync takes in no new file there meanwhile:
/// the import enters its copies itself, with its run and details.
pub fn holds(folder: &str) -> bool {
    let g = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_empty() {
        return false;
    }
    let k = crate::path_key(&format!("{}/", crate::slash_path(folder.trim_end_matches(['/', '\\']))));
    g.iter().flat_map(|(_, v)| v).any(|h| k.starts_with(h.as_str()))
}

/// Does a running import write anywhere inside this folder (absolute path, e.g. a root folder)? A sync of it waits
/// until the import is done: every copy is a change on disk, and the import enters its copies itself.
pub fn writes_into(folder: &str) -> bool {
    let g = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_empty() {
        return false;
    }
    let k = crate::path_key(&format!("{}/", crate::slash_path(folder.trim_end_matches(['/', '\\']))));
    g.iter().flat_map(|(_, v)| v).any(|h| h.starts_with(k.as_str()) || k.starts_with(h.as_str()))
}

/// Hold the folders of order `id` (empty: let go).
fn hold(id: &str, paths: &[&Path]) {
    let mut g = HELD.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|(i, _)| i != id);
    if !paths.is_empty() {
        g.push((id.to_string(), paths.iter().map(|p| crate::path_key(&format!("{}/", crate::slash_path(p.to_string_lossy().trim_end_matches(['/', '\\']))))).collect()));
    }
}

/// Folders (target, second copy) of orders that stopped and may go on: (order, folders).
static AWAITED: Mutex<Vec<(String, Vec<String>)>> = Mutex::new(Vec::new());

/// Do copies of an order that stopped (halted, or interrupted by a crash and offered again) lie in this folder
/// (absolute path)? Going on checks them against the checksums of the journal: until the order has ended, nothing
/// else changes them (the writer of metadata into JPEG files waits).
pub fn awaits_resume(folder: &str) -> bool {
    let g = AWAITED.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_empty() {
        return false;
    }
    let k = crate::path_key(&format!("{}/", crate::slash_path(folder.trim_end_matches(['/', '\\']))));
    g.iter().flat_map(|(_, v)| v).any(|h| k.starts_with(h.as_str()))
}

/// Remember the folders of the stopped order `id` (empty: forget).
pub(crate) fn await_resume(id: &str, folders: &[&Path]) {
    let mut g = AWAITED.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|(i, _)| i != id);
    if !folders.is_empty() {
        g.push((id.to_string(), folders.iter().map(|p| crate::path_key(&format!("{}/", crate::slash_path(p.to_string_lossy().trim_end_matches(['/', '\\']))))).collect()));
    }
}

/// The folders an order copies into (none for one that only adds in place).
fn copy_folders(d: &OrderData) -> Vec<&Path> {
    if d.options.mode == Mode::InPlace {
        return Vec::new();
    }
    d.options.target.as_deref().into_iter().chain(d.options.backup.as_deref()).collect()
}

// ───────────────────────────────────────────── the order as planned

/// A planned file, relative to the source root.
#[derive(Clone, Debug)]
struct PlanFile {
    rel: String,
    size: u64,
    mtime: Option<i64>,
    format: String,
    tag: String,
    partial: Option<String>,
    body: Option<crate::camera_names::Body>,
    /// capture time (file names, [`crate::import_naming`])
    capture: Option<String>,
}

/// A drive the order needs (source root, target, second copy) as it was when queued.
#[derive(Clone, Debug)]
struct PlaceId {
    path: PathBuf,
    id: Option<String>,
}

/// An order as written in its `order` line.
#[derive(Clone, Debug)]
struct OrderData {
    options: Options,
    extra: Value,
    source: PlaceId,
    /// the source root relative to the mount point of its drive (to find it under another mount name)
    mount_rel: Option<PathBuf>,
    source_name: String,
    camera: Option<String>,
    network: bool,
    target: PlaceId,
    backup: Option<PlaceId>,
    plan: Vec<PlanFile>,
    groups: Vec<Vec<usize>>,
    /// photos in the library already when queued (path, size, partial checksum): they get the details
    known: Vec<(PathBuf, u64, Option<String>)>,
}

/// The deepest folder holding all of `dirs`.
fn common_folder<'a>(dirs: impl Iterator<Item = &'a Path>) -> Option<PathBuf> {
    let mut c: Option<PathBuf> = None;
    for d in dirs {
        c = Some(match c {
            None => d.to_path_buf(),
            Some(c) => c.ancestors().find(|a| d.starts_with(a)).map(Path::to_path_buf).unwrap_or_default(),
        });
    }
    c
}

fn place_id(p: &Path) -> PlaceId {
    let base = base_of(p);
    PlaceId { id: crate::platform::volume::identify(&base).and_then(|v| v.id), path: base }
}

/// The folder that tells whether a target's drive is there: the target itself if it exists, otherwise its nearest
/// existing ancestor – but never `/Volumes` itself.
fn base_of(p: &Path) -> PathBuf {
    let mut a = p;
    loop {
        if a.is_dir() {
            return a.to_path_buf();
        }
        match a.parent() {
            Some(parent) if parent == Path::new("/Volumes") => return a.to_path_buf(),
            Some(parent) => a = parent,
            None => return p.to_path_buf(),
        }
    }
}

impl OrderData {
    fn from_order(o: &Order) -> Result<OrderData, String> {
        let opt = o.options.clone();
        let in_place = opt.mode == Mode::InPlace;
        let root = opt.source.clone().or_else(|| common_folder(o.candidates.iter().filter_map(|k| k.path.parent()))).unwrap_or_default();
        // "Hinzufügen" writes nothing: its "target" is the source itself
        let target = if in_place { root.clone() } else { opt.target.clone().ok_or("kein Zielordner gewählt")? };
        let camera = crate::import_source::parts(&root).map(|(id, _)| id).filter(|_| crate::import_source::is_camera(&root));
        let vol = if camera.is_some() { None } else { crate::platform::volume::identify(&root) };
        let mount_rel = vol.as_ref().and_then(|v| crate::platform::volume::relative(v, &root));
        let source_name = match (&camera, &vol) {
            (Some(id), _) => crate::import_source::active(id).map(|s| s.name()).unwrap_or_else(|| id.clone()),
            (None, Some(v)) if root == v.mount || crate::card_watch::is_on_card(&root) => v.name.clone(),
            _ => root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        };
        let network = camera.is_none() && !crate::platform::local(&root);
        let plan_file = |k: &Candidate| {
            let rel = k.path.strip_prefix(&root).map(|r| crate::slash_path(&r.to_string_lossy())).unwrap_or_else(|_| k.path.to_string_lossy().into_owned());
            PlanFile { rel, size: k.size, mtime: k.mtime, format: k.format.clone(), tag: k.tag.clone(), partial: k.partial.clone(), body: k.body.clone(), capture: k.capture.clone() }
        };
        let mut plan = Vec::new();
        let mut groups = Vec::new();
        let mut known = Vec::new();
        if in_place {
            // every photo of the source: the folders and photos chosen in the options are taken, the others tell which
            // folders were left out; nothing is copied, so there are no groups
            plan = o.candidates.iter().map(plan_file).collect();
        } else {
            let list: Vec<Candidate> = o.candidates.iter().filter(|k| !k.duplicate).cloned().collect();
            for g in &ci::photos(&list) {
                let mut idx = Vec::new();
                for k in g {
                    idx.push(plan.len());
                    plan.push(plan_file(k));
                }
                groups.push(idx);
            }
            known = o.candidates.iter().filter(|k| k.duplicate).map(|k| (k.path.clone(), k.size, k.partial.clone())).collect();
        }
        Ok(OrderData {
            source: PlaceId { path: root, id: vol.and_then(|v| v.id) },
            mount_rel,
            source_name,
            camera,
            network,
            target: place_id(&target),
            backup: opt.backup.as_deref().map(place_id),
            options: opt,
            extra: o.extra.clone(),
            plan,
            groups,
            known,
        })
    }

    fn to_json(&self) -> Value {
        let place = |p: &PlaceId| json!({"path": p.path.to_string_lossy(), "id": p.id});
        json!({
            "options": self.options.to_json(),
            "extra": self.extra,
            "source": {"root": self.source.path.to_string_lossy(), "id": self.source.id, "mount_rel": self.mount_rel.as_ref().map(|p| p.to_string_lossy().into_owned()),
                       "name": self.source_name, "camera": self.camera, "network": self.network},
            "target": place(&self.target),
            "backup": self.backup.as_ref().map(place),
            "plan": self.plan.iter().map(|f| json!([f.rel, f.size, f.mtime, f.format, f.tag, f.partial, f.body.as_ref().map(crate::camera_names::Body::to_json), f.capture])).collect::<Vec<_>>(),
            "groups": self.groups,
            "known": self.known.iter().map(|(p, s, h)| json!([p.to_string_lossy(), s, h])).collect::<Vec<_>>(),
        })
    }

    fn from_json(v: &Value) -> Option<OrderData> {
        let place = |p: &Value| -> Option<PlaceId> { Some(PlaceId { path: PathBuf::from(p["path"].as_str()?), id: p["id"].as_str().map(str::to_string) }) };
        let s = &v["source"];
        let plan = v["plan"]
            .as_array()?
            .iter()
            .filter_map(|e| Some(PlanFile { rel: e[0].as_str()?.to_string(), size: e[1].as_u64()?, mtime: e[2].as_i64(), format: e[3].as_str()?.to_string(), tag: e[4].as_str().unwrap_or("").to_string(), partial: e[5].as_str().map(str::to_string), body: crate::camera_names::Body::from_json(&e[6]), capture: e[7].as_str().map(str::to_string) }))
            .collect();
        let groups = v["groups"].as_array()?.iter().map(|g| g.as_array().map(|a| a.iter().filter_map(|i| i.as_u64().map(|x| x as usize)).collect()).unwrap_or_default()).collect();
        Some(OrderData {
            options: Options::from_json(&v["options"]),
            extra: v["extra"].clone(),
            source: PlaceId { path: PathBuf::from(s["root"].as_str()?), id: s["id"].as_str().map(str::to_string) },
            mount_rel: s["mount_rel"].as_str().map(PathBuf::from),
            source_name: s["name"].as_str().unwrap_or("").to_string(),
            camera: s["camera"].as_str().map(str::to_string),
            network: s["network"].as_bool().unwrap_or(false),
            target: place(&v["target"])?,
            backup: place(&v["backup"]),
            plan,
            groups,
            known: v["known"].as_array().map(|a| a.iter().filter_map(|e| Some((PathBuf::from(e[0].as_str()?), e[1].as_u64()?, e[2].as_str().map(str::to_string)))).collect()).unwrap_or_default(),
        })
    }

    /// "Hinzufügen": every photo of the source as planned (the options choose among them).
    fn in_place_candidates(&self) -> Vec<Candidate> {
        self.plan
            .iter()
            .map(|p| {
                let path = if Path::new(&p.rel).is_absolute() { PathBuf::from(&p.rel) } else { self.source.path.join(&p.rel) };
                Candidate { path, size: p.size, format: p.format.clone(), tag: p.tag.clone(), mtime: p.mtime, partial: p.partial.clone(), body: p.body.clone(), capture: p.capture.clone(), ..Default::default() }
            })
            .collect()
    }

    /// Photos the order brings: to copy, or ("Hinzufügen") chosen.
    fn photos(&self) -> usize {
        if self.options.mode == Mode::InPlace {
            ci::chosen_candidates(&self.in_place_candidates(), &self.options).len()
        } else {
            self.groups.len()
        }
    }

    fn target_name(&self) -> String {
        self.options.target.as_deref().and_then(|t| t.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    fn group_bytes(&self, g: usize) -> u64 {
        self.groups[g].iter().map(|&i| self.plan[i].size).sum()
    }
}

// ───────────────────────────────────────────── the service

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cmd {
    Pause,
    Cancel,
    Quit,
}

struct Slot {
    data: Arc<OrderData>,
    path: PathBuf,
    view: OrderView,
    cmd: Option<Cmd>,
    /// the journal of the run working now (the worker writes it; quitting writes its `pause` line through it)
    writer: Option<Arc<Writer>>,
    /// orders of this service that entered photos when this one was queued (re-classify at its start only if more)
    generation: u64,
    /// halted after crashes in a row: skip the photo it hung at when resumed
    skip_first: bool,
}

#[derive(Default)]
struct Shared {
    slots: Vec<Slot>,
    events: Vec<Event>,
    generation: u64,
    quitting: bool,
    /// the worker ends (tests: one service per simulated process)
    stopped: bool,
}

struct Inner {
    cfg: Config,
    shared: Mutex<Shared>,
    cv: Condvar,
}

/// Handle of the import service (one per app; cheap to clone).
#[derive(Clone)]
pub struct Service {
    inner: Arc<Inner>,
}

impl Service {
    /// Start the service: read the open orders of the journal folder (the queue), go on with an order after quitting,
    /// offer one after a crash, and start the worker.
    pub fn start(cfg: Config) -> Service {
        let mut shared = Shared::default();
        for f in journal::open_orders(&cfg.dir) {
            let Some(data) = OrderData::from_json(&f.order) else { continue };
            let status = match &f.stop {
                Stop::Fresh => Status::Queued,
                Stop::Paused(why) if why == "quit" => Status::Queued,
                Stop::Paused(why) => Status::Halted(Halt::from_key(why)),
                Stop::Crash if f.crash_streak >= 2 => Status::Halted(Halt::CrashLoop),
                Stop::Crash => Status::Halted(Halt::Crash),
            };
            let skip_first = matches!(status, Status::Halted(Halt::CrashLoop));
            let view = view_of(&f.id, &data, status, &f.groups);
            // what the order copied before it stopped is checked when it goes on
            await_resume(&f.id, &copy_folders(&data));
            shared.slots.push(Slot { data: Arc::new(data), path: f.path.clone(), view, cmd: None, writer: None, generation: u64::MAX, skip_first });
        }
        let inner = Arc::new(Inner { cfg, shared: Mutex::new(shared), cv: Condvar::new() });
        let w = inner.clone();
        std::thread::Builder::new()
            .name("import".into())
            .spawn(move || {
                let _job = crate::conn::as_job();
                pools::platform::set_priority(pools::platform::Priority::Utility);
                worker(&w);
            })
            .expect("import thread");
        let s = Service { inner };
        s.publish();
        s
    }

    /// Queue an order: its journal is written (and synced) first, then it waits for its turn. Returns its id.
    pub fn enqueue(&self, order: Order) -> Result<String, String> {
        let data = OrderData::from_order(&order)?;
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = format!("{}-{}-{}", crate::now(), std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
        let w = Writer::create(&self.inner.cfg.dir, &id, data.to_json())?;
        let view = view_of(&id, &data, Status::Queued, &vec![GroupState::Planned; data.groups.len()]);
        {
            let mut g = self.lock();
            let generation = g.generation;
            g.slots.push(Slot { data: Arc::new(data), path: w.path().to_path_buf(), view, cmd: None, writer: None, generation, skip_first: false });
        }
        self.publish();
        self.inner.cv.notify_all();
        Ok(id)
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot { orders: self.lock().slots.iter().map(|s| s.view.clone()).collect() }
    }

    pub fn take_events(&self) -> Vec<Event> {
        std::mem::take(&mut self.lock().events)
    }

    /// Stop after the photo being copied (nothing is lost; the queue waits).
    pub fn pause(&self, id: &str) {
        self.command(id, Cmd::Pause);
    }

    /// Cancel: what is copied stays in the library, the rest is not imported. Asked for by the interface first.
    pub fn cancel(&self, id: &str) {
        let halted = {
            let mut g = self.lock();
            let Some(s) = g.slots.iter_mut().find(|s| s.view.id == id) else { return };
            match s.view.status {
                Status::Running | Status::Waiting(_) => {
                    s.cmd = Some(Cmd::Cancel);
                    false
                }
                Status::Queued => {
                    s.cmd = Some(Cmd::Cancel);
                    false
                }
                Status::Halted(_) => true,
                Status::Finished => return,
            }
        };
        if halted {
            // a halted order ends at once: what it copied is entered (the worker does it, it owns the library writes)
            let mut g = self.lock();
            if let Some(s) = g.slots.iter_mut().find(|s| s.view.id == id) {
                s.cmd = Some(Cmd::Cancel);
                s.view.status = Status::Queued;
            }
        }
        self.inner.cv.notify_all();
        self.publish();
    }

    /// Go on with a halted order (also one offered after a crash).
    pub fn resume(&self, id: &str) {
        {
            let mut g = self.lock();
            if let Some(s) = g.slots.iter_mut().find(|s| s.view.id == id && matches!(s.view.status, Status::Halted(_))) {
                s.view.status = Status::Queued;
                s.cmd = None;
            }
        }
        self.inner.cv.notify_all();
        self.publish();
    }

    /// Take a waiting order out of the queue (nothing was copied for it).
    pub fn remove(&self, id: &str) {
        let path = {
            let mut g = self.lock();
            let Some(i) = g.slots.iter().position(|s| s.view.id == id && s.view.status == Status::Queued && s.view.copied == 0) else { return };
            g.slots.remove(i).path
        };
        await_resume(id, &[]);
        Writer::append(&path).end("dismissed");
        self.publish();
    }

    /// Do not go on with a halted order: what it copied and entered stays in the library.
    pub fn dismiss(&self, id: &str) {
        let path = {
            let mut g = self.lock();
            let Some(i) = g.slots.iter().position(|s| s.view.id == id && matches!(s.view.status, Status::Halted(_))) else { return };
            g.slots.remove(i).path
        };
        await_resume(id, &[]);
        Writer::append(&path).end("dismissed");
        self.publish();
    }

    /// Forget a finished order shown in the list.
    pub fn forget(&self, id: &str) {
        self.lock().slots.retain(|s| !(s.view.id == id && s.view.status == Status::Finished));
        self.publish();
    }

    /// graineo quits: the running order notes `pause quit` now (it goes on at the next start) and stops; nothing waits
    /// for the file being copied.
    pub fn quit(&self) {
        let mut g = self.lock();
        g.quitting = true;
        for s in g.slots.iter_mut().filter(|s| matches!(s.view.status, Status::Running | Status::Waiting(_))) {
            s.cmd = Some(Cmd::Quit);
            if let Some(w) = &s.writer {
                w.pause("quit");
            }
        }
        drop(g);
        self.inner.cv.notify_all();
    }

    /// End the worker once its order is done or halted (tests; the app ends with the process).
    pub fn stop(&self) {
        self.lock().stopped = true;
        self.inner.cv.notify_all();
    }

    fn command(&self, id: &str, c: Cmd) {
        let mut g = self.lock();
        if let Some(s) = g.slots.iter_mut().find(|s| s.view.id == id) {
            if matches!(s.view.status, Status::Running | Status::Waiting(_) | Status::Queued) {
                s.cmd = Some(c);
            }
        }
        drop(g);
        self.inner.cv.notify_all();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.inner.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn publish(&self) {
        publish(&self.inner);
    }
}

fn publish(inner: &Inner) {
    let active = inner.shared.lock().unwrap_or_else(|e| e.into_inner()).slots.iter().any(|s| matches!(s.view.status, Status::Queued | Status::Running | Status::Waiting(_)));
    let me = inner as *const Inner as usize;
    let mut a = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if !active {
        a.retain(|x| x.0 != me);
    } else if !a.iter().any(|x| x.0 == me) {
        a.push((me, crate::upkeep::job(crate::upkeep::JobKind::Import)));
    }
    drop(a);
    (inner.cfg.wake)();
}

fn view_of(id: &str, d: &OrderData, status: Status, groups: &[GroupState]) -> OrderView {
    let skipped = groups.iter().filter(|g| **g == GroupState::Skipped).count();
    let copied = groups.iter().filter(|g| !g.copies().is_empty()).count();
    let registered = groups.iter().filter(|g| matches!(g, GroupState::Registered(_) | GroupState::Disposed(_))).count();
    let errors = groups.iter().filter(|g| matches!(g, GroupState::Failed(_))).count();
    let factor = if d.backup.is_some() { 2 } else { 1 };
    let bytes = groups.iter().enumerate().filter(|(_, g)| !g.copies().is_empty()).map(|(i, _)| d.group_bytes(i)).sum::<u64>() * factor;
    let bytes_total = (0..d.groups.len()).filter(|i| groups.get(*i) != Some(&GroupState::Skipped)).map(|i| d.group_bytes(i)).sum::<u64>() * factor;
    OrderView {
        id: id.to_string(),
        mode: d.options.mode,
        status,
        source_name: d.source_name.clone(),
        target_name: d.target_name(),
        photos: d.photos() - skipped,
        copied,
        registered,
        errors,
        bytes,
        bytes_total,
        since: None,
        current: String::new(),
    }
}

// ───────────────────────────────────────────── the worker

fn worker(inner: &Arc<Inner>) {
    loop {
        // the first order in the queue; a halted order holds the queue (the next one often has the same target)
        let next = {
            let mut g = inner.shared.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if g.stopped {
                    return;
                }
                let mut pick = None;
                for (i, s) in g.slots.iter().enumerate() {
                    match s.view.status {
                        Status::Finished => continue,
                        Status::Queued => {
                            pick = Some(i);
                            break;
                        }
                        _ => break,
                    }
                }
                if let (Some(i), false) = (pick, g.quitting) {
                    let s = &mut g.slots[i];
                    s.view.status = Status::Running;
                    break (s.view.id.clone(), s.data.clone(), s.path.clone(), s.generation, s.skip_first);
                }
                g = match inner.cv.wait_timeout(g, Duration::from_secs(1)) {
                    Ok((g, _)) => g,
                    Err(e) => e.into_inner().0,
                };
            }
        };
        publish(inner);
        let (id, data, path, generation, skip_first) = next;
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_order(inner, &id, &data, &path, generation, skip_first)));
        hold(&id, &[]);
        let end = r.unwrap_or_else(|p| {
            let why = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
            eprintln!("import: order {id} panicked: {why}");
            End::Halted(Halt::Crash)
        });
        let mut g = inner.shared.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = g.slots.iter_mut().find(|s| s.view.id == id) {
            s.writer = None;
            s.cmd = None;
            s.skip_first = false;
            s.view.since = None;
            await_resume(&id, &if matches!(end, End::Finished) { Vec::new() } else { copy_folders(&s.data) });
            s.view.status = match end {
                End::Finished => Status::Finished,
                End::Halted(h) => Status::Halted(h),
                End::Died => Status::Halted(Halt::Crash),
            };
        } else {
            await_resume(&id, &[]);
        }
        drop(g);
        publish(inner);
    }
}

/// How a run of an order ended.
#[derive(Debug)]
enum End {
    Finished,
    Halted(Halt),
    /// test aid: the journal stopped (as if the process had ended)
    Died,
}

/// One run of an order (its first or a resumed one).
struct Run<'a> {
    inner: &'a Arc<Inner>,
    id: String,
    d: &'a OrderData,
    j: Arc<Writer>,
    db: Db,
    run: i64,
    states: Vec<GroupState>,
    incomplete: HashSet<usize>,
    /// groups copied and waiting to be entered; `true`: entered again after a crash (details like "already there")
    pending: Vec<(usize, bool)>,
    /// "move": groups entered whose originals are still there; `true`: check again before disposing (resuming)
    to_dispose: Vec<(usize, bool)>,
    collection: Option<i64>,
    root: PathBuf,
    root_dev: Option<u64>,
    target_dev: Option<u64>,
    backup_dev: Option<u64>,
    last_batch: Instant,
    keyword_images: usize,
    collection_added: usize,
    notes: Vec<String>,
    errors: Vec<String>,
    awake: Option<crate::platform::KeepAwake>,
    waiting_since: Option<Instant>,
    gone_since: Option<Instant>,
}

fn run_order(inner: &Arc<Inner>, id: &str, d: &OrderData, path: &Path, generation: u64, skip_first: bool) -> End {
    let cfg = &inner.cfg;
    let Some(f) = journal::fold(path) else { return End::Halted(Halt::Crash) };
    let j = Arc::new(Writer::append(path).die_before(cfg.hooks.die_before_line));
    {
        let mut g = inner.shared.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = g.slots.iter_mut().find(|s| s.view.id == id) {
            s.writer = Some(j.clone());
            s.view = view_of(id, d, Status::Running, &f.groups);
            s.view.since = Some((Instant::now(), s.view.bytes));
        }
    }
    publish(inner);
    // cancelled while queued or halted: enter what is there, then end
    let copied_so_far = f.count(|g| !g.copies().is_empty());
    j.resume(copied_so_far);
    if j.dead() {
        return End::Died;
    }
    let db = match (cfg.open_db)() {
        Ok(db) => db,
        Err(e) => {
            eprintln!("import: library not opened: {e}");
            j.pause("library");
            return End::Halted(Halt::Library);
        }
    };
    let run = match f.run {
        Some(r) => r,
        // "Hinzufügen" claims its run at the end, for exactly the photos new in the library
        None if d.options.mode == Mode::InPlace => 0,
        None => {
            let source = d.options.source.as_deref().or(d.options.target.as_deref()).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            match crate::not_in_catalog::with_retry(|| db.new_run("import", &source).map_err(|e| e.to_string())) {
                Ok(r) => {
                    j.run(r);
                    r
                }
                Err(e) => {
                    eprintln!("import: run not created: {e}");
                    j.pause("library");
                    return End::Halted(Halt::Library);
                }
            }
        }
    };
    if j.dead() {
        return End::Died;
    }
    let mut r = Run {
        inner,
        id: id.to_string(),
        d,
        j,
        db,
        run,
        states: f.groups.clone(),
        incomplete: f.incomplete.clone(),
        pending: Vec::new(),
        to_dispose: Vec::new(),
        collection: f.collection,
        root: d.source.path.clone(),
        root_dev: None,
        target_dev: None,
        backup_dev: None,
        last_batch: Instant::now(),
        keyword_images: 0,
        collection_added: 0,
        notes: Vec::new(),
        errors: Vec::new(),
        awake: None,
        waiting_since: None,
        gone_since: None,
    };
    if d.options.mode == Mode::InPlace {
        return r.go_in_place(f.stop == Stop::Fresh);
    }
    r.go(f.stop == Stop::Fresh, generation, skip_first)
}

impl Run<'_> {
    fn hooks(&self) -> &Hooks {
        &self.inner.cfg.hooks
    }

    fn cmd(&self) -> Option<Cmd> {
        self.inner.shared.lock().unwrap_or_else(|e| e.into_inner()).slots.iter().find(|s| s.view.id == self.id).and_then(|s| s.cmd)
    }

    fn update(&self, f: impl FnOnce(&mut OrderView)) {
        {
            let mut g = self.inner.shared.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(s) = g.slots.iter_mut().find(|s| s.view.id == self.id) {
                f(&mut s.view);
            }
        }
        (self.inner.cfg.wake)();
    }

    fn event(&self, e: Event) {
        self.inner.shared.lock().unwrap_or_else(|e| e.into_inner()).events.push(e);
        (self.inner.cfg.wake)();
    }

    fn refresh_counts(&self) {
        let v = view_of(&self.id, self.d, Status::Running, &self.states);
        self.update(|o| {
            o.photos = v.photos;
            o.copied = v.copied;
            o.registered = v.registered;
            o.errors = v.errors;
            o.bytes = v.bytes;
            o.bytes_total = v.bytes_total;
        });
    }

    fn crash_hook(&self, phase: &str, g: usize) {
        if let Some((p, n)) = &self.hooks().crash {
            if p == phase && g >= *n {
                eprintln!("import: test crash at {phase} of photo {g}");
                std::process::abort();
            }
        }
    }

    /// The file of plan entry `i` where it is now.
    fn file(&self, i: usize) -> PathBuf {
        let rel = &self.d.plan[i].rel;
        if Path::new(rel).is_absolute() || rel.contains("://") {
            PathBuf::from(rel)
        } else {
            self.root.join(rel)
        }
    }

    fn candidate(&self, i: usize) -> Candidate {
        let p = &self.d.plan[i];
        Candidate { path: self.file(i), size: p.size, format: p.format.clone(), tag: p.tag.clone(), mtime: p.mtime, partial: p.partial.clone(), body: p.body.clone(), capture: p.capture.clone(), ..Default::default() }
    }

    fn go(&mut self, fresh: bool, generation: u64, skip_first: bool) -> End {
        let d = self.d;
        let target = d.options.target.clone().unwrap_or_default();
        let held: Vec<&Path> = std::iter::once(target.as_path()).chain(d.options.backup.as_deref()).collect();
        hold(&self.id, &held);
        // resuming: partial copies of an ended process go at once
        if !fresh {
            let at = steps::Placement { target: &target, by_date: d.options.by_date, pattern: &d.options.folder_pattern, backup: d.options.backup.as_deref(), camera: None, cameras: &d.options.cameras, naming: None };
            let dirs: HashSet<PathBuf> = (0..d.plan.len()).map(|i| at.dir(&target, &self.candidate(i))).collect();
            for dir in dirs {
                ci::tidy_side_files_now(&dir);
            }
        }
        // copied, not entered → enter (the copy must still be there, else copy again); entered, original still there
        // ("move") → dispose of it after checking again
        for g in 0..self.states.len() {
            match &self.states[g] {
                GroupState::Copied(c) => {
                    if c.iter().all(|r| std::fs::metadata(&r.dst).is_ok_and(|m| m.len() == self.d.plan[r.index].size)) {
                        self.pending.push((g, true));
                    } else {
                        self.states[g] = GroupState::Planned;
                    }
                }
                GroupState::Registered(_) if d.options.mode == Mode::MoveFiles && !self.incomplete.contains(&g) => self.to_dispose.push((g, true)),
                _ => {}
            }
        }
        // a photo that crashed the app twice: skipped as a single error
        if skip_first {
            if let Some(g) = self.states.iter().position(|s| *s == GroupState::Planned) {
                self.j.error(g, "import of this photo interrupted twice, skipped", "crash");
                self.states[g] = GroupState::Failed("übersprungen".into());
            }
        }
        // the order starts: photos another order brought meanwhile are not copied again
        let reclassify = fresh && self.inner.shared.lock().unwrap_or_else(|e| e.into_inner()).generation != generation;
        if reclassify {
            self.reclassify();
        }
        self.ensure_collection(fresh);
        if self.j.dead() {
            return End::Died;
        }
        self.refresh_counts();
        if self.cmd() != Some(Cmd::Cancel) {
            if let Err(end) = self.copy_all() {
                return end;
            }
        }
        // end (finished or cancelled)
        if let Err(end) = self.flush(true) {
            return end;
        }
        let cancelled = self.cmd() == Some(Cmd::Cancel);
        self.finish(cancelled)
    }

    /// "Hinzufügen": wait for the source, enter the chosen folders and photos where they are
    /// ([`steps::add_in_place`]), the details, the end. Nothing is copied or removed, so there is nothing to resume
    /// step by step: a run that did not end is simply done again (idempotent).
    fn go_in_place(&mut self, fresh: bool) -> End {
        let d = self.d;
        self.ensure_collection(fresh);
        if self.j.dead() {
            return End::Died;
        }
        // the source folder must be there (a folder on a drive or the NAS); never remapped – the options name its paths
        loop {
            match self.cmd() {
                Some(Cmd::Cancel) => return self.finish_in_place(None, true),
                Some(_) => return self.check_command().err().unwrap_or(End::Halted(Halt::User)),
                None => {}
            }
            if d.options.source.as_deref().is_none_or(Path::is_dir) {
                break;
            }
            if let Err(end) = self.wait(Wait::Source { camera: false, network: d.network }) {
                return end;
            }
        }
        self.awake_on();
        // test aid: time for screenshots of the running order (interrupted by a command)
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(self.hooks().slow_ms) && self.cmd().is_none() {
            std::thread::sleep(Duration::from_millis(20));
        }
        if self.cmd().is_some() {
            return self.go_in_place(fresh);
        }
        let all = d.in_place_candidates();
        let done = steps::add_in_place(&self.db, &all, &d.options);
        self.finish_in_place(Some(done), false)
    }

    /// The end of "Hinzufügen": details for the photos taken, journal `end`, result for the app.
    fn finish_in_place(&mut self, done: Option<Result<steps::InPlaceDone, String>>, cancelled: bool) -> End {
        let d = self.d;
        let mut e = ci::Outcome::default();
        e.copy_file.cancelled = cancelled;
        match done {
            Some(Ok(x)) => {
                let images: Vec<(i64, bool)> = x.found.iter().map(|f| (f.2, f.3)).collect();
                self.details(&images);
                e.added = x.added;
                for (p, f, i, _) in &x.found {
                    e.files.push((p.clone(), *f));
                    e.images.push(*i);
                }
                e.run = x.run;
                e.twins = x.twins;
                self.notes.extend(x.notes);
            }
            Some(Err(x)) => e.catalog_error = Some(x),
            None => {}
        }
        self.awake = None;
        self.j.end(if cancelled { "cancelled" } else { "finished" });
        if self.j.dead() {
            return End::Died;
        }
        e.notes = self.notes.clone();
        e.keyword_images = self.keyword_images;
        if let Some(id) = self.collection {
            let name = self.db.collections().ok().and_then(|c| c.into_iter().find(|c| c.id == id)).map(|c| c.name).unwrap_or_default();
            e.collection = Some((name, self.collection_added));
        }
        self.event(Event::Finished { id: self.id.clone(), outcome: Box::new(e), extra: d.extra.clone(), source: d.options.source.clone(), source_name: d.source_name.clone() });
        End::Finished
    }

    /// Re-classify the photos still to copy: another order may have brought them.
    fn reclassify(&mut self) {
        let todo: Vec<usize> = (0..self.states.len()).filter(|g| self.states[*g] == GroupState::Planned).collect();
        let mut cands: Vec<(usize, Candidate)> = Vec::new();
        for &g in &todo {
            for &i in &self.d.groups[g] {
                let mut k = self.candidate(i);
                if k.partial.is_none() && ci::library_has_size(&self.db, k.size) {
                    k.partial = crate::reconcile::partial_sum(&k.path);
                }
                cands.push((g, k));
            }
        }
        let mut list: Vec<Candidate> = cands.iter().map(|(_, k)| k.clone()).collect();
        ci::classify(&self.db, &mut list, None);
        let mut skip: Vec<usize> = Vec::new();
        for &g in &todo {
            let all = cands.iter().zip(&list).filter(|((gg, _), _)| *gg == g).all(|(_, k)| k.duplicate);
            if all {
                skip.push(g);
            }
        }
        if !skip.is_empty() {
            self.j.skipped(&skip);
            for g in skip {
                self.states[g] = GroupState::Skipped;
            }
        }
    }

    /// Copy every planned photo; `Err`: the run stops here (halted, died).
    fn copy_all(&mut self) -> Result<(), End> {
        let d = self.d;
        let target = d.options.target.clone().unwrap_or_default();
        let naming = d.options.naming();
        for g in 0..self.states.len() {
            if self.states[g] != GroupState::Planned {
                continue;
            }
            loop {
                self.check_command()?;
                if self.hooks().full_after.is_some_and(|n| g >= n) {
                    return Err(self.halt(Halt::TargetFull));
                }
                if let Err(w) = self.places(g) {
                    self.wait(w)?;
                    continue;
                }
                self.awake_on();
                // the files of the photo, as planned?
                let mut cands: Vec<Candidate> = Vec::new();
                let mut gone = Vec::new();
                let mut changed = Vec::new();
                for &i in &d.groups[g] {
                    let k = self.candidate(i);
                    if d.camera.is_none() {
                        match std::fs::metadata(&k.path) {
                            Err(_) => gone.push(k.path.clone()),
                            Ok(m) if m.len() != k.size || !mtime_matches(ci::mtime_secs(&m), k.mtime) => changed.push(k.path.clone()),
                            Ok(_) => {}
                        }
                    }
                    cands.push(k);
                }
                if !gone.is_empty() {
                    // the drive is there, the file is not (e.g. already in the Trash): a single error, no waiting
                    let why = format!("Nicht mehr in der Quelle: {}", gone[0].display());
                    self.fail(g, &why, "gone");
                    break;
                }
                if !changed.is_empty() {
                    if d.source.id.is_none() {
                        // without an identity of the drive: other files than planned = another card
                        self.wait(Wait::OtherSource)?;
                        continue;
                    }
                    let why = format!("In der Quelle verändert: {}", changed[0].display());
                    self.fail(g, &why, "file");
                    break;
                }
                // space for the photo (and the second copy)
                let need = d.group_bytes(g);
                if !self.room(&d.target.path, need) || d.backup.as_ref().is_some_and(|b| !self.room(&b.path, need)) {
                    return Err(self.halt(Halt::TargetFull));
                }
                let camera = d.camera.as_deref().and_then(crate::import_source::active);
                let at = steps::Placement { target: &target, by_date: d.options.by_date, pattern: &d.options.folder_pattern, backup: d.options.backup.as_deref(), camera: camera.as_deref(), cameras: &d.options.cameras, naming: naming.as_ref() };
                let refs: Vec<&Candidate> = cands.iter().collect();
                let base = self.view_bytes();
                if let Some(name) = refs.first().and_then(|c| c.path.file_name()).map(|n| n.to_string_lossy().into_owned()) {
                    self.update(|o| o.current = name);
                }
                let mut last = Instant::now();
                let crash_mid = self.hooks().crash.as_ref().is_some_and(|(p, n)| p == "copying" && g >= *n);
                let gc = steps::copy_group(&refs, g, &at, &mut |n| {
                    if crash_mid && n > 0 {
                        eprintln!("import: test crash while copying photo {g}");
                        std::process::abort();
                    }
                    if last.elapsed() >= Duration::from_millis(100) {
                        last = Instant::now();
                        self.update(|o| o.bytes = base + n);
                    }
                });
                if !gc.complete() {
                    if self.places(g).is_err() {
                        // a drive went away during the photo: wait for it and try the photo again
                        continue;
                    }
                    if !self.room(&d.target.path, need) || d.backup.as_ref().is_some_and(|b| !self.room(&b.path, need)) {
                        return Err(self.halt(Halt::TargetFull));
                    }
                }
                let recs: Vec<CopyRecord> = gc
                    .files
                    .iter()
                    .filter_map(|c| {
                        let index = d.groups[g].iter().copied().find(|&i| self.file(i) == c.source)?;
                        Some(CopyRecord { index, dst: c.dst.clone(), sha256: c.sha256.clone(), created: c.created })
                    })
                    .collect();
                if !recs.is_empty() {
                    self.j.copied(g, &recs, gc.complete());
                    if !gc.complete() {
                        self.incomplete.insert(g);
                    }
                    self.states[g] = GroupState::Copied(recs);
                    self.pending.push((g, false));
                    self.crash_hook("copied", g);
                }
                for (_, e) in &gc.errors {
                    self.errors.push(e.clone());
                }
                if let Some((_, e)) = gc.errors.first() {
                    if self.states[g] == GroupState::Planned {
                        self.fail(g, e, "file");
                    }
                }
                if self.j.dead() {
                    return Err(End::Died);
                }
                break;
            }
            self.refresh_counts();
            if self.hooks().slow_ms > 0 {
                let t = Instant::now();
                while t.elapsed() < Duration::from_millis(self.hooks().slow_ms) {
                    if self.cmd().is_some() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            if self.pending.len() >= self.inner.cfg.batch || self.last_batch.elapsed() >= self.inner.cfg.batch_time {
                self.flush(false)?;
            }
        }
        Ok(())
    }

    fn view_bytes(&self) -> u64 {
        let factor = if self.d.backup.is_some() { 2 } else { 1 };
        self.states.iter().enumerate().filter(|(_, g)| !g.copies().is_empty()).map(|(i, _)| self.d.group_bytes(i)).sum::<u64>() * factor
    }

    fn fail(&mut self, g: usize, why: &str, what: &str) {
        self.j.error(g, why, what);
        self.states[g] = GroupState::Failed(why.to_string());
        if !self.errors.iter().any(|e| e == why) {
            self.errors.push(why.to_string());
        }
    }

    /// Enough free space for `need` bytes plus the reserve on the drive of `base`?
    fn room(&self, base: &Path, need: u64) -> bool {
        let reserve = self.inner.cfg.reserve.unwrap_or_else(|| if crate::platform::on_startup_volume(base) { 5 << 30 } else { 1 << 30 });
        crate::platform::free_bytes(base).is_none_or(|free| free >= need + reserve)
    }

    fn check_command(&mut self) -> Result<(), End> {
        match self.cmd() {
            None => Ok(()),
            // cancelled: what is copied is entered, then the order ends
            Some(Cmd::Cancel) => Err(self.cancel_now()),
            Some(Cmd::Pause) => Err(self.halt(Halt::User)),
            Some(Cmd::Quit) => {
                // the `pause quit` line is written already (by `Service::quit`); nothing more is written
                self.awake = None;
                Err(End::Halted(Halt::Quit))
            }
        }
    }

    fn cancel_now(&mut self) -> End {
        if let Err(e) = self.flush(true) {
            return e;
        }
        self.finish(true)
    }

    /// Stop without ending: enter what is copied, note why, let the computer sleep again.
    fn halt(&mut self, why: Halt) -> End {
        if let Err(e) = self.flush(true) {
            return e;
        }
        self.awake = None;
        self.j.pause(why.key());
        if self.j.dead() {
            return End::Died;
        }
        if why != Halt::User {
            self.event(Event::Halted { id: self.id.clone(), why: why.clone() });
        }
        End::Halted(why)
    }

    /// Are source, target and second copy there and the same drives as planned?
    fn places(&mut self, g: usize) -> Result<(), Wait> {
        let d = self.d;
        // test aid: the source is gone for a while after photo n (optionally coming back as another card first)
        if let Some((n, secs, swap)) = self.hooks().source_gone {
            if g > n {
                let since = *self.gone_since.get_or_insert_with(Instant::now);
                let t = since.elapsed().as_secs_f64();
                if t < secs {
                    return Err(if swap && t >= secs / 2.0 { Wait::OtherSource } else { Wait::Source { camera: false, network: d.network } });
                }
            }
        }
        if let Some(id) = &d.camera {
            if !crate::import_source::active(id).is_some_and(|s| s.connected()) {
                return Err(Wait::Source { camera: true, network: false });
            }
        } else {
            self.source_here()?;
        }
        let target_ok = same_drive(&d.target, &mut self.target_dev);
        let backup_ok = d.backup.as_ref().is_none_or(|b| same_drive(b, &mut self.backup_dev));
        if !target_ok || !backup_ok {
            return Err(Wait::Target);
        }
        if crate::move_job::touches(&format!("{}/", d.target.path.to_string_lossy().trim_end_matches('/'))) {
            return Err(Wait::MoveJob);
        }
        Ok(())
    }

    /// The source root: where it was, or – same drive under another mount name – where it is now.
    fn source_here(&mut self) -> Result<(), Wait> {
        let d = self.d;
        let gone = Wait::Source { camera: false, network: d.network };
        if self.root.is_dir() {
            let dev = crate::platform::volume::device(&self.root);
            if dev.is_some() && dev == self.root_dev {
                return Ok(());
            }
            let now = crate::platform::volume::identify(&self.root).and_then(|v| v.id);
            match (&d.source.id, now) {
                (Some(want), Some(have)) if *want != have => {}
                _ => {
                    self.root_dev = dev;
                    return Ok(());
                }
            }
        }
        // look for the drive under another mount point
        if let (Some(id), Some(rel)) = (&d.source.id, &d.mount_rel) {
            if let Some(m) = crate::platform::volume::find(id) {
                let root = m.join(rel);
                if root.is_dir() {
                    self.root = root;
                    self.root_dev = crate::platform::volume::device(&self.root);
                    return Ok(());
                }
            }
            if self.root.is_dir() {
                return Err(Wait::OtherSource);
            }
        }
        Err(gone)
    }

    /// Wait for a drive (or for "Verschieben nach …"), polling; commands still work. The computer may sleep after 10
    /// minutes of waiting.
    fn wait(&mut self, w: Wait) -> Result<(), End> {
        let since = *self.waiting_since.get_or_insert_with(Instant::now);
        self.update(|o| o.status = Status::Waiting(w.clone()));
        let step = if matches!(w, Wait::Source { network: true, .. }) { Duration::from_secs(5) } else { Duration::from_millis(500) };
        let t = Instant::now();
        while t.elapsed() < step {
            if self.cmd().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if since.elapsed() > Duration::from_secs(600) {
            self.awake = None;
        }
        let r = self.check_command();
        if r.is_ok() {
            // the next check decides; the status goes back to running once a photo is copied
        }
        r
    }

    fn awake_on(&mut self) {
        if self.waiting_since.take().is_some() {
            self.update(|o| o.status = Status::Running);
        }
        if self.awake.is_none() && self.inner.cfg.keep_awake {
            self.awake = Some(crate::platform::KeepAwake::with_reason("graineo: import"));
        }
    }

    /// Enter the copied photos waiting, then ("move") dispose of the originals of entered photos.
    fn flush(&mut self, all: bool) -> Result<(), End> {
        let _ = all;
        self.last_batch = Instant::now();
        if !self.pending.is_empty() {
            self.j.sync();
            let d = self.d;
            let target = d.options.target.clone().unwrap_or_default();
            let groups: Vec<(usize, bool)> = std::mem::take(&mut self.pending);
            let mut to_enter: Vec<steps::ToEnter> = Vec::new();
            let mut source_of: HashMap<PathBuf, PathBuf> = HashMap::new();
            for (g, _) in &groups {
                for r in self.states[*g].copies() {
                    let p = &d.plan[r.index];
                    let origin = match (&d.source.id, &d.mount_rel, p.mtime) {
                        (Some(v), Some(mr), Some(m)) if !Path::new(&p.rel).is_absolute() => {
                            Some(steps::Origin { volume: v.clone(), rel: crate::nfc(&crate::slash_path(&mr.join(&p.rel).to_string_lossy())), size: p.size, mtime: m })
                        }
                        _ => None,
                    };
                    source_of.insert(r.dst.clone(), self.file(r.index));
                    to_enter.push(steps::ToEnter { dst: r.dst.clone(), sha256: r.sha256.clone(), origin });
                }
            }
            let dsts: Vec<PathBuf> = to_enter.iter().map(|t| t.dst.clone()).collect();
            if let Err(e) = steps::remember_meta_source(&self.db, &d.options, &dsts) {
                self.notes.push(format!("Quelle der Metadaten nicht vermerkt: {e}"));
            }
            let entered = match steps::register_batch(&self.db, &target, &to_enter, self.run) {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("import: batch not entered: {e}");
                    self.pending = groups;
                    self.notes.push(format!("Nicht in die Bibliothek eingetragen: {e}"));
                    self.awake = None;
                    self.j.pause("library");
                    self.event(Event::Halted { id: self.id.clone(), why: Halt::Library });
                    return Err(End::Halted(Halt::Library));
                }
            };
            let ids: Vec<usize> = groups.iter().map(|(g, _)| *g).collect();
            // details before the journal line: `registered` means entered with everything; a crash before it repeats the
            // batch, which changes nothing a second time
            let repeated: HashSet<PathBuf> = groups.iter().filter(|(_, rep)| *rep).flat_map(|(g, _)| self.states[*g].copies().iter().map(|r| r.dst.clone())).collect();
            let images: Vec<(i64, bool)> = entered.iter().map(|e| (e.image, !e.new || repeated.contains(&e.dst))).collect();
            self.details(&images);
            self.j.registered(&ids);
            if self.j.dead() {
                return Err(End::Died);
            }
            if let Some(max) = ids.iter().max() {
                self.crash_hook("registered", *max);
            }
            for (g, repeated) in &groups {
                if let GroupState::Copied(c) = &self.states[*g] {
                    self.states[*g] = GroupState::Registered(c.clone());
                }
                // copies taken over from before a crash were only checked by size: read them again before the Trash
                if d.options.mode == Mode::MoveFiles && !self.incomplete.contains(g) {
                    self.to_dispose.push((*g, *repeated));
                }
            }
            self.inner.shared.lock().unwrap_or_else(|e| e.into_inner()).generation += 1;
            let files = entered.iter().filter_map(|e| Some((e.dst.clone(), source_of.get(&e.dst)?.clone(), e.image))).collect();
            self.event(Event::Registered { id: self.id.clone(), files });
            self.refresh_counts();
        }
        if !self.to_dispose.is_empty() {
            self.dispose()?;
        }
        Ok(())
    }

    /// The collection of the order, before anything is entered: an existing one, or a new one created once and
    /// remembered in the journal. Resuming without that line (a crash right between creating and noting it) takes the
    /// newest collection of that name instead of creating a second one.
    fn ensure_collection(&mut self, fresh: bool) {
        let opt = &self.d.options;
        if self.collection.is_some() || opt.collection == ci::CollectionTarget::Nothing {
            return;
        }
        if let (ci::CollectionTarget::New(name), false) = (&opt.collection, fresh) {
            let parent = opt.parent_name.as_deref().and_then(|u| self.db.conn.query_row("SELECT id FROM collection WHERE name = ?1 AND kind = 1", [u.trim()], |r| r.get::<_, i64>(0)).ok());
            if let Ok(id) = self.db.conn.query_row("SELECT id FROM collection WHERE name = ?1 AND parent IS ?2 ORDER BY id DESC LIMIT 1", rusqlite::params![name.trim(), parent], |r| r.get::<_, i64>(0)) {
                self.collection = Some(id);
                self.j.collection(id);
                return;
            }
        }
        match steps::resolve_collection(&self.db, opt) {
            Ok(Some((id, _))) => {
                self.collection = Some(id);
                if matches!(opt.collection, ci::CollectionTarget::New(_)) {
                    self.j.collection(id);
                }
            }
            Ok(None) => {}
            Err(e) => self.notes.push(format!("Sammlung nicht angelegt: {e}")),
        }
    }

    /// Keywords, rating, label, copyright and the collection for entered photos.
    fn details(&mut self, images: &[(i64, bool)]) {
        if images.is_empty() {
            return;
        }
        let opt = &self.d.options;
        let done = steps::apply_details(&self.db, opt, self.collection, images);
        self.keyword_images += done.keyword_images;
        self.collection_added += done.collection_added;
        for n in done.notes {
            if !self.notes.contains(&n) {
                self.notes.push(n);
            }
        }
    }

    /// "Move": originals of entered photos into the Trash (checked first, see [`steps::dispose_batch`]).
    fn dispose(&mut self) -> Result<(), End> {
        let d = self.d;
        let todo = std::mem::take(&mut self.to_dispose);
        let items: Vec<steps::Disposal> = todo
            .iter()
            .map(|(g, recheck)| {
                let cands: Vec<Candidate> = d.groups[*g].iter().map(|&i| self.candidate(i)).collect();
                let refs: Vec<&Candidate> = cands.iter().collect();
                let copies = self.states[*g].copies().iter().map(|r| (r.dst.clone(), r.sha256.clone())).collect();
                ci::disposal_of(&refs, copies, *recheck)
            })
            .collect();
        self.j.sync();
        let root = self.root.clone();
        let dispose = self.inner.cfg.dispose.clone();
        let results = steps::dispose_batch(&self.db, &items, &|files| dispose(files, Some(&root)));
        let mut ok = Vec::new();
        for ((g, _), r) in todo.iter().zip(results) {
            match r {
                steps::Disposed::Moved | steps::Disposed::WereGone => ok.push(*g),
                steps::Disposed::Kept(why) => self.errors.push(why),
            }
        }
        self.j.disposed(&ok);
        self.j.sync();
        if self.j.dead() {
            return Err(End::Died);
        }
        if let Some(max) = ok.iter().max() {
            self.crash_hook("disposed", *max);
        }
        for g in ok {
            if let GroupState::Registered(c) = &self.states[g] {
                self.states[g] = GroupState::Disposed(c.clone());
            }
        }
        Ok(())
    }

    /// The order ends: details for the photos found in the library, the run closed, journal `end`, result for the app.
    fn finish(&mut self, cancelled: bool) -> End {
        let d = self.d;
        // photos skipped as already in the library get the collection, keywords, rating and label too
        let mut known: Vec<(i64, bool)> = Vec::new();
        let mut seen: HashSet<i64> = HashSet::new();
        for g in (0..self.states.len()).filter(|g| self.states[*g] == GroupState::Skipped) {
            for &i in &d.groups[g] {
                if let Some(b) = ci::library_image_of(&self.db, &self.candidate(i)).filter(|b| seen.insert(*b)) {
                    known.push((b, true));
                }
            }
        }
        for (p, size, partial) in &d.known {
            let k = Candidate { path: p.clone(), size: *size, partial: partial.clone(), ..Default::default() };
            if let Some(b) = ci::library_image_of(&self.db, &k).filter(|b| seen.insert(*b)) {
                known.push((b, true));
            }
        }
        self.details(&known);
        let in_run: usize = self.db.conn.query_row("SELECT count(*) FROM image WHERE run = ?1", [self.run], |r| r.get::<_, i64>(0)).unwrap_or(0) as usize;
        ci::close_run(&self.db, self.run, in_run);
        self.awake = None;
        self.j.end(if cancelled { "cancelled" } else { "finished" });
        if self.j.dead() {
            return End::Died;
        }
        let outcome = self.outcome(cancelled, &known);
        if let Some(run) = outcome.run {
            // every photo of a copy is written and compared with its source, the second copy included, before it counts
            // as copied (`card_import`); what failed or was cancelled is no copy
            let copied = outcome.copy_file.copied;
            let safety = crate::import_runs::Safety {
                mode: d.options.mode.key().to_string(),
                verified: copied,
                second_copy: d.options.backup.is_some(),
                second_verified: if d.options.backup.is_some() { copied } else { 0 },
                errors: outcome.copy_file.error.len() + usize::from(cancelled),
            };
            crate::import_runs::record_safety(&self.db, run, &safety);
        }
        self.event(Event::Finished { id: self.id.clone(), outcome: Box::new(outcome), extra: d.extra.clone(), source: d.options.source.clone(), source_name: d.source_name.clone() });
        End::Finished
    }

    fn outcome(&self, cancelled: bool, known: &[(i64, bool)]) -> ci::Outcome {
        let d = self.d;
        let mut e = ci::Outcome::default();
        let k = &mut e.copy_file;
        for (g, s) in self.states.iter().enumerate() {
            for r in s.copies() {
                k.copied += 1;
                k.bytes += d.plan[r.index].size;
                k.target_files.push(r.dst.clone());
                k.source_files.push(self.file(r.index));
                k.sums.push(r.sha256.clone());
                if let Some(p) = r.dst.parent().map(Path::to_path_buf) {
                    if !k.folder.contains(&p) {
                        k.folder.push(p);
                    }
                }
            }
            if matches!(s, GroupState::Disposed(_)) {
                k.moved += 1;
            }
            if *s == GroupState::Skipped {
                k.duplicate += d.groups[g].len();
            }
            if let GroupState::Failed(why) = s {
                if !self.errors.contains(why) {
                    k.error.push(why.clone());
                }
            }
        }
        k.duplicate += d.known.len();
        k.error.extend(self.errors.iter().cloned());
        k.cancelled = cancelled;
        if cancelled {
            k.error.push("abgebrochen".into());
        }
        k.trash_on_volume = k.moved > 0 && !crate::platform::on_startup_volume(&self.root);
        e.added = self.db.conn.query_row("SELECT count(*) FROM image WHERE run = ?1", [self.run], |r| r.get::<_, i64>(0)).unwrap_or(0) as usize;
        e.notes = self.notes.clone();
        e.keyword_images = self.keyword_images;
        if let Some(id) = self.collection {
            let name = self.db.collections().ok().and_then(|c| c.into_iter().find(|c| c.id == id)).map(|c| c.name).unwrap_or_default();
            e.collection = Some((name, self.collection_added));
        }
        let rows: Vec<(PathBuf, i64, i64)> = e.copy_file.target_files.iter().filter_map(|p| self.db.image_to_path(p).and_then(|i| Some((p.clone(), i, self.db.file_of(i)?)))).collect();
        for (p, i, f) in rows {
            e.files.push((p, f));
            e.images.push(i);
        }
        let have: HashSet<i64> = e.images.iter().copied().collect();
        e.images.extend(known.iter().map(|(i, _)| *i).filter(|i| !have.contains(i)));
        let has_run = self.db.conn.query_row("SELECT EXISTS (SELECT 1 FROM run WHERE id = ?1)", [self.run], |r| r.get::<_, bool>(0)).unwrap_or(false);
        e.run = has_run.then_some(self.run);
        e
    }
}

/// Is the drive of `p` there and the same as planned? (`dev` caches the device number: the identity is read again
/// only when it changed.)
fn same_drive(p: &PlaceId, dev: &mut Option<u64>) -> bool {
    if !p.path.is_dir() {
        return false;
    }
    let now = crate::platform::volume::device(&p.path);
    if now.is_some() && now == *dev {
        return true;
    }
    if let Some(want) = &p.id {
        if crate::platform::volume::identify(&p.path).and_then(|v| v.id).as_deref() != Some(want.as_str()) {
            return false;
        }
    }
    *dev = now;
    true
}

/// Modification times of the same file: equal, or off by up to 2 s or exactly an hour (FAT stores local time in
/// 2-second steps; daylight saving time).
pub fn mtime_matches(a: Option<i64>, b: Option<i64>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            let d = (a - b).abs();
            d <= 2 || (d - 3600).abs() <= 2
        }
        _ => true,
    }
}

#[cfg(test)]
#[path = "import_service_tests.rs"]
mod tests;
