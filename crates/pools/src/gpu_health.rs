//! The state of the graphics card for the session: the one owner of "may the card compute, on which adapter, and what
//! happened to it".
//!
//! Report (Windows, GTX 1050 with 2 GB + Intel UHD 620, Vulkan, 50-MP JPEGs, 1.9.0): after seconds to minutes
//! "Grafikkarte nicht mehr verfügbar", and every later job computed on the processor until the next start (43–47 s per
//! 50-MP export), while Windows itself had reset nothing (no display driver event). Until 1.9.0 three things made the
//! card count as lost for the rest of the session, two of them without any loss:
//! - a wait for the card longer than its patience (20 s; a 50-MP job on a card whose memory the system pages out takes
//!   that long) – the card was fine, only slow;
//! - an out-of-memory error inside wgpu's own work (its upload buffers, a submission, a mapping): wgpu then declares the
//!   device lost itself (`handle_hal_error` in wgpu-core 30) – a new device works;
//! - a real loss of the device (driver reset, sleep).
//!
//! Now a loss is a normal event ([`note_loss`]): resting buffers are given back, the next job opens a new device on the
//! same card ([`crate::gpu_device::shared`]) and computes there; a job that was running when it happened computes once
//! more ([`retry`]), else on the processor. Only repeated losses within [`POLICY`]'s window move to the other adapter of
//! the computer (hybrid notebooks: the integrated graphics), and only when that fails too does the session compute on
//! the processor ([`gave_up`], the user is told). A wait that runs out is not a loss: that one job computes on the
//! processor, card memory is given back and the budget lowered ([`note_timeout`]); a second one within the window counts
//! as a loss (a new device). Out-of-memory errors lower the budget of the memory book ([`crate::gpu_ledger`]).
//!
//! Every event writes one line (stderr and the app's log, [`set_log`]): what, the exact wgpu message, the job and its
//! size, the budget and what was booked, adapter and backend, and what follows. [`summary`] gives the state for the
//! report ("Problem melden").

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use sysdirs::clock::Instant;

/// When repeated trouble moves on (tuning values, see [`after_loss`]).
#[derive(Clone, Copy, Debug)]
pub struct Policy {
    /// losses and timeouts older than this are forgotten
    pub window: Duration,
    /// losses on one adapter within the window that open a new device there; one more moves on
    pub reopen: usize,
    /// waits that ran out within the window before it counts as a loss
    pub timeouts: usize,
}

/// The tuning of the session: a new device twice within 10 minutes, the third loss moves on; the second timeout within
/// 10 minutes counts as a loss.
pub const POLICY: Policy = Policy { window: Duration::from_secs(600), reopen: 2, timeouts: 2 };

/// What follows a loss.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// a new device on the same adapter
    Reopen,
    /// a new device on the other adapter of the computer, for the rest of the session
    OtherAdapter,
    /// no card any more this session: everything computes on the processor
    Processor,
}

/// What follows a loss. `losses`: losses on the current adapter within the window, this one included; `on_other`: the
/// session moved to the other adapter already; `can_switch`: there is another usable adapter and the user did not fix
/// one in the settings. Pure (table test).
pub fn after_loss(losses: usize, on_other: bool, can_switch: bool, p: &Policy) -> Next {
    if losses <= p.reopen {
        Next::Reopen
    } else if !on_other && can_switch {
        Next::OtherAdapter
    } else {
        Next::Processor
    }
}

/// What happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// the compute device was lost (wgpu's callback; the message says why)
    Lost,
    /// a new device could not be opened
    OpenFailed,
    /// the card did not finish a job within the patience
    Timeout,
    /// an out-of-memory error was reported
    OutOfMemory,
    /// another error of the card (validation, internal)
    Error,
    /// a device of a vendored crate (Sigma noise reduction) was lost; it falls back on its own
    Foreign,
    /// a device was opened
    Opened,
}

impl Kind {
    fn key(self) -> &'static str {
        match self {
            Kind::Lost => "lost",
            Kind::OpenFailed => "open failed",
            Kind::Timeout => "timeout",
            Kind::OutOfMemory => "out of memory",
            Kind::Error => "error",
            Kind::Foreign => "foreign device lost",
            Kind::Opened => "opened",
        }
    }
}

/// One event, as written to the log.
#[derive(Clone, Debug)]
pub struct Event {
    pub at: Instant,
    pub kind: Kind,
    pub line: String,
}

/// The adapter of the device in use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Adapter {
    pub name: String,
    pub vendor: u32,
    pub device: u32,
    pub backend: String,
    pub kind: String,
}

#[derive(Default)]
struct State {
    /// generation of the device in use (0: none opened yet)
    generation: u64,
    /// the device in use is lost or did not answer twice (the next job opens a new one)
    dead: bool,
    adapter: Option<Adapter>,
    /// how the adapter was chosen (log, report)
    why: String,
    /// usable adapters besides the one in use (hybrid notebooks: 1)
    others: usize,
    losses: Vec<Instant>,
    timeouts: Vec<Instant>,
    /// losses and timeouts of the session, devices opened again
    lost_total: u32,
    timeouts_total: u32,
    reopened: u32,
    /// moved to the other adapter: the one to avoid
    avoid: Option<Adapter>,
    /// no card any more this session
    gave_up: bool,
    events: VecDeque<Event>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// Losses so far (a job compares before and after, see [`retry`]).
static LOSSES: AtomicU64 = AtomicU64::new(0);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(State::default))
}

/// The app's log (trace log, report): set once at the start.
static LOG: OnceLock<fn(&str)> = OnceLock::new();

/// Lines of card events go to `log` as well (the app's trace log, which "Problem melden" sends).
pub fn set_log(log: fn(&str)) {
    let _ = LOG.set(log);
}

const KEEP_EVENTS: usize = 24;

fn record(s: &mut State, kind: Kind, line: String) {
    eprintln!("{line}");
    if let Some(log) = LOG.get() {
        log(&line);
    }
    s.events.push_back(Event { at: Instant::now(), kind, line });
    while s.events.len() > KEEP_EVENTS {
        s.events.pop_front();
    }
}

/// Facts for a line: job, size, budget, booked, adapter, backend.
fn facts(s: &State) -> String {
    let book = crate::gpu_ledger::process_book();
    let px = crate::gpu::last_job_pixels();
    let a = s.adapter.as_ref().map_or_else(|| "-".to_string(), |a| format!("{} ({}, {})", a.name, a.backend, a.kind));
    format!(
        "job {}, {:.1} MP; budget {} MB, booked {} MB{}; adapter {a}; device #{}",
        crate::card::last_job(),
        px as f64 / 1e6,
        book.budget() >> 20,
        book.used() >> 20,
        book.reading().map_or_else(String::new, |r| format!(", card {} of {} MB in use before the job", r.usage >> 20, r.budget >> 20)),
        s.generation
    )
}

/// A device was opened (generation `generation`, `why` the adapter was taken, `others` usable adapters besides it,
/// `budget`, the card's own memory as the native API reports it: budget, usage).
pub fn device_opened(generation: u64, info: &wgpu::AdapterInfo, why: &str, others: usize, budget: u64, native: Option<(u64, Option<u64>)>) {
    with(|s| {
        let adapter = Adapter { name: info.name.clone(), vendor: info.vendor, device: info.device, backend: format!("{:?}", info.backend), kind: format!("{:?}", info.device_type) };
        let same = s.adapter.as_ref().is_some_and(|a| *a == adapter);
        crate::gpu_ledger::process_book().set_card_budget(budget, same || s.adapter.is_none());
        if s.generation > 0 {
            s.reopened += 1;
        }
        s.generation = generation;
        s.dead = false;
        s.why = why.to_string();
        // the adapter moved away from stays countable as "other" (moving back is never done)
        s.others = others;
        s.adapter = Some(adapter);
        let native = native.map_or_else(|| "unknown".to_string(), |(b, u)| format!("{} MB, in use {} MB", b >> 20, u.map_or_else(|| "?".into(), |u| (u >> 20).to_string())));
        let line = format!(
            "gpu card: device #{generation} opened: {} ({:?}, {:?}, driver {} {}); chosen: {why}; card memory {native}; budget {} MB",
            info.name,
            info.backend,
            info.device_type,
            info.driver,
            info.driver_info,
            crate::gpu_ledger::process_book().budget() >> 20
        );
        record(s, Kind::Opened, line);
    });
}

/// Is the device of `generation` the one in use and not lost?
pub fn alive(generation: u64) -> bool {
    with(|s| s.generation == generation && !s.dead && !s.gave_up)
}

/// Has the session given up the card (repeated losses on every adapter it may use)? Then everything computes on the
/// processor until the next start.
pub fn gave_up() -> bool {
    with(|s| s.gave_up)
}

/// The adapter to avoid when a device opens (moved to the other one after repeated losses).
pub fn avoided() -> Option<Adapter> {
    with(|s| s.avoid.clone())
}

/// Losses so far (see [`retry`]).
pub fn losses() -> u64 {
    LOSSES.load(Ordering::Acquire)
}

/// May the session move to another adapter: there is one (listed when the device opened) and the user fixed none.
fn can_switch(s: &State) -> bool {
    crate::adapter_choice().is_none() && (s.others > 0 || test_other_adapter())
}

/// Test hook: `GRAINEO_GPU_FAIL=…,other` (with `GRAINEO_DATA_DIR`) lets a machine with one card behave as if it had a
/// second one (the move happens, the device opens on the same card again).
fn test_other_adapter() -> bool {
    crate::gpu::test_hook().is_some_and(|v| v.split(',').any(|p| p.trim() == "other"))
}

/// Does a wgpu message say that the card ran out of memory?
pub fn is_out_of_memory(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("out of memory") || m.contains("outofmemory")
}

/// The compute device of `generation` was lost (`source`, wgpu's `message`). Gives back what rests, decides what
/// follows ([`after_loss`]) and writes it. A loss of an older device (already replaced) only writes a line.
pub fn note_loss(generation: u64, source: &str, message: &str) {
    let next = with(|s| {
        if generation != s.generation || s.dead || s.gave_up {
            let line = format!("gpu card: {source}: device #{generation} lost ({message}), already replaced or given up");
            record(s, Kind::Lost, line);
            return None;
        }
        Some(loss(s, Kind::Lost, source, message))
    });
    if next.is_some() {
        after_trouble(message);
    }
}

/// The bookkeeping of a loss in `s`; the decision.
fn loss(s: &mut State, kind: Kind, source: &str, message: &str) -> Next {
    let now = Instant::now();
    s.dead = true;
    s.lost_total += 1;
    LOSSES.fetch_add(1, Ordering::AcqRel);
    s.losses.retain(|t| now.duration_since(*t) < POLICY.window);
    s.losses.push(now);
    let count = s.losses.len();
    let next = after_loss(count, s.avoid.is_some(), s.avoid.is_none() && can_switch(s), &POLICY);
    match next {
        Next::Reopen => {}
        Next::OtherAdapter => {
            s.avoid = s.adapter.clone();
            s.losses.clear();
            s.timeouts.clear();
        }
        Next::Processor => s.gave_up = true,
    }
    let cause = match kind {
        Kind::Timeout => "the second wait within the window that ran out",
        Kind::OpenFailed => "no new device",
        _ if is_out_of_memory(message) => "out of memory inside wgpu (the device is invalid, the card is not)",
        _ => "reported by the driver or wgpu",
    };
    let then = match next {
        Next::Reopen => "a new device on the same card for the next job".to_string(),
        Next::OtherAdapter => "the other graphics adapter from now on".to_string(),
        Next::Processor => "the processor until the next start (no card left)".to_string(),
    };
    let line = format!("gpu card: {} ({source}): {message} [{cause}]; {}; loss {count} within {} min → {then}", kind.key(), facts(s), POLICY.window.as_secs() / 60);
    record(s, kind, line);
    next
}

/// After a loss or a timeout: the idle and resting buffers go (their device is gone or the card pages), and jobs
/// running now discard their results ([`crate::gpu_errors`] moves). An out-of-memory message lowers the budget.
fn after_trouble(message: &str) {
    crate::gpu::count_error();
    crate::gpu_buffers::release_idle_buffers();
    let book = crate::gpu_ledger::process_book();
    if is_out_of_memory(message) {
        book.learn_out_of_memory(crate::gpu::last_job_bytes());
    } else {
        book.release(crate::gpu_ledger::Release::All, "card lost");
    }
}

/// The driver did not come back from opening a device: no further attempt in this session (it would hang as well).
pub(crate) fn open_stuck(message: &str) {
    with(|s| {
        s.dead = true;
        s.gave_up = true;
        let line = format!("gpu card: opening a device: {message} → the processor until the next start");
        record(s, Kind::OpenFailed, line);
    });
}

/// A new device could not be opened (`error`): counts like a loss on that adapter (so the session moves on instead of
/// trying forever). The decision.
pub fn open_failed(error: &str) -> Next {
    with(|s| {
        s.dead = true;
        loss(s, Kind::OpenFailed, "opening a device", error)
    })
}

/// The card did not finish `what` within the patience. Not a loss: this job computes on the processor; the card's
/// resting buffers are given back and the budget lowered (a card that slow pages its memory). The second time within
/// the window counts as a loss (the next job opens a new device).
pub fn note_timeout(generation: u64, what: &str, waited: Duration) {
    let message = format!("{what}: the card did not finish within {} s", waited.as_secs());
    let counted = with(|s| {
        if generation != s.generation || s.dead || s.gave_up {
            return false;
        }
        let now = Instant::now();
        s.timeouts_total += 1;
        s.timeouts.retain(|t| now.duration_since(*t) < POLICY.window);
        s.timeouts.push(now);
        if s.timeouts.len() >= POLICY.timeouts {
            s.timeouts.clear();
            loss(s, Kind::Timeout, what, &message);
        } else {
            let line = format!("gpu card: timeout ({what}): {message}; {}; this job computes on the processor, card memory given back, budget lowered", facts(s));
            record(s, Kind::Timeout, line);
        }
        true
    });
    if counted {
        crate::gpu::count_error();
        crate::gpu_buffers::release_idle_buffers();
        // a slow card is not necessarily a full one: a quarter less each time, not down to the job's size
        let book = crate::gpu_ledger::process_book();
        book.learn_out_of_memory(book.budget());
    }
}

/// An error of the card (validation, out of memory, internal; `source`, wgpu's `message`), the n-th of the session.
/// Writes the first ones; an out-of-memory error lowers the budget. What follows it in the same job (the buffer that
/// was not created is used: "Buffer … is invalid") is counted, but it is no event of its own.
pub fn note_error(source: &str, message: &str, n: u64) {
    thread_local! {
        static OUT_OF_MEMORY_IN: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    }
    let job = crate::card::job();
    let oom = is_out_of_memory(message);
    if !oom && follows_out_of_memory(job, OUT_OF_MEMORY_IN.with(|j| j.get()), message) {
        return;
    }
    if oom {
        OUT_OF_MEMORY_IN.with(|j| j.set(job));
        let lowered = crate::gpu_ledger::process_book().learn_out_of_memory(crate::gpu::last_job_bytes());
        with(|s| {
            let line = format!("gpu card: out of memory ({source}): {message}; {}; budget now {} MB, larger jobs compute on the processor one by one", facts(s), lowered >> 20);
            record(s, Kind::OutOfMemory, line);
        });
    } else if n <= 20 || n % 1000 == 0 {
        with(|s| {
            let line = format!("gpu card: error #{n} ({source}): {message}; {}; this job computes on the processor", facts(s));
            record(s, Kind::Error, line);
        });
    }
}

/// Is `message` only the consequence of the out-of-memory error in job `failed`: the same job uses what was not created?
fn follows_out_of_memory(job: Option<u64>, failed: Option<u64>, message: &str) -> bool {
    job.is_some() && job == failed && (message.contains("is invalid") || message.contains("could not be filled"))
}

/// The card has clearly more room than after the last out-of-memory error: the budget is what the card gives again
/// (`gpu_ledger::Ledger::measure`).
pub fn note_card_free_again(budget: u64) {
    write_line(&format!("gpu card: the card has room again; budget {} MB", budget >> 20));
}

/// The budget lowered by out-of-memory errors rose again after a quiet while (`gpu_ledger::Ledger::recover`).
pub fn note_budget_recovered(budget: u64) {
    write_line(&format!("gpu card: no out-of-memory error for a while; budget raised to {} MB", budget >> 20));
}

/// A line that is no event of the card (stderr and the app's log).
fn write_line(line: &str) {
    eprintln!("{line}");
    if let Some(log) = LOG.get() {
        log(line);
    }
}

/// A GPU device of a vendored crate (`source`, e.g. the Sigma noise reduction) was lost: it computes on the processor
/// by itself; the shared device is not touched.
pub fn note_foreign_loss(source: &str, message: &str) {
    with(|s| {
        let line = format!("gpu card: {source}: its own device was lost ({message}); it computes on the processor, the shared device stays");
        record(s, Kind::Foreign, line);
    });
}

/// Runs a GPU `attempt` (its own processor fallback when it returns `None`); when a loss happened meanwhile and the card
/// is still there, runs it once more – on the new device, with the same code, so the same result. `None`: the caller
/// computes on the processor.
pub fn retry<R>(what: &str, mut attempt: impl FnMut() -> Option<R>) -> Option<R> {
    let before = losses();
    if let Some(r) = attempt() {
        return Some(r);
    }
    if losses() == before || gave_up() {
        return None;
    }
    with(|s| {
        let line = format!("gpu card: {what}: the card was lost during the job; once more on a new device");
        record(s, Kind::Lost, line);
    });
    attempt()
}

/// The state for the report: `card active: …`, `card lost, a new device opens with the next job`, `moved to …`,
/// `no card left this session`, with the counts.
pub fn summary() -> Option<String> {
    with(|s| {
        let a = s.adapter.as_ref()?;
        let state = if s.gave_up {
            "no card left this session (processor)".to_string()
        } else if s.dead {
            "card lost, a new device opens with the next job".to_string()
        } else if s.avoid.is_some() {
            format!("moved to {} after repeated losses", a.name)
        } else {
            "card active".to_string()
        };
        Some(format!(
            "{state}; {} ({}, {}); chosen: {}; budget {} MB; losses {}, timeouts {}, reopened {}",
            a.name,
            a.backend,
            a.kind,
            s.why,
            crate::gpu_ledger::process_book().budget() >> 20,
            s.lost_total,
            s.timeouts_total,
            s.reopened
        ))
    })
}

/// The last card events (oldest first), `age s: line`.
pub fn recent_events() -> Vec<String> {
    with(|s| s.events.iter().map(|e| format!("-{:.0} s: {}", e.at.elapsed().as_secs_f64(), e.line)).collect())
}

/// Tests in this process: forget everything (no device, no losses).
#[doc(hidden)]
pub fn reset_for_test() {
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Table: a loss opens a new device twice within the window, the third moves to the other adapter when there is
    /// one and the user fixed none, on the other adapter the same; then the processor.
    #[test]
    fn repeated_losses_move_on_then_the_processor() {
        let p = POLICY;
        let cases = [
            // (losses, on_other, can_switch) → next
            ((1, false, true), Next::Reopen),
            ((2, false, true), Next::Reopen),
            ((3, false, true), Next::OtherAdapter),
            ((3, false, false), Next::Processor),
            ((1, true, false), Next::Reopen),
            ((2, true, true), Next::Reopen),
            ((3, true, true), Next::Processor),
            ((7, false, false), Next::Processor),
        ];
        for ((n, other, switch), want) in cases {
            assert_eq!(after_loss(n, other, switch, &p), want, "{n} losses, on other {other}, can switch {switch}");
        }
    }

    #[test]
    fn only_the_same_jobs_invalid_buffers_follow_an_out_of_memory_error() {
        let invalid = "Validation Error: In Queue::submit: Buffer with '' label is invalid";
        assert!(follows_out_of_memory(Some(7), Some(7), invalid));
        assert!(follows_out_of_memory(Some(7), Some(7), "buffer of 16 bytes could not be filled: MapRangeError"));
        assert!(!follows_out_of_memory(Some(8), Some(7), invalid), "the next job");
        assert!(!follows_out_of_memory(None, None, invalid), "outside a job nothing is known");
        assert!(!follows_out_of_memory(Some(7), Some(7), "Validation Error: bind group layout mismatch"), "another mistake");
    }

    #[test]
    fn out_of_memory_is_recognised() {
        assert!(is_out_of_memory("Out of memory"));
        assert!(is_out_of_memory("Device::create_buffer: OutOfMemory"));
        assert!(!is_out_of_memory("Device is lost"));
        assert!(!is_out_of_memory("Validation Error"));
    }
}
