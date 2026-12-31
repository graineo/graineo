//! Upkeep of the library: one lean planner for the work nobody waits for (1.9.0).
//!
//! - **Every kind of background work is a [`Chore`]** and asks here before each piece ([`piece`], [`wait_for`]); a thread
//!   holds the [`Piece`] while it works. A background connection demands it: a write block without one is an error in
//!   tests and a line in the log of the app ([`crate::conn`]).
//! - **What a chore waits for**: earlier work it really needs or that reads the same drive ([`Chore::earlier`], with
//!   aging: after [`AGING`] a piece anyway); the turns of the heavy ones ([`SLICE`]); a job of the user ([`job`]): export,
//!   import, moving and print get the computer, only short database work goes on beside them; short memory: nothing
//!   that computes or needs much memory begins, database blocks get smaller.
//! - **One upkeep thread** ([`start`]) does the post-processing of a sync in short pieces: stale metadata, place names
//!   the library knows, the header pass ([`crate::header_pass`], [`PIECE`] files per piece) and the search index
//!   (incremental, [`crate::search::update_missing`]). Before each piece it yields to a foreground that really
//!   computes ([`crate::foreground::Yield`]) and takes its pace from the app ([`Pacer`]). Every piece stores its state
//!   per file, so stopping (app quits) loses nothing and the next start continues.
//! - **One source for progress and remaining time** ([`Progress`], [`remaining`]).
//! - **Paused by the user**: all background work at once ([`set_paused`]) or one chore ([`set_chore_paused`]). A paused
//!   chore holds nobody back; its write block ends in the middle of the statement and is repeated later. Not
//!   persistent: the next start runs again. Work the user started or is looking at (visible tiles, the opened photo)
//!   does not ask here.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;
use sysdirs::clock::Instant;

use crate::db::Db;
use crate::header_pass::Pace;

/// Kinds of background work.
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
    /// search vectors of photos and descriptions
    Vectors,
    Series,
    /// automatic sync with the folders
    Sync,
    /// reading new sidecars
    Sidecars,
    /// RAW+JPEG pairs
    Pairs,
    /// photos in the folders that are not in the library
    NotInCatalog,
    ApplePhotos,
    /// small previews of edited photos, previews of an older computation
    Developed,
    /// bitmap masks of pasted settings
    Masks,
    /// picture styles read ahead
    Styles,
    /// aesthetic scores (has a pause of its own as well, `aesthetic::status`)
    Scores,
    /// one-time conversions, tidying up
    Care,
    /// metadata written into JPEG files: only the common pause holds it
    Embed,
    /// neural denoising of photos the user left before it was complete
    Denoise,
}

const COUNT: usize = 20;
const ALL: [Chore; COUNT] = [
    Chore::Raster, Chore::Header, Chore::Lens, Chore::Index, Chore::Faces, Chore::Offline, Chore::Vectors, Chore::Series, Chore::Sync, Chore::Sidecars,
    Chore::Pairs, Chore::NotInCatalog, Chore::ApplePhotos, Chore::Developed, Chore::Masks, Chore::Styles, Chore::Scores, Chore::Care, Chore::Embed,
    Chore::Denoise,
];

impl Chore {
    pub fn all() -> impl Iterator<Item = Chore> {
        ALL.into_iter()
    }

    fn idx(self) -> usize {
        self as usize
    }

    /// Faces, offline copies, vectors, scores, neural denoising: only one of them computes at a time, they take turns.
    pub fn fair(self) -> bool {
        matches!(self, Chore::Faces | Chore::Offline | Chore::Vectors | Chore::Scores | Chore::Denoise)
    }

    /// Computes for long or needs much memory.
    pub fn heavy(self) -> bool {
        self.fair() || matches!(self, Chore::Raster | Chore::Developed | Chore::Masks)
    }

    /// Only the database, in short blocks: may go on beside a job of the user.
    fn database_only(self) -> bool {
        matches!(self, Chore::Index | Chore::Series | Chore::Pairs)
    }

    /// Has the user a pause for this chore alone?
    pub fn pausable(self) -> bool {
        !matches!(self, Chore::Embed)
    }

    /// Chores this one waits for: the index and the pairs need the shooting data (else the work is done twice); the
    /// others only stand behind the previews of the grid, which read the same drive or compute as well. The series look
    /// themselves at which days are complete; the offline copies have their order in the preview generator.
    fn earlier(self) -> &'static [Chore] {
        match self {
            Chore::Header | Chore::Lens | Chore::Faces | Chore::Vectors | Chore::Scores => &[Chore::Raster],
            Chore::Index | Chore::Pairs => &[Chore::Header],
            _ => &[],
        }
    }
}

/// A waiting chore of the fair group gets a piece anyway after this long (nothing starves behind 25 000 previews).
pub const AGING: Duration = Duration::from_secs(120);
/// The same for the light chores (shooting data, index …): a piece at least every 10 s, so sorting by date and the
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
    /// a job of the user has the computer
    Job(JobKind),
    /// memory is short
    Memory,
    /// quiet mode (battery, low-power mode, heat): mass work pauses
    Quiet,
    /// the user paused this chore or all background work ([`set_chore_paused`], [`set_paused`])
    User,
}

// ───────────────────────────────────────────── jobs of the user

/// What the user ordered and watches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    Export,
    Import,
    Move,
    Print,
    /// Lightroom import, check, "+", rebuild: they write the library all the time
    Library,
}

impl JobKind {
    fn holds(self, c: Chore) -> bool {
        match self {
            // their own steps read the same files and tables; previews, faces … go on as they are not in the way
            JobKind::Library => !c.heavy() && !matches!(c, Chore::Embed | Chore::Sync),
            // the series once after the import, not after each of its batches
            JobKind::Import => !matches!(c, Chore::Index | Chore::Pairs | Chore::Embed),
            _ => !c.database_only() && c != Chore::Embed,
        }
    }
}

static JOBS: Mutex<Vec<(u64, JobKind, Instant)>> = Mutex::new(Vec::new());

/// A job of the user runs as long as this lives.
#[must_use = "the job ends when the guard is dropped"]
#[derive(Debug)]
pub struct Job(u64);

/// Announce a job of the user: the background gives way to it ([`Wait::Job`]).
pub fn job(kind: JobKind) -> Job {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).push((id, kind, Instant::now()));
    Job(id)
}

impl Drop for Job {
    fn drop(&mut self) {
        let mut j = JOBS.lock().unwrap_or_else(|e| e.into_inner());
        j.retain(|x| x.0 != self.0);
        let last = j.is_empty();
        drop(j);
        if last {
            wake(false);
        }
    }
}

/// Does a job of the user run (its kind, the one that began first)?
pub fn job_running() -> Option<JobKind> {
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).first().map(|j| j.1)
}

/// After this long a job no longer holds everything: a waiting chore gets a piece every [`JOB_PIECE_GAP`].
pub const JOB_LONG: Duration = Duration::from_secs(600);
pub const JOB_PIECE_GAP: Duration = Duration::from_secs(120);

/// What stands around a decision of the planner.
#[derive(Clone, Debug, Default)]
struct Around {
    jobs: Vec<(JobKind, Instant)>,
    memory_short: bool,
}

impl Around {
    fn now() -> Around {
        Around { jobs: JOBS.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|j| (j.1, j.2)).collect(), memory_short: memory_short() }
    }
}

/// Is the memory short (asked at most twice a second)?
pub fn memory_short() -> bool {
    // (the unit tests hand it in, [`Around`]; the machine they run on must not decide)
    if cfg!(test) {
        return false;
    }
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut l = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, short)) = l.filter(|(at, _)| at.elapsed() < Duration::from_millis(500)) {
        return short;
    }
    let short = pools::platform::memory_pressure() != pools::platform::Pressure::Normal;
    *l = Some((Instant::now(), short));
    short
}

/// Open work from which a chore counts as mass work (paused in quiet mode).
pub const MASS: usize = 2000;

static QUIET: AtomicBool = AtomicBool::new(false);

/// Quiet mode on or off (the app follows the power state: automatic, no setting).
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

/// The common pause alone, for work that is no [`Chore`] (an import of a foreign catalog, moving the cache). [`may_run`]
/// asks it first.
pub fn gate() -> Result<(), Wait> {
    if paused() { Err(Wait::User) } else { Ok(()) }
}

/// Chores paused one by one, a bit each: a copy of [`Gates::paused`] for SQLite's callback, which must not lock.
static CHORES_PAUSED: AtomicU32 = AtomicU32::new(0);

/// Pause (`true`) or resume one chore (its row of the activity list). Holds until resumed, [`request_now`] or the end
/// of the program.
pub fn set_chore_paused(c: Chore, on: bool) {
    if !c.pausable() {
        return;
    }
    let mut g = gates();
    g.paused[c.idx()] = on;
    if on {
        CHORES_PAUSED.fetch_or(1 << c.idx(), Ordering::SeqCst);
        g.release(c);
    } else {
        CHORES_PAUSED.fetch_and(!(1 << c.idx()), Ordering::SeqCst);
        g.blocked[c.idx()] = None;
    }
    drop(g);
    if !on {
        wake(false);
    }
}

/// Did the user pause this chore (alone)?
pub fn chore_paused(c: Chore) -> bool {
    CHORES_PAUSED.load(Ordering::SeqCst) & (1 << c.idx()) != 0
}

// ───────────────────────────────────────────── pieces

thread_local! {
    /// the chore this thread works on, and whether the thread has other chores to go on with when it is paused
    static HERE: std::cell::Cell<Option<(Chore, bool)>> = const { std::cell::Cell::new(None) };
}

/// This thread works on a chore as long as this lives.
#[must_use = "the piece ends when the guard is dropped"]
pub struct Piece {
    before: Option<(Chore, bool)>,
    chore: Chore,
    _thread: std::marker::PhantomData<*const ()>,
}

impl Piece {
    fn enter(chore: Chore, shared: bool) -> Piece {
        Piece { before: HERE.with(|h| h.replace(Some((chore, shared)))), chore, _thread: std::marker::PhantomData }
    }

    /// Between two parts of the work: waits until the chore may go on. `false`: `stop` ended the wait.
    pub fn next(&self, stop: &dyn Fn() -> bool) -> bool {
        wait_until_free(self.chore, stop)
    }
}

impl Drop for Piece {
    fn drop(&mut self) {
        let _ = HERE.try_with(|h| h.set(self.before));
    }
}

/// The next piece of work of chore `c`, or what it waits for.
pub fn piece(c: Chore) -> Result<Piece, Wait> {
    may_run(c).map(|()| Piece::enter(c, false))
}

/// Waits for the next piece of chore `c`; `None`: `stop` ended the wait.
pub fn wait_for(c: Chore, stop: &dyn Fn() -> bool) -> Option<Piece> {
    wait_until_free(c, stop).then(|| Piece::enter(c, false))
}

/// [`wait_for`] for a thread with several chores: `None` also when the user paused this one alone (the thread goes on
/// with the next; the work stays open).
pub fn turn_of(c: Chore) -> Option<Piece> {
    wait_for(c, &|| stopping() || chore_paused(c))
}

fn wait_until_free(c: Chore, stop: &dyn Fn() -> bool) -> bool {
    while may_run(c).is_err() {
        if stop() {
            return false;
        }
        sysdirs::thread::sleep(Duration::from_millis(200));
    }
    !stop()
}

/// The chore this thread works on.
pub fn current() -> Option<Chore> {
    HERE.try_with(|h| h.get()).ok().flatten().map(|h| h.0)
}

/// Must the work of this thread stop right now (the common pause, or its chore is paused)? Without locks.
pub(crate) fn paused_here() -> bool {
    paused() || current().is_some_and(chore_paused)
}

/// This thread's chore is paused, and the thread has other chores to go on with: its block ends with an error instead
/// of waiting.
pub(crate) fn leaves_here() -> bool {
    !paused() && HERE.try_with(|h| h.get()).ok().flatten().is_some_and(|(c, shared)| shared && chore_paused(c))
}

/// Blocks while the user paused the background work (polling five times a second); `false` when `stop` ended the wait.
pub fn wait_while_paused(stop: &dyn Fn() -> bool) -> bool {
    while gate().is_err() {
        if stop() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    !stop()
}

#[derive(Default)]
struct Gates {
    open: [usize; COUNT],
    /// since when a chore asks without getting a piece
    waiting: [Option<Instant>; COUNT],
    /// last time a fair chore got a turn
    served: [Option<Instant>; COUNT],
    /// the fair chore whose turn it is, and since when
    turn: Option<(Chore, Instant)>,
    /// the user asked for this chore (a button): it skips the priority list and the turns until it is done
    urgent: [bool; COUNT],
    /// why a chore waited at its last question (`None`: it got its piece)
    blocked: [Option<Wait>; COUNT],
    /// the chore cannot or may not run at all right now (module missing, consent missing, switched off): it neither
    /// holds earlier work against the others nor keeps a turn nor counts among the waiting ones
    unavailable: [bool; COUNT],
    /// paused by the user: for the others like `unavailable`
    paused: [bool; COUNT],
    /// the last piece given beside a long job, and to whom
    beside_job: Option<(Chore, Instant)>,
}

impl Gates {
    /// Nobody waits for this chore.
    fn out(&self, c: Chore) -> bool {
        self.unavailable[c.idx()] || self.paused[c.idx()]
    }

    /// The chore stops asking: its turn is free.
    fn release(&mut self, c: Chore) {
        self.waiting[c.idx()] = None;
        if self.turn.is_some_and(|(t, _)| t == c) {
            self.turn = None;
        }
    }
}

static GATES: Mutex<Option<Gates>> = Mutex::new(None);

struct GatesGuard(std::sync::MutexGuard<'static, Option<Gates>>);

impl std::ops::Deref for GatesGuard {
    type Target = Gates;
    fn deref(&self) -> &Gates {
        self.0.as_ref().expect("set in gates()")
    }
}

impl std::ops::DerefMut for GatesGuard {
    fn deref_mut(&mut self) -> &mut Gates {
        self.0.as_mut().expect("set in gates()")
    }
}

fn gates() -> GatesGuard {
    let mut g = GATES.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(Gates::default);
    GatesGuard(g)
}

/// The owner of a chore reports how much is open (0 = done).
pub fn report_open(c: Chore, n: usize) {
    let mut g = gates();
    g.open[c.idx()] = n;
    if n == 0 {
        g.release(c);
    }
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
        g.blocked[c.idx()] = None;
        g.release(c);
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
    let r = may_run_at(&mut g, c, Instant::now(), &Around::now());
    g.blocked[c.idx()] = r.err();
    r
}

/// May chore `c` work on what is on screen right now? Such a piece does not wait for earlier chores, turns or the quiet
/// mode; the pauses of the user, a job that holds the chore (export, import) and short memory stop it like any other.
pub fn may_run_visible(c: Chore) -> Result<(), Wait> {
    gate()?;
    may_run_visible_at(&gates(), c, &Around::now())
}

fn may_run_visible_at(g: &Gates, c: Chore, around: &Around) -> Result<(), Wait> {
    if g.paused[c.idx()] {
        return Err(Wait::User);
    }
    if around.memory_short && c.heavy() {
        return Err(Wait::Memory);
    }
    around.jobs.iter().find(|j| j.0.holds(c)).map_or(Ok(()), |j| Err(Wait::Job(j.0)))
}

/// The user asked for this chore explicitly ("Neu berechnen"): until it reports [`done`] it does not wait for earlier
/// chores, the turns of the fair group, quiet mode, a job or memory; only the user's pause stops it. Wakes the
/// upkeep thread. Ends the pause of this chore.
pub fn request_now(c: Chore) {
    if chore_paused(c) {
        set_chore_paused(c, false);
    }
    gates().urgent[c.idx()] = true;
    wake(false);
}

/// Why chore `c` waits right now (as of its last question); `None`: it runs or has nothing to do.
pub fn waiting_for(c: Chore) -> Option<Wait> {
    gates().blocked[c.idx()]
}

fn may_run_at(g: &mut Gates, c: Chore, now: Instant, around: &Around) -> Result<(), Wait> {
    let i = c.idx();
    if g.paused[i] {
        return Err(Wait::User);
    }
    if g.urgent[i] {
        g.waiting[i] = None;
        if c.fair() {
            g.served[i] = Some(now);
        }
        return Ok(());
    }
    let since = *g.waiting[i].get_or_insert(now);
    // the computer's memory: nothing that needs much of it begins, however long it waits
    if around.memory_short && c.heavy() {
        return Err(Wait::Memory);
    }
    if let Some((kind, _)) = around.jobs.iter().find(|j| j.0.holds(c) || around.memory_short && j.0 != JobKind::Library && c.database_only()) {
        // a long job: one waiting chore gets a piece now and then, not the same one twice while another one waits
        let long = around.jobs.iter().all(|j| now.duration_since(j.1) >= JOB_LONG);
        let another = |g: &Gates| ALL.iter().any(|o| *o != c && !g.out(*o) && g.waiting[o.idx()].is_some_and(|t| t < since || now.duration_since(t) >= JOB_PIECE_GAP));
        let free = match g.beside_job {
            None => true,
            Some((last, at)) => now.duration_since(at) >= JOB_PIECE_GAP * if last == c && another(g) { 2 } else { 1 },
        };
        if around.memory_short || !long || !free {
            return Err(Wait::Job(*kind));
        }
        g.beside_job = Some((c, now));
        g.waiting[i] = None;
        return Ok(());
    }
    let aged = now.duration_since(since) >= c.aging();
    if let Some(e) = c.earlier().iter().find(|e| g.open[e.idx()] > 0 && !g.out(**e)) {
        if !aged && !c.small_first(g.open[i]) {
            return Err(Wait::Earlier(*e));
        }
    }
    // quiet mode: mass work of the fair group waits (no aging: it is the user's power state)
    if c.fair() && QUIET.load(Ordering::Relaxed) && g.open[i] >= MASS {
        return Err(Wait::Quiet);
    }
    if c.fair() {
        let others: Vec<Chore> = ALL.iter().copied().filter(|o| o.fair() && *o != c && g.waiting[o.idx()].is_some() && !g.out(*o)).collect();
        let oldest = |g: &Gates, cands: &[Chore]| cands.iter().copied().min_by_key(|o| g.served[o.idx()]);
        match g.turn {
            // the own turn ends after the slice when another one waits
            Some((t, at)) if t == c => {
                if now.duration_since(at) >= SLICE && !others.is_empty() {
                    g.turn = None;
                    return Err(Wait::Turn(oldest(g, &others).unwrap_or(c)));
                }
            }
            Some((t, at)) if now.duration_since(at) < SLICE && !g.out(t) => return Err(Wait::Turn(t)),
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
    g.urgent[c.idx()] = false;
    g.blocked[c.idx()] = None;
    g.release(c);
}

/// Is `path` on a drive an import is copying to right now?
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

/// Time still to go from the share done and the active time, only once it is reliable: at least 10 %
/// done and 30 s active; otherwise `None` (the display says "läuft seit …"). The one formula for upkeep work.
pub fn remaining(fraction: f32, active: Duration) -> Option<Duration> {
    (fraction >= 0.1 && fraction < 1.0 && active >= Duration::from_secs(30)).then(|| active.mul_f32((1.0 - fraction) / fraction))
}

// ───────────────────────────────────────────── The upkeep thread

/// What the app decides for the upkeep thread.
pub trait Pacer: Send + Sync {
    /// pace of the next piece (quiet or fast)
    fn pace(&self) -> Pace;
    /// something changed the app shows (capture dates, index built, done)
    fn changed(&self, e: Event);
    /// Wake the UI when the displayed background progress changes.
    fn status_changed(&self) {}
    /// on mains power (mass work keeps the app from App Nap only then)
    fn on_mains(&self) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// capture dates were committed (the grid sorts by them)
    CaptureDates,
    /// photos got a location: a place name or location fields of the file (the place filters read them)
    Places,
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
            for c in [Chore::Header, Chore::Lens, Chore::Index] {
                // (what the user paused stays open and is taken up when resumed)
                if !chore_paused(c) {
                    report_open(c, 0);
                }
            }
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

/// The app quits ([`stop`]).
pub fn stopping() -> bool {
    SHARED.get().is_some_and(|s| s.stop.load(Ordering::Relaxed))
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
    // the next piece of `c`: waits for its turn and yields to the foreground. `None`: stopped, or the user paused
    // this chore (the thread goes on with the next one; resuming wakes it)
    let next = |c: Chore| -> Option<Piece> {
        loop {
            if stopped() || chore_paused(c) {
                return None;
            }
            let Err(w) = may_run(c) else { break };
            s.status.lock().unwrap_or_else(|e| e.into_inner()).waiting = Some(w);
            s.pacer.status_changed();
            std::thread::sleep(Duration::from_millis(300));
        }
        s.status.lock().unwrap_or_else(|e| e.into_inner()).waiting = None;
        yielding.now(&stopped);
        Some(Piece::enter(c, true))
    };
    // a block broken off by the pause of its chore is no error
    let left = |c: Chore| stopped() || chore_paused(c);
    let pace = || {
        let p = s.pacer.pace();
        pools::platform::set_priority(p.priority);
        p
    };
    let db = Db::standard().map_err(|e| e.to_string())?;
    pace();
    let t_pass = Instant::now();
    let stage = |what: &str| eprintln!("upkeep: {what} after {} ms", t_pass.elapsed().as_millis());
    if let Some(_piece) = next(Chore::Care) {
        // exports that ended with the program before the library had them
        if let Err(e) = crate::export_pending::settle(&db) {
            eprintln!("upkeep: exports not entered: {e}");
        }
        let _ = crate::exif::add_fixed_lenses_once(&db);
        let _ = crate::metadata_reread::mark_empty_once(&db);
        let _ = crate::metadata_reread::mark_lensless_once(&db);
    }
    // a failing query skips the pass (as before), it does not end the chain
    let total = crate::metadata_reread::count_stale(&db).unwrap_or(0);
    let (mut done, mut after) = (0usize, 0i64);
    report_open(Chore::Lens, total);
    if total > 0 { set(Chore::Lens, 0, total); }
    while done < total {
        let Some(_piece) = next(Chore::Lens) else { break };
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
    if !chore_paused(Chore::Lens) {
        report_open(Chore::Lens, 0);
    }
    stage("lens done");
    let mut named = Vec::new();
    // (looks up what the library knows, a few pages: not in the turn of the header pass behind the previews)
    if let Some(_piece) = next(Chore::Care) {
        named = crate::places::backfill_known(&db, 100_000, stop, &|_| {}).unwrap_or_default().named;
    }
    if !named.is_empty() {
        s.pacer.changed(Event::Places);
    }
    stage("places known");
    // without a search index the search finds nothing: build it first (stepwise, `search::build_index`)
    let without_index = db.info("search_index").is_none();
    if without_index || full_index {
        set(Chore::Index, 0, 0);
        report_open(Chore::Index, 1);
        match next(Chore::Index) {
            Some(_piece) => {
                pace();
                match crate::search::build_index(&db) {
                    Ok((n, ms)) => {
                        eprintln!("upkeep: search index built ({n} images, {ms} ms)");
                        s.pacer.changed(Event::IndexBuilt);
                        named.clear();
                    }
                    Err(e) if !left(Chore::Index) => return Err(e),
                    Err(_) => {}
                }
            }
            None => s.wake.lock().unwrap_or_else(|e| e.into_inner()).full_index |= full_index,
        }
    }
    // the header pass in pieces, after the previews of the grid (with aging)
    let total = crate::header_pass::open_count(&db);
    let (mut done, mut refined) = (0usize, 0usize);
    report_open(Chore::Header, total);
    stage(&format!("header pass starts, {total} files open"));
    // mass work on mains power: a hidden graineo is not throttled by App Nap (the system may still sleep)
    let _awake = (total >= MASS && s.pacer.on_mains()).then(|| crate::platform::awake::KeepAwake::app_only("graineo: reading shooting data"));
    if total > 0 {
        set(Chore::Header, 0, total);
    }
    while done < total {
        let Some(_piece) = next(Chore::Header) else { break };
        set(Chore::Header, done, total);
        let before = done;
        let pass = crate::header_pass::run(&db, PIECE, stop, &pace, &|p, _| {
            set(Chore::Header, before + p.done, total);
        });
        let pass = match pass {
            Err(_) if left(Chore::Header) => break,
            r => r?,
        };
        done += pass.done;
        refined += pass.refined;
        report_open(Chore::Header, total.saturating_sub(done));
        if pass.located > 0 || !pass.named.is_empty() {
            s.pacer.changed(Event::Places);
        }
        named.extend(pass.named);
        if pass.exif > 0 {
            s.pacer.changed(Event::CaptureDates);
        }
        if pass.done == 0 {
            break;
        }
    }
    // once at the end: only the order within a second changes, no reason to reload the grid while an old library is read
    if refined > 0 {
        s.pacer.changed(Event::CaptureDates);
    }
    if !chore_paused(Chore::Header) {
        report_open(Chore::Header, 0);
    }
    stage("header pass done");
    // kept places of collections that wait for a capture time or for photos that came in on another way
    // (`crate::collection_keep`; one query when there are none)
    if let Some(_piece) = next(Chore::Care) {
        if let Ok(n @ 1..) = crate::collection_keep::fill(&db, None) {
            eprintln!("upkeep: {n} kept places of collections filled");
            s.pacer.changed(Event::CaptureDates);
        }
    }
    if stopped() {
        return Ok(());
    }
    // the index: new photos and newly named places, incrementally in short blocks (E6)
    if db.info("search_index").is_some() {
        set(Chore::Index, 0, 0);
        report_open(Chore::Index, 1);
        if let Some(_piece) = next(Chore::Index) {
            pace();
            match crate::search::update_missing(&db).and_then(|added| crate::search::update_files(&db, &named).map(|n| (added, n))) {
                Ok((added, n)) if added + n > 0 => eprintln!("upkeep: search index +{added} new, {n} named"),
                Err(e) if !left(Chore::Index) => return Err(e),
                _ => {}
            }
        }
    }
    if !chore_paused(Chore::Index) {
        report_open(Chore::Index, 0);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A few files of the header chores do not wait for the previews; mass work does.
    #[test]
    fn small_batches_go_first() {
        let mut g = Gates::default();
        let t0 = Instant::now();
        g.open[Chore::Raster.idx()] = 5000;
        g.open[Chore::Header.idx()] = SMALL;
        assert_eq!(may_run_at(&mut g, Chore::Header, t0, &Around::default()), Ok(()));
        g.open[Chore::Header.idx()] = SMALL + 1;
        assert_eq!(may_run_at(&mut g, Chore::Header, t0, &Around::default()), Err(Wait::Earlier(Chore::Raster)));
        g.open[Chore::Lens.idx()] = 3;
        assert_eq!(may_run_at(&mut g, Chore::Lens, t0, &Around::default()), Ok(()));
        // the index and the fair chores keep their order whatever their size
        g.open[Chore::Index.idx()] = 3;
        assert_eq!(may_run_at(&mut g, Chore::Index, t0, &Around::default()), Err(Wait::Earlier(Chore::Header)));
        g.open[Chore::Faces.idx()] = 3;
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0, &Around::default()), Err(Wait::Earlier(Chore::Raster)));
    }

    /// Work for the photos on screen goes before the order of the chores, never before the user's own work.
    #[test]
    fn work_on_screen_waits_only_for_the_user() {
        let mut g = Gates::default();
        let t0 = Instant::now();
        let c = Chore::Developed;
        g.open[Chore::Raster.idx()] = 5000;
        assert_eq!(may_run_visible_at(&g, c, &Around::default()), Ok(()));
        for kind in [JobKind::Export, JobKind::Import] {
            assert_eq!(may_run_visible_at(&g, c, &Around { jobs: vec![(kind, t0)], memory_short: false }), Err(Wait::Job(kind)));
        }
        assert_eq!(may_run_visible_at(&g, c, &Around { jobs: vec![], memory_short: true }), Err(Wait::Memory));
        g.paused[c.idx()] = true;
        assert_eq!(may_run_visible_at(&g, c, &Around::default()), Err(Wait::User));
    }

    #[test]
    fn order_and_aging() {
        let mut g = Gates::default();
        let t0 = Instant::now();
        g.open[Chore::Raster.idx()] = 100;
        assert_eq!(may_run_at(&mut g, Chore::Header, t0, &Around::default()), Err(Wait::Earlier(Chore::Raster)));
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0, &Around::default()), Err(Wait::Earlier(Chore::Raster)));
        // after the aging time a piece anyway
        assert_eq!(may_run_at(&mut g, Chore::Header, t0 + AGING_HEADER, &Around::default()), Ok(()));
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0 + AGING_HEADER, &Around::default()), Err(Wait::Earlier(Chore::Raster)));
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0 + AGING, &Around::default()), Ok(()));
        g.open[Chore::Raster.idx()] = 0;
        assert_eq!(may_run_at(&mut g, Chore::Header, t0 + AGING, &Around::default()), Ok(()));
        // faces wait during an import
        let mut g = Gates::default();
        let import = Around { jobs: vec![(JobKind::Import, t0)], memory_short: false };
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0, &import), Err(Wait::Job(JobKind::Import)));
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0 + Duration::from_secs(1), &Around::default()), Ok(()));
        // quiet mode holds back mass work only
        g.turn = None;
        g.open[Chore::Offline.idx()] = MASS;
        set_quiet(true);
        assert_eq!(may_run_at(&mut g, Chore::Offline, t0, &Around::default()), Err(Wait::Quiet));
        g.open[Chore::Offline.idx()] = 10;
        assert_eq!(may_run_at(&mut g, Chore::Offline, t0, &Around::default()), Ok(()));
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
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0, &Around::default()), Ok(()));
        g.unavailable[Chore::Faces.idx()] = true;
        assert_eq!(may_run_at(&mut g, Chore::Vectors, t0 + s(1), &Around::default()), Ok(()), "no wait for a chore that cannot run");
        assert_eq!(may_run_at(&mut g, Chore::Vectors, t0 + s(2), &Around::default()), Ok(()));
        // an unavailable earlier chore does not hold the list either
        g.open[Chore::Raster.idx()] = 5;
        g.unavailable[Chore::Raster.idx()] = true;
        assert_eq!(may_run_at(&mut g, Chore::Vectors, t0 + s(3), &Around::default()), Ok(()));
        // it can run now: the two alternate
        g.unavailable[Chore::Faces.idx()] = false;
        g.unavailable[Chore::Raster.idx()] = false;
        g.open[Chore::Raster.idx()] = 0;
        assert!(may_run_at(&mut g, Chore::Faces, t0 + s(4), &Around::default()).is_err(), "vectors have the turn");
        let t1 = t0 + SLICE + s(5);
        assert_eq!(may_run_at(&mut g, Chore::Vectors, t1, &Around::default()), Err(Wait::Turn(Chore::Faces)), "the slice is over");
        assert_eq!(may_run_at(&mut g, Chore::Faces, t1, &Around::default()), Ok(()));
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
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0, &Around::default()), Err(Wait::Earlier(Chore::Raster)));
        assert_eq!(may_run_at(&mut g, Chore::Vectors, t0, &Around::default()), Err(Wait::Earlier(Chore::Raster)));
        g.urgent[Chore::Vectors.idx()] = true;
        // every piece goes at once, no aging per piece, also when another chore of the group has the turn
        g.turn = Some((Chore::Faces, t0));
        for k in 0..3 {
            assert_eq!(may_run_at(&mut g, Chore::Vectors, t0 + Duration::from_secs(k), &Around::default()), Ok(()));
        }
        // the others keep waiting
        assert!(may_run_at(&mut g, Chore::Faces, t0 + Duration::from_secs(1), &Around::default()).is_err());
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

    /// Beside an export only short database work goes on, and only with enough memory; after ten minutes one waiting
    /// chore gets a piece every two minutes.
    #[test]
    fn a_job_gets_the_computer() {
        let s = Duration::from_secs;
        let t0 = Instant::now();
        let mut g = Gates::default();
        let export = Around { jobs: vec![(JobKind::Export, t0)], memory_short: false };
        for c in ALL {
            let r = may_run_at(&mut g, c, t0 + s(1), &export);
            if c.database_only() || c == Chore::Embed {
                assert_eq!(r, Ok(()), "{c:?}");
            } else {
                assert_eq!(r, Err(Wait::Job(JobKind::Export)), "{c:?}");
            }
        }
        let short = Around { memory_short: true, ..export.clone() };
        assert_eq!(may_run_at(&mut g, Chore::Series, t0 + s(1), &short), Err(Wait::Job(JobKind::Export)));
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0 + s(1), &short), Err(Wait::Memory));
        // the long job: one piece, then nothing for two minutes, then another chore
        let mut g = Gates::default();
        let _ = may_run_at(&mut g, Chore::Faces, t0, &export);
        let _ = may_run_at(&mut g, Chore::Header, t0, &export);
        let t = t0 + JOB_LONG;
        assert!(may_run_at(&mut g, Chore::Faces, t, &short).is_err(), "never with short memory");
        assert_eq!(may_run_at(&mut g, Chore::Faces, t, &export), Ok(()));
        assert!(may_run_at(&mut g, Chore::Header, t + s(1), &export).is_err());
        assert!(may_run_at(&mut g, Chore::Faces, t + JOB_PIECE_GAP, &export).is_err(), "another one waits");
        assert_eq!(may_run_at(&mut g, Chore::Header, t + JOB_PIECE_GAP, &export), Ok(()));
        // a job of the library holds only what reads and writes the same
        let lightroom = Around { jobs: vec![(JobKind::Library, t0)], memory_short: false };
        let mut g = Gates::default();
        assert_eq!(may_run_at(&mut g, Chore::Raster, t0, &lightroom), Ok(()));
        assert_eq!(may_run_at(&mut g, Chore::Header, t0, &lightroom), Err(Wait::Job(JobKind::Library)));
    }

    /// Short memory: nothing heavy begins, the light work goes on.
    #[test]
    fn short_memory_stops_heavy_work() {
        let mut g = Gates::default();
        let short = Around { jobs: Vec::new(), memory_short: true };
        for c in ALL {
            assert_eq!(may_run_at(&mut g, c, Instant::now(), &short).is_err(), c.heavy(), "{c:?}");
        }
    }

    /// One paused chore: it waits, nobody waits for it, its turn is free.
    #[test]
    fn a_paused_chore_holds_nobody_back() {
        let mut g = Gates::default();
        let t0 = Instant::now();
        let none = Around::default();
        g.open[Chore::Header.idx()] = 5000;
        assert!(may_run_at(&mut g, Chore::Index, t0, &none).is_err());
        g.paused[Chore::Header.idx()] = true;
        assert_eq!(may_run_at(&mut g, Chore::Index, t0, &none), Ok(()));
        assert_eq!(may_run_at(&mut g, Chore::Header, t0, &none), Err(Wait::User));
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0, &none), Ok(()));
        g.paused[Chore::Faces.idx()] = true;
        assert_eq!(may_run_at(&mut g, Chore::Vectors, t0, &none), Ok(()), "the turn of a paused chore is free");
        // asking for it ends the pause (own chore: global state)
        set_chore_paused(Chore::Pairs, true);
        assert!(chore_paused(Chore::Pairs));
        request_now(Chore::Pairs);
        assert!(!chore_paused(Chore::Pairs));
        done(Chore::Pairs);
        set_chore_paused(Chore::Embed, true);
        assert!(!chore_paused(Chore::Embed), "no pause of its own");
    }

    #[test]
    fn every_chore_has_its_own_place() {
        for (i, c) in ALL.iter().enumerate() {
            assert_eq!(c.idx(), i);
        }
    }

    #[test]
    fn fair_chores_take_turns() {
        let mut g = Gates::default();
        let t0 = Instant::now();
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0, &Around::default()), Ok(()));
        // vectors ask: faces keep the turn within the slice
        assert_eq!(may_run_at(&mut g, Chore::Vectors, t0 + Duration::from_secs(1), &Around::default()), Err(Wait::Turn(Chore::Faces)));
        assert_eq!(may_run_at(&mut g, Chore::Faces, t0 + Duration::from_secs(2), &Around::default()), Ok(()));
        // the slice is over: vectors get it, faces wait
        let t1 = t0 + SLICE + Duration::from_secs(2);
        assert!(may_run_at(&mut g, Chore::Faces, t1, &Around::default()).is_err());
        assert_eq!(may_run_at(&mut g, Chore::Vectors, t1, &Around::default()), Ok(()));
        // faces done: the turn is free for anyone
        g.turn = None;
        assert_eq!(may_run_at(&mut g, Chore::Offline, t1, &Around::default()), Ok(()));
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
        // (another test may have a job running)
        assert_ne!(may_run(Chore::Raster), Err(Wait::User));
    }

    #[test]
    fn remaining_only_when_reliable() {
        let s = Duration::from_secs;
        assert_eq!(remaining(0.05, s(100)), None);
        assert_eq!(remaining(0.5, s(20)), None);
        assert_eq!(remaining(0.5, s(60)), Some(s(60)));
    }
}
