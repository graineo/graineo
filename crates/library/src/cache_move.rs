//! Moving the existing cache to another place ("Zwischenspeicher wechseln" → "Umziehen"), as a job that survives a
//! restart. Same pattern as the import service: a journal (`<DATA>/cache-move.json`) with phases, resumed after
//! quitting or a crash.
//!
//! Until the switch the old place is the valid one and stays fully usable; the program keeps reading and writing it.
//! The copy runs in two passes so nothing new is missing afterwards:
//!
//! 1. `Copy`: file by file (side name `.part`, size check, modification time kept – the LRU orders depend on it),
//!    while the program goes on working at the old place.
//! 2. `Final`: writing to the cache is refused for a moment (`cache_root` state `Moving`, reading goes on), and what
//!    changed since the first pass (new or larger files) is copied. Files that were deleted meanwhile stay at the
//!    target as harmless leftovers of a cache.
//! 3. `Switch`: setting `cacheLocation`, `cache_root::switch`.
//! 4. `Clear`: the old place is deleted for good, after the user confirmed it in the window: a folder with an identity
//!    file as a whole, the standard place only in its cache folders (never library, settings, journals).
//!
//! A cancelled or interrupted move before the switch leaves the old place valid; a target folder made by this move
//! (fresh, with identity file) is removed again on cancelling. Pausing and cancelling are checked before every file.
//! Quiet in everyday use: one thread at background priority, the machine is kept awake like for "Verschieben nach …".
//!
//! Test aids (with `GRAINEO_DATA_DIR`): `GRAINEO_CACHE_MOVE_TEST="step=<ms>;crash=<copy|final|switch|clear>@<n>;full=<n>;gone=<n>"`:
//! every file takes `step` ms more; the process ends (`abort`) after n files of that phase; after n files the target
//! counts as full / gone (the job pauses and says why).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use sysdirs::clock::Instant;

use serde::{Deserialize, Serialize};
use sysdirs::cache_root::{self, CacheArea, CacheState};

use crate::cache_location as place;

/// Where the move stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Copy,
    Final,
    Switch,
    Clear,
}

/// What the user asked for.
#[derive(Clone, Debug)]
pub struct Plan {
    /// the picked parent folder of the new place; `None` = back to the standard place
    pub to_parent: Option<PathBuf>,
    /// identity of this library (for the identity file of the new place)
    pub library_id: String,
    /// the folders of the library: the new place must not lie in one (its previews would become photos)
    pub library_roots: Vec<PathBuf>,
}

/// The journal: everything needed to go on after a restart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    /// old place: the cache folder, `None` = standard place
    pub from: Option<PathBuf>,
    /// new place: the cache folder, `None` = standard place
    pub to: Option<PathBuf>,
    /// the picked parent of the new place (what `cacheLocation` holds), `None` = standard
    pub to_parent: Option<PathBuf>,
    pub library_id: String,
    pub phase: Phase,
    pub bytes_total: u64,
    pub bytes_done: u64,
    /// the target folder was made by this move (cancelling removes it again)
    pub fresh: bool,
}

/// How the job stands, for the activity list.
#[derive(Clone, Debug)]
pub struct Status {
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
    pub started: Instant,
    pub paused: bool,
    /// why it waits (the user paused it, interrupted by quitting or a crash, target full, target gone)
    pub waiting: Option<Wait>,
    pub from: Option<PathBuf>,
    pub to: Option<PathBuf>,
    pub error: Option<String>,
}

/// Why a move waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    User,
    /// found in the journal after quitting or a crash: "Fortsetzen" goes on
    Interrupted,
    TargetFull,
    TargetGone,
}

static STATUS: Mutex<Option<Status>> = Mutex::new(None);
static PAUSED: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
static DONE: AtomicU64 = AtomicU64::new(0);
/// the half copy of an interrupted move is being deleted (a helper thread)
static ABANDONING: AtomicBool = AtomicBool::new(false);
/// device of the target when the job started: another one later = the drive is gone and something else is mounted
static TARGET_DEV: Mutex<Option<u64>> = Mutex::new(None);
/// when the target was looked at last (it is not looked at before every file)
static TARGET_LOOKED: Mutex<Option<Instant>> = Mutex::new(None);

/// The job as the activity list shows it (`None`: none).
pub fn status() -> Option<Status> {
    let mut s = STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    s.done = DONE.load(Ordering::Relaxed);
    s.paused = PAUSED.load(Ordering::Relaxed) || s.waiting.is_some();
    Some(s)
}

/// Is a move running or waiting? (The quit question and the lock of other changes of place ask this.)
pub fn active() -> bool {
    STATUS.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// Is the work itself going on right now (not waiting)? Quitting then asks first.
pub fn working() -> bool {
    RUNNING.load(Ordering::SeqCst) && status().is_some_and(|s| !s.paused && s.phase != Phase::Clear)
}

/// The user pauses or goes on.
pub fn pause(on: bool) {
    PAUSED.store(on, Ordering::SeqCst);
    if let Some(s) = STATUS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        s.waiting = if on { Some(Wait::User) } else { None };
    }
}

/// The user cancels (only before the switch; afterwards the move is only being finished).
pub fn cancel() {
    if status().is_some_and(|s| matches!(s.phase, Phase::Copy | Phase::Final)) {
        CANCEL.store(true, Ordering::SeqCst);
        // an interrupted move (no thread) is cancelled by a helper thread: deleting the half copy can take long and the
        // caller is the interface
        if !RUNNING.load(Ordering::SeqCst) && !ABANDONING.swap(true, Ordering::SeqCst) {
            match read_journal() {
                Some(j) => {
                    sysdirs::thread::background("cache-move-cancel", move || {
                        abandon(&j);
                        ABANDONING.store(false, Ordering::SeqCst);
                    });
                }
                None => ABANDONING.store(false, Ordering::SeqCst),
            }
        }
    }
}

fn journal_path() -> PathBuf {
    crate::data_dir().join("cache-move.json")
}

/// The journal of a move that was not finished (after quitting or a crash).
pub fn read_journal() -> Option<Journal> {
    serde_json::from_str(&std::fs::read_to_string(journal_path()).ok()?).ok()
}

fn write_journal(j: &Journal) {
    if let Ok(text) = serde_json::to_string_pretty(j) {
        let _ = crate::files::write_atomic(&journal_path(), text.as_bytes());
    }
}

fn remove_journal() {
    let _ = std::fs::remove_file(journal_path());
}

// ───────────────────────────────────────────── test aids

#[derive(Default)]
struct Hooks {
    step: u64,
    crash: Option<(Phase, u64)>,
    full: Option<u64>,
    gone: Option<u64>,
}

fn hooks() -> &'static Hooks {
    static H: OnceLock<Hooks> = OnceLock::new();
    H.get_or_init(|| {
        let mut h = Hooks::default();
        let (Some(_), Ok(text)) = (std::env::var_os("GRAINEO_DATA_DIR"), std::env::var("GRAINEO_CACHE_MOVE_TEST")) else { return h };
        for part in text.split(';').map(str::trim) {
            let Some((k, v)) = part.split_once('=') else { continue };
            match k {
                "step" => h.step = v.parse().unwrap_or(0),
                "full" => h.full = v.parse().ok(),
                "gone" => h.gone = v.parse().ok(),
                "crash" => {
                    h.crash = v.split_once('@').and_then(|(p, n)| {
                        let ph = match p {
                            "copy" => Phase::Copy,
                            "final" => Phase::Final,
                            "switch" => Phase::Switch,
                            "clear" => Phase::Clear,
                            _ => return None,
                        };
                        Some((ph, n.parse().ok()?))
                    })
                }
                _ => {}
            }
        }
        h
    })
}

// ───────────────────────────────────────────── planning

/// Bytes of the cache folders at a place (`None` = standard place): what a move would carry.
pub fn size_at(place: Option<&Path>) -> u64 {
    cache_root::AREAS.iter().filter_map(|a| cache_root::dir_in(*a, place)).map(|d| place::dir_size(&d)).sum()
}

/// Is there room at the target for `total` bytes and the minimum free space of the cache? `Err(missing bytes)`.
pub fn room_for(free: Option<u64>, total: u64) -> Result<(), u64> {
    let Some(free) = free else { return Ok(()) };
    let need = total + crate::preview::min_free_default();
    if free >= need { Ok(()) } else { Err(need - free) }
}

/// Starts a move from the current place to the picked one (a background thread). `Err`: the target cannot be used or
/// another move is running.
pub fn start(plan: Plan) -> Result<(), String> {
    if active() {
        return Err("Es läuft schon ein Umzug".into());
    }
    let from = cache_root::chosen_place();
    // only a cache of this library at a place that is there can be carried over: the by-ID parts of another library
    // would show other photos, and its folder is never deleted
    if let Some(f) = &from {
        if matches!(cache_root::state(), CacheState::Missing) {
            return Err("Der alte Ort ist nicht erreichbar".into());
        }
        if place::read_marker(f).is_none_or(|m| m.library_id != plan.library_id) {
            return Err("Der alte Ort gehört nicht zu dieser Bibliothek".into());
        }
    }
    // the target must not be the cache in use, lie in it or contain it (copying a folder into itself, deleting the
    // new place with the old one), nor lie in a folder of the library
    if let Some(p) = &plan.to_parent {
        place::check_position(p, &plan.library_roots).map_err(|e| match e {
            place::TargetError::InLibrary => "Liegt in einem Ordner der Bibliothek".to_string(),
            _ => "Ordner wird schon benutzt".to_string(),
        })?;
    }
    let to = match &plan.to_parent {
        Some(p) => {
            let existing = place::folder_in(p).exists();
            let folder = place::adopt(p, &plan.library_id, false)?;
            Some((folder, !existing))
        }
        None => None,
    };
    let fresh = to.as_ref().is_some_and(|t| t.1);
    let to = to.map(|t| t.0);
    if from == to {
        return Err("Schon dieser Ort".into());
    }
    let total = size_at(from.as_deref());
    let j = Journal { from, to, to_parent: plan.to_parent, library_id: plan.library_id, phase: Phase::Copy, bytes_total: total, bytes_done: 0, fresh };
    write_journal(&j);
    spawn(j, false);
    Ok(())
}

/// At the start of the program (after `cache_location::init_from_settings`): a journal of an unfinished move. After
/// the switch the move is finished by itself (the old place is deleted – it was confirmed before); before the switch it
/// waits as "interrupted" until the user goes on or cancels.
pub fn resume_at_start() {
    let Some(mut j) = read_journal() else { return };
    let switched = place::chosen_parent() == j.to_parent;
    if switched && matches!(j.phase, Phase::Copy | Phase::Final) {
        // the new place is in use already (switched without moving): nothing is left to carry
        remove_journal();
        return;
    }
    match j.phase {
        Phase::Switch | Phase::Clear if switched => {
            j.phase = Phase::Clear;
            spawn(j, false);
        }
        Phase::Switch => {
            // the settings were not written yet: do the switch again
            spawn(j, false);
        }
        Phase::Copy | Phase::Final => {
            let started = Instant::now();
            DONE.store(j.bytes_done, Ordering::Relaxed);
            *STATUS.lock().unwrap_or_else(|e| e.into_inner()) = Some(Status { phase: Phase::Copy, done: j.bytes_done, total: j.bytes_total, started, paused: true, waiting: Some(Wait::Interrupted), from: j.from.clone(), to: j.to.clone(), error: None });
        }
        Phase::Clear => {
            // the settings do not name the new place (reset from outside): switch again; clearing the place in use is
            // refused anyway
            j.phase = Phase::Switch;
            spawn(j, false);
        }
    }
}

/// "Fortsetzen" after an interruption.
pub fn resume() {
    if RUNNING.load(Ordering::SeqCst) {
        PAUSED.store(false, Ordering::SeqCst);
        if let Some(s) = STATUS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            if s.waiting != Some(Wait::Interrupted) {
                s.waiting = None;
            }
        }
        return;
    }
    if let Some(j) = read_journal() {
        spawn(j, true);
    }
}

fn spawn(j: Journal, _resumed: bool) {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    PAUSED.store(false, Ordering::SeqCst);
    CANCEL.store(false, Ordering::SeqCst);
    // every file counts again (copied or found there already), so a resumed move counts from the start
    DONE.store(if matches!(j.phase, Phase::Copy | Phase::Final) { 0 } else { j.bytes_done }, Ordering::Relaxed);
    *TARGET_DEV.lock().unwrap_or_else(|e| e.into_inner()) = j.to.as_deref().and_then(crate::platform::device);
    *TARGET_LOOKED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *STATUS.lock().unwrap_or_else(|e| e.into_inner()) = Some(Status { phase: j.phase, done: j.bytes_done, total: j.bytes_total, started: Instant::now(), paused: false, waiting: None, from: j.from.clone(), to: j.to.clone(), error: None });
    sysdirs::thread::background("cache-move", move || {
        crate::preview::background_priority_thread();
        let _awake = crate::platform::KeepAwake::app_only("cache move");
        run(j);
        RUNNING.store(false, Ordering::SeqCst);
    });
}

// ───────────────────────────────────────────── the job

#[derive(Debug)]
enum Stop {
    Cancelled,
    Failed(String),
}

fn set_status(f: impl FnOnce(&mut Status)) {
    if let Some(s) = STATUS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        f(s);
    }
}

fn run(mut j: Journal) {
    let result = (|| -> Result<(), Stop> {
        if matches!(j.phase, Phase::Copy | Phase::Final) {
            j.phase = Phase::Copy;
            set_status(|s| s.phase = Phase::Copy);
            write_journal(&j);
            copy_all(&mut j, false)?;
            j.phase = Phase::Final;
            set_status(|s| s.phase = Phase::Final);
            write_journal(&j);
            // a moment without writing to the old place; reading goes on
            cache_root::set_state(CacheState::Moving { from: j.from.clone().unwrap_or_else(cache_root::root) });
            // the target must hold everything the source holds before the place is switched; a file that changed
            // meanwhile gets one more pass
            let r = copy_all(&mut j, true).and_then(|()| match verify(&j, true) {
                Ok(()) => Ok(()),
                Err(_) => copy_all(&mut j, true).and_then(|()| verify(&j, true).map_err(Stop::Failed)),
            });
            if r.is_err() {
                cache_root::set_state(CacheState::Ready);
            }
            r?;
            j.phase = Phase::Switch;
            set_status(|s| s.phase = Phase::Switch);
            write_journal(&j);
        }
        if j.phase == Phase::Switch {
            crash_if(Phase::Switch, 0);
            switch(&j).inspect_err(|_| cache_root::set_state(CacheState::Ready)).map_err(Stop::Failed)?;
            j.phase = Phase::Clear;
            write_journal(&j);
        }
        Ok(())
    })();
    match result {
        Ok(()) => {
            set_status(|s| s.phase = Phase::Clear);
            clear_source(&j);
            remove_journal();
            *STATUS.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        Err(Stop::Cancelled) => abandon(&j),
        Err(Stop::Failed(e)) => {
            // the old place stays valid; the journal stays, the job waits with its message
            set_status(|s| {
                s.error = Some(e);
                s.waiting = Some(Wait::Interrupted);
            });
        }
    }
}

/// Cancelled before the switch: the old place stays; a target folder made by this move goes again (only with the
/// identity file – never something that was there before).
fn abandon(j: &Journal) {
    if matches!(cache_root::state(), CacheState::Moving { .. }) {
        cache_root::set_state(CacheState::Ready);
    }
    if let (true, Some(t)) = (j.fresh, &j.to) {
        // never the place the program uses now, part of it or a folder that contains it
        if place::read_marker(t).is_some() && !place::in_use(t) {
            place::remove_identity_folder(t);
        }
    }
    remove_journal();
    *STATUS.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn switch(j: &Journal) -> Result<(), String> {
    match &j.to_parent {
        Some(p) => crate::settings::set_checked(place::SETTING, serde_json::Value::String(p.to_string_lossy().to_string()))?,
        None => crate::settings::set_checked(place::SETTING, serde_json::Value::Null)?,
    }
    cache_root::switch(j.to.clone());
    place::poke();
    Ok(())
}

/// Deletes the old place for good (the user confirmed): a folder with its identity file as a whole, the standard place
/// only in its cache folders. Right before deleting each folder: never the cache in use, a part of it or a folder
/// that contains it (canonical paths and folder identity), never a folder of another library, and only when the new
/// place holds everything of it – otherwise the old place is kept and offered as "Alter Zwischenspeicher".
fn clear_source(j: &Journal) {
    crash_if(Phase::Clear, 0);
    let old_root = || j.from.clone().or_else(|| cache_root::dir_in(CacheArea::Previews, None).and_then(|d| d.parent().map(Path::to_path_buf)));
    if let Err(why) = verify(j, false) {
        eprintln!("cache-move: the old place is kept: {why}");
        if let Some(r) = old_root().filter(|r| !place::same_dir(r, &cache_root::root())) {
            place::set_previous(&r);
        }
        return;
    }
    match &j.from {
        Some(f) => {
            let ours = place::read_marker(f).is_some_and(|m| m.library_id == j.library_id);
            if ours && !place::in_use(f) {
                place::remove_identity_folder(f);
            }
        }
        None => {
            for a in cache_root::AREAS {
                if let Some(d) = cache_root::dir_in(a, None) {
                    if !place::in_use(&d) {
                        let _ = std::fs::remove_dir_all(&d);
                    }
                }
            }
            // the previous place of the previews at the STANDARD place (not at the new one)
            if let Some(legacy) = cache_root::legacy_previews_at(None) {
                if !place::in_use(&legacy) {
                    let _ = std::fs::remove_dir_all(legacy);
                }
            }
        }
    }
}

/// Temporary side files of the writers of the cache: they come and go while the program works.
fn transient(p: &Path) -> bool {
    p.extension().and_then(|x| x.to_str()).is_some_and(|x| matches!(x, "part" | "tmp" | "teil" | "turn" | "restamp" | "laden") || x.starts_with("tmp"))
}

/// Does a failed read mean "regularly gone" (a file or folder that vanished while the program works)?
fn vanished(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::NotFound
}

/// The counter-check of the copy: everything the old place holds is at the new one. `exact`: also with the same size
/// (before the switch); after it only that the file is there (a straggler may have rewritten one at the old place).
/// Files that vanish meanwhile and temporary files do not count. A source that cannot be read is an error, not "empty".
fn verify(j: &Journal, exact: bool) -> Result<(), String> {
    if let Some(f) = &j.from {
        if place::read_marker(f).is_none() {
            return Err("old place not readable".into());
        }
    }
    for area in cache_root::AREAS {
        let (Some(src), Some(dst)) = (cache_root::dir_in(area, j.from.as_deref()), cache_root::dir_in(area, j.to.as_deref())) else { continue };
        if src == dst || !src.is_dir() {
            continue;
        }
        verify_tree(&src, &dst, exact)?;
    }
    Ok(())
}

fn verify_tree(src: &Path, dst: &Path, exact: bool) -> Result<(), String> {
    let rd = match std::fs::read_dir(src) {
        Ok(rd) => rd,
        Err(e) if vanished(&e) => return Ok(()),
        Err(e) => return Err(format!("{}: {e}", src.display())),
    };
    for e in rd {
        let e = e.map_err(|e| format!("{}: {e}", src.display()))?;
        let t = match e.file_type() {
            Ok(t) => t,
            Err(e) if vanished(&e) => continue,
            Err(e) => return Err(e.to_string()),
        };
        let (from, to) = (e.path(), dst.join(e.file_name()));
        if t.is_dir() {
            verify_tree(&from, &to, exact)?;
        } else if t.is_file() && !transient(&from) {
            let len = match e.metadata() {
                Ok(m) => m.len(),
                Err(e) if vanished(&e) => continue,
                Err(e) => return Err(e.to_string()),
            };
            match std::fs::metadata(&to) {
                Ok(m) if !exact || m.len() == len => {}
                _ if !from.exists() => {}
                _ => return Err(format!("{} is not complete at the new place", from.display())),
            }
        }
    }
    Ok(())
}

fn crash_if(phase: Phase, n: u64) {
    if hooks().crash.is_some_and(|(p, k)| p == phase && (matches!(phase, Phase::Switch | Phase::Clear) || k == n)) {
        eprintln!("cache-move: crash test in {phase:?} at {n}");
        std::process::abort();
    }
}

/// Copies every kind from the old to the new place. `delta`: only what is new or changed (the final pass).
fn copy_all(j: &mut Journal, delta: bool) -> Result<(), Stop> {
    check_source(j)?;
    let mut files = 0u64;
    let mut last_journal = Instant::now();
    for area in cache_root::AREAS {
        let (Some(src), Some(dst)) = (cache_root::dir_in(area, j.from.as_deref()), cache_root::dir_in(area, j.to.as_deref())) else { continue };
        if src == dst || !src.is_dir() {
            continue;
        }
        copy_tree(&src, &dst, delta, &mut files, j, &mut last_journal)?;
    }
    Ok(())
}

fn copy_tree(src: &Path, dst: &Path, delta: bool, files: &mut u64, j: &mut Journal, last_journal: &mut Instant) -> Result<(), Stop> {
    let rd = match std::fs::read_dir(src) {
        Ok(rd) => rd,
        // a folder that vanished while the program works (emptied, replaced) is nothing to carry
        Err(e) if vanished(&e) => return Ok(()),
        // anything else is not "empty": the old place could not be read, deleting it afterwards would lose its files
        Err(e) => return Err(Stop::Failed(format!("{}: {e}", src.display()))),
    };
    std::fs::create_dir_all(dst).map_err(|e| Stop::Failed(e.to_string()))?;
    for e in rd {
        let e = e.map_err(|e| Stop::Failed(format!("{}: {e}", src.display())))?;
        let (from, to) = (e.path(), dst.join(e.file_name()));
        let t = match e.file_type() {
            Ok(t) => t,
            Err(e) if vanished(&e) => continue,
            Err(e) => return Err(Stop::Failed(format!("{}: {e}", from.display()))),
        };
        if t.is_dir() {
            copy_tree(&from, &to, delta, files, j, last_journal)?;
            continue;
        }
        if !t.is_file() || transient(&from) {
            continue;
        }
        let meta = match e.metadata() {
            Ok(m) => m,
            Err(e) if vanished(&e) => continue,
            Err(e) => return Err(Stop::Failed(format!("{}: {e}", from.display()))),
        };
        let len = meta.len();
        // before every file: pause, cancel, test aids, the target still there
        gate(*files, j)?;
        let unchanged = std::fs::metadata(&to).is_ok_and(|m| carried(len, meta.modified().ok(), m.len(), m.modified().ok()));
        if !unchanged {
            loop {
                match copy_file(&from, &to, &meta) {
                    Ok(()) => break,
                    // removed after it was listed (replaced, trimmed by the limit, emptied): nothing to carry
                    Err(e) if vanished(&e) && !from.exists() => break,
                    // the target is full: wait and say so (it goes on when room is made, or is cancelled)
                    Err(e) if e.kind() == std::io::ErrorKind::StorageFull => {
                        if CANCEL.load(Ordering::SeqCst) {
                            return Err(Stop::Cancelled);
                        }
                        set_status(|s| s.waiting = Some(Wait::TargetFull));
                        std::thread::sleep(Duration::from_millis(1000));
                    }
                    Err(e) => return Err(Stop::Failed(format!("{}: {e}", from.display()))),
                }
            }
        }
        *files += 1;
        if !delta {
            let done = DONE.fetch_add(len, Ordering::Relaxed) + len;
            if last_journal.elapsed() > Duration::from_secs(2) {
                j.bytes_done = done;
                write_journal(j);
                *last_journal = Instant::now();
            }
        }
        crash_if(if delta { Phase::Final } else { Phase::Copy }, *files);
    }
    Ok(())
}

fn copy_file(from: &Path, to: &Path, meta: &std::fs::Metadata) -> std::io::Result<()> {
    let part = to.with_extension(format!("{}.part", to.extension().and_then(|x| x.to_str()).unwrap_or("")));
    let r = (|| {
        std::fs::copy(from, &part)?;
        if std::fs::metadata(&part)?.len() != meta.len() {
            return Err(std::io::Error::other("size differs after copying"));
        }
        if let Ok(m) = meta.modified() {
            if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&part) {
                let _ = f.set_modified(m);
            }
        }
        std::fs::rename(&part, to)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    r
}

/// The old place is there and is ours (checked before every pass and file).
fn check_source(j: &Journal) -> Result<(), Stop> {
    if let Some(f) = &j.from {
        if place::read_marker(f).is_none() {
            return Err(Stop::Failed(format!("{}: nicht erreichbar", f.display())));
        }
    }
    Ok(())
}

/// Is the target gone (looked at once a second at most)? Not only below `/Volumes` or a drive letter: the identity
/// file must be readable and the folder on the drive it was on when the job started (the empty mount point of a drive
/// that is not mounted lies on the startup volume).
fn target_gone(t: &Path) -> bool {
    {
        let mut last = TARGET_LOOKED.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|l| l.elapsed() < Duration::from_secs(1)) {
            return TARGET_GONE.load(Ordering::Relaxed);
        }
        *last = Some(Instant::now());
    }
    let dev = *TARGET_DEV.lock().unwrap_or_else(|e| e.into_inner());
    let gone = place::read_marker(t).is_none() || dev.is_some_and(|d| crate::platform::device(t) != Some(d));
    TARGET_GONE.store(gone, Ordering::Relaxed);
    gone
}

static SOURCE_LOOKED: Mutex<Option<Instant>> = Mutex::new(None);
static TARGET_GONE: AtomicBool = AtomicBool::new(false);

/// Checked before every file: waits while paused, the user's background pause or a target that is full or gone;
/// `Err(Cancelled)` when cancelled.
fn gate(files: u64, j: &Journal) -> Result<(), Stop> {
    let h = hooks();
    if h.step > 0 {
        std::thread::sleep(Duration::from_millis(h.step));
    }
    let target_wait = |files: u64| -> Option<Wait> {
        if h.full.is_some_and(|n| files >= n) {
            return Some(Wait::TargetFull);
        }
        if h.gone.is_some_and(|n| files >= n) {
            return Some(Wait::TargetGone);
        }
        let t = j.to.as_ref()?;
        if !crate::relink::volume_present(t) || target_gone(t) {
            return Some(Wait::TargetGone);
        }
        None
    };
    // the source going away is an error, not something to wait for (it would copy "nothing" and then delete)
    {
        let mut last = SOURCE_LOOKED.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_none_or(|l| l.elapsed() >= Duration::from_secs(1)) {
            *last = Some(Instant::now());
            drop(last);
            check_source(j)?;
        }
    }
    loop {
        if CANCEL.load(Ordering::SeqCst) {
            return Err(Stop::Cancelled);
        }
        let waiting = if PAUSED.load(Ordering::SeqCst) {
            Some(Wait::User)
        } else if crate::upkeep::gate().is_err() {
            Some(Wait::User)
        } else {
            target_wait(files)
        };
        set_status(|s| s.waiting = waiting);
        if waiting.is_none() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// Coarsest time a file system keeps for a file (FAT/exFAT: 2 s; HFS+ and many network shares: 1 s).
const TIME_GRAIN: std::time::Duration = std::time::Duration::from_secs(2);

/// Is the file at the target the copy of the source as it is now: same length, and not older than the source? The target's
/// drive may cut the time it was given (see [`TIME_GRAIN`]): a copy that is "older" by less than that is the same file,
/// or the last pass and every "go on" would copy everything again.
fn carried(len: u64, modified: Option<std::time::SystemTime>, target_len: u64, target_modified: Option<std::time::SystemTime>) -> bool {
    if target_len != len {
        return false;
    }
    match (modified, target_modified) {
        (Some(s), Some(t)) => t + TIME_GRAIN >= s,
        (None, _) => true,
        (Some(_), None) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("graineo-cmove-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn file(p: &Path, n: usize) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![7u8; n]).unwrap();
    }

    fn journal(from: &Path, to: &Path) -> Journal {
        Journal { from: Some(from.to_path_buf()), to: Some(to.to_path_buf()), to_parent: None, library_id: "x".into(), phase: Phase::Copy, bytes_total: 0, bytes_done: 0, fresh: true }
    }

    /// A journal without places: the gate has nothing to look at (plain folders are copied).
    fn plain() -> Journal {
        Journal { from: None, to: None, to_parent: None, library_id: "x".into(), phase: Phase::Copy, bytes_total: 0, bytes_done: 0, fresh: false }
    }

    #[test]
    fn tree_is_copied_checked_and_idempotent() {
        let d = tmp("tree");
        let (src, dst) = (d.join("src"), d.join("dst"));
        file(&src.join("a/1.jpg"), 100);
        file(&src.join("a/b/2.jpg"), 2000);
        file(&src.join("3.bin.part"), 5);
        let (mut files, mut last) = (0, Instant::now());
        let mut j = plain();
        assert!(copy_tree(&src, &dst, false, &mut files, &mut j, &mut last).is_ok());
        assert_eq!(files, 2);
        assert_eq!(std::fs::metadata(dst.join("a/b/2.jpg")).unwrap().len(), 2000);
        assert!(!dst.join("3.bin.part").exists());
        // the modification time stays (the LRU orders depend on it)
        let m = |p: PathBuf| std::fs::metadata(p).unwrap().modified().unwrap();
        assert_eq!(m(src.join("a/1.jpg")), m(dst.join("a/1.jpg")));
        // a delta pass copies only what changed
        file(&src.join("a/1.jpg"), 150);
        file(&src.join("new.jpg"), 10);
        let mut files = 0;
        copy_tree(&src, &dst, true, &mut files, &mut j, &mut last).unwrap();
        assert_eq!(std::fs::metadata(dst.join("a/1.jpg")).unwrap().len(), 150);
        assert!(dst.join("new.jpg").exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_source_that_cannot_be_read_is_an_error_not_empty() {
        let d = tmp("unreadable");
        let (src, dst) = (d.join("src"), d.join("dst"));
        file(&src.join("ok/1.jpg"), 10);
        let (mut files, mut last) = (0, Instant::now());
        let mut j = plain();
        // a folder that is not there is regular (emptied meanwhile), a file that vanished is skipped
        assert!(copy_tree(&d.join("nothing"), &dst, false, &mut files, &mut j, &mut last).is_ok());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file(&src.join("locked/2.jpg"), 10);
            std::fs::set_permissions(src.join("locked"), std::fs::Permissions::from_mode(0o000)).unwrap();
            let r = copy_tree(&src, &dst, false, &mut files, &mut j, &mut last);
            let v = verify_tree(&src, &dst, true);
            std::fs::set_permissions(src.join("locked"), std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(matches!(r, Err(Stop::Failed(_))), "{r:?}");
            assert!(v.is_err());
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_counter_check_finds_what_the_copy_lacks_and_ignores_side_files() {
        let d = tmp("verify");
        let (src, dst) = (d.join("src"), d.join("dst"));
        file(&src.join("a/1.jpg"), 100);
        file(&src.join("a/2.jpg.tmp"), 5);
        file(&src.join("a/3.jpg.part"), 5);
        assert!(verify_tree(&src, &dst, true).is_err(), "nothing copied yet");
        file(&dst.join("a/1.jpg"), 99);
        assert!(verify_tree(&src, &dst, true).is_err(), "another size");
        assert!(verify_tree(&src, &dst, false).is_ok(), "after the switch only that it is there");
        file(&dst.join("a/1.jpg"), 100);
        assert!(verify_tree(&src, &dst, true).is_ok(), "side files do not count");
        assert!(transient(Path::new("x.jpg.tmp")) && transient(Path::new("x.tmp123")) && transient(Path::new("x.turn")) && !transient(Path::new("x.jpg")));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_target_that_lost_its_identity_is_gone_outside_volumes_too() {
        let d = tmp("gone");
        let t = place::adopt(&d, "lib", false).unwrap();
        *TARGET_DEV.lock().unwrap() = crate::platform::device(&t);
        *TARGET_LOOKED.lock().unwrap() = None;
        assert!(!target_gone(&t));
        // unmounted: the folder (and its identity) is not there; or it is another drive
        *TARGET_LOOKED.lock().unwrap() = None;
        std::fs::remove_file(t.join(place::ID_FILE)).unwrap();
        assert!(target_gone(&t));
        *TARGET_DEV.lock().unwrap() = None;
        *TARGET_LOOKED.lock().unwrap() = None;
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn room_check_counts_the_minimum_free_space() {
        let min = crate::preview::min_free_default();
        assert_eq!(room_for(None, 5), Ok(()));
        assert_eq!(room_for(Some(10 + min), 10), Ok(()));
        assert_eq!(room_for(Some(9 + min), 10), Err(1));
    }

    #[test]
    fn journal_survives_a_round_trip_and_names_the_phase() {
        let j = Journal { from: None, to: Some(PathBuf::from("/x/graineo Cache")), to_parent: Some(PathBuf::from("/x")), library_id: "abc".into(), phase: Phase::Final, bytes_total: 9, bytes_done: 4, fresh: true };
        let text = serde_json::to_string(&j).unwrap();
        assert!(text.contains("\"phase\":\"final\""));
        assert_eq!(serde_json::from_str::<Journal>(&text).unwrap(), j);
    }

    #[test]
    fn cancelling_removes_only_a_fresh_target_with_identity() {
        let d = tmp("abandon");
        let fresh = place::adopt(&d, "lib", false).unwrap();
        file(&fresh.join("images/1.jpg"), 5);
        let mut j = journal(Path::new("/nowhere"), &fresh);
        // not fresh (was there before): stays
        j.fresh = false;
        abandon(&j);
        assert!(fresh.exists());
        // fresh but without the identity file: stays
        j.fresh = true;
        std::fs::remove_file(fresh.join(place::ID_FILE)).unwrap();
        abandon(&j);
        assert!(fresh.exists());
        // fresh with identity: gone
        std::fs::write(fresh.join(place::ID_FILE), serde_json::to_string(&place::Marker { format: 1, app: "graineo".into(), library_id: "lib".into(), created: "x".into() }).unwrap()).unwrap();
        abandon(&j);
        assert!(!fresh.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    /// A drive that cuts the time of a file (exFAT, HFS+, network shares) still has "the same file".
    #[test]
    fn a_copy_whose_time_the_drive_cut_counts_as_carried() {
        use std::time::{Duration, UNIX_EPOCH};
        let at = |ms: u64| Some(UNIX_EPOCH + Duration::from_millis(ms));
        assert!(carried(5, at(1_700_000_001_750), 5, at(1_700_000_001_750)));
        assert!(carried(5, at(1_700_000_001_750), 5, at(1_700_000_001_000)), "cut to the second");
        assert!(carried(5, at(1_700_000_001_750), 5, at(1_700_000_000_000)), "cut to two seconds");
        assert!(carried(5, at(1_700_000_001_750), 5, at(1_700_000_009_000)), "newer at the target");
        assert!(!carried(5, at(1_700_000_005_000), 5, at(1_700_000_001_000)), "the source was written again");
        assert!(!carried(5, at(1_700_000_001_750), 6, at(1_700_000_001_750)), "another length");
        // through the copy itself: a second pass over a tree whose target times were cut copies nothing
        let d = tmp("grain");
        let (from, to) = (d.join("a"), d.join("b"));
        file(&from.join("images/1.jpg"), 5);
        std::fs::create_dir_all(to.join("images")).unwrap();
        std::fs::copy(from.join("images/1.jpg"), to.join("images/1.jpg")).unwrap();
        let src = std::fs::metadata(from.join("images/1.jpg")).unwrap().modified().unwrap();
        let cut = UNIX_EPOCH + Duration::from_secs(src.duration_since(UNIX_EPOCH).unwrap().as_secs() / 2 * 2);
        std::fs::OpenOptions::new().write(true).open(to.join("images/1.jpg")).unwrap().set_modified(cut).unwrap();
        let m = std::fs::metadata(to.join("images/1.jpg")).unwrap();
        assert!(carried(5, Some(src), m.len(), m.modified().ok()));
        let _ = std::fs::remove_dir_all(d);
    }
}
