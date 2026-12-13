//! Fill Light map of the current photo computed ahead in the background (engine side of `Job::FillAhead`; the
//! interface asks once per preview, `app/src/fill_prefetch.rs`).
//!
//! A preview computes its Fill Light map only on first use (`develop::session::FillMap`), so opening a photo and every
//! new Sigma base stay free of it while the slider is at 0. Without help the first move of the Fill Light slider would
//! then pay for the map (tens of milliseconds at 2400 px). [`FillPrefetch`] is the one place that hands this work to
//! the background: the interface asks for the preview the current photo is rendered from once that preview has settled
//! (no exact base on its way), and the map is scheduled once on the background lane. The job waits while the user
//! works or photos are being opened (`pools::foreground::busy`) and runs in the shared background pool with the lowest
//! priority. It is dropped when its preview is gone (photo changed, new base) or another preview was scheduled since.
//! The slider never waits for it: a caller that finds no map computes it itself (same function, same result).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use develop::session::Preview;
use develop::{Calibration, Settings};

#[cfg(test)]
use crate::docs::Previews;

/// Schedules the Fill Light map of the current preview (owned by the app, updated once per frame).
#[derive(Default)]
pub struct FillPrefetch {
    /// the preview scheduled last (not kept alive by this)
    scheduled: Weak<Preview>,
    /// number of the latest schedule: an older job that has not started yet is superseded
    latest: Arc<AtomicU64>,
}

/// What a scheduled job did (tests, log).
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Computed,
    /// the map was there already (the slider was faster)
    Present,
    /// the preview was dropped meanwhile
    Gone,
    /// another preview was scheduled meanwhile
    Superseded,
}

/// One scheduled computation.
pub struct Ticket {
    preview: Weak<Preview>,
    cal: Arc<Calibration>,
    number: u64,
    latest: Arc<AtomicU64>,
}

/// What the engine remembers of the last schedule (one current photo).
static STATE: std::sync::Mutex<Option<FillPrefetch>> = std::sync::Mutex::new(None);

/// `Job::FillAhead` (background lane): the map of the preview a render of `settings` starts from on photo `id`, unless
/// it was scheduled already or has its map. Waits while the user works or photos are being opened.
pub fn run(id: crate::DocId, settings: &Settings) {
    let Some((previews, cal)) = crate::docs::previews(id) else { return };
    let ticket = STATE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).ticket(crate::jobs::developed_preview(&previews, settings), &cal);
    drop(previews);
    if let Some(ticket) = ticket {
        let outcome = ticket.run(pools::foreground::busy);
        if outcome == Outcome::Computed && crate::env::var_os("GRAINEO_LOG").is_some() {
            crate::log("fill light map: computed ahead");
        }
    }
}

impl FillPrefetch {
    /// A ticket for `preview` unless it was scheduled already or has its map (or none at all).
    fn ticket(&mut self, preview: &Arc<Preview>, cal: &Arc<Calibration>) -> Option<Ticket> {
        if std::ptr::eq(self.scheduled.as_ptr(), Arc::as_ptr(preview)) && self.scheduled.strong_count() > 0 {
            return None;
        }
        self.scheduled = Arc::downgrade(preview);
        if !preview.fill_map.applies() || preview.fill_map.is_computed() {
            return None;
        }
        let number = self.latest.fetch_add(1, Ordering::SeqCst) + 1;
        Some(Ticket { preview: Arc::downgrade(preview), cal: cal.clone(), number, latest: self.latest.clone() })
    }
}

impl Ticket {
    /// Wait while `busy` (the user works, photos open), then compute the map in the background pool, unless the
    /// preview is gone or superseded by then.
    pub fn run(self, busy: impl Fn() -> bool) -> Outcome {
        loop {
            if self.latest.load(Ordering::SeqCst) != self.number {
                return Outcome::Superseded;
            }
            if self.preview.strong_count() == 0 {
                return Outcome::Gone;
            }
            if !busy() {
                break;
            }
            sysdirs::thread::sleep(Duration::from_millis(50));
        }
        let Some(preview) = self.preview.upgrade() else { return Outcome::Gone };
        if preview.fill_map.is_computed() {
            return Outcome::Present;
        }
        pools::platform::background_run(|| preview.compute_fill_map(&self.cal));
        Outcome::Computed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use develop::Session;
    use std::path::PathBuf;

    /// A Merrill file without people (`GRAINEO_TEST_FILL_PHOTO`); the tests are skipped without it.
    fn photo() -> Option<(Session, Previews)> {
        let path = std::env::var_os("GRAINEO_TEST_FILL_PHOTO").map(PathBuf::from)?;
        let session = Session::open(&path).ok()?;
        let previews = crate::jobs::previews(&session, &Settings::default());
        Some((session, previews))
    }

    /// The scheduled map is computed and bit-identical to the one computed on demand; the same preview is not
    /// scheduled twice.
    #[test]
    fn computes_map_once() {
        let Some((session, previews)) = photo() else { return };
        let cal = session.cal.clone();
        let mut fp = FillPrefetch::default();
        let ticket = fp.ticket(&previews.developed, &cal).expect("scheduled");
        assert!(fp.ticket(&previews.developed, &cal).is_none(), "scheduled twice");
        assert_eq!(ticket.run(|| false), Outcome::Computed);
        let ahead = previews.developed.fill_map.get(&previews.developed.lin, &cal).unwrap().to_vec();
        // the same preview made once more (as the photo opens: with or without the own noise reduction, `preview_hold`)
        let fresh = crate::jobs::previews(&session, &Settings::default()).developed;
        assert!(!fresh.fill_map.is_computed());
        assert!(ahead == fresh.fill_map.get(&fresh.lin, &cal).unwrap());
        // a sensor preview has no map: nothing to schedule
        assert!(fp.ticket(&previews.sensor, &cal).is_none());
    }

    /// A job waiting for the foreground stops when its preview is dropped (photo changed) or another one is
    /// scheduled; nothing is computed then.
    #[test]
    fn dropped_or_superseded_job_stops() {
        let Some((session, previews)) = photo() else { return };
        let cal = session.cal.clone();
        let mut fp = FillPrefetch::default();
        let ticket = fp.ticket(&previews.developed, &cal).unwrap();
        let weak = Arc::downgrade(&previews.developed);
        drop(previews);
        assert_eq!(ticket.run(|| true), Outcome::Gone);
        assert!(weak.upgrade().is_none());

        let previews = crate::jobs::previews(&session, &Settings::default());
        let first = fp.ticket(&previews.developed, &cal).unwrap();
        let other = crate::jobs::previews(&session, &Settings::default());
        let second = fp.ticket(&other.developed, &cal).unwrap();
        assert_eq!(first.run(|| true), Outcome::Superseded);
        assert!(!previews.developed.fill_map.is_computed());
        // the map computed by the slider first: the job leaves it
        other.developed.compute_fill_map(&cal);
        assert_eq!(second.run(|| false), Outcome::Present);
    }
}
