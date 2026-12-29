//! Photos whose file was overwritten outside graineo: new previews in the background, and the photo on screen read
//! again. The sync leaves a durable note per file ([`library::preview::renew`]); one quiet thread works through them,
//! whatever the window shows. Visible photos come first, the others one after another while the user is idle; exports,
//! imports, the pause and quiet mode hold it like the edited photos ([`crate::edited_thumbs`], whose rules it shares).
//! A photo that cannot be read keeps its note: tried again when the file changes or at the next start.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use eframe::egui;
use library::db::Db;
use library::preview::{self, renew};
use library::upkeep::{self, Chore};

use crate::edited_thumbs::{may_off_screen, may_visible, on_screen, Next, Queue};

static STARTED: AtomicBool = AtomicBool::new(false);
static OPEN: AtomicUsize = AtomicUsize::new(0);
/// Files found changed that the window has not heard of yet.
static CHANGED: Mutex<Vec<i64>> = Mutex::new(Vec::new());

/// Notes that wait for something else (a drive, their shooting data) are looked at again after this long.
const LOOK_AGAIN: Duration = Duration::from_secs(60);
/// A file is read once nothing was written to it for this long.
const SETTLED: Duration = Duration::from_secs(5);
/// Between two photos off screen: the drive (often a network drive) stays free for others.
const PAUSE: Duration = Duration::from_millis(150);

/// Photos still to do (activity list); 0 while quiet mode holds them.
pub fn open() -> usize {
    OPEN.load(Ordering::Relaxed)
}

/// What this run knows of the notes, by file: the note as read.
#[derive(Default)]
struct Known {
    /// told to the window
    told: HashMap<i64, String>,
    /// could not be read or written in this state
    failed: HashMap<i64, String>,
    /// done; the note goes with the next turn that may write to the library
    done: Vec<renew::Stale>,
}

impl Known {
    fn is_open(&self, s: &renew::Stale) -> bool {
        self.failed.get(&s.file) != Some(&s.note) && !self.done.contains(s)
    }

    fn settle(&mut self, db: &Db) {
        if self.done.is_empty() {
            return;
        }
        if let Ok(_piece) = upkeep::piece(Chore::Developed) {
            match renew::settle(db, &self.done) {
                Ok(()) => self.done.clear(),
                Err(e) => engine::log(&format!("previews of changed files: {e}")),
            }
        }
    }
}

fn run() {
    pools::set_intent(pools::Intent::Idle);
    let (mut known, mut rest, mut waited) = (Known::default(), true, Duration::ZERO);
    while !upkeep::stopping() {
        if renew::take_new() || (rest && waited >= LOOK_AGAIN) {
            waited = Duration::ZERO;
            rest = match Db::standard() {
                Ok(db) => round(&db, &mut known).unwrap_or_else(|e| {
                    engine::log(&format!("previews of changed files: {e}"));
                    true
                }),
                Err(_) => true,
            };
            OPEN.store(0, Ordering::Relaxed);
            continue;
        }
        sysdirs::thread::sleep(Duration::from_secs(1));
        waited += Duration::from_secs(1);
    }
}

/// Works through the notes until none is left to do or the sync left more. Returns: notes remain.
fn round(db: &Db, known: &mut Known) -> library::db::Result<bool> {
    let (list, more) = renew::stale(db)?;
    if list.is_empty() {
        return Ok(more);
    }
    let news: Vec<i64> = list.iter().filter(|s| known.told.insert(s.file, s.note.clone()).as_ref() != Some(&s.note)).map(|s| s.file).collect();
    CHANGED.lock().unwrap_or_else(|e| e.into_inner()).extend(news);
    // by image, the original stands for its virtual copies
    let of: HashMap<i64, i64> = list.iter().flat_map(|s| s.images.iter().map(|i| (i.0, s.file))).collect();
    let mut queue = Queue::new(|s: &renew::Stale| s.file, Vec::new());
    queue.lacks(list.into_iter().filter(|s| known.is_open(s)).collect());
    let (mut n, mut again) = (0, false);
    while !upkeep::stopping() && !renew::has_new() {
        OPEN.store(if upkeep::quiet() { 0 } else { queue.open() }, Ordering::Relaxed);
        // the place of the previews is not there: nothing can be said about them
        let ready = sysdirs::cache_root::usable();
        let screen: HashSet<i64> = on_screen().iter().filter_map(|i| of.get(i).copied()).collect();
        let (s, visible) = match queue.next(&screen, ready && may_visible(), ready && may_off_screen()) {
            Next::Visible(s) => (s, true),
            Next::OffScreen(s) => (s, false),
            Next::Check(some) => {
                queue.lacks(some);
                continue;
            }
            Next::Wait => {
                known.settle(db);
                sysdirs::thread::sleep(Duration::from_millis(500));
                continue;
            }
            Next::Done => break,
        };
        match one(&s) {
            Ok(renew::Renewed::Done(images)) => {
                if !images.is_empty() {
                    n += 1;
                    crate::sigma_refresh::push_finished(s.file);
                }
                known.done.push(s);
            }
            Ok(renew::Renewed::Again) => again = true,
            Err(e) => {
                engine::log(&format!("preview of the changed file {}: {e}", s.path.display()));
                known.failed.insert(s.file, s.note.clone());
            }
        }
        if known.done.len() >= 20 {
            known.settle(db);
        }
        if !visible {
            sysdirs::thread::sleep(PAUSE);
        }
    }
    known.settle(db);
    if n > 0 {
        engine::log(&format!("previews of changed files: {n} photo(s) renewed"));
    }
    Ok(more || again || !known.done.is_empty())
}

fn just_written(path: &std::path::Path) -> bool {
    sysdirs::vfs::metadata(path).ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|t| t < SETTLED)
}

fn one(s: &renew::Stale) -> Result<renew::Renewed, String> {
    // nothing is fetched for it (iCloud), and a drive that just went away is no failure of the file
    if !crate::preview_repair::on_this_computer(&s.path) {
        return Ok(renew::Renewed::Again);
    }
    // written a moment ago: it may still be written
    while just_written(&s.path) && !upkeep::stopping() {
        sysdirs::thread::sleep(Duration::from_millis(500));
    }
    let store = preview::standard_store();
    let settings = |copy: Option<&str>| library::store::settings_time(s.file, copy);
    let develop = |path: &std::path::Path, copy: Option<&str>, level: u32| crate::preview_repair::standard_of(path, copy, level);
    let r = pools::platform::background_run(|| renew::renew(&store, s, &renew::Developer { develop: &develop, settings: &settings }))?;
    if !sysdirs::cache_root::usable() {
        return Ok(renew::Renewed::Again);
    }
    if matches!(&r, renew::Renewed::Done(made) if !made.is_empty()) {
        // the view developed last showed the file before; the small preview, new now, takes its place
        preview::renew::drop_older_stores(s);
        for (image, _) in &s.images {
            crate::browse::forget_developed(*image);
        }
    }
    Ok(r)
}

impl crate::App {
    /// Every frame: starts the thread once the library is read, and lets go of what is held of changed files.
    pub(crate) fn preview_renew_step(&mut self, ctx: &egui::Context) {
        if cfg!(test) || !library::db::CATALOG {
            return;
        }
        if !STARTED.load(Ordering::Relaxed) {
            if self.lib.is_read() {
                STARTED.store(true, Ordering::Relaxed);
                sysdirs::thread::background("preview-renew", run);
            }
            return;
        }
        let mut changed = CHANGED.lock().unwrap_or_else(|e| e.into_inner());
        // not in the middle of a drag or a crop
        if changed.is_empty() || self.crop_mode.is_some() || self.loading.is_some() || ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        let files: HashSet<i64> = changed.drain(..).collect();
        drop(changed);
        self.files_changed(&files);
    }

    /// These files are others now: what was opened, developed or kept of them shows the old ones. The photo on screen
    /// is opened again, its picture stays until then.
    fn files_changed(&mut self, files: &HashSet<i64>) {
        let hit: Vec<usize> = (0..self.entries.len()).filter(|&i| files.contains(&self.entries[i].file)).collect();
        for &i in &hit {
            self.entries[i].thumb = None;
        }
        let (drop, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.cache).into_iter().partition(|(i, _)| hit.contains(i));
        self.cache = keep;
        for (_, l) in drop {
            self.worker.send(engine::jobs::Job::release_and_forget(l, &self.shown_doc));
        }
        if let Some(index) = self.current.as_ref().map(|c| c.index).filter(|i| hit.contains(i)) {
            engine::log(&format!("photo {index}: file changed, opened again"));
            self.open_again(index);
        }
        for i in hit {
            self.recent_views.forget(&self.entries[i].path);
        }
        self.developed_tex = None;
        // their shooting data were read again before the note was taken up
        self.lib.reload();
    }
}
