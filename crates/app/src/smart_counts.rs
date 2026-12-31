//! The numbers beside the smart collections, and the only place that keeps them.
//!
//! Nobody has to report a change: a thread of its own watches the change number SQLite keeps for the library
//! (`library::smart_counts::change_number`). It moves with every commit of every connection – writes of the user, ⌘Z, import,
//! background work, another process – and with the rules themselves, which are read from the database too. The thread
//! then counts anew from the database; the interface takes the finished numbers over and shows the old ones until then.
//! Submodule of `library_ui`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use eframe::egui;
use library::aesthetic::choice::Choice;
use library::db::{Db, Shown};
use library::smart_counts::{change_number, count, Counts};
use sysdirs::clock::Instant;

use super::LibraryView;

/// How often the change number is read (a few microseconds each time).
const LOOK: Duration = Duration::from_millis(250);
/// A series of changes is counted once, when the number has been still for one look, or at the latest after this time.
const LATEST: Duration = Duration::from_secs(2);
/// After a count the thread rests this many times as long as the count took. With [`LATEST`] a steady stream of commits
/// (a long import) costs about a tenth of one core for 30 000 photos and never more than a third, however large.
const REST: u32 = 2;
/// Pause after the library could not be read.
const FAILED: Duration = Duration::from_secs(10);
/// Rules that hold an age ("edited:<7d") are counted anew this often without any change.
const AGES: Duration = Duration::from_secs(60);

/// What the numbers depend on besides the database.
#[derive(Clone, Debug, PartialEq)]
struct Wish {
    path: PathBuf,
    shown: Shown,
    /// scorer chosen for the column "Ästhetik" (`None`: the one in use)
    aesthetic: Option<Choice>,
    /// RAW+JPEG together: a pair counts once
    together: bool,
}

#[derive(Default)]
struct State {
    wish: Option<Wish>,
    /// finished numbers, not taken over yet
    done: Option<Counts>,
    /// the view is gone: the thread ends
    closed: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What to count, after `time` or as soon as it is something else than `served`; `None`: the view is gone.
    fn wait(&self, served: Option<&Wish>, time: Duration) -> Option<Wish> {
        let mut s = self.lock();
        while !s.closed {
            if s.wish.is_some() && s.wish.as_ref() != served {
                break;
            }
            let (guard, over) = self.wake.wait_timeout(s, time).unwrap_or_else(|e| e.into_inner());
            s = guard;
            if over.timed_out() && s.wish.is_some() {
                break;
            }
        }
        if s.closed { None } else { s.wish.clone() }
    }
}

#[derive(Default)]
pub(super) struct SmartCounts {
    /// the numbers shown
    counts: Counts,
    /// what the thread was told last
    told: Option<Wish>,
    shared: Option<Arc<Shared>>,
}

impl SmartCounts {
    /// Every frame the list is drawn: take finished numbers over, tell the thread what to count. Never waits.
    fn frame(&mut self, ctx: &egui::Context, path: &Path, shown: Shown, aesthetic: Option<Choice>, together: bool) {
        if !crate::ui_threads::available() {
            return;
        }
        let shared = self.shared.get_or_insert_with(|| start(ctx.clone()));
        // (the lock is only ever held for a moment; if just now, the next frame does it)
        let Ok(mut s) = shared.state.try_lock() else {
            ctx.request_repaint();
            return;
        };
        if let Some(counts) = s.done.take() {
            self.counts = counts;
        }
        if self.told.as_ref().is_none_or(|t| t.path != path || t.shown != shown || t.aesthetic != aesthetic || t.together != together) {
            let wish = Wish { path: path.to_path_buf(), shown, aesthetic, together };
            s.wish = Some(wish.clone());
            self.told = Some(wish);
            shared.wake.notify_one();
        }
    }
}

impl Drop for SmartCounts {
    fn drop(&mut self) {
        if let Some(shared) = &self.shared {
            shared.lock().closed = true;
            shared.wake.notify_one();
        }
    }
}

fn start(ctx: egui::Context) -> Arc<Shared> {
    let shared = Arc::new(Shared::default());
    let of_thread = shared.clone();
    if let Err(e) = sysdirs::thread::Builder::new().name("smart-counts".into()).spawn(move || watch(&of_thread, &ctx)) {
        engine::log(&format!("smart collections: no thread to count: {e}"));
    }
    shared
}

/// The thread: look, wait until the changes pause, count, rest.
fn watch(shared: &Shared, ctx: &egui::Context) {
    pools::platform::set_priority(pools::platform::Priority::Utility);
    let mut watcher = Watcher::default();
    let mut served: Option<Wish> = None;
    let mut pause = LOOK;
    let mut shown = None;
    while let Some(wish) = shared.wait(served.as_ref(), pause) {
        pause = LOOK;
        let t = Instant::now();
        match watcher.look(&wish) {
            Ok(Some(counts)) => {
                pause = LOOK.max(t.elapsed() * REST);
                if shown.as_ref() != Some(&counts) {
                    shown = Some(counts.clone());
                    shared.lock().done = Some(counts);
                    ctx.request_repaint();
                }
            }
            Ok(None) => {}
            Err(e) => {
                // the old numbers stay; tried again with a new connection
                engine::log(&format!("smart collections: not counted: {e}"));
                watcher = Watcher::default();
                pause = FAILED;
            }
        }
        served = Some(wish);
    }
}

/// The state of the last count.
struct Counted {
    wish: Wish,
    /// change number read before the count (a change during it is seen at the next look)
    number: i64,
    ages: bool,
    at: Instant,
}

#[derive(Default)]
struct Watcher {
    /// the connection the change number is read from; it only reads
    db: Option<(PathBuf, Db)>,
    counted: Option<Counted>,
    /// changes going on: the number seen last, and since when it differs from the counted one
    moving: Option<(i64, Instant)>,
}

impl Watcher {
    /// New numbers, if something changed and it is time to count.
    fn look(&mut self, wish: &Wish) -> Result<Option<Counts>, String> {
        if self.db.as_ref().is_none_or(|(p, _)| *p != wish.path) {
            *self = Watcher { db: Some((wish.path.clone(), Db::read_only(&wish.path).map_err(|e| e.to_string())?)), ..Default::default() };
        }
        let Some((_, db)) = &self.db else { return Ok(None) };
        let number = change_number(db)?;
        if let Some(c) = self.counted.as_ref().filter(|c| c.wish == *wish) {
            if c.number != number {
                let (seen, since) = self.moving.unwrap_or((c.number, Instant::now()));
                if seen != number && since.elapsed() < LATEST {
                    self.moving = Some((number, since));
                    return Ok(None);
                }
            } else if !(c.ages && c.at.elapsed() >= AGES) {
                return Ok(None);
            }
        }
        self.moving = None;
        let (counts, ages) = count(db, wish.shown, wish.aesthetic, wish.together)?;
        self.counted = Some(Counted { wish: wish.clone(), number, ages, at: Instant::now() });
        Ok(Some(counts))
    }
}

impl LibraryView {
    /// Before the list SAMMLUNGEN is drawn: bring its smart numbers up to date.
    pub(super) fn smart_counts_frame(&mut self, ctx: &egui::Context) {
        if let Some(db) = &self.db {
            self.smart_counts.frame(ctx, &db.path, crate::apple_photos_ui::shown(), self.best.choice, self.stack);
        }
    }

    /// Hit count of a smart collection as counted last (`None`: not yet, or its rule is not translatable).
    pub(super) fn smart_count(&self, id: i64) -> Option<usize> {
        self.smart_counts.counts.get(&id).copied().flatten()
    }
}

#[cfg(test)]
#[path = "smart_counts_test.rs"]
mod tests;
