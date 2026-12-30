//! The card's turn: one gate with precedence in front of every GPU job of the process.
//!
//! Before 1.9.0 every GPU path had its own "one job at a time" lock (look stage, Quattro chain, Quattro grid, masks,
//! export scaling), without precedence: whichever thread submitted first ran first, and the look stage even computed on
//! the processor when its lock was taken. Now a path takes [`turn`] for a job. Waiters are served by [`Purpose`]
//! (display before crop before whole image before export before preload before background), then in arrival order.
//!
//! - **Nested jobs** (a stage that calls another stage while holding the turn) pass at once: the turn belongs to the
//!   thread.
//! - **Large jobs** submit in slices ([`crate::gpu_budget::SlicePacer`]) and call [`Turn::between_slices`] between
//!   two: it stops the job when its photo was left ([`crate::abandon`]) and gives the card to a waiting job of a higher
//!   purpose, then waits for its turn again. So a slider job waits at most one slice of a preload, and a preload never
//!   has more than one unfinished submission in the queue.
//! - **No silent processor fallback:** a job that does not get the card waits. Only after [`PATIENCE`] (a hang
//!   somewhere else) does it give up and compute on the processor, written to stderr.
//!
//! Lock order: the turn sits right of the gates and of the Sigma `Session` (see [`crate::gate`]): while it is held,
//! no gate may be taken. Helper threads of a stage do not inherit the turn; a stage that submits from helper threads
//! takes the turn on the thread that starts them only.
//!
//! The purpose comes from the thread's job ([`with_purpose`], set by the app per kind of job), otherwise from the
//! thread's intent at the gates ([`crate::intent`]): `Visible` → [`Purpose::Display`], `Soon` → `Preload`, `Idle` →
//! `Background`.
//!
//! Measurement: `GRAINEO_GPU_TIMING=1` writes every wait for the turn longer than 1 ms and every yield to stderr
//! (`gpu timing: turn <what> <purpose> waited <ms>`).

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;
use sysdirs::clock::Instant;

use crate::Intent;

/// What a GPU job is for, in ascending precedence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Purpose {
    /// work nobody waits for (thumbnails, analyses)
    Background = 0,
    /// the neighbour photo computed ahead
    Preload = 1,
    /// files being written
    Export = 2,
    /// the whole image at full size after a change
    Full = 3,
    /// the zoomed crop (100 %)
    Region = 4,
    /// what the user looks at while dragging (fitted view, slider)
    Display = 5,
}

const LEVELS: usize = 6;

impl Purpose {
    fn from_intent(i: Intent) -> Purpose {
        match i {
            Intent::Visible => Purpose::Display,
            Intent::Soon => Purpose::Preload,
            Intent::Idle => Purpose::Background,
        }
    }
}

thread_local! {
    static PURPOSE: Cell<Option<Purpose>> = const { Cell::new(None) };
    /// depth of the turns this thread holds (nested jobs pass)
    static HELD: Cell<u32> = const { Cell::new(0) };
    /// the outermost turn of this thread: its purpose, its name, and whether it holds the card (`false` after a wait
    /// for the card ran out while yielding)
    static OUTER: Cell<Option<(Purpose, &'static str, bool)>> = const { Cell::new(None) };
    /// since when this thread holds the card without a break (measurement: `gpu timing: turn … held …`)
    static HELD_SINCE: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// A hold of the card this long is written to stderr with `GRAINEO_GPU_TIMING=1` (who keeps others waiting).
const LOG_HOLD: Duration = Duration::from_millis(250);

/// With `GRAINEO_GPU_TIMING=1`: a long hold of the card that ends now (release or yield).
fn log_hold(what: &str, p: Purpose) {
    if let Some(since) = HELD_SINCE.with(|h| h.take()) {
        let held = since.elapsed();
        if held >= LOG_HOLD && crate::gpu_timing::enabled() {
            eprintln!("[{}] gpu timing: turn {what} {p:?} held {:.1} ms (thread {})", crate::gpu_timing::stamp(), held.as_secs_f64() * 1e3, std::thread::current().name().unwrap_or("?"));
        }
    }
}

/// The purpose of this thread's GPU jobs.
pub fn purpose() -> Purpose {
    PURPOSE.with(Cell::get).unwrap_or_else(|| Purpose::from_intent(crate::intent()))
}

/// Is this thread's GPU work only ahead of the user ([`Purpose::Preload`], [`Purpose::Background`])? Card buffers kept
/// by such work go first under memory pressure ([`crate::gpu_ledger::relieve`]).
pub fn ahead() -> bool {
    purpose() <= Purpose::Preload
}

/// Runs `f` with `p` as the purpose of this thread's GPU jobs (the previous one comes back afterwards, also on a panic).
pub fn with_purpose<R>(p: Purpose, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Purpose>);
    impl Drop for Restore {
        fn drop(&mut self) {
            PURPOSE.with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(PURPOSE.with(|c| c.replace(Some(p))));
    f()
}

/// Longest wait for the turn before a job computes on the processor (a job that holds the card that long hangs).
pub const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Default)]
struct State {
    /// purpose of the job that holds the card
    holder: Option<Purpose>,
    /// waiting jobs per purpose: (ticket) in arrival order
    waiting: [Vec<u64>; LEVELS],
    next_ticket: u64,
    /// statistics: turns handed out, yields
    granted: u64,
    yielded: u64,
}

impl State {
    /// The ticket that goes next: highest purpose, then oldest.
    fn first(&self) -> Option<u64> {
        self.waiting.iter().rev().find_map(|q| q.first().copied())
    }

    fn above(&self, p: Purpose) -> bool {
        self.waiting[p as usize + 1..].iter().any(|q| !q.is_empty())
    }
}

struct Card {
    state: Mutex<State>,
    turn: Condvar,
}

fn card() -> &'static Card {
    static CARD: std::sync::OnceLock<Card> = std::sync::OnceLock::new();
    CARD.get_or_init(|| Card { state: Mutex::new(State::default()), turn: Condvar::new() })
}

fn lock(c: &Card) -> MutexGuard<'_, State> {
    c.state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Waits for the card as `p`; `false` after `patience`.
fn acquire(p: Purpose, patience: Duration) -> bool {
    let c = card();
    let mut s = lock(c);
    if s.holder.is_none() && s.first().is_none() {
        s.holder = Some(p);
        s.granted += 1;
        return true;
    }
    let ticket = s.next_ticket;
    s.next_ticket += 1;
    s.waiting[p as usize].push(ticket);
    let until = Instant::now() + patience;
    loop {
        if s.holder.is_none() && s.first() == Some(ticket) {
            s.waiting[p as usize].retain(|&t| t != ticket);
            s.holder = Some(p);
            s.granted += 1;
            return true;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            s.waiting[p as usize].retain(|&t| t != ticket);
            drop(s);
            // the next one may be served now
            c.turn.notify_all();
            return false;
        }
        s = c.turn.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
    }
}

fn release() {
    let c = card();
    lock(c).holder = None;
    c.turn.notify_all();
}

/// The card for one job of this thread (see the module documentation). Dropping it gives the card to the next waiter.
pub struct Turn {
    /// the outermost turn of this thread (nested ones only count the depth)
    outer: bool,
    purpose: Purpose,
    /// the program does not end while the job is in the driver; given back after the card (field order)
    _work: Option<crate::ending::Work>,
}

/// Waits for the card for a job of this thread's [`purpose`]; `None` after [`PATIENCE`] (the caller computes on the
/// processor). A thread that holds a turn already gets a nested one at once.
pub fn turn(what: &'static str) -> Option<Turn> {
    turn_as(purpose(), what)
}

/// [`turn`] with an explicit purpose.
pub fn turn_as(p: Purpose, what: &'static str) -> Option<Turn> {
    if HELD.with(Cell::get) > 0 {
        HELD.with(|h| h.set(h.get() + 1));
        return Some(Turn { outer: false, purpose: p, _work: None });
    }
    // test hook GRAINEO_GPU_FAIL (lost@…, oom-once …): every job asks, also those that need no room check
    crate::gpu::test_faults();
    let t = Instant::now();
    let got = acquire(p, PATIENCE);
    log_wait(what, p, t, "waited");
    // the program is ending: no new job on the card
    let work = got.then(|| crate::ending::begin(crate::ending::Kind::Job)).flatten();
    if got && work.is_none() {
        release();
        return None;
    }
    if !got {
        crate::compute_path::note_fallback_for(p, crate::compute_path::Reason::CardBusy);
        eprintln!("gpu: {what} did not get the card within {} s, computing on the processor", PATIENCE.as_secs());
        return None;
    }
    HELD.with(|h| h.set(1));
    HELD_SINCE.with(|h| h.set(Some(Instant::now())));
    crate::compute_path::note_card(p);
    OUTER.with(|o| o.set(Some((p, what, true))));
    JOB.with(|j| j.set(JOBS.fetch_add(1, Ordering::Relaxed) + 1));
    // the one moment nothing of a job is on the card: what is really free, for this job's plan
    crate::gpu_ledger::process_book().measure(Instant::now());
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((what, p));
    Some(Turn { outer: true, purpose: p, _work: work })
}

/// Jobs so far, and the one of this thread's outermost turn (0: none).
static JOBS: AtomicU64 = AtomicU64::new(0);
thread_local! {
    static JOB: Cell<u64> = const { Cell::new(0) };
}

/// The number of the job this thread has the card for (`None` outside a turn).
pub(crate) fn job() -> Option<u64> {
    held_here().then(|| JOB.with(Cell::get))
}

/// Does a job have the card right now?
pub(crate) fn busy() -> bool {
    lock(card()).holder.is_some()
}

/// The job that got the card last (name, purpose), for the log line of a card event ([`crate::gpu_health`]).
static LAST: Mutex<Option<(&'static str, Purpose)>> = Mutex::new(None);

/// The job that got the card last: `name (purpose)`, `-` before the first one.
pub fn last_job() -> String {
    match *LAST.lock().unwrap_or_else(|e| e.into_inner()) {
        Some((what, p)) => format!("{what} ({p:?})"),
        None => "-".into(),
    }
}

fn log_wait(what: &str, p: Purpose, since: Instant, verb: &str) {
    if crate::gpu_timing::enabled() {
        let ms = since.elapsed().as_secs_f64() * 1e3;
        if ms >= 1.0 {
            eprintln!("[{}] gpu timing: turn {what} {p:?} {verb} {ms:.1} ms (thread {})", crate::gpu_timing::stamp(), std::thread::current().name().unwrap_or("?"));
        }
    }
}

impl Turn {
    pub fn purpose(&self) -> Purpose {
        self.purpose
    }

    /// Is a job of higher purpose waiting for the card?
    pub fn wanted(&self) -> bool {
        lock(card()).above(self.purpose)
    }

    /// [`between_slices`].
    pub fn between_slices(&mut self) -> Result<(), String> {
        between_slices()
    }
}

/// Between two slices of this thread's GPU job: `Err(ABANDONED)` when the photo of the job was left
/// ([`crate::abandon`]); otherwise, when a job of higher purpose waits, the card goes to it and this job waits for its
/// turn again. Only the outermost turn yields (a nested job's caller is in the middle of its own work); a stage that
/// keeps per-job state on its path must key it by thread (a yielded job of the same path may run meanwhile).
pub fn between_slices() -> Result<(), String> {
    crate::abandon::check()?;
    if crate::ending::closing() {
        return Err("the program is ending".into());
    }
    let Some((p, what, true)) = OUTER.with(Cell::get) else { return Ok(()) };
    if HELD.with(Cell::get) != 1 || !lock(card()).above(p) {
        return Ok(());
    }
    let t = Instant::now();
    lock(card()).yielded += 1;
    log_hold(what, p);
    release();
    let got = acquire(p, PATIENCE);
    if got {
        HELD_SINCE.with(|h| h.set(Some(Instant::now())));
    }
    if !got {
        // the higher job hangs: go on without the turn (the queue itself is shared safely)
        eprintln!("gpu: {what} did not get the card back within {} s", PATIENCE.as_secs());
        OUTER.with(|o| o.set(Some((p, what, false))));
    }
    log_wait(what, p, t, "yielded");
    crate::abandon::check()
}

impl Drop for Turn {
    fn drop(&mut self) {
        if self.outer {
            HELD.with(|h| h.set(0));
            if let Some((p, what, true)) = OUTER.with(|o| o.take()) {
                log_hold(what, p);
                release();
            }
            report_memory();
        } else {
            HELD.with(|h| h.set(h.get().saturating_sub(1)));
        }
    }
}

/// With `GRAINEO_GPU_TIMING=1`: the state of the device's memory book after a job, when it changed.
fn report_memory() {
    if let Some(dev) = crate::gpu_device::opened() {
        dev.ledger.log_if_changed();
    }
}

/// (turns granted, yields) so far, for measurements and tests.
pub fn stats() -> (u64, u64) {
    let s = lock(card());
    (s.granted, s.yielded)
}

/// Does this thread hold the card's turn right now?
pub fn held_here() -> bool {
    HELD.with(Cell::get) > 0
}

/// Waiting jobs per purpose (index = `Purpose as usize`) and whether the card is held.
pub fn snapshot() -> ([usize; LEVELS], Option<Purpose>) {
    let s = lock(card());
    (std::array::from_fn(|i| s.waiting[i].len()), s.holder)
}

#[cfg(test)]
pub(crate) fn test_lock() -> MutexGuard<'static, ()> {
    static T: Mutex<()> = Mutex::new(());
    T.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::thread;

    fn wait_until(f: impl Fn() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(5), "timed out");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn higher_purpose_goes_first_and_nested_turns_pass() {
        let _t = test_lock();
        let held = turn_as(Purpose::Background, "test").unwrap();
        // nested: at once
        drop(turn_as(Purpose::Display, "nested").unwrap());
        let order = Arc::new(Mutex::new(Vec::new()));
        let spawn = |p: Purpose| {
            let order = order.clone();
            thread::spawn(move || {
                let _t = turn_as(p, "test").unwrap();
                order.lock().unwrap().push(p);
            })
        };
        let a = spawn(Purpose::Preload);
        wait_until(|| snapshot().0[Purpose::Preload as usize] == 1);
        let b = spawn(Purpose::Export);
        wait_until(|| snapshot().0[Purpose::Export as usize] == 1);
        let c = spawn(Purpose::Display);
        wait_until(|| snapshot().0[Purpose::Display as usize] == 1);
        drop(held);
        for h in [a, b, c] {
            h.join().unwrap();
        }
        assert_eq!(*order.lock().unwrap(), vec![Purpose::Display, Purpose::Export, Purpose::Preload]);
        assert_eq!(snapshot().1, None);
    }

    #[test]
    fn a_lower_job_yields_between_slices() {
        let _t = test_lock();
        let mut low = turn_as(Purpose::Preload, "low").unwrap();
        assert!(!low.wanted());
        low.between_slices().unwrap();
        let ran = Arc::new(AtomicBool::new(false));
        let r = ran.clone();
        let high = thread::spawn(move || {
            let _t = turn_as(Purpose::Display, "high").unwrap();
            r.store(true, Ordering::SeqCst);
        });
        wait_until(|| snapshot().0[Purpose::Display as usize] == 1);
        assert!(low.wanted());
        // yields: the display job runs, then the preload has the card again
        low.between_slices().unwrap();
        assert!(ran.load(Ordering::SeqCst));
        assert_eq!(snapshot().1, Some(Purpose::Preload));
        high.join().unwrap();
        drop(low);
        // an abandoned job stops between slices
        let cancel = AtomicBool::new(true);
        let mut t = turn_as(Purpose::Display, "x").unwrap();
        assert!(crate::abandon::scope(&cancel, || t.between_slices()).is_err());
    }

    #[test]
    fn purpose_follows_intent_unless_set() {
        thread::spawn(|| {
            assert_eq!(purpose(), Purpose::Display);
            crate::set_intent(Intent::Soon);
            assert_eq!(purpose(), Purpose::Preload);
            with_purpose(Purpose::Export, || assert_eq!(purpose(), Purpose::Export));
            assert_eq!(purpose(), Purpose::Preload);
        })
        .join()
        .unwrap();
    }
}
