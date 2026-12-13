//! The foreground signal in one place: is the user's own work running (photos being opened or preloaded), did the
//! user just page or type, is the app idle? Background work of the app and of the library asks here instead of
//! receiving function pointers.
//!
//! Two notions are kept apart on purpose:
//! - [`computing`]: the foreground really uses the processor (opening, preloading). Background slices yield only
//!   for this ([`Yield`]); clicks and scrolling cost no processor time.
//! - [`busy`]: computing, or an image change or input within the last 1.5 s. This stays the hold-back of the film
//!   gate (offline copies) and of the waits of [`wait`], whose behaviour is unchanged.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;
use sysdirs::clock::Instant;

/// Opens and preloads in progress (see [`Guard`]).
static FOREGROUND: AtomicUsize = AtomicUsize::new(0);
/// Last image change (ms since [`clock_start`]); 0 = none yet.
static LAST_BROWSE_MS: AtomicU64 = AtomicU64::new(0);
/// Last input of the user (key, click, scroll; ms since [`clock_start`]); 0 = none yet.
static LAST_INPUT_MS: AtomicU64 = AtomicU64::new(0);
/// Background work also waits this long after the last image change or input (paging on usually follows within it).
pub const BROWSE_QUIET: Duration = Duration::from_millis(1500);
/// Without input for this long (and nothing being opened) the app counts as idle.
pub const IDLE_AFTER: Duration = Duration::from_secs(20);

fn clock_start() -> Instant {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *START.get_or_init(Instant::now)
}

fn now_ms() -> u64 {
    clock_start().elapsed().as_millis() as u64 + 1
}

fn since(ms: u64) -> Option<Duration> {
    (ms > 0).then(|| clock_start().elapsed().saturating_sub(Duration::from_millis(ms - 1)))
}

/// Held while a photo is opened or preloaded for the user.
pub struct Guard(());

impl Guard {
    pub fn enter() -> Guard {
        FOREGROUND.fetch_add(1, Ordering::SeqCst);
        Guard(())
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        FOREGROUND.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The user changed the image (paging).
pub fn note_browsing() {
    LAST_BROWSE_MS.store(now_ms(), Ordering::SeqCst);
}

/// The user typed, clicked or scrolled.
pub fn note_input() {
    LAST_INPUT_MS.store(now_ms(), Ordering::SeqCst);
}

/// Time since the last image change (`None`: no change yet in this run).
pub fn since_browsing() -> Option<Duration> {
    since(LAST_BROWSE_MS.load(Ordering::SeqCst))
}

/// The foreground really computes: photos are being opened or preloaded.
pub fn computing() -> bool {
    FOREGROUND.load(Ordering::SeqCst) > 0
}

/// Computing, or the user changed the image or worked a moment ago ([`BROWSE_QUIET`]).
pub fn busy() -> bool {
    computing() || since_browsing().is_some_and(|d| d < BROWSE_QUIET) || since(LAST_INPUT_MS.load(Ordering::SeqCst)).is_some_and(|d| d < BROWSE_QUIET)
}

/// Nothing happens: no input and no image change for [`IDLE_AFTER`], nothing being opened.
pub fn idle() -> bool {
    !computing() && since(LAST_INPUT_MS.load(Ordering::SeqCst)).is_none_or(|d| d >= IDLE_AFTER) && since_browsing().is_none_or(|d| d >= IDLE_AFTER)
}

/// Wait while [`busy`], at most `max`. Returns the time waited.
pub fn wait(max: Duration) -> Duration {
    let t = Instant::now();
    while busy() && t.elapsed() < max {
        sysdirs::thread::sleep(Duration::from_millis(50));
    }
    t.elapsed()
}

/// Yielding of one background run to the foreground, with a budget: each yield lasts at most [`Yield::EACH`] and
/// only while the foreground [`computing`]; all yields together stay within [`Yield::SHARE`] of the run's time (plus
/// one first allowance). A run that was paused for 30 s per folder while the user paged through photos (an hour for
/// a few hundred folders) now finishes in about its own time.
pub struct Yield {
    started: Instant,
    paused_ms: AtomicU64,
}

impl Default for Yield {
    fn default() -> Self {
        Yield::new()
    }
}

impl Yield {
    /// Longest single yield.
    pub const EACH: Duration = Duration::from_secs(2);
    /// Share of the run's time that may go into yields.
    pub const SHARE: f64 = 0.2;

    pub fn new() -> Yield {
        Yield { started: Instant::now(), paused_ms: AtomicU64::new(0) }
    }

    /// Time still allowed for yields.
    fn allowance(&self) -> Duration {
        let paused = Duration::from_millis(self.paused_ms.load(Ordering::Relaxed));
        let budget = Self::EACH + self.started.elapsed().mul_f64(Self::SHARE);
        budget.saturating_sub(paused.mul_f64(1.0 + Self::SHARE)).min(Self::EACH)
    }

    /// Yield to the foreground (see [`Yield`]); `stopped` ends the wait early. Returns the time waited.
    pub fn now(&self, stopped: &dyn Fn() -> bool) -> Duration {
        self.now_with(&computing, stopped)
    }

    /// [`Yield::now`] with a given foreground test (tests).
    pub fn now_with(&self, computing: &dyn Fn() -> bool, stopped: &dyn Fn() -> bool) -> Duration {
        if !computing() {
            return Duration::ZERO;
        }
        let max = self.allowance();
        let t = Instant::now();
        while !stopped() && computing() && t.elapsed() < max {
            sysdirs::thread::sleep(Duration::from_millis(20));
        }
        let waited = t.elapsed();
        self.paused_ms.fetch_add(waited.as_millis() as u64, Ordering::Relaxed);
        waited
    }

    /// Time spent yielding so far.
    pub fn paused(&self) -> Duration {
        Duration::from_millis(self.paused_ms.load(Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A foreground that computes all the time: each yield at most 2 s, all yields within about 20 % of the run.
    #[test]
    fn yield_has_a_budget() {
        let y = Yield::new();
        let t = Instant::now();
        let mut n = 0;
        while t.elapsed() < Duration::from_secs(4) {
            y.now_with(&|| true, &|| false);
            sysdirs::thread::sleep(Duration::from_millis(50));
            n += 1;
        }
        let total = t.elapsed().as_secs_f64();
        let paused = y.paused().as_secs_f64();
        assert!(paused <= Yield::EACH.as_secs_f64() + total * Yield::SHARE + 0.2, "paused {paused:.2} s of {total:.2} s");
        assert!(n > 10, "the run went on ({n} slices)");
    }

    #[test]
    fn no_yield_without_foreground() {
        let y = Yield::new();
        assert_eq!(y.now_with(&|| false, &|| false), Duration::ZERO);
        assert!(y.now_with(&|| true, &|| true) < Duration::from_millis(5), "stopped: no wait");
    }
}
