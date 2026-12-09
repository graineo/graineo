//! GPU work in slices of about one frame: a long computing job on the graphics card delays the window's drawing
//! (the card works on one thing at a time), so a slider drag stutters while the job runs. Jobs that can be cut
//! between dispatches submit slices of at most [`SLICE`] estimated card time and wait for each one before the next
//! ([`SlicePacer`]); the window gets the card between two slices.
//!
//! The cost per unit of work (threads of a dispatch) is learnt from the slices that ran. `GRAINEO_GPU_SLICE_MS=<ms>`
//! sets another budget for measurements, `0` switches slicing off (one submit per job as before).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

/// Card time one slice may take: half a frame at 60 Hz, so drawing still fits beside it.
pub const SLICE: Duration = Duration::from_millis(8);

/// First guess of the card time per unit of work before anything was measured (ns per 1024 threads): low on
/// purpose, the first slices are then short rather than long.
const START_NS_PER_KILO_UNIT: u64 = 2_000;

fn slice_budget() -> Option<Duration> {
    static B: OnceLock<Option<Duration>> = OnceLock::new();
    *B.get_or_init(|| match std::env::var("GRAINEO_GPU_SLICE_MS").ok().and_then(|v| v.parse::<f64>().ok()) {
        Some(ms) if ms <= 0.0 => None,
        Some(ms) => Some(Duration::from_secs_f64(ms / 1000.0)),
        None => Some(SLICE),
    })
}

/// Learnt card time per unit of work of one kind of job (one per GPU stage).
pub struct SlicePacer {
    /// ns per 1024 units, smoothed
    ns_per_kilo: AtomicU64,
}

impl Default for SlicePacer {
    fn default() -> Self {
        Self::new()
    }
}

impl SlicePacer {
    pub const fn new() -> Self {
        SlicePacer { ns_per_kilo: AtomicU64::new(START_NS_PER_KILO_UNIT) }
    }

    /// Units of work one slice may hold (`None`: slicing is off, submit the whole job at once).
    pub fn units_per_slice(&self) -> Option<u64> {
        let budget = slice_budget()?;
        let per_kilo = self.ns_per_kilo.load(Ordering::Relaxed).max(1);
        Some((budget.as_nanos() as u64).saturating_mul(1024) / per_kilo)
    }

    /// A slice of `units` took `elapsed` on the card (submit to done): updates the estimate (a quarter of the new
    /// value, so one stalled slice does not shrink the slices for long).
    pub fn learn(&self, units: u64, elapsed: Duration) {
        if units < 1024 {
            return;
        }
        let measured = (elapsed.as_nanos() as u64).saturating_mul(1024) / units;
        let old = self.ns_per_kilo.load(Ordering::Relaxed);
        let new = (old * 3 + measured.max(1)) / 4;
        self.ns_per_kilo.store(new.max(1), Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    #[test]
    fn slices_follow_the_measured_cost() {
        let p = super::SlicePacer::new();
        let Some(first) = p.units_per_slice() else { return };
        // the card turns out four times slower than the first guess: slices shrink towards a quarter
        for _ in 0..30 {
            p.learn(1 << 20, Duration::from_nanos(4 * super::START_NS_PER_KILO_UNIT * 1024));
        }
        let later = p.units_per_slice().unwrap();
        assert!(later < first / 3 && later > first / 5, "{first} → {later}");
        // tiny slices teach nothing
        p.learn(10, Duration::from_secs(1));
        assert_eq!(p.units_per_slice().unwrap(), later);
    }
}
