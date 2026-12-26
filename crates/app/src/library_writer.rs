//! Writing to the library without waiting: the UI (main thread) never waits for a write lock
//! and never for files (sidecars, moving to the NAS). Jobs run in order in a dedicated
//! thread with its own connection; if the library is currently busy (sync, faces …), it takes the lock as soon as
//! a block of the background work has ended (`library::conn`, up to two minutes). The UI applies the
//! result in the next frame (`LibraryView::prepare`).
//!
//! Two priorities: a write of the user ([`Writer::task`]) is announced to the background work from the moment it is
//! queued (`library::write_priority`: import, sync and index work give way between their blocks) and overtakes the
//! queued background jobs of this thread ([`Writer::task_bulk`]: completions of previews, pair marks, repairs).
//! Jobs of the same priority run in the order they were queued (⌘Z relies on it).

use std::path::PathBuf;
use std::collections::VecDeque;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use library::db::Db;
use eframe::egui;

use crate::library_ui::{Action, LibraryView};

/// Completion callback of a job; runs on the main thread.
pub type Done = Box<dyn FnOnce(&mut LibraryView, &mut Vec<Action>) + Send>;
/// A write job that waited or ran at least this long is noted in the log (what holds the library).
const SLOW_JOB: std::time::Duration = std::time::Duration::from_millis(300);
type Task = Box<dyn FnOnce(Result<&Db, &str>) -> Done + Send>;

/// The two waiting lines of the writer thread: user writes first, each line in the order queued.
struct Lanes<T> {
    user: VecDeque<T>,
    bulk: VecDeque<T>,
}

impl<T> Lanes<T> {
    fn new() -> Self {
        Self { user: VecDeque::new(), bulk: VecDeque::new() }
    }

    fn push(&mut self, user: bool, item: T) {
        if user { &mut self.user } else { &mut self.bulk }.push_back(item);
    }

    fn pop(&mut self) -> Option<T> {
        self.user.pop_front().or_else(|| self.bulk.pop_front())
    }

    fn is_empty(&self) -> bool {
        self.user.is_empty() && self.bulk.is_empty()
    }
}

/// A queued job: when it was queued, whether a user write, the work.
struct Queued {
    at: sysdirs::clock::Instant,
    user: bool,
    task: Task,
}

#[derive(Default)]
pub struct Writer {
    tx: Option<Sender<Queued>>,
    rx: Option<Receiver<Done>>,
    /// the library the thread's connection belongs to: a job for another one starts a new thread
    path: Option<PathBuf>,
    ctx: Arc<Mutex<Option<egui::Context>>>,
    opened: usize,
    /// jobs sent but not yet carried out by the thread (for a clean quit)
    unfinished: Arc<std::sync::atomic::AtomicUsize>,
    /// results of a writer thread that ended, still to be picked up
    leftover: Vec<Done>,
}

impl Writer {
    /// Run the write of the user `work` in the background, then `done` with its result on the main thread.
    pub fn task<R: Send + 'static>(
        &mut self,
        db_path: PathBuf,
        work: impl FnOnce(&Db) -> Result<R, String> + Send + 'static,
        done: impl FnOnce(&mut LibraryView, &mut Vec<Action>, Result<R, String>) + Send + 'static,
    ) {
        self.queue(db_path, true, work, done);
    }

    /// Like [`Self::task`] for background work: runs after the queued writes of the user and does not hold
    /// the background work back. It works as a job, not as background: the user's pause must not stop this thread.
    pub fn task_bulk<R: Send + 'static>(
        &mut self,
        db_path: PathBuf,
        work: impl FnOnce(&Db) -> Result<R, String> + Send + 'static,
        done: impl FnOnce(&mut LibraryView, &mut Vec<Action>, Result<R, String>) + Send + 'static,
    ) {
        self.queue(db_path, false, work, done);
    }

    fn queue<R: Send + 'static>(
        &mut self,
        db_path: PathBuf,
        user: bool,
        work: impl FnOnce(&Db) -> Result<R, String> + Send + 'static,
        done: impl FnOnce(&mut LibraryView, &mut Vec<Action>, Result<R, String>) + Send + 'static,
    ) {
        // announced from now on (not only once the job runs): the background work gives way already
        let announced = user.then(library::write_priority::user_write);
        let a: Task = Box::new(move |db| {
            let _announced = announced;
            let r = match db {
                Ok(db) => work(db),
                Err(e) => Err(e.to_string()),
            };
            if let Err(e) = &r {
                engine::log(&format!("library: write failed: {e}"));
            }
            Box::new(move |b: &mut LibraryView, actions: &mut Vec<Action>| done(b, actions, r))
        });
        self.unfinished.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut a = Queued { at: sysdirs::clock::Instant::now(), user, task: a };
        // the view switched to another library (tests, a library opened later): never write into the old one
        if self.path.as_ref().is_some_and(|p| *p != db_path) {
            self.tx = None;
        }
        for _ in 0..2 {
            if self.tx.is_none() {
                self.spawn(db_path.clone());
            }
            match self.tx.as_ref().map(|tx| tx.send(a)) {
                Some(Ok(())) => {
                    self.opened += 1;
                    return;
                }
                Some(Err(e)) => {
                    // the thread has ended: start a new one and hand the job to it
                    engine::log("library: writer thread gone, starting a new one");
                    a = e.0;
                    self.tx = None;
                }
                None => break,
            }
        }
        self.unfinished.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        engine::log("library: writer thread not started, job not carried out");
    }

    /// Start the writer thread (again).
    fn spawn(&mut self, db_path: PathBuf) {
        self.path = Some(db_path.clone());
        let (tx, rx) = channel::<Queued>();
        let (tx_done, rx_done) = channel::<Done>();
        let ctx = self.ctx.clone();
        let unfinished = self.unfinished.clone();
        sysdirs::thread::Builder::new()
            .name("bibliothek-schreiber".into())
            .spawn(move || {
                let _user = library::conn::as_user();
                let db = Db::open(&db_path).map_err(|e| e.to_string());
                let mut lanes: Lanes<Queued> = Lanes::new();
                loop {
                    // everything that has arrived, sorted by priority; wait only if there is nothing to do
                    let mut next = rx.try_recv().ok();
                    if next.is_none() && lanes.is_empty() {
                        match rx.recv() {
                            Ok(q) => next = Some(q),
                            Err(_) => break,
                        }
                    }
                    while let Some(q) = next.take() {
                        lanes.push(q.user, q);
                        next = rx.try_recv().ok();
                    }
                    let Some(Queued { at: queued, user, task: a }) = lanes.pop() else { continue };
                    let class = if user { library::conn::Class::User } else { library::conn::Class::Job };
                    let _class = library::conn::run_as(class);
                    if let Ok(db) = &db {
                        let _ = db.conn.set_class(class);
                    }
                    let waited = queued.elapsed();
                    let started = sysdirs::clock::Instant::now();
                    // a panic in one job ends neither the thread nor the count of open jobs; the view shows it
                    let f = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| a(db.as_ref().map_err(|e| e.as_str())))).unwrap_or_else(|_| -> Done {
                        engine::log("library: write job crashed");
                        Box::new(|b: &mut LibraryView, _: &mut Vec<Action>| b.error = Some(crate::tr("Eine Änderung konnte nicht in die Bibliothek geschrieben werden (interner Fehler).").to_string()))
                    });
                    unfinished.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                    let ran = started.elapsed();
                    if waited.max(ran) >= SLOW_JOB {
                        engine::log(&format!("library: write job waited {} ms in the queue, ran {} ms", waited.as_millis(), ran.as_millis()));
                    }
                    if tx_done.send(f).is_err() {
                        break;
                    }
                    if let Some(c) = ctx.lock().unwrap().as_ref() {
                        c.request_repaint();
                    }
                }
            })
            .ok();
        self.tx = Some(tx);
        if let Some(old) = self.rx.replace(rx_done) {
            // results of the ended thread still to be picked up
            self.leftover.extend(old.try_iter());
        }
    }

    /// Pick up finished jobs (every frame); `ctx` for repainting after the next finished job.
    pub fn fetch(&mut self, ctx: &egui::Context) -> Vec<Done> {
        let mut c = self.ctx.lock().unwrap();
        if c.is_none() {
            *c = Some(ctx.clone());
        }
        drop(c);
        let mut v: Vec<Done> = std::mem::take(&mut self.leftover);
        v.extend(self.rx.as_ref().map(|rx| rx.try_iter().collect::<Vec<_>>()).unwrap_or_default());
        self.opened = self.opened.saturating_sub(v.len());
        v
    }

    /// Are jobs still running?
    pub fn busy(&self) -> bool {
        self.opened > 0
    }

    /// Has the thread carried out every job sent so far (written to the library)? Unlike [`Self::busy`]
    /// this does not wait for the main thread to pick up the results – for quitting.
    pub fn all_written(&self) -> bool {
        self.unfinished.load(std::sync::atomic::Ordering::SeqCst) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::Lanes;

    /// Writes of the user overtake queued background jobs; within a line the order queued stays (⌘Z relies on it).
    #[test]
    fn user_writes_overtake_background_jobs_and_keep_their_order() {
        let mut l = Lanes::new();
        for (user, name) in [(false, "bulk1"), (false, "bulk2"), (true, "undo-a"), (false, "bulk3"), (true, "undo-b")] {
            l.push(user, name);
        }
        let order: Vec<_> = std::iter::from_fn(|| l.pop()).collect();
        assert_eq!(order, ["undo-a", "undo-b", "bulk1", "bulk2", "bulk3"]);
        assert!(l.is_empty());
    }
}
