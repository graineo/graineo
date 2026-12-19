//! Detecting series in the background, quietly: one thread whose work runs at the lowest priority (efficiency
//! cores), short transactions (one per capture day), cancellable at any time. Its SQL reads, the wait for the search
//! index and everything while the view "Serien" is open run one class higher ([`priority`]).
//!
//! 1. Image signatures (`library::series::signature`) from the grid previews already in the cache – never decodes an
//!    original. Photos whose preview is not there yet are skipped and taken on a later pass.
//! 2. Grouping (`library::series::regroup`): only days whose photos changed since the last run.
//!
//! In Low Power Mode it runs slower (ten times the pause per photo) and says so; the left panel shows its state while
//! there are no series yet ([`empty_state`]).
//!
//! Runs after the library was loaded (start, import, sync, time correction, moves: every reload pokes it, a few
//! seconds later it starts) and when the vector job of the semantic search stored new vectors. The grid reads the
//! stacks again when [`generation`] changes.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;
use sysdirs::clock::Instant;

use library::db::Db;
use library::preview::{self, Cache};

/// Stacks changed in the library (the grid reloads them when this moves).
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// Shooting data the job read into the library (the grid reloads its rows when this moves: sorting by capture time,
/// info panel).
static ROWS: AtomicU64 = AtomicU64::new(0);

/// Moves when the job wrote shooting data into the library.
pub fn rows_generation() -> u64 {
    ROWS.load(Ordering::Relaxed)
}
/// Signatures still to compute (shown in the activity list while the job works on them).
static MISSING: AtomicUsize = AtomicUsize::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);
/// What the job does now ([`Phase`] as a number) and its progress in that phase (done, total).
static PHASE: AtomicUsize = AtomicUsize::new(0);
static DONE: AtomicUsize = AtomicUsize::new(0);
static TOTAL: AtomicUsize = AtomicUsize::new(0);
/// A pass has finished in this run (the library was looked at once).
static PASSED: AtomicBool = AtomicBool::new(false);
/// A pass left photos waiting for their previews and will look again ([`WAIT_AGAIN`]): the search is not over.
static RECHECK: AtomicBool = AtomicBool::new(false);
/// Photos the last pass could not compare yet (their preview is not there).
static WAITING: AtomicUsize = AtomicUsize::new(0);

/// What the series job is doing (left panel "Serien", activity list).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// not started yet (waits for the library) or switched off
    Idle,
    /// waits for the search index (first start, restored backup), at most [`INDEX_WAIT`]
    WaitIndex,
    /// compares the content of the photos (signatures from the previews)
    Signatures,
    /// groups the photos of each capture day
    Grouping,
    /// measures sharpness and faces of the members
    Quality,
}

impl Phase {
    fn from(n: usize) -> Phase {
        match n {
            1 => Phase::WaitIndex,
            2 => Phase::Signatures,
            3 => Phase::Grouping,
            4 => Phase::Quality,
            _ => Phase::Idle,
        }
    }
}

/// The search index has priority; the series wait for it at most this long.
pub const INDEX_WAIT: Duration = Duration::from_secs(300);

fn set_phase(p: Phase, done: usize, total: usize) {
    PHASE.store(p as usize, Ordering::Relaxed);
    DONE.store(done, Ordering::Relaxed);
    TOTAL.store(total, Ordering::Relaxed);
}

/// Phase and progress (done, total) right now.
pub fn progress() -> (Phase, usize, usize) {
    (Phase::from(PHASE.load(Ordering::Relaxed)), DONE.load(Ordering::Relaxed), TOTAL.load(Ordering::Relaxed))
}

/// What the search shows (title bar, row "Serien", empty grid). The job's own state jumps: a pass that finds nothing
/// to do takes milliseconds, a library still getting its previews is looked at again every few seconds, every reload
/// and every batch of search vectors pokes it. Shown as it is, "Serien …" blinked in the title bar for hours (tester
/// with 42,000 photos, 1.8.0-test.8). [`Presenter`] turns the jumps into one calm state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    /// nothing worth showing (idle, or only a short pass)
    Hidden,
    /// waits for the search index
    WaitIndex,
    /// works: phase and progress; for the photos counted over the whole search, not per pass
    Searching { phase: Phase, done: usize, total: usize },
    /// between passes: photos without a preview yet, the job looks again in a moment
    WaitPreviews { photos: usize },
}

/// The job's state at one moment, as [`Presenter`] reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Raw {
    pub phase: Phase,
    pub done: usize,
    pub total: usize,
    /// a pass runs
    pub running: bool,
    /// photos the last pass could not compare (no preview yet)
    pub waiting: usize,
    /// more is coming: a look again is scheduled or a poke waits for its settling time
    pub follow_up: bool,
}

/// Work must last this long before it shows (a pass with nothing to do never does).
pub const SHOW_AFTER: Duration = Duration::from_secs(1);
/// Once shown, the state stays this long after the work ended (no blinking between passes).
pub const HOLD: Duration = Duration::from_secs(2);
/// A search shown this long says that it has finished (a short note in the title bar).
pub const LONG: Duration = Duration::from_secs(20);

/// The one owner of what the search shows: debounces the job's state (shown after [`SHOW_AFTER`] of work, kept
/// across the gaps between passes while more is coming and for [`HOLD`] after), counts the photos over the whole
/// search and says once when a long search has finished. Pure apart from the given time (table tests).
#[derive(Debug, Default)]
pub struct Presenter {
    busy_since: Option<Instant>,
    shown_since: Option<Instant>,
    last_busy: Option<Instant>,
    last: Option<Shown>,
    /// photos to compare over the whole search (the passes count again each time)
    photos_total: usize,
    finished: bool,
}

impl Presenter {
    pub fn step(&mut self, raw: Raw, now: Instant) -> Shown {
        let work = raw.running || raw.phase == Phase::WaitIndex;
        let shown = self.shown_since.is_some();
        if work {
            self.busy_since.get_or_insert(now);
            self.last_busy = Some(now);
        } else if shown && raw.follow_up {
            self.last_busy = Some(now);
        } else if !shown {
            // a short pass ended unseen
            self.busy_since = None;
        }
        if !shown && work && self.busy_since.is_some_and(|t| now.duration_since(t) >= SHOW_AFTER) {
            self.shown_since = Some(now);
            self.photos_total = 0;
        }
        let Some(since) = self.shown_since else { return Shown::Hidden };
        if !work && !raw.follow_up && self.last_busy.is_none_or(|t| now.duration_since(t) >= HOLD) {
            self.finished |= self.last_busy.unwrap_or(now).duration_since(since) >= LONG;
            *self = Presenter { finished: self.finished, ..Presenter::default() };
            return Shown::Hidden;
        }
        // a pass that only looks again at the photos still waiting for their previews: the state stays "waiting"
        // (otherwise the text swapped every few seconds between the search and the waiting)
        let rechecking = raw.running
            && raw.waiting > 0
            && match raw.phase {
                Phase::Signatures => raw.total <= raw.waiting,
                _ => matches!(self.last, Some(Shown::WaitPreviews { .. })),
            };
        let state = match raw.phase {
            _ if rechecking => Shown::WaitPreviews { photos: raw.waiting },
            Phase::WaitIndex => Shown::WaitIndex,
            Phase::Signatures if raw.running => {
                // over the whole search: the photos still to compare never grow within it unless new ones came
                let left = raw.total.saturating_sub(raw.done);
                self.photos_total = self.photos_total.max(raw.total);
                Shown::Searching { phase: Phase::Signatures, done: self.photos_total - left.min(self.photos_total), total: self.photos_total }
            }
            p if raw.running && p != Phase::Idle => Shown::Searching { phase: p, done: raw.done, total: raw.total },
            // between passes
            _ if raw.waiting > 0 => Shown::WaitPreviews { photos: raw.waiting },
            // the wait for the index is over once the phase left it: a pass that starts (its first query may take
            // long under load) is the search, not the wait (1.8.0-test.9: "warten auf den Suchindex" stood 10 minutes
            // although the index was built after 11 s – the query after it was starved)
            _ if raw.running && matches!(self.last, Some(Shown::WaitIndex)) => Shown::Searching { phase: Phase::Idle, done: 0, total: 0 },
            _ => self.last.unwrap_or(Shown::Searching { phase: Phase::Idle, done: 0, total: 0 }),
        };
        self.last = Some(state);
        state
    }

    /// A long search finished since the last call (once).
    pub fn take_finished(&mut self) -> bool {
        std::mem::take(&mut self.finished)
    }

    /// Something may change without input (shown, or work that may soon show): redraw now and then.
    pub fn active(&self) -> bool {
        self.busy_since.is_some() || self.shown_since.is_some()
    }
}

fn presenter() -> &'static Mutex<Presenter> {
    static P: OnceLock<Mutex<Presenter>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(Presenter::default()))
}

/// The job's state now ([`Raw`]).
fn raw() -> Raw {
    let (phase, done, total) = progress();
    let poked = wake().poked.lock().map(|g| g.is_some()).unwrap_or(false);
    Raw { phase, done, total, running: RUNNING.load(Ordering::Relaxed), waiting: WAITING.load(Ordering::Relaxed), follow_up: RECHECK.load(Ordering::Relaxed) || poked }
}

/// What the search shows now (the one place every display asks). Changes of it are logged.
pub fn shown() -> Shown {
    let raw = raw();
    let mut p = presenter().lock().unwrap_or_else(|e| e.into_inner());
    let before = p.last;
    let now = p.step(raw, Instant::now());
    let kind = |s: Option<Shown>| std::mem::discriminant(&s.unwrap_or(Shown::Hidden));
    if kind(before) != kind(Some(now)) && (before.is_some() || now != Shown::Hidden) {
        engine::log(&format!("series: shown {now:?} (job {:?} {}/{}, running {}, waiting {}, follow-up {})", raw.phase, raw.done, raw.total, raw.running, raw.waiting, raw.follow_up));
    }
    now
}

/// A long search finished since the last call (the title bar says so once).
pub fn take_finished() -> bool {
    presenter().lock().unwrap_or_else(|e| e.into_inner()).take_finished()
}

/// The display of the search may change by itself: the caller redraws in a while.
pub fn display_active() -> bool {
    RUNNING.load(Ordering::Relaxed) || presenter().lock().unwrap_or_else(|e| e.into_inner()).active()
}

/// Has a pass looked at the whole library in this run? (Then "no series" means none were found.)
pub fn passed() -> bool {
    PASSED.load(Ordering::Relaxed)
}

/// What the row "Serien" shows its state from: detection switched on, what the search shows ([`shown`]), a whole
/// pass made, the computer saving power.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowState {
    pub enabled: bool,
    pub shown: Shown,
    pub passed: bool,
    pub low_power: bool,
}

/// The state of the detection right now, for the row "Serien". It is process-wide (the job, the setting, the power
/// state); a test that draws the row fixes it for its own thread with [`fix_row_state`], so other tests that run
/// the detection or change these states at the same time cannot change what it sees.
pub fn row_state() -> RowState {
    #[cfg(test)]
    if let Some(fixed) = FIXED_ROW_STATE.with(|f| f.get()) {
        return fixed;
    }
    RowState { enabled: enabled(), shown: shown(), passed: passed(), low_power: crate::perf_mode::power() == crate::perf_mode::Power::LowPower }
}

#[cfg(test)]
thread_local! {
    static FIXED_ROW_STATE: std::cell::Cell<Option<RowState>> = const { std::cell::Cell::new(None) };
}

/// Tests: [`row_state`] answers `state` on this thread from now on (`None`: the real state again).
#[cfg(test)]
pub fn fix_row_state(state: Option<RowState>) {
    FIXED_ROW_STATE.with(|f| f.set(state));
}

/// Test hook `GRAINEO_SERIES_SLOW_MS=<ms>` (only with `GRAINEO_DATA_DIR`): extra wait per photo and per day, so the
/// progress of the search can be seen in screenshots of a small test library.
fn test_slow() {
    static MS: OnceLock<u64> = OnceLock::new();
    let ms = *MS.get_or_init(|| engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var("GRAINEO_SERIES_SLOW_MS").ok()).and_then(|v| v.parse().ok()).unwrap_or(0));
    if ms > 0 {
        sysdirs::thread::sleep(Duration::from_millis(ms));
    }
}

/// Test hook `GRAINEO_SERIES_TRACE=1` (only with `GRAINEO_DATA_DIR`): one log line per pass (time course of a large
/// library, next to the changes of [`shown`]).
fn trace() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var("GRAINEO_SERIES_TRACE").is_ok_and(|v| v == "1"))
}

/// What the job thread does at a moment, for its priority class ([`priority`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// waits for the search index (sleeps; wakes promptly when it is built)
    WaitIndex,
    /// reads the library with SQL (photos without signature, days, members without quality): short, but under
    /// load the lowest class waited minutes for a query of 0.1 s (1.8.0-test.9)
    Query,
    /// computes and writes signatures, groups days, measures quality: the long work, quiet in everyday use
    Work,
}

/// How long the view "Serien" counts as watched after its last frame ([`watched_now`]).
const WATCH_WINDOW: Duration = Duration::from_secs(3);
/// Milliseconds since [`epoch`] of the last frame with the view "Serien" open (0: never).
static WATCHED_AT: AtomicU64 = AtomicU64::new(0);

fn epoch() -> Instant {
    static E: OnceLock<Instant> = OnceLock::new();
    *E.get_or_init(Instant::now)
}

/// The view "Serien" is shown this frame: the user waits for the series; the job works one class higher (UTILITY)
/// for [`WATCH_WINDOW`] after the last call.
pub fn watched_now() {
    WATCHED_AT.store(epoch().elapsed().as_millis().max(1) as u64, Ordering::Relaxed);
}

fn watched() -> bool {
    watched_at(WATCHED_AT.load(Ordering::Relaxed), epoch().elapsed().as_millis() as u64)
}

/// Last frame of the view at `at`, now `now` (milliseconds since [`epoch`], `at` 0: never). Pure (tests).
fn watched_at(at: u64, now: u64) -> bool {
    at > 0 && now <= at + WATCH_WINDOW.as_millis() as u64
}

/// Test hook `GRAINEO_SERIES_PRIORITY=utility|background` (only with `GRAINEO_DATA_DIR`): one class for every stage
/// (measurements: `background` is the behaviour before 1.8.0-test.10, `utility` lifts all the work).
fn forced_priority() -> Option<pools::platform::Priority> {
    static P: OnceLock<Option<pools::platform::Priority>> = OnceLock::new();
    *P.get_or_init(|| {
        engine::env::var_os("GRAINEO_DATA_DIR")?;
        match engine::env::var("GRAINEO_SERIES_PRIORITY").ok()?.as_str() {
            "utility" => Some(pools::platform::Priority::Utility),
            "background" => Some(pools::platform::Priority::Background),
            _ => None,
        }
    })
}

/// The priority class of the job thread: the work itself stays quiet (BACKGROUND, efficiency cores, rule "quiet in
/// everyday use"); its SQL reads, the wait for the search index and all of it while the user watches the view
/// "Serien" run one class higher (UTILITY), so they are not starved by the system's own background work. Pure
/// (tests); `forced` is the test hook.
pub fn priority(stage: Stage, watched: bool, forced: Option<pools::platform::Priority>) -> pools::platform::Priority {
    use pools::platform::Priority;
    if let Some(p) = forced {
        return p;
    }
    match stage {
        Stage::WaitIndex | Stage::Query => Priority::Utility,
        Stage::Work if watched => Priority::Utility,
        Stage::Work => Priority::Background,
    }
}

/// The one place that sets the job thread's priority (called at every stage and per step of the work; only a change
/// reaches the system). The mapping to the platform (QoS class on macOS, thread priority on Windows, nothing
/// elsewhere) is `pools::platform::set_priority`.
fn apply_priority(stage: Stage) {
    thread_local! {
        static NOW: std::cell::Cell<Option<pools::platform::Priority>> = const { std::cell::Cell::new(None) };
    }
    let p = priority(stage, watched(), forced_priority());
    if NOW.with(|n| n.replace(Some(p))) != Some(p) {
        pools::platform::set_priority(p);
        if trace() {
            engine::log(&format!("series trace: priority {p:?} ({stage:?})"));
        }
    }
}

/// In Low Power Mode the job runs slower (a longer pause per photo); the texts say so.
fn throttled() -> bool {
    crate::perf_mode::power() == crate::perf_mode::Power::LowPower
}

struct Wake {
    poked: Mutex<Option<Instant>>,
    cv: Condvar,
}

fn wake() -> &'static Wake {
    static W: OnceLock<Wake> = OnceLock::new();
    W.get_or_init(|| Wake { poked: Mutex::new(Some(Instant::now())), cv: Condvar::new() })
}

/// Wait this long after the last poke (a sync reloads several times in a row).
const SETTLE: Duration = Duration::from_secs(3);
/// Days left waiting for shooting data or previews: the job looks again after this time.
const WAIT_AGAIN: Duration = Duration::from_secs(10);
/// Passes without any progress after which waiting days are grouped as they are (about two minutes).
const WAIT_ROUNDS: usize = 10;
/// Passes in a row that left days waiting without any progress.
static STALLED: AtomicUsize = AtomicUsize::new(0);
/// Pause per signature: the job never takes a core for long (fans).
const PAUSE: Duration = Duration::from_millis(4);

/// Series detection switched on (setting "seriesDetect", default on).
pub fn enabled() -> bool {
    library::settings::value("seriesDetect").as_bool().unwrap_or(true)
}

/// Stacks changed: the number moves on.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// Something in the library changed (photos added, times corrected, vectors stored): group again soon.
pub fn poke() {
    let w = wake();
    *w.poked.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    w.cv.notify_all();
}

/// The user changed stacks directly (the grid already shows it): reload them, no regrouping needed.
pub fn changed() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// Stop the current pass (setting switched off, quit); the thread waits for the next poke.
pub fn cancel() {
    CANCEL.store(true, Ordering::Relaxed);
}

/// Text for the activity list while the search is shown ([`shown`]; `None`: nothing to show).
/// What the search still has to look at, when known: "12 Tage", "300" photos (the row of the activity list while the
/// user paused the background work, `bg_pause::waiting_tasks`; the job does not count ahead of a pass).
pub fn open_count() -> Option<String> {
    let n = crate::library_ui::thousands;
    match shown() {
        Shown::Searching { phase: Phase::Grouping, done, total } if total > 0 => Some(crate::trf!("{n} Tage", n = n(total.saturating_sub(done)))),
        Shown::Searching { done, total, .. } if total > 0 => Some(n(total.saturating_sub(done))),
        Shown::WaitPreviews { photos } if photos > 0 => Some(n(photos)),
        _ => None,
    }
}

pub fn status() -> Option<String> {
    status_text(shown(), throttled())
}

/// [`status`] for a shown state. Pure (tests).
pub fn status_text(shown: Shown, throttled: bool) -> Option<String> {
    let n = crate::library_ui::thousands;
    let t = match shown {
        Shown::Hidden => return None,
        Shown::WaitIndex => return Some(crate::tr("Serien: warten auf den Suchindex").to_string()),
        Shown::Searching { phase: Phase::Grouping, done, total } if total > 0 => crate::trf!("Serien werden gesucht … {d} von {n} Tagen", d = n(done), n = n(total)),
        Shown::Searching { phase: Phase::Quality, done, total } if total > 0 => crate::trf!("Serien werden geprüft … {d} von {n} Fotos", d = n(done), n = n(total)),
        Shown::Searching { done, total, .. } if total > 0 => crate::trf!("Serien werden gesucht … {d} von {n} Fotos", d = n(done), n = n(total)),
        Shown::Searching { .. } => crate::tr("Serien werden gesucht …").to_string(),
        Shown::WaitPreviews { photos } => crate::trf!("Serien: warten auf Vorschauen · noch {n} Fotos", n = n(photos)),
    };
    Some(if throttled { format!("{t} · {}", crate::tr("gedrosselt: Stromsparmodus")) } else { t })
}

/// State of the series detection while the library has no series yet: a short line for the left panel ("Serien"),
/// a title and at most one short line (state or progress, never an explanation) for the middle of the grid and the
/// row's tooltip. What series are and how to make them: the card "?" of the view ([`crate::help::SERIES_VIEW`]).
#[derive(Clone, Debug, PartialEq)]
pub struct EmptyState {
    pub short: String,
    /// a few characters for the number column of the row "Serien" ("sucht 19/27", "keine", "aus")
    pub count: String,
    pub title: String,
    /// one short line below the title (may be empty)
    pub line: String,
}

/// [`EmptyState`] from the state of the job (the same [`Shown`] as the title bar). Pure (tests).
pub fn empty_state(enabled: bool, shown: Shown, passed: bool, throttled: bool) -> EmptyState {
    let n = crate::library_ui::thousands;
    let slow = if throttled { format!(" · {}", crate::tr("gedrosselt: Stromsparmodus")) } else { String::new() };
    // the left panel is narrow: there only "gedrosselt", the tooltip says why
    let slow_short = if throttled { format!(" · {}", crate::tr("gedrosselt")) } else { String::new() };
    let searching = || crate::tr("Serien werden gesucht").to_string();
    let (short, title, line) = if !enabled {
        (crate::tr("Erkennung aus").to_string(), crate::tr("Serienerkennung ist aus").to_string(), crate::tr("Einstellungen → Bibliothek").to_string())
    } else {
        match shown {
            Shown::WaitIndex => (crate::tr("wartet auf den Suchindex").to_string(), crate::tr("Serien werden vorbereitet").to_string(), crate::tr("Suchindex wird gebaut").to_string()),
            Shown::Searching { phase: Phase::Signatures | Phase::Quality, done, total } if total > 0 => (
                crate::trf!("Suche … {d} von {n} Fotos{s}", d = n(done), n = n(total), s = &slow_short),
                searching(),
                crate::trf!("{d} von {n} Fotos{s}", d = n(done), n = n(total), s = &slow),
            ),
            Shown::Searching { phase: Phase::Grouping, done, total } if total > 0 => (
                crate::trf!("Suche … {d} von {n} Tagen{s}", d = n(done), n = n(total), s = &slow_short),
                searching(),
                crate::trf!("{d} von {n} Tagen{s}", d = n(done), n = n(total), s = &slow),
            ),
            Shown::Searching { .. } => (crate::trf!("Suche …{s}", s = &slow_short), searching(), slow.trim_start_matches(" · ").to_string()),
            Shown::WaitPreviews { photos } => (
                crate::tr("wartet auf Vorschauen").to_string(),
                crate::tr("Serien warten auf Vorschauen").to_string(),
                crate::trf!("noch {n} Fotos", n = n(photos)),
            ),
            Shown::Hidden if passed => (crate::tr("noch keine gefunden").to_string(), crate::tr("Noch keine Serien gefunden").to_string(), String::new()),
            Shown::Hidden => (crate::tr("Suche beginnt …").to_string(), searching(), crate::tr("beginnt gleich").to_string()),
        }
    };
    let count = if !enabled {
        crate::tr("aus").to_string()
    } else {
        match shown {
            Shown::WaitIndex | Shown::WaitPreviews { .. } => crate::tr("wartet").to_string(),
            Shown::Searching { phase: Phase::Signatures | Phase::Grouping | Phase::Quality, done, total } if total > 0 => crate::trf!("sucht {d}/{n}", d = n(done), n = n(total)),
            Shown::Hidden if passed => crate::tr("keine").to_string(),
            _ => crate::tr("sucht …").to_string(),
        }
    };
    EmptyState { short, count, title, line }
}

/// Keys of the series named in the card of the view "Serien" (from `shortcuts.rs`, never by hand).
pub fn help_controls() -> String {
    crate::trf!(
        "Eigener Stapel: Foto → Als Stapel bündeln ({g}) · Sichten: Foto → Serie sichten ({r})",
        g = crate::shortcuts::display("stack_group"),
        r = crate::shortcuts::display("stack_review")
    )
}

/// Start the thread (once; later calls do nothing).
pub fn start(cache: Arc<Cache>) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = sysdirs::thread::Builder::new().name("serien".into()).spawn(move || {
        apply_priority(Stage::Work);
        loop {
            wait_for_poke();
            // an import is running: one pass after it, not one per batch it enters (quiet, no double work)
            while library::import_service::active() {
                sysdirs::thread::sleep(Duration::from_secs(2));
            }
            // the search index has priority (first start, restored backup): wait until it is built, at most 5 minutes
            if index_missing() {
                apply_priority(Stage::WaitIndex);
                set_phase(Phase::WaitIndex, 0, 0);
                let waited = wait_for_index(&|| enabled() && index_missing(), INDEX_WAIT, Duration::from_millis(500));
                if trace() {
                    engine::log(&format!("series trace: waited {} ms for the search index (still missing {})", waited.as_millis(), index_missing()));
                }
            }
            set_phase(Phase::Idle, 0, 0);
            CANCEL.store(false, Ordering::Relaxed);
            if !enabled() {
                continue;
            }
            // its turn in the upkeep's priority list (E4: after previews, shooting data and index, taking turns with
            // faces, offline copies and vectors)
            while library::upkeep::may_run(library::upkeep::Chore::Series).is_err() && !cancelled() {
                sysdirs::thread::sleep(Duration::from_secs(2));
            }
            let Ok(db) = Db::standard() else { continue };
            RUNNING.store(true, Ordering::Relaxed);
            let t = Instant::now();
            let r = pass(&db, &cache);
            RUNNING.store(false, Ordering::Relaxed);
            library::upkeep::done(library::upkeep::Chore::Series);
            if trace() {
                // what the title bar showed before 1.8.0-test.9: one blink per pass
                engine::log(&format!("series trace: pass {} ms, waiting {}, recheck {}", t.elapsed().as_millis(), WAITING.load(Ordering::Relaxed), RECHECK.load(Ordering::Relaxed)));
            }
            MISSING.store(0, Ordering::Relaxed);
            set_phase(Phase::Idle, 0, 0);
            if r.is_ok() && !cancelled() {
                PASSED.store(true, Ordering::Relaxed);
            }
            match r {
                Ok(true) => {
                    GENERATION.fetch_add(1, Ordering::Relaxed);
                }
                Ok(false) => {}
                Err(e) => engine::log(&format!("series: {e}")),
            }
        }
    });
}

/// Wait while `missing` says so, at most `max`, looking every `step`; returns the time waited. The wait ends at the
/// next look after the index is there (the thread waits at UTILITY, so the look is not starved under load).
fn wait_for_index(missing: &dyn Fn() -> bool, max: Duration, step: Duration) -> Duration {
    let t = Instant::now();
    while missing() && t.elapsed() < max {
        sysdirs::thread::sleep(step.min(max.saturating_sub(t.elapsed())));
    }
    t.elapsed()
}

fn index_missing() -> bool {
    crate::library_ui::INDEX_MISSING.load(Ordering::Relaxed)
}

fn wait_for_poke() {
    let w = wake();
    let mut g = w.poked.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        match *g {
            Some(t) if t.elapsed() >= SETTLE => {
                *g = None;
                return;
            }
            Some(t) => {
                let left = SETTLE.saturating_sub(t.elapsed());
                g = w.cv.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
            }
            None => {
                g = w.cv.wait(g).unwrap_or_else(|e| e.into_inner());
            }
        }
    }
}

fn cancelled() -> bool {
    CANCEL.load(Ordering::Relaxed)
}

/// The preview for measuring a photo: graineo's own development or the cache, the level nearest to 1024 px, reduced
/// to at most 1024 px. Never decodes the original.
pub fn preview_for(cache: &Cache, file: i64, path: &str, size: i64, mtime: i64) -> Option<image::RgbImage> {
    let key = preview::cache_key(path, size, mtime);
    let img = preview::read_stored_of_file(file, 1024).or_else(|| preview::read_developed_best(file, 1024).map(|(i, _)| i)).or_else(|| cache.nearest_level(key, 1024).and_then(|l| cache.read(key, l)))?;
    Some(preview::downscale(img, 1024))
}

/// One pass: signatures for the previews there are, then grouping. Returns: stacks changed.
fn pass(db: &Db, cache: &Cache) -> Result<bool, String> {
    let t = Instant::now();
    apply_priority(Stage::Query);
    let todo = library::series::files_without_signature(db);
    apply_priority(Stage::Work);
    if trace() {
        engine::log(&format!("series trace: {} photos without signature, read in {} ms; plan {:?}", todo.len(), t.elapsed().as_millis(), library::series::signature_query_plan(db)));
    }
    let small = preview::small();
    let mut done = 0usize;
    // files whose preview is not there yet: their days wait (grouped without signatures, brackets fell apart)
    let mut waiting: std::collections::HashSet<i64> = std::collections::HashSet::new();
    MISSING.store(todo.len(), Ordering::Relaxed);
    set_phase(Phase::Signatures, 0, todo.len());
    for (k, task) in todo.iter().enumerate() {
        if cancelled() {
            return Ok(false);
        }
        DONE.store(k, Ordering::Relaxed);
        apply_priority(Stage::Work);
        test_slow();
        let key = preview::cache_key(&task.path, task.size, task.mtime);
        // the preview the grid shows: graineo's own development first, else the cache
        let img = preview::read_stored_of_file(task.file, small).or_else(|| preview::read_developed_best(task.file, small).map(|(i, _)| i)).or_else(|| cache.nearest_level(key, small).and_then(|l| cache.read(key, l)));
        if let Some(img) = img {
            let sig = library::series::signature(&img);
            library::series::save_signature(db, task.file, &sig)?;
            done += 1;
            // Low Power Mode: ten times the pause (the job takes longer, the computer stays cool)
            sysdirs::thread::sleep(if throttled() { PAUSE * 10 } else { PAUSE });
        } else {
            waiting.insert(task.file);
        }
        MISSING.store(todo.len() - k - 1, Ordering::Relaxed);
    }
    set_phase(Phase::Grouping, 0, 0);
    // shooting data not read yet (right after an import the sync that reads it may not run – QA 1.5.0-test.5: the
    // series stayed in pieces until the next start): read it here, as the sync does, before grouping
    apply_priority(Stage::Query);
    let unread: i64 = db.conn.query_row("SELECT count(*) FROM file WHERE exif = 0 AND status = 0 AND format <> 'VIDEO'", [], |r| r.get(0)).unwrap_or(0);
    apply_priority(Stage::Work);
    if unread > 0 && !cancelled() {
        match library::exif::backfill(db, 5_000, &CANCEL) {
            Ok(n) if n > 0 => {
                engine::log(&format!("series: shooting data of {n} photos read before grouping"));
                ROWS.fetch_add(1, Ordering::Relaxed);
                // an idle window draws no frame: wake it, so the grid reloads (and the views derived from the rows follow)
                if let Some(ctx) = crate::ui_watchdog::ui_ctx() {
                    ctx.request_repaint();
                }
            }
            Ok(_) => {}
            Err(e) => engine::log(&format!("series: reading shooting data failed: {e}")),
        }
    }
    // days whose photos are not complete wait (shooting data, previews) – but not for ever: after
    // [`WAIT_ROUNDS`] passes without any progress they are grouped as they are
    let give_up = STALLED.load(Ordering::Relaxed) >= WAIT_ROUNDS;
    // reading the capture days is a query; the first progress call comes after it, the grouping is work
    apply_priority(Stage::Query);
    let stats = library::series::regroup_ready(db, false, &cancelled, &|d, n| {
        apply_priority(Stage::Work);
        set_phase(Phase::Grouping, d, n);
        test_slow();
    }, (!give_up).then_some(&waiting));
    apply_priority(Stage::Work);
    let stats = stats?;
    if stats.waiting_days > 0 && !cancelled() {
        if done == 0 && stats.regrouped_days == 0 {
            STALLED.fetch_add(1, Ordering::Relaxed);
        } else {
            STALLED.store(0, Ordering::Relaxed);
        }
        // look again in a while, in this session (the previews and shooting data come in the background)
        WAITING.store(waiting.len(), Ordering::Relaxed);
        RECHECK.store(true, Ordering::Relaxed);
        let _ = sysdirs::thread::Builder::new().name("serien-warten".into()).spawn(|| {
            sysdirs::thread::sleep(WAIT_AGAIN);
            poke();
            RECHECK.store(false, Ordering::Relaxed);
        });
    } else {
        STALLED.store(0, Ordering::Relaxed);
        WAITING.store(0, Ordering::Relaxed);
    }
    // quality hints for the members of stacks (preview ≤ 1024 px, faces with Vision on macOS)
    apply_priority(Stage::Query);
    let todo = library::series_quality::stack_files_without_quality(db);
    apply_priority(Stage::Work);
    MISSING.store(todo.len(), Ordering::Relaxed);
    set_phase(Phase::Quality, 0, todo.len());
    let mut measured = 0usize;
    for (k, (file, path, size, mtime, _, _)) in todo.iter().enumerate() {
        if cancelled() {
            break;
        }
        apply_priority(Stage::Work);
        if let Some(img) = preview_for(cache, *file, path, *size, *mtime) {
            let (q, _) = library::series_quality::measure_all(&img);
            library::series_quality::save(db, *file, &q)?;
            measured += 1;
            sysdirs::thread::sleep(if throttled() { PAUSE * 50 } else { PAUSE * 5 });
        }
        MISSING.store(todo.len() - k - 1, Ordering::Relaxed);
    }
    if measured > 0 {
        engine::log(&format!("series: quality of {measured} photos measured"));
    }
    if done > 0 || stats.regrouped_days > 0 {
        engine::log(&format!(
            "series: {done} signatures, {} of {} days grouped ({} new, {} kept, {} removed stacks) in {} ms",
            stats.regrouped_days,
            stats.days,
            stats.stacks_created,
            stats.stacks_kept,
            stats.stacks_removed,
            t.elapsed().as_millis()
        ));
    }
    Ok(stats.stacks_created + stats.stacks_removed > 0 || stats.regrouped_days > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: Raw = Raw { phase: Phase::Idle, done: 0, total: 0, running: false, waiting: 0, follow_up: false };

    fn sig(done: usize, total: usize) -> Raw {
        Raw { phase: Phase::Signatures, done, total, running: true, ..IDLE }
    }

    /// Runs a time line of the job's states (milliseconds from the start, state) through one presenter; returns what
    /// was shown at each step.
    fn run(steps: &[(u64, Raw)]) -> (Vec<Shown>, bool) {
        let t0 = Instant::now();
        let mut p = Presenter::default();
        let mut finished = false;
        let out = steps
            .iter()
            .map(|&(ms, raw)| {
                let s = p.step(raw, t0 + Duration::from_millis(ms));
                finished |= p.take_finished();
                s
            })
            .collect();
        (out, finished)
    }

    fn hidden(v: &[Shown]) -> Vec<bool> {
        v.iter().map(|s| *s == Shown::Hidden).collect()
    }

    /// Short passes (a reload, a batch of search vectors) never show, however often they come: the blinking the tester
    /// saw in the title bar.
    #[test]
    fn short_passes_never_show() {
        let mut steps = Vec::new();
        for k in 0..20u64 {
            let t = k * 4_000;
            steps.push((t, Raw { phase: Phase::Grouping, done: 3, total: 9, running: true, ..IDLE }));
            steps.push((t + 300, Raw { phase: Phase::Quality, running: true, ..IDLE }));
            steps.push((t + 600, IDLE));
            steps.push((t + 1_500, Raw { follow_up: true, ..IDLE }));
        }
        let (v, finished) = run(&steps);
        assert!(v.iter().all(|s| *s == Shown::Hidden), "{v:?}");
        assert!(!finished);
    }

    /// A long search: shown after a second, stays across the gaps between passes while more is coming (photos waiting
    /// for previews), counts the photos over the whole search, ends after the hold time and says once that it finished.
    #[test]
    fn long_search_is_one_calm_state() {
        let steps = [
            (0, sig(0, 42_000)),
            (500, sig(100, 42_000)),
            (1_200, sig(300, 42_000)),
            (30_000, sig(40_000, 42_000)),
            // pass ends, 2,000 photos wait for their previews, a look again is scheduled
            (31_000, Raw { waiting: 2_000, follow_up: true, ..IDLE }),
            (40_000, Raw { waiting: 2_000, follow_up: true, ..IDLE }),
            // next pass: counts again from its own todo (2,000 left)
            (44_000, sig(500, 2_000)),
            (46_000, Raw { phase: Phase::Grouping, done: 10, total: 365, running: true, ..IDLE }),
            (47_000, IDLE),
            (47_900, IDLE),
            (48_100, IDLE),
            (51_000, IDLE),
        ];
        let (v, finished) = run(&steps);
        assert_eq!(hidden(&v), [true, true, false, false, false, false, false, false, false, false, true, true]);
        assert_eq!(v[2], Shown::Searching { phase: Phase::Signatures, done: 300, total: 42_000 });
        assert_eq!(v[4], Shown::WaitPreviews { photos: 2_000 });
        // the second pass continues the count of the first: 40,500 of 42,000, not 500 of 2,000
        assert_eq!(v[6], Shown::Searching { phase: Phase::Signatures, done: 40_500, total: 42_000 });
        assert_eq!(v[7], Shown::Searching { phase: Phase::Grouping, done: 10, total: 365 });
        // within the hold time the last state stays
        assert_eq!(v[9], v[7]);
        assert!(finished, "a search shown for longer than LONG says it has finished");
    }

    /// The display never goes Hidden → shown → Hidden → shown while one search runs with gaps (the flicker), whatever
    /// the gaps between passes (settle time 3 s, look again 10 s), as long as the job says more is coming.
    #[test]
    fn no_flicker_between_passes() {
        let mut steps = vec![(0, sig(0, 1_000)), (2_000, sig(200, 1_000))];
        let mut t = 2_000;
        for _ in 0..30 {
            t += 1_000;
            steps.push((t, Raw { waiting: 800, follow_up: true, ..IDLE }));
            t += 13_000;
            steps.push((t, Raw { waiting: 800, follow_up: true, ..IDLE }));
            t += 100;
            steps.push((t, sig(10, 800)));
        }
        let (v, _) = run(&steps);
        let changes = hidden(&v).windows(2).filter(|w| w[0] != w[1]).count();
        assert_eq!(changes, 1, "shown once and kept: {:?}", hidden(&v));
    }

    /// Passes that only look again at the photos waiting for their previews keep the state "waiting" (measured in a
    /// test library: the text swapped every 6–13 s between "1 401 von 1 500" and "warten auf Vorschauen"); a pass with
    /// new photos shows the search again.
    #[test]
    fn looking_again_stays_waiting() {
        let wait = Raw { waiting: 100, follow_up: true, ..IDLE };
        let again = |phase: Phase, done: usize, total: usize| Raw { phase, done, total, running: true, waiting: 100, follow_up: false };
        let (v, _) = run(&[
            (0, sig(0, 1_500)),
            (2_000, sig(1_400, 1_500)),
            (3_000, wait),
            (16_000, again(Phase::Signatures, 1, 100)),
            (17_000, again(Phase::Grouping, 3, 14)),
            (18_000, again(Phase::Quality, 0, 0)),
            (19_000, wait),
            (30_000, again(Phase::Signatures, 0, 400)),
        ]);
        assert_eq!(v[1], Shown::Searching { phase: Phase::Signatures, done: 1_400, total: 1_500 });
        assert!(v[2..7].iter().all(|s| *s == Shown::WaitPreviews { photos: 100 }), "{v:?}");
        assert!(matches!(v[7], Shown::Searching { phase: Phase::Signatures, .. }), "new photos: searching again");
    }

    /// A short search (under LONG) ends without the note; waiting for the search index shows like work.
    #[test]
    fn short_search_ends_quietly_and_index_wait_shows() {
        let (v, finished) = run(&[(0, sig(0, 50)), (1_500, sig(40, 50)), (2_000, IDLE), (4_100, IDLE)]);
        assert_eq!(hidden(&v), [true, false, false, true]);
        assert!(!finished);
        let wait = Raw { phase: Phase::WaitIndex, ..IDLE };
        let (v, _) = run(&[(0, wait), (1_000, wait)]);
        assert_eq!(v, [Shown::Hidden, Shown::WaitIndex]);
    }

    /// The wait for the search index shows only while it lasts: the pass after it (its first query may take
    /// minutes under load) shows as the search, never as the wait (1.8.0-test.9: the wait stood 10 minutes).
    #[test]
    fn index_wait_ends_when_the_pass_starts() {
        let wait = Raw { phase: Phase::WaitIndex, ..IDLE };
        // the wait, then a pass whose first query is still running (phase Idle, running), for minutes
        let mut steps = vec![(0, wait), (1_500, wait), (11_000, wait), (11_100, Raw { running: true, ..IDLE })];
        for t in (20_000..600_000).step_by(30_000) {
            steps.push((t, Raw { running: true, ..IDLE }));
        }
        let (v, _) = run(&steps);
        assert_eq!(v[1], Shown::WaitIndex);
        assert!(v[3..].iter().all(|s| *s == Shown::Searching { phase: Phase::Idle, done: 0, total: 0 }), "{v:?}");
        // the signatures then count as usual
        let (v, _) = run(&[(0, wait), (1_500, wait), (2_000, Raw { running: true, ..IDLE }), (3_000, sig(5, 100))]);
        assert_eq!(v[3], Shown::Searching { phase: Phase::Signatures, done: 5, total: 100 });
    }

    /// The wait loop ends at the next look after the index is built, not at its limit.
    #[test]
    fn index_wait_returns_once_the_index_is_there() {
        let missing = Arc::new(AtomicBool::new(true));
        let m = missing.clone();
        let flip = sysdirs::thread::spawn(move || {
            sysdirs::thread::sleep(Duration::from_millis(200));
            m.store(false, Ordering::Relaxed);
        });
        let waited = wait_for_index(&|| missing.load(Ordering::Relaxed), Duration::from_secs(30), Duration::from_millis(20));
        flip.join().unwrap();
        assert!(waited >= Duration::from_millis(200) && waited < Duration::from_secs(5), "waited {waited:?}");
        // never longer than the limit, nothing to wait for: back at once
        assert!(wait_for_index(&|| true, Duration::from_millis(100), Duration::from_millis(500)) < Duration::from_millis(400));
        assert!(wait_for_index(&|| false, Duration::from_secs(30), Duration::from_millis(500)) < Duration::from_millis(50));
    }

    /// Priority classes: SQL reads, the index wait and the watched view at UTILITY, the work alone at BACKGROUND;
    /// the test hook forces one class.
    #[test]
    fn priority_classes() {
        use pools::platform::Priority::{Background, Utility};
        let table = [
            (Stage::Query, false, None, Utility),
            (Stage::Query, true, None, Utility),
            (Stage::WaitIndex, false, None, Utility),
            (Stage::Work, false, None, Background),
            (Stage::Work, true, None, Utility),
            (Stage::Work, false, Some(Utility), Utility),
            (Stage::Query, true, Some(Background), Background),
        ];
        for (stage, watched, forced, want) in table {
            assert_eq!(priority(stage, watched, forced), want, "{stage:?} watched {watched} forced {forced:?}");
        }
        // the view counts as watched for a few seconds after its last frame, then the work is quiet again
        assert!(!watched_at(0, 10));
        assert!(watched_at(1_000, 1_000));
        assert!(watched_at(1_000, 3_900));
        assert!(!watched_at(1_000, 4_100));
    }

    #[test]
    fn texts_of_the_shown_states() {
        assert_eq!(status_text(Shown::Hidden, false), None);
        assert_eq!(status_text(Shown::Searching { phase: Phase::Signatures, done: 12_400, total: 42_000 }, false).as_deref(), Some("Serien werden gesucht … 12\u{202f}400 von 42\u{202f}000 Fotos"));
        assert_eq!(status_text(Shown::WaitPreviews { photos: 37 }, false).as_deref(), Some("Serien: warten auf Vorschauen · noch 37 Fotos"));
        // the title bar's short form: word and progress
        let t = status_text(Shown::Searching { phase: Phase::Grouping, done: 3, total: 9 }, false).unwrap();
        assert_eq!(crate::activity::progress_of(&t).as_deref(), Some("3/9"));
    }
}
