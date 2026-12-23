//! Upkeep of the library: one lean planner for the work nobody waits for (1.9.0, decisions E4, E8, E13 of the
//! background-work concept).
//!
//! - **Priority list** ([`Chore`], order of E4): previews of the grid → shooting data (header pass) → search index →
//!   then, taking turns, faces / offline copies / vectors / series.
//! - **One upkeep thread** ([`start`]) does the post-processing of a sync in short pieces: stale metadata, place names
//!   the library knows, the header pass ([`crate::header_pass`], [`PIECE`] files per piece) and the search index
//!   (incremental, [`crate::search::update_missing`]). Before each piece it yields to a foreground that really
//!   computes ([`crate::foreground::Yield`]) and takes its pace from the app ([`Pacer`]). Every piece stores its state
//!   per file, so stopping (app quits) loses nothing and the next start continues.
//! - **Gates for the other chores** ([`may_run`]): faces, offline copies, vectors and series keep their own threads
//!   but ask here before each piece. They wait while an earlier chore has open work (with aging: after [`AGING`] a
//!   piece anyway) and take turns among themselves ([`SLICE`]); faces and vectors never read from the drive an import
//!   is copying to (E8, [`on_import_target`]).
//! - **One source for progress and remaining time** ([`Progress`], [`remaining`]).
//! - **Paused by the user** ([`set_paused`], 1.9.3): one switch for all background work (activity list, Window
//!   menu). Every kind passes [`gate`] (or [`may_run`], which asks it first) before its next piece; the piece in
//!   progress finishes. Not persistent: the next start runs again. Work the user started or is looking at (import,
//!   export, moving, visible tiles, the opened photo) does not ask the gate.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;
use sysdirs::clock::Instant;

use crate::db::Db;
use crate::header_pass::Pace;

/// Kinds of upkeep work, in the order of decision E4.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Chore {
    /// small previews of the grid (preview generator, reported by the app)
    Raster,
    /// shooting data, texts, GPS positions (upkeep thread)
    Header,
    /// metadata marked for background rereading
    Lens,
    /// search index (upkeep thread)
    Index,
    Faces,
    /// developed offline copies (preview generator, heavy lane)
    Offline,
    Vectors,
    Series,
}

const ALL: [Chore; 8] = [Chore::Raster, Chore::Header, Chore::Lens, Chore::Index, Chore::Faces, Chore::Offline, Chore::Vectors, Chore::Series];

impl Chore {
    fn idx(self) -> usize {
        ALL.iter().position(|c| *c == self).unwrap_or(0)
    }

    /// Faces, offline copies, vectors, series: they take turns once the earlier chores are done.
    pub fn fair(self) -> bool {
        matches!(self, Chore::Faces | Chore::Offline | Chore::Vectors | Chore::Series)
    }

    /// Chores this one waits for (E4). The fair ones also wait for the index; offline copies do not wait for the
    /// previews (the same generator does both, its own lanes order them).
    fn earlier(self) -> &'static [Chore] {
        match self {
            Chore::Raster => &[],
            Chore::Header | Chore::Lens => &[Chore::Raster],
            Chore::Index => &[Chore::Raster, Chore::Header],
            Chore::Offline => &[Chore::Header, Chore::Index],
            Chore::Faces | Chore::Vectors | Chore::Series => &[Chore::Raster, Chore::Header, Chore::Index],
        }
    }
}

/// A waiting chore of the fair group gets a piece anyway after this long (nothing starves behind 25 000 previews).
pub const AGING: Duration = Duration::from_secs(120);
/// The same for shooting data and index behind the previews: a piece at least every 10 s, so sorting by date and the
/// search come along while thousands of previews of RAWs take hours (the previews still get most of the time).
pub const AGING_HEADER: Duration = Duration::from_secs(10);

impl Chore {
    /// A small batch of the cheap header chores goes first ([`SMALL`]).
    fn small_first(self, open: usize) -> bool {
        matches!(self, Chore::Header | Chore::Lens) && open > 0 && open <= SMALL
    }

    fn aging(self) -> Duration {
        if self.fair() { AGING } else { AGING_HEADER }
    }
}
/// Open work up to this many files of the shooting-data and name chores ([`Chore::Header`], [`Chore::Lens`]) is read at
/// once, without waiting for the previews: a few headers cost milliseconds and are what the user just added (six
/// files of a new folder showed their texts only after the RAW previews had been made, minutes on a slow drive).
/// Mass work (a whole archive) still waits behind the previews.
pub const SMALL: usize = 200;

/// A fair chore holds its turn at most this long while another one waits.
pub const SLICE: Duration = Duration::from_secs(20);

/// Why a chore waits (the sentence for "Sperre erklären" comes from the app).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// an earlier chore of the priority list still has open work
    Earlier(Chore),
    /// another chore of the fair group has its turn
    Turn(Chore),
    /// an import copies to this drive (E8)
    ImportTarget,
    /// quiet mode (battery, low-power mode, heat; E7): mass work pauses
    Quiet,
    /// the user paused all background work ([`set_paused`])
    User,
}

/// Open work from which a chore counts as mass work (paused in quiet mode, E7).
pub const MASS: usize = 2000;

static QUIET: AtomicBool = AtomicBool::new(false);

/// Quiet mode on or off (the app follows the power state, decision E7: automatic, no setting).
pub fn set_quiet(on: bool) {
    QUIET.store(on, Ordering::Relaxed);
}

pub fn quiet() -> bool {
    QUIET.load(Ordering::Relaxed)
}

/// Does quiet mode hold back mass work right now (for the line "Ruhig: Massenarbeit pausiert")?
pub fn quiet_pauses() -> bool {
    quiet() && [Chore::Faces, Chore::Offline].iter().any(|c| open(*c) >= MASS)
}

/// Background work paused by the user. One owner (this module), not persistent: a new process starts unpaused.
static USER_PAUSE: AtomicBool = AtomicBool::new(false);

/// Pause (`true`) or resume all background work (the button of the activity list, Window menu).
pub fn set_paused(on: bool) {
    USER_PAUSE.store(on, Ordering::SeqCst);
    if !on {
        // the upkeep thread may sleep in its wait for the next wake
        wake(false);
    }
}

/// Did the user pause the background work?
pub fn paused() -> bool {
    USER_PAUSE.load(Ordering::SeqCst)
}

/// The one gate of all background work: asked before each next piece (preview backlog, offline copies, shooting data,
/// index, faces, vectors, aesthetic preparation, series, picture styles ahead). [`may_run`] asks it first.
pub fn gate() -> Result<(), Wait> {
    if paused() { Err(Wait::User) } else { Ok(()) }
}

/// Blocks while the user paused the background work (polling twice a second); `false` when `stop` ended the wait.
pub fn wait_while_paused(stop: &dyn Fn() -> bool) -> bool {
    while gate().is_err() {
        if stop() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    !stop()
}

#[derive(Default)]
struct Gates {
    open: [usize; 8],
    /// since when a chore asks without getting a piece
    waiting: [Option<Instant>; 8],
    /// last time a fair chore got a turn
    served: [Option<Instant>; 8],
    /// the fair chore whose turn it is, and since when
    turn: Option<(Chore, Instant)>,
    /// the user asked for this chore (a button): it skips the priority list and the turns until it is done
    urgent: [bool; 8],
    /// why a chore waited at its last question (`None`: it got its piece)
    blocked: [Option<Wait>; 8],
    /// the chore cannot or may not run at all right now (module missing, consent missing, switched off): it neither
    /// holds earlier work against the others nor keeps a turn nor counts among the waiting ones
    unavailable: [bool; 8],
}

static GATES: Mutex<Gates> = Mutex::new(Gates { open: [0; 8], waiting: [None; 8], served: [None; 8], turn: None, urgent: [false; 8], blocked: [None; 8], unavailable: [false; 8] });

fn gates() -> std::sync::MutexGuard<'static, Gates> {
    GATES.lock().unwrap_or_else(|e| e.into_inner())
}

/// The owner of a chore reports how much is open (0 = done).
pub fn report_open(c: Chore, n: usize) {
    gates().open[c.idx()] = n;
}

pub fn open(c: Chore) -> usize {
    gates().open[c.idx()]
}

/// The owner says whether its chore can run at all (`false`: the module is not installed, the user did not agree,
/// the chore is switched off). Such a chore is invisible to the fair order: its open work holds nobody back, it does
/// not take turns and a turn it holds is free ([`may_run_at`]). Without this a chore that reports open work but never
/// asks for a piece held the turn of the others for ever (face search without its model: the search vectors waited
/// for it, 0 of 72 photos after 16 minutes).
pub fn set_available(c: Chore, available: bool) {
    let mut g = gates();
    g.unavailable[c.idx()] = !available;
    if !available {
        g.waiting[c.idx()] = None;
        g.blocked[c.idx()] = None;
        if g.turn.is_some_and(|(t, _)| t == c) {
            g.turn = None;
        }
    }
}

pub fn available(c: Chore) -> bool {
    !gates().unavailable[c.idx()]
}

/// May chore `c` take its next piece now? Fair chores get the turn until another one has waited [`SLICE`].
pub fn may_run(c: Chore) -> Result<(), Wait> {
    if let Err(w) = gate() {
        gates().blocked[c.idx()] = Some(w);
        return Err(w);
    }
    let mut g = gates();
    let r = may_run_at(&mut g, c, Instant::now(), crate::import_service::active());
    g.blocked[c.idx()] = r.err();
    r
}

/// The user asked for this chore explicitly ("Neu berechnen"): until it reports [`done`] it does not wait for earlier
/// chores, the turns of the fair group, quiet mode or an import target; only the user's pause stops it. Wakes the
/// upkeep thread.
pub fn request_now(c: Chore) {
    gates().urgent[c.idx()] = true;
    wake(false);
}

/// Why chore `c` waits right now (as of its last question); `None`: it runs or has nothing to do.
pub fn waiting_for(c: Chore) -> Option<Wait> {
    gates().blocked[c.idx()]
}

fn may_run_at(g: &mut Gates, c: Chore, now: Instant, importing: bool) -> Result<(), Wait> {
    let i = c.idx();
    if g.urgent[i] {
        g.waiting[i] = None;
        if c.fair() {
            g.served[i] = Some(now);
        }
        return Ok(());
    }
    let since = *g.waiting[i].get_or_insert(now);
    let aged = now.duration_since(since) >= c.aging();
    if let Some(e) = c.earlier().iter().find(|e| g.open[e.idx()] > 0 && !g.unavailable[e.idx()]) {
        if !aged && !c.small_first(g.open[i]) {
            return Err(Wait::Earlier(*e));
        }
    }
    // E8, simple form: faces and vectors pause while an import copies (they would read the drive it writes to);
    // vectors check each photo themselves with [`on_import_target`]
    if c == Chore::Faces && importing && !aged {
        return Err(Wait::ImportTarget);
    }
    // quiet mode: mass work of the fair group waits (no aging: it is the user's power state)
    if c.fair() && QUIET.load(Ordering::Relaxed) && g.open[i] >= MASS {
        return Err(Wait::Quiet);
    }
    if c.fair() {
        let others: Vec<Chore> = ALL.iter().copied().filter(|o| o.fair() && *o != c && g.waiting[o.idx()].is_some() && !g.unavailable[o.idx()]).collect();
        let oldest = |g: &Gates, cands: &[Chore]| cands.iter().copied().min_by_key(|o| g.served[o.idx()]);
        match g.turn {
            // the own turn ends after the slice when another one waits
            Some((t, at)) if t == c => {
                if now.duration_since(at) >= SLICE && !others.is_empty() {
                    g.turn = None;
                    return Err(Wait::Turn(oldest(g, &others).unwrap_or(c)));
                }
            }
            Some((t, at)) if now.duration_since(at) < SLICE && !g.unavailable[t.idx()] => return Err(Wait::Turn(t)),
            // free or expired: the waiting one served longest ago gets it
            _ => {
                let mut cands = others.clone();
                cands.push(c);
                let best = oldest(g, &cands).unwrap_or(c);
                if best != c {
                    return Err(Wait::Turn(best));
                }
                g.turn = Some((c, now));
            }
        }
        g.served[i] = Some(now);
    }
    g.waiting[i] = None;
    Ok(())
}

/// A fair chore has nothing to do (or stopped): the turn goes to the next one at once.
pub fn done(c: Chore) {
    let mut g = gates();
    g.waiting[c.idx()] = None;
    g.urgent[c.idx()] = false;
    g.blocked[c.idx()] = None;
    if g.turn.is_some_and(|(t, _)| t == c) {
        g.turn = None;
    }
}

/// Is `path` on a drive an import is copying to right now (E8)?
pub fn on_import_target(path: &std::path::Path) -> bool {
    let targets = crate::import_service::target_volumes();
    !targets.is_empty() && targets.contains(&crate::relink::volume_root(path))
}

// ───────────────────────────────────────────── Progress

/// Progress of a chore for the activity list.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    /// time the chore really worked (yields to the foreground not counted)
    pub active: Duration,
}

impl Progress {
    pub fn fraction(&self) -> Option<f32> {
        (self.total > 0).then(|| self.done as f32 / self.total as f32)
    }

    pub fn remaining(&self) -> Option<Duration> {
        self.fraction().and_then(|f| remaining(f, self.active))
    }
}

/// Time still to go from the share done and the active time, only once it is reliable (decision E5): at least 10 %
/// done and 30 s active; otherwise `None` (the display says "läuft seit …"). The one formula for upkeep work.
pub fn remaining(fraction: f32, active: Duration) -> Option<Duration> {
    (fraction >= 0.1 && fraction < 1.0 && active >= Duration::from_secs(30)).then(|| active.mul_f32((1.0 - fraction) / fraction))
}

// ───────────────────────────────────────────── The upkeep thread

/// What the app decides for the upkeep thread.
pub trait Pacer: Send + Sync {
    /// pace of the next piece (quiet or fast, E3)
    fn pace(&self) -> Pace;
    /// a job of the library writes right now (Lightroom import, check …): the upkeep waits (one writer at a time)
    fn held(&self) -> bool;
    /// something changed the app shows (capture dates, index built, done)
    fn changed(&self, e: Event);
    /// Wake the UI when the displayed background progress changes.
    fn status_changed(&self) {}
    /// on mains power (mass work keeps the app from App Nap only then, E10)
    fn on_mains(&self) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// capture dates were committed (the grid sorts by them)
    CaptureDates,
    /// the search index was built
    IndexBuilt,
    /// the post-processing is done
    Done,
}

/// State of the post-processing for the activity list.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub chore: Option<Chore>,
    pub progress: Progress,
    /// what the chore waits for right now ("Sperre erklären")
    pub waiting: Option<Wait>,
}

struct Shared {
    wake: Mutex<Wake>,
    cv: Condvar,
    status: Mutex<Status>,
    pacer: Box<dyn Pacer>,
    stop: AtomicBool,
}

#[derive(Default)]
struct Wake {
    pending: bool,
    /// when the first wake since the last pass came (for the log)
    at: Option<Instant>,
    full_index: bool,
}

static SHARED: OnceLock<Shared> = OnceLock::new();

/// Files of the header pass per piece (a few seconds quiet, well under one at full pace).
pub const PIECE: usize = 512;

/// Start the upkeep thread (once per process; later calls do nothing).
pub fn start(pacer: Box<dyn Pacer>) {
    if SHARED.set(Shared { wake: Mutex::new(Wake::default()), cv: Condvar::new(), status: Mutex::new(Status::default()), pacer, stop: AtomicBool::new(false) }).is_err() {
        return;
    }
    let _ = std::thread::Builder::new().name("graineo-upkeep".into()).spawn(|| {
        let s = SHARED.get().expect("set above");
        loop {
            let full_index = {
                let mut w = s.wake.lock().unwrap_or_else(|e| e.into_inner());
                while !w.pending {
                    w = s.cv.wait_timeout(w, Duration::from_secs(300)).unwrap_or_else(|e| e.into_inner()).0;
                    // also now and then without a wake: files whose header could not be read are tried again
                    w.pending = true;
                }
                w.pending = false;
                if let Some(t) = w.at.take() {
                    eprintln!("upkeep: pass starts {} ms after the wake", t.elapsed().as_millis());
                }
                std::mem::take(&mut w.full_index)
            };
            if s.stop.load(Ordering::Relaxed) {
                return;
            }
            if let Err(e) = post_process(s, full_index) {
                eprintln!("upkeep: {e}");
            }
            *s.status.lock().unwrap_or_else(|e| e.into_inner()) = Status::default();
            report_open(Chore::Header, 0);
            report_open(Chore::Lens, 0);
            report_open(Chore::Index, 0);
            s.pacer.changed(Event::Done);
        }
    });
}

#[cfg(test)]
thread_local! {
    /// Wake calls of this thread (tests: "this way into the library wakes the upkeep thread").
    pub(crate) static WAKES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// New or changed files (after a sync, an import, a Lightroom import): the upkeep thread looks for open work.
/// `full_index`: rebuild the search index completely (Lightroom import, check, on request).
pub fn wake(full_index: bool) {
    #[cfg(test)]
    WAKES.with(|n| n.set(n.get() + 1));
    let Some(s) = SHARED.get() else { return };
    let mut w = s.wake.lock().unwrap_or_else(|e| e.into_inner());
    if !w.pending {
        w.at = Some(Instant::now());
    }
    w.pending = true;
    w.full_index |= full_index;
    s.cv.notify_all();
}

/// The current post-processing, if one runs.
pub fn status() -> Option<Status> {
    let s = SHARED.get()?;
    let st = s.status.lock().unwrap_or_else(|e| e.into_inner());
    st.chore.is_some().then(|| st.clone())
}

/// Stop the upkeep thread after its current piece (app quits; the next start continues).
pub fn stop() {
    if let Some(s) = SHARED.get() {
        s.stop.store(true, Ordering::Relaxed);
        wake(false);
    }
}

fn post_process(s: &Shared, full_index: bool) -> Result<(), String> {
    let stop = &s.stop;
    let stopped = || stop.load(Ordering::Relaxed);
    let yielding = crate::foreground::Yield::new();
    let started = Instant::now();
    let set = |c: Chore, done: usize, total: usize| {
        let mut st = s.status.lock().unwrap_or_else(|e| e.into_inner());
        st.chore = Some(c);
        st.waiting = None;
        st.progress = Progress { done, total, active: started.elapsed().saturating_sub(yielding.paused()) };
        drop(st);
        s.pacer.status_changed();
    };
    // between pieces: a library job writes → wait (one writer at a time), the foreground computes → yield
    let between = || {
        while s.pacer.held() && !stopped() {
            std::thread::sleep(Duration::from_millis(500));
        }
        // paused by the user: the status says so, the thread waits before its next piece
        if gate().is_err() {
            s.status.lock().unwrap_or_else(|e| e.into_inner()).waiting = Some(Wait::User);
            wait_while_paused(&stopped);
            s.status.lock().unwrap_or_else(|e| e.into_inner()).waiting = None;
        }
        yielding.now(&stopped);
    };
    let pace = || {
        let p = s.pacer.pace();
        pools::platform::set_priority(p.priority);
        p
    };
    let db = Db::standard().map_err(|e| e.to_string())?;
    pace();
    let t_pass = Instant::now();
    let stage = |what: &str| eprintln!("upkeep: {what} after {} ms", t_pass.elapsed().as_millis());
    let _ = crate::metadata_reread::mark_empty_once(&db);
    let _ = crate::metadata_reread::mark_lensless_once(&db);
    // a failing query skips the pass (as before), it does not end the chain
    let total = crate::metadata_reread::count_stale(&db).unwrap_or(0);
    let (mut done, mut after) = (0usize, 0i64);
    report_open(Chore::Lens, total);
    if total > 0 { set(Chore::Lens, 0, total); }
    while done < total && !stopped() {
        between();
        if stopped() { break; }
        if let Err(w) = may_run(Chore::Lens) {
            s.status.lock().unwrap_or_else(|e| e.into_inner()).waiting = Some(w);
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        pace();
        set(Chore::Lens, done, total);
        // by id cursor: unreachable files stay marked but are not looked at again in this pass
        let Ok(piece) = crate::metadata_reread::refresh_stale_after(&db, after, 256, stop) else { break };
        if piece.looked == 0 { break; }
        after = piece.last;
        done += piece.looked;
        report_open(Chore::Lens, total.saturating_sub(done));
        set(Chore::Lens, done, total);
    }
    report_open(Chore::Lens, 0);
    stage("lens done");
    let known = crate::places::backfill_known(&db, 100_000, stop, &|_| {}).unwrap_or_default();
    let mut named = known.named;
    stage("places known");
    // without a search index the search finds nothing: build it first (stepwise, `search::build_index`)
    let without_index = db.info("search_index").is_none();
    if (without_index || full_index) && !stopped() {
        between();
        pace();
        set(Chore::Index, 0, 0);
        report_open(Chore::Index, 1);
        let (n, ms) = crate::search::build_index(&db)?;
        eprintln!("upkeep: search index built ({n} images, {ms} ms)");
        s.pacer.changed(Event::IndexBuilt);
        named.clear();
    }
    // the header pass in pieces, after the previews of the grid (E4; with aging)
    let total = crate::header_pass::open_count(&db);
    let mut done = 0usize;
    report_open(Chore::Header, total);
    stage(&format!("header pass starts, {total} files open"));
    // mass work on mains power: a hidden graineo is not throttled by App Nap (E10; the system may still sleep)
    let _awake = (total >= MASS && s.pacer.on_mains()).then(|| crate::platform::awake::KeepAwake::app_only("graineo: reading shooting data"));
    if total > 0 {
        set(Chore::Header, 0, total);
    }
    while done < total && !stopped() {
        between();
        if let Err(w) = may_run(Chore::Header) {
            s.status.lock().unwrap_or_else(|e| e.into_inner()).waiting = Some(w);
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        set(Chore::Header, done, total);
        let before = done;
        let pass = crate::header_pass::run(&db, PIECE, stop, &pace, &|p, _| {
            set(Chore::Header, before + p.done, total);
        })?;
        done += pass.done;
        report_open(Chore::Header, total.saturating_sub(done));
        named.extend(pass.named);
        if pass.exif > 0 {
            s.pacer.changed(Event::CaptureDates);
        }
        if pass.done == 0 {
            break;
        }
    }
    report_open(Chore::Header, 0);
    stage("header pass done");
    if stopped() {
        return Ok(());
    }
    // the index: new photos and newly named places, incrementally in short blocks (E6)
    if db.info("search_index").is_some() {
        between();
        pace();
        set(Chore::Index, 0, 0);
        let added = crate::search::update_missing(&db)?;
        let n = crate::search::update_files(&db, &named)?;
        if added + n > 0 {
            eprintln!("upkeep: search index +{added} new, {n} named");
        }
    }
    report_open(Chore::Index, 0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A few files of the header chores do not wait for the previews; mass work does (decision E4 stays for it).
    #[test]
    fn small_batches_go_first() {
        let mut g = Gates::default();
        let t0 = Instant::now();
        g.open[Chore::Raster.idx()] = 5000;
        g.open[Chore::Header.idx()] = SMALL;
        assert_eq!(may_run_at(&mut g, Chore::Header, t0, false), Ok(()));
        g.open[Chore::Header.idx()] = SMALL + 1;
        assert_eq!(may_run_at(&mut g, Chore::Header, t0, false), Err(Wait::Earlier(Chore::Raster)));
        g.open[Chore::Lens.idx()] = 3;
        assert_eq!(may_run_at(&mut g, Chore::Lens, t0, false), Ok(()));
        // the index and the fair chores keep their order whatever their size
        g.open[Chore::Index.idx()] = 3;
        assert_eq!(may_run_at(&mut g, Chore::Index, t0, false), Err(Wait::Earlier(Chore::Raster)));
        g.open[Chore::Faces.idx()] = 3;
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0, false), Err(Wait::Earlier(Chore::Raster)));
    }

    #[test]
    fn order_and_aging() {
        let mut g = Gates::default();
        let t0 = Instant::now();
        g.open[Chore::Raster.idx()] = 100;
        assert_eq!(may_run_at(&mut g, Chore::Header, t0, false), Err(Wait::Earlier(Chore::Raster)));
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0, false), Err(Wait::Earlier(Chore::Raster)));
        // after the aging time a piece anyway
        assert_eq!(may_run_at(&mut g, Chore::Header, t0 + AGING_HEADER, false), Ok(()));
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0 + AGING_HEADER, false), Err(Wait::Earlier(Chore::Raster)));
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0 + AGING, false), Ok(()));
        g.open[Chore::Raster.idx()] = 0;
        assert_eq!(may_run_at(&mut g, Chore::Header, t0 + AGING, false), Ok(()));
        // faces pause during an import (E8)
        let mut g = Gates::default();
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0, true), Err(Wait::ImportTarget));
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0 + Duration::from_secs(1), false), Ok(()));
        // quiet mode holds back mass work only (E7)
        g.turn = None;
        g.open[Chore::Offline.idx()] = MASS;
        set_quiet(true);
        assert_eq!(may_run_at(&mut g, Chore::Offline, t0, false), Err(Wait::Quiet));
        g.open[Chore::Offline.idx()] = 10;
        assert_eq!(may_run_at(&mut g, Chore::Offline, t0, false), Ok(()));
        set_quiet(false);
    }

    /// A chore that cannot run (face search without its model) reports open work but never asks: it must neither keep
    /// the turn nor count among the waiting ones. As soon as it can run, the two take turns again.
    #[test]
    fn unavailable_chore_does_not_block_the_others() {
        let mut g = Gates::default();
        let t0 = Instant::now();
        let s = Duration::from_secs;
        g.open[Chore::Faces.idx()] = 72;
        g.open[Chore::Vectors.idx()] = 72;
        // the face search got its turn (the grant came before the model check), then it could not start
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0, false), Ok(()));
        g.unavailable[Chore::Faces.idx()] = true;
        assert_eq!(may_run_at(&mut g, Chore::Vectors, t0 + s(1), false), Ok(()), "no wait for a chore that cannot run");
        assert_eq!(may_run_at(&mut g, Chore::Vectors, t0 + s(2), false), Ok(()));
        // an unavailable earlier chore does not hold the list either
        g.open[Chore::Index.idx()] = 5;
        g.unavailable[Chore::Index.idx()] = true;
        assert_eq!(may_run_at(&mut g, Chore::Vectors, t0 + s(3), false), Ok(()));
        // it can run now: the two alternate
        g.unavailable[Chore::Faces.idx()] = false;
        g.unavailable[Chore::Index.idx()] = false;
        g.open[Chore::Index.idx()] = 0;
        assert!(may_run_at(&mut g, Chore::Faces, t0 + s(4), false).is_err(), "vectors have the turn");
        let t1 = t0 + SLICE + s(5);
        assert_eq!(may_run_at(&mut g, Chore::Vectors, t1, false), Err(Wait::Turn(Chore::Faces)), "the slice is over");
        assert_eq!(may_run_at(&mut g, Chore::Faces, t1, false), Ok(()));
    }

    #[test]
    fn set_available_frees_a_held_turn() {
        // own chore index state is global: use a chore no other test asks for
        set_available(Chore::Offline, true);
        assert!(available(Chore::Offline));
        gates().turn = Some((Chore::Offline, Instant::now()));
        set_available(Chore::Offline, false);
        assert!(gates().turn.is_none());
        set_available(Chore::Offline, true);
    }

    #[test]
    fn urgent_chore_skips_the_order_and_the_turns() {
        let mut g = Gates::default();
        let t0 = Instant::now();
        g.open[Chore::Raster.idx()] = 5000;
        g.open[Chore::Vectors.idx()] = 500;
        set_quiet(true);
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0, false), Err(Wait::Earlier(Chore::Raster)));
        assert_eq!(may_run_at(&mut g, Chore::Vectors, t0, false), Err(Wait::Earlier(Chore::Raster)));
        g.urgent[Chore::Vectors.idx()] = true;
        // every piece goes at once, no aging per piece, also when another chore of the group has the turn
        g.turn = Some((Chore::Faces, t0));
        for k in 0..3 {
            assert_eq!(may_run_at(&mut g, Chore::Vectors, t0 + Duration::from_secs(k), false), Ok(()));
        }
        // the others keep waiting
        assert!(may_run_at(&mut g, Chore::Faces, t0 + Duration::from_secs(1), false).is_err());
        set_quiet(false);
    }

    #[test]
    fn request_now_wakes_and_done_clears_it() {
        // own chore index state is global: use a chore no other test asks for
        let before = WAKES.with(|n| n.get());
        request_now(Chore::Series);
        assert_eq!(WAKES.with(|n| n.get()), before + 1);
        assert!(gates().urgent[Chore::Series.idx()]);
        done(Chore::Series);
        assert!(!gates().urgent[Chore::Series.idx()]);
    }

    #[test]
    fn fair_chores_take_turns() {
        let mut g = Gates::default();
        let t0 = Instant::now();
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0, false), Ok(()));
        // vectors ask: faces keep the turn within the slice
        assert_eq!(may_run_at(&mut g, Chore::Vectors, t0 + Duration::from_secs(1), false), Err(Wait::Turn(Chore::Faces)));
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0 + Duration::from_secs(2), false), Ok(()));
        // the slice is over: vectors get it, faces wait
        let t1 = t0 + SLICE + Duration::from_secs(2);
        assert!(may_run_at(&mut g, Chore::Faces, t1, false).is_err());
        assert_eq!(may_run_at(&mut g, Chore::Vectors, t1, false), Ok(()));
        // faces done: the turn is free for anyone
        g.turn = None;
        assert_eq!(may_run_at(&mut g, Chore::Series, t1, false), Ok(()));
    }

    /// The user's pause: one gate for every chore, also the ones that take turns; resuming frees them; a new process
    /// (the default of the static) is not paused.
    #[test]
    fn user_pause_holds_every_chore() {
        assert!(!paused(), "a new process starts unpaused");
        set_paused(true);
        for c in ALL {
            assert_eq!(may_run(c), Err(Wait::User), "{c:?}");
        }
        assert_eq!(gate(), Err(Wait::User));
        let stop = std::sync::atomic::AtomicBool::new(true);
        assert!(!wait_while_paused(&|| stop.load(Ordering::Relaxed)), "quitting ends the wait");
        set_paused(false);
        assert_eq!(gate(), Ok(()));
        assert!(wait_while_paused(&|| false));
        assert_eq!(may_run(Chore::Raster), Ok(()));
    }

    #[test]
    fn remaining_only_when_reliable() {
        let s = Duration::from_secs;
        assert_eq!(remaining(0.05, s(100)), None);
        assert_eq!(remaining(0.5, s(20)), None);
        assert_eq!(remaining(0.5, s(60)), Some(s(60)));
    }
}
