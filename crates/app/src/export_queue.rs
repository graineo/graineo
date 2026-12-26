//! The export queue: exports asked for while another one runs wait here instead of being refused; the queue can be
//! paused (the running export holds before its next photo, nothing new starts) and resumed.
//!
//! One owner: [`ExportQueue`] holds the waiting orders, the running one and the pause state; the engine only sees
//! the pause through `engine::jobs::EXPORT_PAUSE`, which [`ExportQueue::set_paused`] keeps in step. An order is
//! complete when it is queued (photos, settings and names are taken at the moment of the request, so changing the
//! dialog or the view afterwards never changes a waiting export). The App drives it: `export_start_next` takes the
//! next order, the write test and the look-profile check run as before, the progress messages end the order.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use engine::jobs::Job;

use crate::export_after::AfterExport;

/// One export as asked for.
pub(crate) struct Order {
    pub id: u64,
    /// what it is called in the queue and the history: the template's name, otherwise the format ("JPEG · 2048 px")
    pub label: String,
    /// template it was started with, if any
    pub template: Option<String>,
    /// number of photos
    pub count: usize,
    /// the folder written to (also the one shown afterwards; "next to the original": the first photo's folder)
    pub dir: PathBuf,
    /// the originals (retry after a failure)
    pub items: Vec<PathBuf>,
    /// what happens afterwards, as it was when the export was asked for
    pub after: AfterExport,
    /// the job; taken out when it is sent to the worker
    pub job: Option<Job>,
    /// the look profiles are checked before the job is sent (developed exports; originals need no check)
    pub check_profiles: bool,
    /// per written photo: original and fingerprint of what it is exported with (`export_stamps`, recorded when the
    /// order ends)
    pub stamps: Vec<crate::export_stamps::Stamped>,
}

#[derive(Default)]
pub(crate) struct ExportQueue {
    waiting: VecDeque<Order>,
    running: Option<Order>,
    paused: bool,
    /// the background gives way while an order runs (not while the queue is paused)
    work: Option<library::upkeep::Job>,
    next_id: u64,
}

impl ExportQueue {
    /// Queue an order; returns its id.
    pub fn push(&mut self, mut order: Order) -> u64 {
        self.next_id += 1;
        order.id = self.next_id;
        self.waiting.push_back(order);
        self.next_id
    }

    /// The next order to start: none while one runs or while paused.
    pub fn start_next(&mut self) -> Option<&mut Order> {
        if self.running.is_some() || self.paused {
            return None;
        }
        self.running = Some(self.waiting.pop_front()?);
        self.announce();
        self.running.as_mut()
    }

    fn announce(&mut self) {
        match self.running.is_some() && !self.paused {
            false => self.work = None,
            true if self.work.is_none() => self.work = Some(library::upkeep::job(library::upkeep::JobKind::Export)),
            true => {}
        }
    }

    pub fn running(&self) -> Option<&Order> {
        self.running.as_ref()
    }

    pub fn running_mut(&mut self) -> Option<&mut Order> {
        self.running.as_mut()
    }

    /// The running order ended (done, failed or cancelled).
    pub fn finish(&mut self) -> Option<Order> {
        let ended = self.running.take();
        self.announce();
        ended
    }

    pub fn waiting(&self) -> impl Iterator<Item = &Order> {
        self.waiting.iter()
    }

    pub fn waiting_len(&self) -> usize {
        self.waiting.len()
    }

    /// Take a waiting order out of the queue (it never starts).
    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.waiting.len();
        self.waiting.retain(|o| o.id != id);
        self.waiting.len() != before
    }

    /// Nothing runs and nothing waits.
    pub fn is_idle(&self) -> bool {
        self.running.is_none() && self.waiting.is_empty()
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Pause or resume: the running export holds before its next photo, waiting ones do not start.
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        self.announce();
        engine::jobs::EXPORT_PAUSE.store(paused, Ordering::SeqCst);
    }

    /// "Alle abbrechen": the running export stops before its next photo, the waiting ones go; the pause ends with it
    /// (a paused queue that is empty would only confuse).
    pub fn cancel_all(&mut self) {
        self.waiting.clear();
        if self.running.is_some() {
            engine::jobs::EXPORT_CANCEL.store(true, Ordering::SeqCst);
        }
        self.set_paused(false);
    }
}

/// Seconds since 1970 (history and queue times).
pub(crate) fn now_secs() -> u64 {
    sysdirs::clock::now().duration_since(sysdirs::clock::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(label: &str) -> Order {
        Order { id: 0, label: label.into(), template: None, count: 3, dir: PathBuf::from("/x"), items: Vec::new(), after: AfterExport::default(), job: None, check_profiles: false, stamps: Vec::new() }
    }

    #[test]
    fn orders_run_one_after_the_other() {
        let mut q = ExportQueue::default();
        assert!(q.is_idle());
        let a = q.push(order("a"));
        let b = q.push(order("b"));
        assert_ne!(a, b);
        assert_eq!(q.start_next().map(|o| o.id), Some(a));
        assert!(q.start_next().is_none(), "only one runs at a time");
        assert_eq!(q.waiting_len(), 1);
        assert_eq!(q.finish().map(|o| o.label), Some("a".into()));
        assert_eq!(q.start_next().map(|o| o.id), Some(b));
        q.finish();
        assert!(q.is_idle());
    }

    #[test]
    fn pause_holds_the_queue_and_the_engine() {
        // the engine's flags are global: one test at a time (as the activity's export test)
        let _lock = crate::ui_test::app_lock();
        let mut q = ExportQueue::default();
        q.push(order("a"));
        q.set_paused(true);
        assert!(engine::jobs::EXPORT_PAUSE.load(Ordering::SeqCst));
        assert!(q.start_next().is_none(), "a paused queue starts nothing");
        q.set_paused(false);
        assert!(!engine::jobs::EXPORT_PAUSE.load(Ordering::SeqCst));
        assert!(q.start_next().is_some());
    }

    #[test]
    fn remove_and_cancel_all() {
        let _lock = crate::ui_test::app_lock();
        let mut q = ExportQueue::default();
        q.push(order("a"));
        let b = q.push(order("b"));
        let c = q.push(order("c"));
        q.start_next();
        assert!(q.remove(b));
        assert!(!q.remove(b));
        assert_eq!(q.waiting().map(|o| o.id).collect::<Vec<_>>(), vec![c]);
        q.set_paused(true);
        engine::jobs::EXPORT_CANCEL.store(false, Ordering::SeqCst);
        q.cancel_all();
        assert_eq!(q.waiting_len(), 0);
        assert!(!q.paused() && !engine::jobs::EXPORT_PAUSE.load(Ordering::SeqCst));
        assert!(engine::jobs::EXPORT_CANCEL.swap(false, Ordering::SeqCst), "the running export is told to stop");
    }
}
