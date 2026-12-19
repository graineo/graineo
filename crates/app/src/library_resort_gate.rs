//! Throttles the re-sorting of the grid while an import is running: every load that brings new photos would sort the
//! grid again (it jumps, and sorting costs time). During an import the list is sorted at most every [`EVERY`]; what a
//! load brings in between is sorted by one trailing update, and once the import is over at once. The order itself is
//! not touched: the same `apply_filter` runs, only later.

use std::time::Duration;
use sysdirs::clock::Instant;

/// Least time between two re-sorts caused by loads while an import runs.
pub(super) const EVERY: Duration = Duration::from_millis(2500);

#[derive(Default)]
pub(super) struct ResortGate {
    last: Option<Instant>,
    deferred: bool,
}

impl ResortGate {
    /// A load was taken over: sort now (`true`) or leave it to the trailing update (`false`).
    pub(super) fn on_load(&mut self, now: Instant, importing: bool) -> bool {
        if importing && self.last.is_some_and(|t| now.saturating_duration_since(t) < EVERY) {
            self.deferred = true;
            return false;
        }
        self.last = Some(now);
        self.deferred = false;
        true
    }

    /// Every frame: is the deferred sort due (import over, or [`EVERY`] passed)?
    pub(super) fn trailing_due(&mut self, now: Instant, importing: bool) -> bool {
        if !self.deferred {
            return false;
        }
        if importing && self.last.is_some_and(|t| now.saturating_duration_since(t) < EVERY) {
            return false;
        }
        self.last = Some(now);
        self.deferred = false;
        true
    }

    /// Time until the deferred sort is due (`None`: nothing deferred), for the next repaint.
    pub(super) fn wait(&self, now: Instant) -> Option<Duration> {
        let t = self.last?;
        self.deferred.then(|| EVERY.saturating_sub(now.saturating_duration_since(t)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_most_one_sort_per_interval_and_final_sort_at_the_end() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut g = ResortGate::default();
        // first load of the import sorts at once
        assert!(g.on_load(at(0), true));
        // a burst of loads (one per photo) within the interval: no sort, one is deferred
        let sorted = (1..=20).filter(|i| g.on_load(at(i * 100), true)).count();
        assert_eq!(sorted, 0);
        assert!(!g.trailing_due(at(2000), true));
        assert_eq!(g.wait(at(2000)), Some(Duration::from_millis(500)));
        // after the interval the trailing update sorts once
        assert!(g.trailing_due(at(2600), true));
        assert!(!g.trailing_due(at(2700), true));
        // the import ends while a sort is deferred: sorted at once
        assert!(!g.on_load(at(3000), true));
        assert!(g.trailing_due(at(3010), false));
        assert_eq!(g.wait(at(3020)), None);
    }

    #[test]
    fn without_import_every_load_sorts() {
        let t0 = Instant::now();
        let mut g = ResortGate::default();
        assert!(g.on_load(t0, false));
        assert!(g.on_load(t0 + Duration::from_millis(10), false));
        assert!(!g.trailing_due(t0 + Duration::from_secs(9), false));
    }
}
