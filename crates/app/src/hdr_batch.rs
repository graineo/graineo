//! "Alle zusammenfügen": several series at once (the merge area, `merge_series.rs`).
//!
//! One merged photo per series is created in the library (`LibraryView::start_merge_batch`) and computed **one after the
//! other** in a single background job: the title bar shows "Reihe 3 von 12", cancelling stops the running merge and
//! takes the not yet computed ones out again, ⌘Z takes the whole batch back (`Undo::MergeBatch`). Every result is made
//! exactly as the result of a single merge (same recipe, cache and grid preview).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::hdr_ui::SourceRow;

/// Exposure brackets in a set of photos: shots one after the other (same camera, size and focal length, at most 12 s
/// apart plus the exposure time) whose exposure differs from every earlier one of the bracket by at least 0.4 EV; a
/// repeated exposure starts the next bracket. Brackets have at least two photos and one EV of spread, at most nine photos.
/// Independent of the series of the library: those compare image content and split wide brackets (−3 … +3 EV) apart.
pub fn brackets(mut rows: Vec<SourceRow>) -> Vec<Vec<SourceRow>> {
    rows.retain(|r| r.capture.is_some() && r.exif_ev().is_some());
    rows.sort_by(|a, b| (&a.camera, a.moment(), &a.name).cmp(&(&b.camera, b.moment(), &b.name)));
    let same = |a: &SourceRow, b: &SourceRow| {
        let focal = match (a.focal, b.focal) {
            (Some(x), Some(y)) => (x - y).abs() <= 0.01 * x.max(y),
            _ => true,
        };
        a.camera == b.camera && (a.width, a.height) == (b.width, b.height) && focal
    };
    let mut out: Vec<Vec<SourceRow>> = Vec::new();
    for r in rows {
        let ev = r.exif_ev().unwrap_or(0.0);
        let joins = out.last().is_some_and(|g| {
            let last = &g[g.len() - 1];
            let gap = r.capture.unwrap_or(0) - last.capture.unwrap_or(0);
            let max_gap = 12.0 + last.time.unwrap_or(0.0);
            same(&g[0], &r) && gap as f64 <= max_gap && g.len() < hdr::MAX_FRAMES && g.iter().all(|m| (m.exif_ev().unwrap_or(0.0) - ev).abs() >= 0.4)
        });
        if joins {
            out.last_mut().map(|g| g.push(r));
        } else {
            out.push(vec![r]);
        }
    }
    out.retain(|g| {
        let evs: Vec<f64> = g.iter().filter_map(|r| r.exif_ev()).collect();
        g.len() >= hdr::MIN_FRAMES && evs.iter().copied().fold(f64::MIN, f64::max) - evs.iter().copied().fold(f64::MAX, f64::min) >= 1.0
    });
    out
}

/// Why "Alle zusammenfügen" does nothing while a batch runs.
pub const RUNNING: &str = "Es werden gerade Reihen zusammengefügt – weitere Reihen danach";

/// Is a merge of a cancelled batch that was not computed yet taken out of the library again? Not when something was
/// computed for it meanwhile (the user opened it) or it carries work of the user: cancelling a batch stops
/// computations, it never takes work away. Such a photo stays (computed when it is opened) and belongs to the ⌘Z step
/// of the batch like the finished ones.
pub(crate) fn abandoned_on_cancel(has_result: bool, has_work: bool) -> bool {
    !has_result && !has_work
}

// ─────────────────────────────────────────────── the batch job

/// One merge of a batch, already created in the library.
pub struct Item {
    pub src: rawdev::merged::MergedSource,
    pub name: String,
    pub undo: Option<library::series::Change>,
}

#[derive(Default)]
struct State {
    /// files of the batch in order, with the position of the one being computed
    files: Vec<i64>,
    current: Option<usize>,
    /// a batch is being created in the library (its job has not started yet)
    starting: bool,
    cancel: Option<Arc<AtomicBool>>,
    items: Option<Arc<Vec<Item>>>,
    /// taken out before their turn
    skipped: Vec<i64>,
}

static STATE: Mutex<State> = Mutex::new(State { files: Vec::new(), current: None, starting: false, cancel: None, items: None, skipped: Vec::new() });

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Position `(k, n)` ("Reihe k von n") of the running merge of `file` when it belongs to a batch of more than one.
pub fn position(file: i64) -> Option<(usize, usize)> {
    let s = state();
    let n = s.files.len();
    (n > 1 && s.current.is_some_and(|c| s.files.get(c) == Some(&file))).then(|| (s.current.unwrap_or(0) + 1, n))
}

/// Is a batch running (or being created in the library)?
pub fn active() -> bool {
    let s = state();
    s.starting || s.current.is_some()
}

/// A batch is about to be created: from now on it counts as running (a second one asked for before the library has
/// written the first would share its state). `false`: one runs already.
pub fn reserve() -> bool {
    let mut s = state();
    if s.starting || s.current.is_some() {
        return false;
    }
    s.starting = true;
    true
}

/// The batch reserved was not started (nothing could be created).
pub fn release() {
    state().starting = false;
}

/// Stop the batch: the running merge ends (the caller cancels it), the ones not yet computed are taken out again.
pub fn cancel() {
    if let Some(c) = &state().cancel {
        c.store(true, Ordering::Relaxed);
    }
}

/// Is `file` waiting for its turn or running in a batch?
pub fn pending(file: i64) -> bool {
    let s = state();
    s.current.is_some() && !s.skipped.contains(&file) && s.files.iter().position(|f| *f == file).is_some_and(|p| s.current.is_some_and(|c| p >= c))
}

/// Take `file` out of the running batch before its turn: its photo leaves the library again as with a cancelled batch,
/// the others go on. `false`: it does not wait in a batch (it is being computed, or ended).
pub fn skip(file: i64) -> bool {
    let (items, k) = {
        let mut s = state();
        let Some(k) = s.files.iter().position(|f| *f == file).filter(|k| s.current.is_some_and(|c| *k > c) && !s.skipped.contains(&file)) else { return false };
        let Some(items) = s.items.clone() else { return false };
        s.skipped.push(file);
        (items, k)
    };
    crate::hdr_ui::mark_changed();
    // (the photo on screen is computed ahead of its turn: that ends first)
    crate::hdr_ui::cancel(file);
    crate::hdr_ui::spawn(move || {
        let t = sysdirs::clock::Instant::now();
        while crate::hdr_ui::job_alive(file) && t.elapsed() < std::time::Duration::from_secs(120) {
            sysdirs::thread::sleep(std::time::Duration::from_millis(50));
        }
        let src = &items[k].src;
        if abandoned_on_cancel(rawdev::merged::has_cached(file) || crate::hdr_ui::job_alive(file), crate::hdr_ui::carries_work(file)) {
            let removed = crate::hdr_ui::discard(src, items[k].undo.as_ref());
            if removed {
                crate::hdr_ui::push(crate::hdr_ui::Event::Failed { text: String::new(), cancelled: Some(crate::merge_kind::Kind::of(src)), removed, file, ticket: 0 });
            }
        }
    });
    true
}

/// Test: a new session (the state of a batch whose session ended is forgotten).
#[cfg(test)]
pub(crate) fn test_new_session() {
    *state() = State::default();
}

/// Test: the library has reserved a batch but has not finished creating its photos yet.
#[cfg(test)]
pub(crate) fn test_starting() -> bool {
    state().starting
}

/// Test: the files of the batch and the position of the one being computed.
#[cfg(test)]
pub(crate) fn test_state() -> (Vec<i64>, Option<usize>) {
    let s = state();
    (s.files.clone(), s.current)
}

/// Compute the merges one after the other (background thread). Every merge asks for its turn anew
/// ([`crate::hdr_ui::turn`]): a change of another photo the user makes meanwhile is computed before the next bracket.
pub fn run(items: Vec<Item>) {
    let cancel = Arc::new(AtomicBool::new(false));
    let items = Arc::new(items);
    {
        let mut s = state();
        (s.items, s.skipped) = (Some(items.clone()), Vec::new());
        s.files = items.iter().map(|i| i.src.file).collect();
        s.current = Some(0);
        s.starting = false;
        s.cancel = Some(cancel.clone());
    }
    crate::hdr_ui::mark_changed();
    crate::hdr_ui::spawn(move || {
        #[cfg(test)]
        let session = crate::hdr_ui::test_session();
        // Whatever happens to this thread (a panic as well): the batch does not count as running for ever, and the
        // app hears that it ended (a ⌘Z waiting for it goes on).
        struct Ended {
            removed: bool,
            cancelled: bool,
            #[cfg(test)]
            session: u64,
        }
        impl Drop for Ended {
            fn drop(&mut self) {
                // (test: a batch of a session that ended leaves no trace, as if its process had gone)
                #[cfg(test)]
                if self.session != crate::hdr_ui::test_session() {
                    return;
                }
                {
                    let mut s = state();
                    s.current = None;
                    s.cancel = None;
                    (s.items, s.skipped) = (None, Vec::new());
                }
                crate::hdr_ui::mark_changed();
                crate::hdr_ui::push(crate::hdr_ui::Event::BatchEnded { removed: self.removed, cancelled: self.cancelled });
            }
        }
        let mut ended = Ended {
            removed: false,
            cancelled: false,
            #[cfg(test)]
            session,
        };
        for (k, item) in items.iter().enumerate() {
            #[cfg(test)]
            if session != crate::hdr_ui::test_session() {
                return;
            }
            // (its turn begins, or it was taken out: never both)
            let skipped = {
                let mut s = state();
                let skipped = s.skipped.contains(&item.src.file);
                if !skipped && !cancel.load(Ordering::Relaxed) {
                    s.current = Some(k);
                }
                skipped
            };
            if skipped {
                continue;
            }
            if cancel.load(Ordering::Relaxed) {
                ended.cancelled = true;
                // not started: out of the library again, as when a single merge is cancelled – unless the user worked
                // on it meanwhile or something was computed for it (it stays; ⌘Z of the batch takes it out as well)
                let file = item.src.file;
                if abandoned_on_cancel(rawdev::merged::has_cached(file) || crate::hdr_ui::job_alive(file), crate::hdr_ui::carries_work(file)) {
                    ended.removed |= crate::hdr_ui::discard(&item.src, item.undo.as_ref());
                }
                continue;
            }
            crate::hdr_ui::mark_changed();
            // (a panic outside the computation itself ends this merge, not the batch)
            let end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::hdr_ui::job(&item.src, &item.name, item.undo.as_ref(), false))).unwrap_or(crate::hdr_ui::JobEnd::Failed);
            if end == crate::hdr_ui::JobEnd::Failed {
                if cancel.load(Ordering::Relaxed) {
                    ended.cancelled = true;
                }
                // (it took itself out of the library unless it shows a picture or carries work)
                ended.removed = true;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn row(name: &str, t: f64) -> SourceRow {
        SourceRow { file: 1, image: 1, path: PathBuf::from(format!("/nicht/da/{name}")), name: name.into(), format: "CR2".into(), camera: Some("Canon".into()), time: Some(t), iso: Some(100), aperture: Some(8.0), focal: None, capture: None, nanos: None, width: Some(100), height: Some(80) }
    }

    fn shot(name: &str, capture: i64, t: f64) -> SourceRow {
        SourceRow { capture: Some(capture), ..row(name, t) }
    }

    /// Cancelling a batch takes the merges not yet computed out again – never one the user opened (something was
    /// computed for it) or worked on.
    #[test]
    fn cancel_of_a_batch_keeps_merges_with_results_or_work() {
        assert!(abandoned_on_cancel(false, false));
        assert!(!abandoned_on_cancel(true, false));
        assert!(!abandoned_on_cancel(false, true));
        assert!(!abandoned_on_cancel(true, true));
    }

    #[test]
    fn finds_brackets_in_a_run_of_shots() {
        // two brackets of three shots (0, −2, +2 EV order of the camera), then a single shot, then a burst of equal exposures
        let rows = vec![
            shot("a1", 100, 0.01),
            shot("a2", 100, 0.0025),
            shot("a3", 101, 0.04),
            shot("b1", 105, 0.01),
            shot("b2", 105, 0.0025),
            shot("b3", 106, 0.04),
            shot("c1", 400, 0.01),
            shot("d1", 600, 0.01),
            shot("d2", 600, 0.01),
            shot("d3", 601, 0.01),
        ];
        let b = brackets(rows);
        let names: Vec<Vec<String>> = b.iter().map(|g| g.iter().map(|r| r.name.clone()).collect()).collect();
        assert_eq!(names, vec![vec!["a1", "a2", "a3"], vec!["b1", "b2", "b3"]]);
    }

    /// Two brackets in one second across the restart of the file counter: by name the second one came first and both were
    /// torn apart; the fraction of the second keeps the shooting order.
    #[test]
    fn the_fraction_orders_brackets_within_a_second() {
        let at = |name: &str, nanos: u32, t: f64| SourceRow { nanos: Some(nanos), ..shot(name, 100, t) };
        let rows = vec![at("IMG_0001", 300, 0.01), at("IMG_0002", 400, 0.0025), at("IMG_0003", 500, 0.04), at("IMG_9998", 0, 0.01), at("IMG_9999", 100, 0.0025), at("IMG_0000", 200, 0.04)];
        let names: Vec<Vec<String>> = brackets(rows).iter().map(|g| g.iter().map(|r| r.name.clone()).collect()).collect();
        assert_eq!(names, vec![vec!["IMG_9998", "IMG_9999", "IMG_0000"], vec!["IMG_0001", "IMG_0002", "IMG_0003"]]);
    }

    #[test]
    fn long_exposures_keep_the_chain_and_big_gaps_break_it() {
        // 1 s, 0.125 s, 8 s apart by the exposure times; a new scene a minute later with the same settings
        let rows = vec![shot("m1", 0, 1.0), shot("m2", 0, 0.125), shot("m3", 4, 4.0), shot("m4", 13, 8.0), shot("n1", 120, 1.0), shot("n2", 121, 0.125)];
        let names: Vec<usize> = brackets(rows).iter().map(|g| g.len()).collect();
        assert_eq!(names, vec![4, 2]);
    }

    #[test]
    fn other_cameras_and_sizes_do_not_chain() {
        let mut b = shot("b", 101, 0.04);
        b.camera = Some("Nikon".into());
        assert!(brackets(vec![shot("a", 100, 0.01), b]).is_empty());
        let mut c = shot("c", 101, 0.04);
        c.width = Some(200);
        assert!(brackets(vec![shot("a", 100, 0.01), c]).is_empty());
        // one EV of spread is the least
        assert!(brackets(vec![shot("a", 100, 0.01), shot("b", 100, 0.0141)]).is_empty());
    }

    #[test]
    fn position_counts_only_real_batches() {
        let _app_lock = crate::ui_test::app_lock();
        {
            let mut s = state();
            s.files = vec![10, 11, 12];
            s.current = Some(1);
        }
        assert_eq!(position(11), Some((2, 3)));
        assert_eq!(position(10), None);
        assert!(pending(12) && pending(11) && !pending(10));
        assert!(!skip(11), "it is being computed: cancelled, not skipped");
        state().skipped.push(12);
        assert!(!pending(12), "taken out: it does not wait any more");
        *state() = State::default();
        assert_eq!(position(11), None);
        // a batch counts as running from the moment it is asked for, not only once the library has created it
        assert!(!active());
        assert!(reserve());
        assert!(active(), "reserved: a second one is refused");
        assert!(!reserve());
        release();
        assert!(!active());
    }
}
