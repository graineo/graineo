//! Time per GPU stage for all paths: `GRAINEO_GPU_TIMING=1` (or the older `GRAINEO_GPU_STAGES=1` of rawdev) writes
//! `gpu timing: <stage> <ms>` to stderr. Wall time from start to drop of a [`Span`]; a stage that wants card time
//! waits for its submit before the span ends.

use std::sync::OnceLock;
use std::time::Instant;

/// Is the stage timing on (read once)?
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| ["GRAINEO_GPU_TIMING", "GRAINEO_GPU_STAGES"].iter().any(|k| std::env::var(k).as_deref() == Ok("1")))
}

/// Wall clock in ms (modulo 10^8), the clock of the app's trace log (`GRAINEO_LOG`), so GPU waits and app events
/// line up in one log.
pub fn stamp() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() % 100_000_000)
}

/// Measures one stage while it lives (nothing when the timing is off).
pub struct Span {
    stage: &'static str,
    started: Option<Instant>,
}

impl Span {
    pub fn start(stage: &'static str) -> Span {
        Span { stage, started: enabled().then(Instant::now) }
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some(t) = self.started {
            eprintln!("[{}] gpu timing: {} {:.2} ms", stamp(), self.stage, t.elapsed().as_secs_f64() * 1e3);
        }
    }
}
