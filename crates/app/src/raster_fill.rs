//! Pending bitmap masks: a raster leaf pasted, transferred or synchronised onto another photo has no raster yet (its
//! name is empty); the rule (subject, people, sky, scene part, depth classes) computes it again there. Without this
//! module that happened only while the Masks tool showed exactly that photo; a photo that was never opened there
//! showed no effect of the mask in the grid, in Develop and in the export, silently.
//!
//! One owner for all of it:
//! - **Queue** (background thread, QoS utility, one photo at a time, asks the gate of [`library::upkeep`] and the
//!   memory state before each photo): photos whose saved settings hold a pending leaf ([`note_saved`] after each save,
//!   [`scan_library`] once at start). The photo on screen is not computed here but by the panel's own way
//!   ([`App::raster_fill_tick`] drives `subject_ui::update` in every tool); the queue leaves it alone until it
//!   leaves the screen.
//! - **Result**: the finished rasters are put into the pending leaves of the photo's settings as saved *now* (a leaf
//!   the user removed meanwhile is simply not there), saved through the usual way, recorded as the history step "Maske
//!   berechnet", and handed to the UI ([`take_done`]) so that an entry held in memory follows and its tile is rendered
//!   again.
//! - **The photo came on screen meanwhile**: its settings in memory may hold a change not saved yet. The result is
//!   then never written over them: only the rasters are named in the pending leaves of the settings in memory
//!   ([`Done`], [`fill_into`]), and the usual autosave and history follow.
//! - **Nothing found** (no sky, no module, no analysis on this system, failed): the leaf stays pending, the photo is
//!   remembered with what was tried (`State::skipped`) and not tried again in this session unless the wish changes.
//!   "Nothing found" alone is also kept across starts (`memory`, `<data>/raster-fill-tried.json`), with the wishes
//!   and the models that answered them.
//! - **Export** computes what the queue has not yet ([`start_export_fill`]) before the job goes to the engine and
//!   counts the photos that go out without their mask ([`take_without_mask`]).
//! - **Activity**: one row "Masken werden berechnet · n" with cancel ([`tasks`], [`cancel`]).
//!
//! Test aids (own data folder only): `GRAINEO_RASTER_FILL_TRACE=1` writes `raster-fill queue <n>`, `start <name>
//! <rule>`, `done <name> <ms>`, `skip <name> <reason>` to stderr; `GRAINEO_RASTER_FILL_STEP_MS=<ms>` makes every
//! photo take that much longer (to look at the row, to cancel).

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use develop::Settings;
use engine::jobs::Job;
use masks::{Document, Mask, RasterSource};
#[cfg(test)]
use masks::RasterData;

use crate::activity::{Rank, Task};
use crate::activity_row::Row;
use crate::analysis_progress as progress;
use crate::depth_ui::{self, What};
use crate::settings_group::Change;
use crate::subject_ui::{self, Analysis};
use crate::App;

#[path = "raster_fill_memory.rs"]
mod memory;

/// A photo or virtual copy (`Some(name)`).
pub(crate) type Key = (PathBuf, Option<String>);

/// What the rule of a pending leaf asks for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Want {
    /// subject or people (the system's image analysis)
    Analyse(segment::Kind),
    /// sky, a scene class, or depth with the depth rule of the leaf
    Scene(What, String),
}

impl Want {
    fn name(&self) -> String {
        match self {
            Want::Analyse(k) => format!("{k:?}").to_lowercase(),
            Want::Scene(What::Depth, _) => "depth".into(),
            Want::Scene(What::Sky, _) => "sky".into(),
            Want::Scene(What::Class(g), _) => g.key().into(),
        }
    }

    fn tool(&self) -> progress::Tool {
        match self {
            Want::Analyse(k) => subject_ui::tool_of(*k),
            Want::Scene(w, _) => depth_ui::progress_tool(*w),
        }
    }
}

/// What a finished computation holds, not yet in any photo's settings.
enum Found {
    Subject(Arc<Analysis>),
    Scene(depth_ui::Computed),
    /// a stand-in of the tests: `None` = nothing found
    #[cfg(test)]
    Fake(Want, Option<Arc<RasterData>>),
}

impl Found {
    fn found(&self) -> bool {
        match self {
            Found::Subject(a) => !a.masks.is_empty(),
            Found::Scene(c) => c.found(),
            #[cfg(test)]
            Found::Fake(_, d) => d.is_some(),
        }
    }

    /// Into the pending leaves of its rule; `false`: nothing changed (the leaf is gone, or was filled meanwhile).
    fn fill(&self, local: &mut Option<Document>, path: &Path) -> bool {
        match self {
            Found::Subject(a) => subject_ui::fill_pending(local, path, a),
            Found::Scene(c) => c.fill_pending(local),
            #[cfg(test)]
            Found::Fake(want, Some(data)) => {
                let before = local.clone();
                let id = masks::raster::remember(data.clone());
                if let Some(d) = local.as_mut() {
                    for l in &mut d.layers {
                        l.mask.visit_mut(&mut |m| {
                            if let Mask::Raster { raster, source, .. } = m {
                                if raster.is_empty() && want_of(source).as_ref() == Some(want) {
                                    *raster = id.clone();
                                }
                            }
                        });
                    }
                    d.settle_version();
                }
                *local != before
            }
            #[cfg(test)]
            Found::Fake(_, None) => false,
        }
    }
}

/// The rule of a leaf as a wish (`None`: no rule that computes on another photo).
fn want_of(source: &RasterSource) -> Option<Want> {
    match source {
        RasterSource::Subject { .. } | RasterSource::Person { .. } => subject_ui::kind_of(source).map(Want::Analyse),
        RasterSource::Depth { model, .. } => Some(Want::Scene(What::Depth, model.clone())),
        _ => depth_ui::what_of(source).map(|w| Want::Scene(w, depth_ui::STANDARD.into())),
    }
}

/// Can this system compute `want` for the photo at `path` right now (no module to load first, analysis available)?
fn computable(want: &Want, path: &Path) -> bool {
    #[cfg(test)]
    if let Some(seam) = SEAM.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return (seam.computable)(want);
    }
    match want {
        Want::Analyse(k) => segment::available(*k) != segment::Support::None,
        Want::Scene(w, model) => depth_ui::missing(*w, model, path).is_empty(),
    }
}

/// Does the document hold a leaf without a raster (whatever its rule)?
pub(crate) fn has_empty_leaf(doc: &Option<Document>) -> bool {
    let Some(d) = doc else { return false };
    let mut empty = false;
    for l in &d.layers {
        l.mask.visit(&mut |m| empty |= matches!(m, Mask::Raster { raster, .. } if raster.is_empty()));
    }
    empty
}

/// What the pending leaves of the document ask for and this system can compute, each wish once.
pub(crate) fn wants(doc: &Document, path: &Path) -> Vec<Want> {
    let mut out: Vec<Want> = Vec::new();
    for l in &doc.layers {
        l.mask.visit(&mut |m| {
            if let Mask::Raster { raster, source, .. } = m {
                if let Some(w) = want_of(source).filter(|_| raster.is_empty()) {
                    if !out.contains(&w) && computable(&w, path) {
                        out.push(w);
                    }
                }
            }
        });
    }
    out
}

fn signature(wants: &[Want]) -> String {
    format!("{wants:?}")
}

/// A photo whose masks were computed in the background, for the UI (its entry follows, its history step, its tile).
pub(crate) struct Done {
    pub key: Key,
    /// what was computed: for settings in memory that must not be replaced ([`fill_into`])
    found: Vec<Found>,
    /// what was written; `None`: the photo was on screen when the result came, nothing was saved
    pub stored: Option<Stored>,
}

/// The settings of a photo before and after its leaves were filled, as saved.
pub(crate) struct Stored {
    pub before: Settings,
    pub after: Settings,
    pub meta: engine::meta::Meta,
}

/// Name the rasters of `found` in the pending leaves of `local`; everything else in it stays. `false`: nothing changed.
fn fill_into(found: &[Found], local: &mut Option<Document>, path: &Path) -> bool {
    found.iter().fold(false, |c, f| f.fill(local, path) | c)
}

/// Must the result only be filled into the settings held in memory (instead of replacing them by the saved ones)?
/// Yes when the photo is on screen and nothing was saved, or what memory holds is not what the queue read (a change
/// of the user not saved yet). The view (before/after) does not count.
fn keeps_memory(on_screen: bool, memory: &Settings, read: Option<&Settings>) -> bool {
    let plain = |s: &Settings| Settings { view: develop::View::Developed, ..s.clone() };
    on_screen && read.is_none_or(|r| plain(memory) != plain(r))
}

/// Put `found` into the photo's settings as saved now and save them. `None`: nothing to fill there (the leaf is gone
/// or filled meanwhile), or not saved.
fn store(key: &Key, found: &[Found], photos: &dyn Photos, rasters_stored: &dyn Fn()) -> Option<Stored> {
    // the photo as saved now: a leaf the user removed or filled meanwhile is not there (or not pending) any more
    let (mut s, meta) = photos.load(key);
    let before = s.clone();
    if !fill_into(found, &mut s.local, &key.0) {
        return None;
    }
    // the leaves name rasters that are only written to the library in the background
    rasters_stored();
    match photos.save(key, &s, &meta) {
        Ok(()) => Some(Stored { before, after: s, meta }),
        Err(e) => {
            engine::log(&format!("pending masks {}: not saved: {e}", key.0.display()));
            None
        }
    }
}

// ─────────────────────────────────────────────── the work on one photo

/// The saved settings of photos, as the app reads and writes them (a stand-in in the tests).
trait Photos {
    fn load(&self, key: &Key) -> (Settings, engine::meta::Meta);
    fn save(&self, key: &Key, s: &Settings, meta: &engine::meta::Meta) -> Result<(), String>;
}

struct Saved;

impl Photos for Saved {
    fn load(&self, key: &Key) -> (Settings, engine::meta::Meta) {
        let (s, meta, _) = crate::sidecar::load_entry(&key.0, key.1.as_deref());
        (s, meta)
    }

    fn save(&self, key: &Key, s: &Settings, meta: &engine::meta::Meta) -> Result<(), String> {
        crate::sidecar::save_entry(&key.0, key.1.as_deref(), s, meta)
    }
}

/// How the work on one photo ended.
enum Outcome {
    /// nothing pending that this system can compute
    Nothing,
    Tried {
        /// the wishes that are still open afterwards (nothing found, failed): not tried again
        remaining: String,
        done: Option<Done>,
        /// cancelled: the wishes stay open for a later try
        stopped: bool,
        /// every wish still open was answered with "nothing found" (none failed): worth remembering across starts
        nothing_found: bool,
    },
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

/// Compute what one photo's pending leaves ask for and put it into the settings as saved now. `tried`: the wishes
/// this photo was tried with before (the same again: nothing to do). `on_screen`: is the photo shown now? Then
/// nothing is saved; the result goes to the UI, which fills the settings in memory.
fn process(key: &Key, photos: &dyn Photos, tried: Option<&str>, cancelled: &dyn Fn() -> bool, on_screen: &dyn Fn() -> bool, rasters_stored: &dyn Fn()) -> Outcome {
    let (settings, _) = photos.load(key);
    let name = file_name(&key.0);
    let asked = settings.local.as_ref().map(|d| wants(d, &key.0)).unwrap_or_default();
    if asked.is_empty() {
        trace(format!("skip {name} nothing to compute"));
        return Outcome::Nothing;
    }
    if tried == Some(signature(&asked).as_str()) {
        trace(format!("skip {name} tried before"));
        return Outcome::Nothing;
    }
    let _one_at_a_time = COMPUTE.lock().unwrap_or_else(|e| e.into_inner());
    let (mut found, mut stopped, mut failed) = (Vec::new(), false, false);
    for w in &asked {
        if cancelled() {
            stopped = true;
            break;
        }
        trace(format!("start {name} {}", w.name()));
        match compute(&key.0, &settings, w) {
            Ok(f) if f.found() => found.push(f),
            Ok(_) => trace(format!("skip {name} nothing found: {}", w.name())),
            Err(e) if progress::is_cancel(&e) => {
                stopped = true;
                break;
            }
            Err(e) => {
                failed = true;
                engine::log(&format!("pending masks {}: {}: {e}", key.0.display(), w.name()));
                trace(format!("skip {name} failed: {}", w.name()));
            }
        }
    }
    let mut remaining = signature(&asked);
    let mut done = None;
    if !found.is_empty() {
        if on_screen() {
            // the settings in memory may hold a change not saved yet: nothing is written past them
            trace(format!("hand over {name} on screen"));
            let mut local = settings.local.clone();
            fill_into(&found, &mut local, &key.0);
            remaining = signature(&local.as_ref().map(|d| wants(d, &key.0)).unwrap_or_default());
            done = Some(Done { key: key.clone(), found, stored: None });
        } else if let Some(stored) = store(key, &found, photos, rasters_stored) {
            remaining = signature(&stored.after.local.as_ref().map(|d| wants(d, &key.0)).unwrap_or_default());
            done = Some(Done { key: key.clone(), found, stored: Some(stored) });
        }
    }
    Outcome::Tried { remaining, done, stopped, nothing_found: !stopped && !failed }
}

/// Compute one wish for the photo (this thread; the result is in the library, not yet in any settings).
fn compute(path: &Path, settings: &Settings, want: &Want) -> Result<Found, String> {
    #[cfg(test)]
    {
        // the lock is not held while the stand-in runs (a panic in it must not poison the seam)
        let stand_in = SEAM.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|seam| seam.compute);
        if let Some(compute) = stand_in {
            return compute(path, want).map(|d| Found::Fake(want.clone(), d));
        }
    }
    let ticket = progress::begin(want.tool(), path, progress::DEVELOP);
    match want {
        Want::Analyse(k) => subject_ui::guarded("subject mask", || subject_ui::analyse(path, settings, *k, Some(&ticket))).map(|a| Found::Subject(Arc::new(a))),
        Want::Scene(w, model) => depth_ui::compute_stored(path, settings, *w, model, &ticket).map(Found::Scene),
    }
}

/// Test seam: stand-ins for the computation and for what this system can compute.
#[cfg(test)]
pub(crate) struct Seam {
    pub computable: fn(&Want) -> bool,
    pub compute: fn(&Path, &Want) -> Result<Option<Arc<RasterData>>, String>,
}

#[cfg(test)]
pub(crate) static SEAM: Mutex<Option<Seam>> = Mutex::new(None);

/// One computation at a time: the queue and the export share it.
static COMPUTE: Mutex<()> = Mutex::new(());

fn trace(line: String) {
    static ON: LazyLock<bool> = LazyLock::new(|| engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var_os("GRAINEO_RASTER_FILL_TRACE").is_some());
    if *ON {
        eprintln!("raster-fill {line}");
    }
}

// ─────────────────────────────────────────────── the queue

#[derive(Default)]
struct State {
    queue: VecDeque<Key>,
    running: Option<Key>,
    /// the photo on screen: its panel computes it
    shown: Option<Key>,
    /// photos tried in this session and the wishes still open after it
    skipped: HashMap<Key, String>,
    done: Vec<Done>,
    /// the photo that was running when the queue was cancelled: it stops at its next step. Bound to that photo, so
    /// that one queued afterwards is computed
    cancelled: Option<Key>,
    started: bool,
    /// "nothing found" of earlier starts was read into `skipped`
    remembered: bool,
}

impl State {
    /// The next waiting photo that is not on screen (it leaves the queue and runs).
    fn next(&mut self) -> Option<Key> {
        let i = self.queue.iter().position(|k| self.shown.as_ref() != Some(k))?;
        let key = self.queue.remove(i)?;
        self.running = Some(key.clone());
        Some(key)
    }

    fn add(&mut self, key: Key) -> bool {
        if self.running.as_ref() == Some(&key) || self.queue.contains(&key) {
            return false;
        }
        self.queue.push_back(key);
        true
    }

    /// Stop: the waiting photos leave the queue; returns the running one, which stops at its next step.
    fn cancel(&mut self) -> Option<Key> {
        self.queue.clear();
        self.cancelled = self.running.clone();
        self.running.clone()
    }

    fn is_cancelled(&self, key: &Key) -> bool {
        self.cancelled.as_ref() == Some(key)
    }

    /// The running photo ended (done, stopped or given back to the queue).
    fn finish(&mut self) {
        if self.cancelled == self.running {
            self.cancelled = None;
        }
        self.running = None;
    }

    /// What earlier starts found nothing for (once; what this session tried already wins).
    fn remember(&mut self) {
        if !std::mem::replace(&mut self.remembered, true) {
            for (k, v) in memory::load() {
                self.skipped.entry(k).or_insert(v);
            }
        }
    }

    /// Photos waiting or running that are not on screen.
    fn open(&self) -> usize {
        self.queue.iter().filter(|k| self.shown.as_ref() != Some(k)).count() + usize::from(self.running.is_some())
    }
}

static STATE: LazyLock<(Mutex<State>, Condvar)> = LazyLock::new(|| (Mutex::new(State::default()), Condvar::new()));
static CTX: Mutex<Option<egui::Context>> = Mutex::new(None);

fn state() -> MutexGuard<'static, State> {
    STATE.0.lock().unwrap_or_else(|e| e.into_inner())
}

fn repaint() {
    if let Some(c) = CTX.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        c.request_repaint();
    }
}

/// A photo's settings were saved: queue it when they hold a pending leaf this system can compute and it was not tried
/// with the same wishes already.
pub(crate) fn note_saved(path: &Path, copy: Option<&str>, s: &Settings) {
    if !has_empty_leaf(&s.local) {
        return;
    }
    let Some(doc) = &s.local else { return };
    let wants = wants(doc, path);
    if wants.is_empty() {
        return;
    }
    let key = (path.to_path_buf(), copy.map(str::to_string));
    let tried = {
        let mut g = state();
        g.remember();
        g.skipped.get(&key).is_some_and(|tried| *tried == signature(&wants))
    };
    if tried {
        return;
    }
    enqueue(key);
}

fn enqueue(key: Key) {
    let start = {
        let mut g = state();
        if !g.add(key) {
            return;
        }
        trace(format!("queue {}", g.queue.len() + usize::from(g.running.is_some())));
        !std::mem::replace(&mut g.started, true)
    };
    if start && sysdirs::thread::Builder::new().name("raster-fill".into()).spawn(worker).is_err() {
        state().started = false;
    }
    STATE.1.notify_all();
    repaint();
}

/// Queue the photos of the library whose saved settings hold a pending leaf (once at start, quiet).
pub(crate) fn scan_library() {
    let scan = || {
        pools::platform::set_priority(pools::platform::Priority::Utility);
        trace("scan start".into());
        let photos = library::store::pending_raster_photos();
        trace(format!("scan {}", photos.len()));
        for (path, copy) in photos {
            enqueue((path, copy));
        }
    };
    let _ = sysdirs::thread::Builder::new().name("raster-fill-scan".into()).spawn(scan);
}

/// The photo on screen (its panel computes it; the queue skips it).
pub(crate) fn set_shown(key: Option<Key>) {
    let mut g = state();
    if g.shown != key {
        g.shown = key;
        STATE.1.notify_all();
    }
}

/// The panel's own way ended for the photo on screen without filling every pending leaf (cancelled, nothing found,
/// failed): the queue does not try again.
fn note_tried_on_screen(key: &Key, doc: &Document) {
    let sig = signature(&wants(doc, &key.0));
    state().skipped.insert(key.clone(), sig);
}

/// Stop: the waiting photos leave the queue, the running one stops at its next step. They are queued again by the
/// next save with a pending leaf or at the next start.
pub(crate) fn cancel() {
    let running = state().cancel();
    if let Some((path, _)) = running {
        use progress::Tool;
        progress::cancel(&path, &[Tool::Subject, Tool::Person, Tool::Depth, Tool::Sky, Tool::Classes]);
    }
    STATE.1.notify_all();
    repaint();
}

fn cancelled(key: &Key) -> bool {
    state().is_cancelled(key)
}

/// The queue's thread: one photo after the other, only when nothing else holds the analysis and the background work
/// is not paused.
fn worker() {
    pools::platform::set_priority(pools::platform::Priority::Utility);
    loop {
        let key = {
            let (_, cv) = &*STATE;
            let mut g = state();
            loop {
                if let Some(k) = g.next() {
                    break k;
                }
                g = cv.wait_timeout(g, Duration::from_millis(500)).unwrap_or_else(|e| e.into_inner()).0;
            }
        };
        let proceed = wait_for_room(&key);
        if proceed {
            let t = sysdirs::clock::Instant::now();
            let tried = {
                let mut g = state();
                g.remember();
                g.skipped.get(&key).cloned()
            };
            let on_screen = || state().shown.as_ref() == Some(&key);
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| process(&key, &Saved, tried.as_deref(), &|| cancelled(&key), &on_screen, &wait_for_stored)));
            match r {
                Ok(Outcome::Tried { remaining, done, stopped, nothing_found }) => {
                    if done.is_some() {
                        trace(format!("done {} {}", file_name(&key.0), t.elapsed().as_millis()));
                    }
                    // across starts only "nothing found" counts (a failure is tried again at the next start)
                    if !stopped {
                        let keep = (nothing_found && remaining != signature(&[])).then(|| remaining.clone());
                        memory::note(&key, keep.as_deref());
                    }
                    let mut g = state();
                    if !stopped {
                        g.skipped.insert(key.clone(), remaining);
                    }
                    if let Some(d) = done {
                        g.done.push(d);
                    }
                }
                Ok(Outcome::Nothing) => {}
                Err(_) => engine::log(&format!("pending masks {}: panic", key.0.display())),
            }
        }
        state().finish();
        repaint();
    }
}

/// Wait until the photo may be computed: background work not paused, no other analysis running, memory not short.
/// `false`: it was cancelled or came on screen meanwhile (then it waits for its panel).
fn wait_for_room(key: &Key) -> bool {
    let ms: u64 = engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var("GRAINEO_RASTER_FILL_STEP_MS").ok()).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
    let mut waited = 0;
    loop {
        if cancelled(key) {
            return false;
        }
        if state().shown.as_ref() == Some(key) {
            let mut g = state();
            g.queue.push_back(key.clone());
            return false;
        }
        let busy = library::upkeep::gate().is_err() || subject_ui::analysing() || depth_ui::busy() || crate::perf_mode::memory_short();
        if !busy && waited >= ms {
            return true;
        }
        let slice = if busy { 300 } else { (ms - waited).min(100) };
        std::thread::sleep(Duration::from_millis(slice));
        if !busy {
            waited += slice;
        }
    }
}

/// Rasters made by the leaves' computation are written to the library in the background: the settings name them only
/// once they are there.
fn wait_for_stored() {
    for _ in 0..400 {
        if !subject_ui::storing() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The results waiting for the UI.
pub(crate) fn take_done() -> Vec<Done> {
    std::mem::take(&mut state().done)
}

/// The row of the activity list while masks are computed in the background ([`Rank::Masks`]).
pub(crate) fn tasks() -> Vec<Task> {
    let n = state().open();
    if n == 0 {
        return Vec::new();
    }
    let mut row = Row::new(crate::tr("Masken werden berechnet")).left(n);
    if library::upkeep::paused() {
        row = row.paused();
    }
    vec![Task::new(Rank::Masks, crate::trf!("Masken werden berechnet · {n}", n = n)).with_row(row)]
}

// ─────────────────────────────────────────────── the export

/// The export job while its photos get their masks (one at a time), and the order's own stop flag: the global
/// `EXPORT_CANCEL` is reset when the next order starts, which can happen while this thread still computes the masks of
/// the cancelled one.
static EXPORT: Mutex<Option<(Receiver<(Job, Filled)>, Arc<AtomicBool>)>> = Mutex::new(None);

/// How the mask step of an export ended: photos that still go out with an unfilled leaf, or the photo whose
/// computation panicked (the order fails: such a photo is never exported without its local corrections).
pub(crate) type Filled = Result<usize, PathBuf>;
/// Photos of the last export that went out without their mask.
static WITHOUT_MASK: AtomicUsize = AtomicUsize::new(0);

pub(crate) enum ExportPoll {
    /// no export waits for masks
    Idle,
    Waiting,
    /// the job with every computable mask in its photos' settings
    Done(Job),
    /// the computation of this photo's masks panicked
    Failed(PathBuf),
}

/// Before an export job goes to the engine: its photos with a pending leaf get their masks, computed here in a helper
/// thread (the UI goes on). Returns the job at once when none has one; otherwise `None` and [`poll_export_fill`]
/// hands it back.
pub(crate) fn start_export_fill(ctx: &egui::Context, job: Job) -> Option<Job> {
    WITHOUT_MASK.store(0, Ordering::SeqCst);
    let pending = matches!(&job, Job::Export { items, .. } if items.iter().any(|(_, s, ..)| has_empty_leaf(&s.local)));
    if !pending {
        return Some(job);
    }
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    let shared = Arc::new(Mutex::new(Some(job)));
    let taken = shared.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let own_stop = stop.clone();
    let spawned = sysdirs::thread::Builder::new().name("export-masks".into()).spawn(move || {
        let Some(mut job) = taken.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fill_export_job(&mut job, &own_stop)));
        // a panic outside the per-photo guard: the photo is not known, so the first one that still waits for its mask is named
        let r = r.unwrap_or_else(|_| Err(first_pending(&job)));
        let _ = tx.send((job, r));
        ctx.request_repaint();
    });
    if spawned.is_err() {
        // no thread: the photos go out as they are
        return shared.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
    *EXPORT.lock().unwrap_or_else(|e| e.into_inner()) = Some((rx, stop));
    None
}

/// The first photo of the job whose settings still have a pending leaf (empty path: none).
fn first_pending(job: &Job) -> PathBuf {
    match job {
        Job::Export { items, .. } => items.iter().find(|(_, s, ..)| has_empty_leaf(&s.local)).map(|(p, ..)| p.clone()).unwrap_or_default(),
        _ => PathBuf::new(),
    }
}

/// Fill the pending leaves of the job's photos until `stop` (the order's own flag) or the global cancel says so.
fn fill_export_job(job: &mut Job, stop: &AtomicBool) -> Filled {
    let Job::Export { items, .. } = job else { return Ok(0) };
    fill_all(items.iter_mut().map(|(path, st, ..)| (path.as_path(), st)), stop)
}

/// [`fill_export_job`] on the photos' paths and settings: returns how many photos still go out with an unfilled leaf,
/// or the photo whose computation panicked (its settings are as they were).
fn fill_all<'a>(photos: impl Iterator<Item = (&'a Path, &'a mut Settings)>, stop: &AtomicBool) -> Filled {
    let mut without = 0;
    for (path, st) in photos {
        if !has_empty_leaf(&st.local) {
            continue;
        }
        if !stop.load(Ordering::SeqCst) && !engine::jobs::EXPORT_CANCEL.load(Ordering::SeqCst) {
            // a panic loses nothing: the photo's settings are only changed when its masks are all there
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fill_settings(path, st))).is_err() {
                engine::log(&format!("export masks {}: the computation panicked", path.display()));
                return Err(path.to_path_buf());
            }
        }
        if has_empty_leaf(&st.local) {
            without += 1;
        }
    }
    Ok(without)
}

/// Compute the pending leaves of `st` (the photo at `path`) and name the rasters in it; what cannot be computed stays.
/// `st` is changed only at the end (a panic in between leaves it as it was).
fn fill_settings(path: &Path, st: &mut Settings) {
    let Some(doc) = st.local.as_ref() else { return };
    let wants = wants(doc, path);
    if wants.is_empty() {
        return;
    }
    let name = file_name(path);
    let _one_at_a_time = COMPUTE.lock().unwrap_or_else(|e| e.into_inner());
    let mut local = st.local.clone();
    for w in &wants {
        trace(format!("start {name} {} (export)", w.name()));
        match compute(path, st, w) {
            Ok(f) if f.found() => {
                f.fill(&mut local, path);
            }
            Ok(_) => trace(format!("skip {name} nothing found: {}", w.name())),
            Err(e) => {
                engine::log(&format!("export masks {}: {}: {e}", path.display(), w.name()));
                trace(format!("skip {name} failed: {}", w.name()));
            }
        }
    }
    st.local = local;
}

/// Once per frame: is the export's mask step done?
pub(crate) fn poll_export_fill() -> ExportPoll {
    let mut g = EXPORT.lock().unwrap_or_else(|e| e.into_inner());
    let Some((rx, _)) = g.as_ref() else { return ExportPoll::Idle };
    match rx.try_recv() {
        Ok((job, Ok(without))) => {
            *g = None;
            WITHOUT_MASK.store(without, Ordering::SeqCst);
            ExportPoll::Done(job)
        }
        Ok((_, Err(path))) => {
            *g = None;
            ExportPoll::Failed(path)
        }
        Err(TryRecvError::Empty) => ExportPoll::Waiting,
        Err(TryRecvError::Disconnected) => {
            *g = None;
            ExportPoll::Idle
        }
    }
}

/// The export was cancelled while its photos wait for masks: the thread stops before its next photo and the result is
/// thrown away.
pub(crate) fn drop_export_fill() {
    if let Some((_, stop)) = EXPORT.lock().unwrap_or_else(|e| e.into_inner()).take() {
        stop.store(true, Ordering::SeqCst);
    }
}

pub(crate) fn export_filling() -> bool {
    EXPORT.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// How many photos of the export that just ended went out without their mask (and forgets it).
pub(crate) fn take_without_mask() -> usize {
    WITHOUT_MASK.swap(0, Ordering::SeqCst)
}

// ─────────────────────────────────────────────── the UI side

/// Seconds after the start before the library is searched for pending masks.
const SCAN_AFTER: f64 = 6.0;

impl App {
    /// Every frame, in every tool: the photo on screen is computed by the panel's own way (so a pasted mask fills
    /// when the photo is shown, whatever tool is open); results of the queue reach the entries; once after the start
    /// the library is searched.
    pub(crate) fn raster_fill_tick(&mut self, ctx: &egui::Context) {
        static CTX_SET: AtomicBool = AtomicBool::new(false);
        if !CTX_SET.swap(true, Ordering::Relaxed) {
            *CTX.lock().unwrap_or_else(|e| e.into_inner()) = Some(ctx.clone());
        }
        static SCANNED: AtomicBool = AtomicBool::new(false);
        static TICKED: AtomicBool = AtomicBool::new(false);
        if !TICKED.swap(true, Ordering::Relaxed) {
            trace("tick".into());
        }
        if ctx.input(|i| i.time) > SCAN_AFTER && !SCANNED.swap(true, Ordering::Relaxed) {
            scan_library();
        }
        let shown = self.current.as_ref().map(|c| c.index).filter(|&i| i < self.entries.len());
        set_shown(shown.map(|i| (self.entries[i].path.clone(), self.entries[i].copy.clone())));
        for d in take_done() {
            self.raster_fill_done(d);
        }
        let Some(i) = shown.filter(|&i| has_empty_leaf(&self.entries[i].settings.local)) else { return };
        let path = self.entries[i].path.clone();
        let request = subject_ui::update(&mut self.entries[i].settings.local, &path);
        // the panel's way ended without a raster (cancelled, nothing found, failed): not tried again from the queue
        if request.is_none() && (subject_ui::message(&path).is_some() || subject_ui::failure(&path).is_some()) {
            if let Some(doc) = &self.entries[i].settings.local {
                note_tried_on_screen(&(path.clone(), self.entries[i].copy.clone()), doc);
            }
        }
        self.start_mask_request(ctx, i, &path, request);
    }

    /// A photo of the queue got its masks: its step in the history, its entry (if the list holds it) takes the new
    /// settings and gets a new tile. The photo on screen with settings the queue did not read (a change not saved yet)
    /// keeps them: only the rasters are named in its pending leaves, autosave and history follow as for any change.
    fn raster_fill_done(&mut self, d: Done) {
        let held = self.entries.iter().position(|e| e.path == d.key.0 && e.copy == d.key.1);
        if let Some(i) = held.filter(|&i| self.entries[i].loaded) {
            let on_screen = self.current_entry() == Some(i);
            if keeps_memory(on_screen, &self.entries[i].settings, d.stored.as_ref().map(|s| &s.before)) {
                fill_into(&d.found, &mut self.entries[i].settings.local, &d.key.0);
                return;
            }
        }
        // handed over unsaved for a photo that left the screen again: saved now
        let Some(stored) = d.stored.or_else(|| store(&d.key, &d.found, &Saved, &wait_for_stored)) else { return };
        let cmd = crate::history::Command::new(crate::history::Hint::mask_computed());
        let located = library::store::locate(&d.key.0);
        match (held, located) {
            (Some(i), _) => self.history_command(i, &stored.before, &stored.after, &cmd, false),
            (None, Some((file, _))) => library::store::command_step(file, d.key.1.as_deref(), &crate::history::value(&stored.before), &crate::history::value(&stored.after), cmd.hint.kind, &cmd.hint.label, cmd.id, false),
            (None, None) => {}
        }
        if let Some((file, _)) = located {
            library::store::send_history_of(file, d.key.1.as_deref());
        }
        if let Some(i) = held {
            let change = Change { image: self.entries[i].image, copy: d.key.1.clone(), before: stored.before, after: stored.after };
            self.multi_block(&[(change, stored.meta)]);
        }
    }

    /// Before an export job goes to the engine: photos with a pending leaf get their masks first (helper thread).
    pub(crate) fn export_masks_then(&mut self, job: Job) {
        if let Some(job) = start_export_fill(&self.egui_ctx, job) {
            self.export_dispatch(job);
        } else if export_filling() {
            self.export_status = crate::tr("Masken werden berechnet …").into();
        }
    }

    /// Once per frame: the export's mask step is done, the job goes on.
    pub(crate) fn poll_export_masks(&mut self) {
        if !export_filling() {
            return;
        }
        if engine::jobs::EXPORT_CANCEL.load(Ordering::SeqCst) {
            drop_export_fill();
            self.export_order_cancelled();
            return;
        }
        match poll_export_fill() {
            ExportPoll::Done(job) => self.export_dispatch(job),
            ExportPoll::Failed(path) => self.export_masks_failed(path),
            ExportPoll::Idle | ExportPoll::Waiting => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use masks::{Adjustments, Instances, Layer};
    use std::cell::RefCell;

    /// Tests share the seam and the memory of rasters: one after the other.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn leaf(source: RasterSource) -> Layer {
        Layer::new(Mask::Raster { raster: String::new(), source, feather: 0.0, range: None, edge: 0.0 }, Adjustments::default())
    }

    fn doc(sources: Vec<RasterSource>) -> Document {
        let mut d = Document { version: 3, layers: sources.into_iter().map(leaf).collect() };
        d.settle_version();
        d
    }

    fn subject() -> RasterSource {
        RasterSource::Subject { instances: Instances::All }
    }

    fn sky() -> RasterSource {
        RasterSource::Scene { part: "sky".into() }
    }

    fn data(v: u8) -> Arc<RasterData> {
        Arc::new(RasterData { width: 2, height: 2, data: vec![v; 4] })
    }

    fn seam(computable: fn(&Want) -> bool, compute: fn(&Path, &Want) -> Result<Option<Arc<RasterData>>, String>) {
        *SEAM.lock().unwrap() = Some(Seam { computable, compute });
    }

    /// Photos in memory.
    struct Mem(RefCell<HashMap<Key, Settings>>);

    impl Mem {
        fn with(keys: &[(&str, Vec<RasterSource>)]) -> Mem {
            Mem(RefCell::new(keys.iter().map(|(n, s)| ((PathBuf::from(n), None), Settings { local: Some(doc(s.clone())), ..Settings::default() })).collect()))
        }
        fn raster_names(&self, name: &str) -> Vec<String> {
            let g = self.0.borrow();
            masks::raster::ids(g[&(PathBuf::from(name), None)].local.as_ref().unwrap())
        }
    }

    impl Photos for Mem {
        fn load(&self, key: &Key) -> (Settings, engine::meta::Meta) {
            (self.0.borrow().get(key).cloned().unwrap_or_default(), engine::meta::Meta::default())
        }
        fn save(&self, key: &Key, s: &Settings, _: &engine::meta::Meta) -> Result<(), String> {
            self.0.borrow_mut().insert(key.clone(), s.clone());
            Ok(())
        }
    }

    fn key(n: &str) -> Key {
        (PathBuf::from(n), None)
    }

    fn all_computable(_: &Want) -> bool {
        true
    }

    #[test]
    fn a_queue_fills_every_pending_photo_and_only_those() {
        let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        seam(all_computable, |_, _| Ok(Some(data(200))));
        let mem = Mem::with(&[("/p/a.jpg", vec![subject()]), ("/p/b.jpg", vec![sky()]), ("/p/c.jpg", vec![subject(), sky()])]);
        for n in ["/p/a.jpg", "/p/b.jpg", "/p/c.jpg"] {
            match process(&key(n), &mem, None, &|| false, &|| false, &|| {}) {
                Outcome::Tried { done: Some(Done { stored: Some(d), .. }), stopped: false, .. } => assert!(!has_empty_leaf(&d.after.local) && has_empty_leaf(&d.before.local), "{n}"),
                _ => panic!("{n} not filled"),
            }
            assert!(mem.raster_names(n).iter().all(|r| !r.is_empty()), "{n}: every leaf names its raster");
        }
        // nothing pending: nothing to do, nothing written
        assert!(matches!(process(&key("/p/a.jpg"), &mem, None, &|| false, &|| false, &|| {}), Outcome::Nothing));
        *SEAM.lock().unwrap() = None;
    }

    #[test]
    fn nothing_found_stays_pending_and_is_remembered_with_its_wishes() {
        let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        // the sky is not found, the subject is
        seam(all_computable, |_, w| Ok(matches!(w, Want::Analyse(_)).then(|| data(9))));
        let mem = Mem::with(&[("/p/a.jpg", vec![subject(), sky()])]);
        let Outcome::Tried { remaining, done: Some(Done { stored: Some(d), .. }), nothing_found, .. } = process(&key("/p/a.jpg"), &mem, None, &|| false, &|| false, &|| {}) else { panic!("not tried") };
        assert!(nothing_found, "no wish failed");
        assert!(has_empty_leaf(&d.after.local), "the sky leaf stays pending");
        assert!(remaining.contains("Sky"), "{remaining}");
        assert!(!remaining.contains("Analyse"), "the subject is done: {remaining}");
        // the saved settings with the same pending leaf are not queued again with these wishes
        let after = d.after.local.as_ref().unwrap();
        assert_eq!(signature(&wants(after, Path::new("/p/a.jpg"))), remaining);
        *SEAM.lock().unwrap() = None;
    }

    #[test]
    fn a_leaf_the_user_removed_meanwhile_is_not_written_back() {
        let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        seam(all_computable, |_, _| Ok(Some(data(77))));
        let mem = Mem::with(&[("/p/a.jpg", vec![subject()])]);
        // while the photo is computed the user deletes the mask: the next load of the settings has none
        let removed = RefCell::new(false);
        struct Racing<'a>(&'a Mem, &'a RefCell<bool>);
        impl Photos for Racing<'_> {
            fn load(&self, key: &Key) -> (Settings, engine::meta::Meta) {
                let first = !*self.1.borrow();
                let r = self.0.load(key);
                if first {
                    *self.1.borrow_mut() = true;
                    self.0 .0.borrow_mut().get_mut(key).unwrap().local = None;
                }
                r
            }
            fn save(&self, key: &Key, s: &Settings, m: &engine::meta::Meta) -> Result<(), String> {
                self.0.save(key, s, m)
            }
        }
        let out = process(&key("/p/a.jpg"), &Racing(&mem, &removed), None, &|| false, &|| false, &|| {});
        assert!(matches!(out, Outcome::Tried { done: None, .. }), "nothing is written for a removed leaf");
        assert!(mem.0.borrow()[&key("/p/a.jpg")].local.is_none());
        *SEAM.lock().unwrap() = None;
    }

    #[test]
    fn cancelling_stops_before_the_next_wish_and_keeps_the_leaves_open() {
        let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        seam(all_computable, |_, _| Ok(Some(data(1))));
        let mem = Mem::with(&[("/p/a.jpg", vec![subject(), sky()])]);
        let Outcome::Tried { done, stopped, .. } = process(&key("/p/a.jpg"), &mem, None, &|| true, &|| false, &|| {}) else { panic!() };
        assert!(stopped && done.is_none());
        assert!(has_empty_leaf(&mem.0.borrow()[&key("/p/a.jpg")].local));
        *SEAM.lock().unwrap() = None;
    }

    #[test]
    fn what_this_system_cannot_compute_is_not_wished() {
        let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        seam(|w| matches!(w, Want::Scene(What::Sky, _)), |_, _| Ok(None));
        let d = doc(vec![subject(), sky(), RasterSource::Painted, RasterSource::Click { points: vec![[0.5, 0.5, 1.0]], rect: None }]);
        assert_eq!(wants(&d, Path::new("/p/a.jpg")), vec![Want::Scene(What::Sky, depth_ui::STANDARD.into())], "only the sky; painted and clicked leaves never");
        *SEAM.lock().unwrap() = None;
    }

    #[test]
    fn the_queue_skips_the_photo_on_screen_and_gives_it_up_when_it_leaves() {
        let mut s = State::default();
        for n in ["a", "b", "c"] {
            assert!(s.add(key(n)));
        }
        assert!(!s.add(key("b")), "no duplicates");
        s.shown = Some(key("a"));
        assert_eq!(s.next(), Some(key("b")));
        assert_eq!(s.open(), 2, "the running one and c; a is on screen");
        assert_eq!(s.next(), Some(key("c")));
        assert_eq!(s.next(), None, "only the photo on screen is left");
        s.shown = None;
        assert_eq!(s.next(), Some(key("a")));
    }

    /// Finding 1: the photo came on screen while its masks were computed and the user changed a slider there (not
    /// saved yet). Nothing is saved past the settings in memory, and the result only names the rasters in them.
    #[test]
    fn a_photo_that_came_on_screen_keeps_its_unsaved_change() {
        let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        seam(all_computable, |_, _| Ok(Some(data(55))));
        let mem = Mem::with(&[("/p/a.jpg", vec![subject(), sky()])]);
        let read = mem.load(&key("/p/a.jpg")).0;
        let Outcome::Tried { done: Some(d), remaining, .. } = process(&key("/p/a.jpg"), &mem, None, &|| false, &|| true, &|| {}) else { panic!("not tried") };
        assert!(d.stored.is_none(), "nothing is saved for the photo on screen");
        assert!(has_empty_leaf(&mem.0.borrow()[&key("/p/a.jpg")].local), "the saved settings are untouched");
        assert_eq!(remaining, signature(&[]), "nothing stays open");
        // the settings in memory: the user's change, not saved
        let mut memory = Settings { exposure: 0.7, ..read.clone() };
        assert!(keeps_memory(true, &memory, None));
        assert!(fill_into(&d.found, &mut memory.local, Path::new("/p/a.jpg")));
        assert!(!has_empty_leaf(&memory.local), "the leaves name their rasters");
        assert_eq!(memory.exposure, 0.7, "the change is kept");
        *SEAM.lock().unwrap() = None;
    }

    #[test]
    fn memory_is_replaced_only_when_it_is_what_the_queue_read() {
        let read = Settings { local: Some(doc(vec![sky()])), ..Settings::default() };
        let changed = Settings { exposure: 0.3, ..read.clone() };
        let other_view = Settings { view: develop::View::Clipping, ..read.clone() };
        assert!(!keeps_memory(true, &read, Some(&read)), "unchanged on screen: the saved result replaces it");
        assert!(!keeps_memory(true, &other_view, Some(&read)), "the view does not count");
        assert!(keeps_memory(true, &changed, Some(&read)), "changed on screen: only the rasters go in");
        assert!(keeps_memory(true, &read, None), "nothing was saved: memory is filled");
        assert!(!keeps_memory(false, &changed, Some(&read)), "not on screen: memory holds nothing unsaved");
    }

    /// A photo handed over unsaved that left the screen again is saved from the same result.
    #[test]
    fn a_result_handed_over_unsaved_can_be_stored_later() {
        let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        seam(all_computable, |_, _| Ok(Some(data(56))));
        let mem = Mem::with(&[("/p/a.jpg", vec![sky()])]);
        let Outcome::Tried { done: Some(d), .. } = process(&key("/p/a.jpg"), &mem, None, &|| false, &|| true, &|| {}) else { panic!("not tried") };
        let stored = store(&d.key, &d.found, &mem, &|| {}).expect("stored");
        assert!(has_empty_leaf(&stored.before.local) && !has_empty_leaf(&stored.after.local));
        assert!(!has_empty_leaf(&mem.0.borrow()[&key("/p/a.jpg")].local));
        *SEAM.lock().unwrap() = None;
    }

    /// Finding 2: a cancel stops the running photo only; one queued afterwards is computed.
    #[test]
    fn a_cancel_is_bound_to_the_running_photo() {
        let mut s = State::default();
        s.add(key("a"));
        s.add(key("b"));
        assert_eq!(s.next(), Some(key("a")));
        assert_eq!(s.cancel(), Some(key("a")));
        assert!(s.queue.is_empty() && s.is_cancelled(&key("a")));
        // queued while the cancelled photo still stops
        assert!(s.add(key("c")));
        assert!(!s.is_cancelled(&key("c")), "the new photo is not cancelled");
        s.finish();
        assert!(!s.is_cancelled(&key("a")), "the cancel ends with its photo");
        assert_eq!(s.next(), Some(key("c")));
        // nothing running: a cancel leaves nothing behind
        s.finish();
        assert_eq!(s.cancel(), None);
        assert!(s.add(key("d")) && !s.is_cancelled(&key("d")));
    }

    /// Finding 3: a photo tried before with the same wishes is not computed again; with other wishes it is. Only
    /// "nothing found" is worth keeping across starts, a failure is not.
    #[test]
    fn what_was_tried_before_is_not_computed_again() {
        let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        CALLS.store(0, Ordering::SeqCst);
        seam(all_computable, |_, _| {
            CALLS.fetch_add(1, Ordering::SeqCst);
            Ok(None)
        });
        let mem = Mem::with(&[("/p/a.jpg", vec![sky()])]);
        let Outcome::Tried { remaining, done: None, nothing_found: true, .. } = process(&key("/p/a.jpg"), &mem, None, &|| false, &|| false, &|| {}) else { panic!("not tried") };
        assert_eq!(CALLS.load(Ordering::SeqCst), 1);
        assert!(matches!(process(&key("/p/a.jpg"), &mem, Some(&remaining), &|| false, &|| false, &|| {}), Outcome::Nothing));
        assert_eq!(CALLS.load(Ordering::SeqCst), 1, "not computed again");
        assert!(matches!(process(&key("/p/a.jpg"), &mem, Some("[other]"), &|| false, &|| false, &|| {}), Outcome::Tried { .. }), "other wishes: tried");
        seam(all_computable, |_, _| Err("model".into()));
        assert!(matches!(process(&key("/p/a.jpg"), &mem, None, &|| false, &|| false, &|| {}), Outcome::Tried { nothing_found: false, .. }), "a failure is not remembered across starts");
        *SEAM.lock().unwrap() = None;
    }

    static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static STOP: AtomicBool = AtomicBool::new(false);

    /// The order's own stop flag ends the mask step although the global cancel was reset meanwhile (the next order
    /// started): no further photo is computed, the thread does not run on for a cancelled order.
    #[test]
    fn the_own_stop_flag_ends_the_mask_step_when_the_global_cancel_was_reset() {
        let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        CALLS.store(0, Ordering::SeqCst);
        STOP.store(false, Ordering::SeqCst);
        seam(|_| true, |_, _| {
            CALLS.fetch_add(1, Ordering::SeqCst);
            // the order is cancelled while its first photo is computed, and the next order resets the global flag
            STOP.store(true, Ordering::SeqCst);
            engine::jobs::EXPORT_CANCEL.store(false, Ordering::SeqCst);
            Ok(Some(data(1)))
        });
        let mut sets: Vec<Settings> = (0..4).map(|_| Settings { local: Some(doc(vec![sky()])), ..Settings::default() }).collect();
        let paths: Vec<PathBuf> = (0..4).map(|i| PathBuf::from(format!("/p/stop-{i}.jpg"))).collect();
        let result = fill_all(paths.iter().map(|p| p.as_path()).zip(sets.iter_mut()), &STOP);
        assert_eq!(result, Ok(3), "the other three go out unfilled (the order is dropped anyway)");
        assert_eq!(CALLS.load(Ordering::SeqCst), 1, "only the first photo was computed");
        *SEAM.lock().unwrap() = None;
    }

    /// A computation that panics fails the order with that photo (it is never exported without its local
    /// corrections), and the photo's settings are as they were.
    #[test]
    fn a_panic_in_the_computation_fails_the_photo_and_keeps_its_settings() {
        let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        seam(|_| true, |path, _| if path.ends_with("bad.jpg") { panic!("model") } else { Ok(Some(data(2))) });
        let mk = || Settings { local: Some(doc(vec![sky()])), ..Settings::default() };
        let (mut a, mut b) = (mk(), mk());
        let before = b.local.clone();
        let paths = [PathBuf::from("/p/good.jpg"), PathBuf::from("/p/bad.jpg")];
        let result = fill_all(paths.iter().map(|p| p.as_path()).zip([&mut a, &mut b]), &AtomicBool::new(false));
        assert_eq!(result, Err(PathBuf::from("/p/bad.jpg")));
        assert!(!has_empty_leaf(&a.local), "the first photo got its mask");
        assert_eq!(b.local, before, "the photo that failed keeps its document");
        *SEAM.lock().unwrap() = None;
    }

    #[test]
    fn the_export_fills_what_it_can_and_counts_what_goes_out_without() {
        let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        // the sky can be computed, the subject cannot (no analysis on this system)
        seam(|w| matches!(w, Want::Scene(What::Sky, _)), |_, _| Ok(Some(data(123))));
        let with_sky = Settings { local: Some(doc(vec![sky()])), ..Settings::default() };
        let with_subject = Settings { local: Some(doc(vec![subject()])), ..Settings::default() };
        let done = Settings::default();
        let mut sets = [with_sky, with_subject, done];
        let mut without = 0;
        for (i, st) in sets.iter_mut().enumerate() {
            if has_empty_leaf(&st.local) {
                fill_settings(Path::new(&format!("/p/{i}.jpg")), st);
                without += usize::from(has_empty_leaf(&st.local));
            }
        }
        assert_eq!(without, 1);
        assert!(!has_empty_leaf(&sets[0].local) && masks::raster::ids(sets[0].local.as_ref().unwrap()).iter().all(|r| masks::raster::resolve(r).is_some()), "the sky leaf names a raster that resolves");
        assert!(has_empty_leaf(&sets[1].local));
        *SEAM.lock().unwrap() = None;
    }
}
