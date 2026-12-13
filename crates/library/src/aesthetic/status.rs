//! What the aesthetic scoring is doing right now (for the app's activity list) and the one pause mark.
//!
//! - Two lanes: the foreground run of "Beste Fotos" ([`super::job::run`]) and the quiet background (CLIP L/14 vectors
//!   for improved-aesthetic, TOPIQ on the pixels, learning the personal scorer). A run says here what it does, how
//!   far it is and whether it waits for its turn; [`snapshot`] reads all of it in one go.
//! - Pause ([`set_paused`]): every scoring loop waits in [`hold`] between two photos (or two batches) while the mark
//!   is set. Nothing is cancelled or lost; resuming goes on where it stopped. The mark lives for the session only.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use sysdirs::clock::Instant;

use super::job::Progress;
use super::ScorerKind;

static PAUSED: AtomicBool = AtomicBool::new(false);

/// Pause (`true`) or resume all scoring runs.
pub fn set_paused(on: bool) {
    if !PAUSED.swap(on, Ordering::SeqCst) || on {
        return;
    }
    // resumed: the remaining time is measured anew (the pause is no work)
    for (_, w) in works().iter_mut() {
        w.rate_base = (Instant::now(), w.done);
    }
}

pub fn paused() -> bool {
    PAUSED.load(Ordering::Relaxed)
}

/// Between two photos or batches: wait while paused. Returns `false` when cancelled meanwhile (stop the run).
/// Test aid `GRAINEO_AESTHETIC_STEP_MS=<ms>` (with `GRAINEO_DATA_DIR`): every step takes this much longer, so
/// running and paused states can be looked at.
pub(crate) fn hold(cancel: &AtomicBool) -> bool {
    if let Some(ms) = step_delay() {
        std::thread::sleep(Duration::from_millis(ms));
    }
    while paused() {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    !cancel.load(Ordering::Relaxed)
}

fn step_delay() -> Option<u64> {
    static DELAY: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *DELAY.get_or_init(|| std::env::var_os("GRAINEO_DATA_DIR").and(std::env::var("GRAINEO_AESTHETIC_STEP_MS").ok()).and_then(|s| s.parse().ok()))
}

/// Who runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    /// "Beste Fotos": the photos of a view, at once
    Foreground,
    /// the quiet background round of the library
    Background,
}

/// What a run does right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    /// reading photos in (image vectors the scorer needs)
    Reading,
    /// scoring
    Scoring,
    /// learning the personal scorer anew
    Learning,
}

/// One running piece of work, as the activity list shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Work {
    pub lane: Lane,
    pub kind: ScorerKind,
    pub doing: Doing,
    pub done: usize,
    pub total: usize,
    /// waiting for its turn among the background chores (previews, search index …) or for a foreground run
    pub waiting: bool,
    /// the pause mark is set
    pub paused: bool,
    /// since when and from which count the speed is measured (reset on resume)
    rate_base: (Instant, usize),
}

impl Work {
    /// Time still needed, from the speed since the start (or the last resume); `None` until it is reliable
    /// (at least 3 photos and 5 s) or while paused or waiting.
    pub fn remaining(&self) -> Option<Duration> {
        remaining(self.rate_base.0.elapsed(), self.done.saturating_sub(self.rate_base.1), self.total.saturating_sub(self.done)).filter(|_| !self.paused && !self.waiting)
    }
}

/// Time for `left` more at the speed of `run` done in `elapsed`.
pub fn remaining(elapsed: Duration, run: usize, left: usize) -> Option<Duration> {
    (run >= 3 && elapsed >= Duration::from_secs(5)).then(|| elapsed.mul_f64(left as f64 / run as f64))
}

/// The running pieces of work with their number (a learning started by hand may run beside a background round).
static WORKS: Mutex<Vec<(u64, Work)>> = Mutex::new(Vec::new());
static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn works() -> std::sync::MutexGuard<'static, Vec<(u64, Work)>> {
    WORKS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The newest work of a lane (the one its loops report for).
fn with_lane(lane: Lane, f: impl FnOnce(&mut Work)) {
    if let Some((_, w)) = works().iter_mut().rev().find(|(_, w)| w.lane == lane) {
        f(w);
    }
}

/// Ends its entry when dropped (also on an early return or an error).
pub(crate) struct Running(u64);

impl Drop for Running {
    fn drop(&mut self) {
        works().retain(|(id, _)| *id != self.0);
    }
}

/// A run starts on `lane`.
pub(crate) fn begin(lane: Lane, kind: ScorerKind, doing: Doing, done: usize, total: usize) -> Running {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    works().push((id, Work { lane, kind, doing, done, total, waiting: false, paused: false, rate_base: (Instant::now(), done) }));
    Running(id)
}

/// The run of `lane` goes on with another step (the count starts anew).
pub(crate) fn doing(lane: Lane, doing: Doing) {
    with_lane(lane, |w| {
        if w.doing != doing {
            *w = Work { doing, done: 0, total: 0, waiting: false, rate_base: (Instant::now(), 0), ..*w };
        }
    });
}

pub(crate) fn progress(lane: Lane, p: Progress) {
    with_lane(lane, |w| {
        if p.total != w.total || p.done < w.done {
            w.rate_base = (Instant::now(), p.done);
        }
        w.done = p.done;
        w.total = p.total;
    });
}

pub(crate) fn set_waiting(lane: Lane, on: bool) {
    with_lane(lane, |w| {
        if w.waiting && !on {
            w.rate_base = (Instant::now(), w.done);
        }
        w.waiting = on;
    });
}

/// All running work (foreground first).
pub fn snapshot() -> Vec<Work> {
    let p = paused();
    let mut v: Vec<Work> = works().iter().map(|(_, w)| Work { paused: p, ..*w }).collect();
    v.sort_by_key(|w| w.lane != Lane::Foreground);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remaining_needs_a_reliable_speed() {
        assert_eq!(remaining(Duration::from_secs(10), 2, 100), None);
        assert_eq!(remaining(Duration::from_secs(2), 50, 100), None);
        assert_eq!(remaining(Duration::from_secs(10), 10, 100), Some(Duration::from_secs(100)));
    }

    #[test]
    fn lanes_pause_and_end() {
        let never = AtomicBool::new(false);
        {
            let _r = begin(Lane::Background, ScorerKind::Topiq, Doing::Scoring, 0, 10);
            progress(Lane::Background, Progress { done: 4, total: 10 });
            set_waiting(Lane::Background, true);
            let s: Vec<Work> = snapshot().into_iter().filter(|w| w.kind == ScorerKind::Topiq).collect();
            assert_eq!(s.len(), 1);
            assert_eq!((s[0].done, s[0].total, s[0].waiting, s[0].paused), (4, 10, true, false));
            set_paused(true);
            assert!(snapshot().iter().all(|w| w.paused));
            // a cancelled run does not wait for the resume
            let cancel = AtomicBool::new(true);
            assert!(!hold(&cancel));
            set_paused(false);
            assert!(hold(&never));
        }
        assert!(snapshot().iter().all(|w| w.kind != ScorerKind::Topiq));
    }
}
