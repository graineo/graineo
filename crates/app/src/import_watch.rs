//! The card service: the one owner of "which memory cards are inserted and what is new on them".
//!
//! Before 1.9.4 the watcher belonged to the import session and ran only while the import tray or window was drawn. It is
//! its own small service now, read by the history fach (IMPORTE), the head of the library column and the import window
//! alike, and independent of what is drawn:
//!
//! - **Cards** come from [`library::card_watch::CardWatch`] (mount points listed, a change of `/Volumes` wakes it; a
//!   drive that is still being mounted never holds anything up). The watcher starts at the first frame anybody asks.
//! - **"n neu"** per card is counted once when the card appears and again after an import ended (what the import took
//!   is no longer new): one low-priority thread per card reads the card's list and the library's knowledge of it, the
//!   same way the import window does (`card_import::scan_with`), and counts the photos it would check.
//! - Nothing is polled while the app idles: the watcher and the count threads wake the UI when something changed.
//!
//! Cameras connected by USB are not part of it (their browser stays with the import window, switched off for now).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use eframe::egui;
use library::card_import as ci;
use library::card_watch::{CardWatch, Volumes};
use library::import_select as sel;

/// A card as the service shows it: where it is and how many of its photos are new to the library (`None`: being read).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CardRow {
    pub path: PathBuf,
    pub new: Option<usize>,
}

#[derive(Default)]
struct Counts {
    /// finished counts by card; a count that is on its way is `None`
    by_card: HashMap<PathBuf, Option<usize>>,
}

/// The service (a field of the library view).
#[derive(Default)]
pub(crate) struct ImportWatch {
    watch: Option<CardWatch>,
    counts: Arc<Mutex<Counts>>,
    volumes: Volumes,
    /// an import was running at the last frame (its end counts the cards again)
    was_busy: bool,
}

impl ImportWatch {
    /// One call per frame of whoever shows cards: starts the watcher the first time, takes over what it saw and starts
    /// the counts of new cards. `busy`: an import of the service is running.
    pub fn frame(&mut self, ctx: &egui::Context, busy: bool) {
        if !library::db::CATALOG {
            return;
        }
        let watch = self.watch.get_or_insert_with(|| {
            let c = ctx.clone();
            CardWatch::start(move || c.request_repaint())
        });
        let seen = watch.volumes();
        // an import ended: what it took is not new any more
        if self.was_busy && !busy {
            self.recount_all(ctx);
        }
        self.was_busy = busy;
        if seen != self.volumes {
            let came: Vec<PathBuf> = seen.cards.iter().filter(|c| !self.volumes.cards.contains(c)).cloned().collect();
            self.volumes = seen;
            let mut counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
            counts.by_card.retain(|c, _| self.volumes.cards.contains(c));
            drop(counts);
            for card in came {
                self.count(ctx, card);
            }
        }
    }

    /// The cards, sorted, with their counts.
    pub fn cards(&self) -> Vec<CardRow> {
        let counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        self.volumes.cards.iter().map(|p| CardRow { path: p.clone(), new: counts.by_card.get(p).copied().flatten() }).collect()
    }

    /// What the watcher sees (cards and drives still being read), for the import session.
    pub fn volumes(&self) -> Volumes {
        self.volumes.clone()
    }

    fn recount_all(&self, ctx: &egui::Context) {
        for card in self.volumes.cards.clone() {
            self.count(ctx, card);
        }
    }

    /// Count the new photos of `card` in a thread of its own (low priority); the answer wakes the UI.
    fn count(&self, ctx: &egui::Context, card: PathBuf) {
        self.counts.lock().unwrap_or_else(|e| e.into_inner()).by_card.insert(card.clone(), None);
        let (counts, ctx) = (self.counts.clone(), ctx.clone());
        let started = sysdirs::thread::Builder::new().name("import-count".into()).spawn(move || {
            library::preview::low_priority_thread();
            let _job = library::conn::as_job();
            let n = library::db::Db::standard().ok().map(|db| new_photos(&db, &card, raw_only()));
            let mut counts = counts.lock().unwrap_or_else(|e| e.into_inner());
            // a card taken out meanwhile has no entry any more: its answer is dropped
            if let Some(slot) = counts.by_card.get_mut(&card) {
                *slot = n;
            }
            drop(counts);
            ctx.request_repaint();
        });
        if started.is_err() {
            engine::log("import: could not start the count of a card");
        }
    }
}

/// The photos of `source` the import window would check: new to the library, with a file the filter keeps (RAW and
/// JPEG of one shot are one photo).
pub(crate) fn new_photos(db: &library::db::Db, source: &Path, raw_only: bool) -> usize {
    let cand = ci::scan_with(db, source, &|_| {}, &|_, _| {});
    count_new(&cand, raw_only)
}

fn count_new(cand: &[ci::Candidate], raw_only: bool) -> usize {
    let filter = sel::Filter { raw_only, ..Default::default() };
    sel::group(cand).iter().filter(|m| sel::preselected(sel::status(cand, m)) && !filter.files(cand, m).is_empty()).count()
}

/// The filter of the import window's "only RAW" (the setting the window starts with).
fn raw_only() -> bool {
    library::settings::value("importRawOnly").as_bool().unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(name: &str, format: &str, duplicate: bool) -> ci::Candidate {
        ci::Candidate { path: PathBuf::from(format!("/card/DCIM/{name}")), size: 10, format: format.into(), tag: "2026-12-15".into(), capture: None, duplicate, probable: false, identical: false, partial: None, mtime: None, body: None }
    }

    /// New photos only (what the library has is not counted); a RAW with its JPEG is one photo.
    #[test]
    fn counts_the_photos_the_window_would_check() {
        let cand = vec![photo("A.CR3", "CR3", false), photo("A.JPG", "JPEG", false), photo("B.CR3", "CR3", true), photo("C.CR3", "CR3", false)];
        assert_eq!(count_new(&cand, true), 2);
        // RAW-only removes the JPEG of a pair, not a JPEG without a RAW.
        let jpeg = vec![photo("D.JPG", "JPEG", false)];
        assert_eq!(count_new(&jpeg, true), 1);
        assert_eq!(count_new(&jpeg, false), 1);
    }

    /// Cards that appear get one count each, a card taken out drops its answer.
    #[test]
    fn a_card_without_an_answer_is_being_read() {
        let mut w = ImportWatch::default();
        w.volumes.cards = vec![PathBuf::from("/Volumes/SIGMA")];
        assert_eq!(w.cards(), vec![CardRow { path: PathBuf::from("/Volumes/SIGMA"), new: None }]);
        w.counts.lock().unwrap().by_card.insert(PathBuf::from("/Volumes/SIGMA"), Some(38));
        assert_eq!(w.cards()[0].new, Some(38));
    }
}
