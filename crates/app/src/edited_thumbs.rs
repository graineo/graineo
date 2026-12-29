//! Grid previews of edited photos that were never opened.
//!
//! Originals and virtual copies alike: a copy has its own image ID, so its own small preview, developed with its own
//! settings (a copy taken over from Lightroom or made by a preset is not opened either). A copy whose original is on
//! another drive also gets its own offline copy (the large preview, so that it stays viewable while the drive is
//! away), developed in the same run; the small preview then comes from that development. The offline copy of an
//! original is made by the generator (`library::preview`) and renewed after an edit (`large_preview`).
//!
//! A photo edited without opening it (Lightroom edits taken over, a preset or "Auto" for a selection from an older
//! version, edits read from sidecars) has its settings in the library, but the grid showed the camera JPEG (or the
//! plain decoded file) until the photo was opened once. This job develops the small level of such photos in the
//! background and stores it as the small preview of the store by image ID (a development, see
//! `library::preview::store`), which the grid takes before the camera JPEG.
//!
//! Visible photos come first and at once: as soon as the user does not type, scroll or open a photo for a moment
//! ([`pools::foreground::busy`]), also on battery; an export, an import, short memory and the user's pause hold them.
//! Photos off screen follow one after another while the user is idle and the planner lets the chore run
//! (`library::upkeep`), never in quiet mode (battery, low power); the activity list counts them. All of it is one thread
//! at QoS background with the idle intent (its parallel parts run in the background pool), so the fans stay quiet.
//! A photo whose settings change while it is developed is dropped (the edit renders its own preview); one that
//! fails is not tried again until the next start. Later edits renew the developed preview through the usual paths.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use sysdirs::clock::Instant;

use library::preview;
use library::upkeep::{self, Chore};
use library::store::{edited_images, settings_time, Edited};
use library::preview::store::{Kind, Look, Mark, Space, Written};

static STARTED: AtomicBool = AtomicBool::new(false);
/// Images the thread wants jobs for (asked of the library in the UI thread, see [`tick`]).
static WANTED: Mutex<Option<HashSet<i64>>> = Mutex::new(None);
/// Jobs handed over by the UI thread, visible photos first.
static JOBS: Mutex<Option<(std::sync::Arc<preview::Cache>, Vec<preview::Job>)>> = Mutex::new(None);
/// Images on screen right now (updated about once a second).
static ON_SCREEN: Mutex<Vec<i64>> = Mutex::new(Vec::new());
static LAST_SCREEN: Mutex<Option<Instant>> = Mutex::new(None);

/// "Regenerate all previews" deleted them: the thread forgets what it has checked or made and looks again at once.
static RESCAN_NOW: AtomicBool = AtomicBool::new(false);

/// Look at every edited photo again (after all previews were deleted), without waiting for the next round.
pub fn rescan() {
    RESCAN_NOW.store(true, Ordering::SeqCst);
}

/// How often the library is asked again for edited photos without a developed grid preview.
const RESCAN: Duration = Duration::from_secs(60);

/// Other photos on screen: the library is asked again after this long already.
const LOOK_AGAIN: Duration = Duration::from_secs(5);

/// After this long the library is asked again although photos are left (edits taken over meanwhile, now on screen).
const ROUND: Duration = Duration::from_secs(300);

/// Photos off screen still to develop in this round (0 while the quiet mode holds them), for the activity list.
static OPEN: AtomicUsize = AtomicUsize::new(0);

pub fn open() -> usize {
    OPEN.load(Ordering::Relaxed)
}

/// Every frame from the app: starts the thread once and answers its requests for jobs.
pub fn tick(lib: &crate::library_ui::LibraryView) {
    // edited photos come from the catalogue: without it (browser) nothing to watch
    if cfg!(test) || !library::db::CATALOG || std::env::var_os("GRAINEO_EDITED_THUMBS").is_some_and(|v| v == "0") {
        return;
    }
    {
        let mut last = LAST_SCREEN.lock().unwrap();
        if last.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            *last = Some(Instant::now());
            *ON_SCREEN.lock().unwrap() = lib.on_screen_images();
        }
    }
    if !STARTED.swap(true, Ordering::Relaxed) {
        sysdirs::thread::Builder::new()
            .name("edited-thumbs".into())
            .spawn(|| {
                pools::platform::background_priority();
                run();
            })
            .ok();
    }
    let wanted = WANTED.lock().unwrap().take();
    if let Some(files) = wanted {
        match lib.preview_jobs_of_images(&files) {
            Some(j) => *JOBS.lock().unwrap() = Some(j),
            // library not read yet: ask again next frame
            None => *WANTED.lock().unwrap() = Some(files),
        }
    }
}

/// Does the store hold a development as the small preview of this image, as large as the chosen size asks? (After a
/// change to a larger size the older ones are developed again, one by one, throttled like everything here.)
fn has_developed(image: i64) -> bool {
    let store = preview::standard_store();
    store.mark(image, Kind::Small).is_some_and(|m| m.look == Look::Developed) && store.edge(image, Kind::Small).is_some_and(|e| !preview::regrow::reduced_to_smaller_choice(e, preview::small()))
}

/// Does the store hold a development as the offline copy of this image?
fn has_developed_offline(image: i64) -> bool {
    preview::standard_store().mark(image, Kind::Offline).is_some_and(|m| m.look == Look::Developed)
}

/// Does this photo (a virtual copy) need its own offline copy: offline copies are on and its original is on another
/// drive than the startup volume?
fn wants_offline(copy: bool, path: &std::path::Path) -> bool {
    copy && preview::offline_enabled() && !library::platform::on_cache_volume(path)
}

/// What a photo still lacks: (small preview, offline copy).
fn lacks(copy: bool, path: &std::path::Path, image: i64) -> (bool, bool) {
    (!has_developed(image), wants_offline(copy, path) && !has_developed_offline(image))
}

/// The photos of a round: which one is next?
pub(crate) struct Queue<T> {
    image: fn(&T) -> i64,
    /// not looked at yet: do they lack a preview at all?
    unchecked: Vec<T>,
    /// to develop, off screen as far as known
    lacking: Vec<T>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Next<T> {
    /// on screen: look at it and develop it now
    Visible(T),
    /// look at some more photos off screen
    Check(Vec<T>),
    OffScreen(T),
    /// nothing may run now
    Wait,
    Done,
}

/// Photos looked at in one go (visible ones get their turn in between).
const CHECK: usize = 50;

impl<T> Queue<T> {
    pub(crate) fn new(image: fn(&T) -> i64, mut all: Vec<T>) -> Queue<T> {
        // taken from the end, in the library's order
        all.reverse();
        Queue { image, unchecked: all, lacking: Vec::new() }
    }

    /// `visible`, `off_screen`: may a photo on screen, off screen be worked on now?
    pub(crate) fn next(&mut self, screen: &HashSet<i64>, visible: bool, off_screen: bool) -> Next<T> {
        if visible {
            for list in [&mut self.lacking, &mut self.unchecked] {
                if let Some(i) = list.iter().rposition(|t| screen.contains(&(self.image)(t))) {
                    return Next::Visible(list.remove(i));
                }
            }
        }
        if self.unchecked.is_empty() && self.lacking.is_empty() {
            Next::Done
        } else if !off_screen {
            Next::Wait
        } else if !self.unchecked.is_empty() {
            let from = self.unchecked.len().saturating_sub(CHECK);
            let mut some = self.unchecked.split_off(from);
            some.reverse();
            Next::Check(some)
        } else {
            self.lacking.pop().map_or(Next::Done, Next::OffScreen)
        }
    }

    pub(crate) fn open(&self) -> usize {
        self.unchecked.len() + self.lacking.len()
    }

    pub(crate) fn lacks(&mut self, some: Vec<T>) {
        self.lacking.splice(0..0, some.into_iter().rev());
    }
}

/// May a photo on screen be developed now (see the module)?
pub(crate) fn may_visible() -> bool {
    !pools::foreground::busy() && upkeep::may_run_visible(Chore::Developed).is_ok()
}

pub(crate) fn may_off_screen() -> bool {
    pools::foreground::idle() && !upkeep::quiet() && upkeep::may_run(Chore::Developed).is_ok()
}

pub(crate) fn on_screen() -> HashSet<i64> {
    ON_SCREEN.lock().unwrap().iter().copied().collect()
}

/// What this run has settled (looked at again only after "regenerate all previews").
#[derive(Default)]
struct Settled {
    failed: HashSet<i64>,
    /// made in this run: a photo smaller than the chosen size would otherwise come round again
    made: HashSet<i64>,
    /// had its previews (the check reads the start of two files; later edits renew themselves)
    checked: HashSet<i64>,
}

impl Settled {
    fn has(&self, image: i64) -> bool {
        self.failed.contains(&image) || self.made.contains(&image) || self.checked.contains(&image)
    }

    /// Does the photo lack a preview that can be made now?
    fn lacking(&mut self, job: &preview::Job, item: &Edited) -> bool {
        let (small, offline) = lacks(item.copy.is_some(), &job.path, job.image);
        if !(small || offline) {
            self.checked.insert(job.image);
            return false;
        }
        crate::preview_repair::on_this_computer(&job.path)
    }
}

/// Develops one photo and stores what it lacks. `true`: written.
fn develop(cache: &preview::Cache, job: &preview::Job, item: &Edited, visible: bool, settled: &mut Settled) -> bool {
    let copy = item.copy.is_some();
    let small = preview::small();
    let (_, lacks_offline) = lacks(copy, &job.path, job.image);
    let t = Instant::now();
    // with an offline copy wanted one development in that size gives both previews
    let level = if lacks_offline { preview::large() } else { small };
    let result = pools::platform::background_run(|| crate::preview_repair::standard_of(&job.path, item.copy.as_deref(), level));
    engine::log(&format!("edited thumbnail {}: {} in {:.1} s", job.path.display(), if visible { "visible" } else { "off screen" }, t.elapsed().as_secs_f32()));
    let img = match result {
        Ok(img) => img,
        Err(e) => {
            engine::log(&format!("edited thumbnails {}: {e}", job.path.display()));
            settled.failed.insert(job.image);
            return false;
        }
    };
    // edited meanwhile, or rendered by the edit itself: drop ours
    if settings_time(item.file, item.copy.as_deref()) != Some(item.settings_time) {
        return false;
    }
    // rendered by the edit itself meanwhile: only what is still missing is written
    let (lacks_small, lacks_offline) = lacks(copy, &job.path, job.image);
    let store = cache.store();
    let src = sysdirs::vfs::metadata(&job.path).ok().map(|m| (m.len() as i64, m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)));
    let mark = Mark::developed_unknown(src);
    let mut wrote = false;
    if job.image > 0 && lacks_offline {
        // (no space: not tried again in this run, the render would be repeated every minute)
        if store.write(job.image, Kind::Offline, &preview::downscale(img.clone(), preview::large()), &mark, Space::Keep) == Written::Yes {
            wrote = true;
        } else {
            settled.failed.insert(job.image);
        }
    }
    if job.image > 0 && lacks_small && store.write(job.image, Kind::Small, &preview::downscale(img, small), &mark, Space::Force) == Written::Yes {
        wrote = true;
    }
    if wrote {
        settled.made.insert(job.image);
        crate::sigma_refresh::push_finished(job.file);
    }
    wrote
}

/// The previews' store and the jobs of these photos from the UI thread (it answers within a frame, or once the library
/// is read).
fn jobs_of(images: HashSet<i64>) -> Option<(std::sync::Arc<preview::Cache>, Vec<preview::Job>)> {
    *WANTED.lock().unwrap() = Some(images);
    let t = Instant::now();
    while t.elapsed() <= Duration::from_secs(30) {
        if let Some(j) = JOBS.lock().unwrap().take() {
            return Some(j);
        }
        sysdirs::thread::sleep(Duration::from_millis(100));
    }
    None
}

/// Works through the edited photos not settled yet; ends when none is left, after [`ROUND`] or for a [`rescan`].
fn round(settled: &mut Settled) {
    let edited: std::collections::HashMap<i64, Edited> = edited_images().into_iter().filter(|e| !settled.has(e.image)).map(|e| (e.image, e)).collect();
    if edited.is_empty() {
        return;
    }
    let Some((cache, jobs)) = jobs_of(edited.keys().copied().collect()) else { return };
    let mut queue = Queue::new(|j: &preview::Job| j.image, jobs);
    let (start, mut n) = (Instant::now(), 0);
    while start.elapsed() < ROUND && !RESCAN_NOW.load(Ordering::SeqCst) && !upkeep::stopping() {
        OPEN.store(if upkeep::quiet() { 0 } else { queue.lacking.len() }, Ordering::Relaxed);
        let (job, visible) = match queue.next(&on_screen(), may_visible(), may_off_screen()) {
            Next::Visible(job) => (job, true),
            Next::OffScreen(job) => (job, false),
            Next::Check(some) => {
                let some = some.into_iter().filter(|j| edited.get(&j.image).is_some_and(|e| settled.lacking(j, e))).collect();
                queue.lacks(some);
                continue;
            }
            Next::Wait => {
                sysdirs::thread::sleep(Duration::from_millis(500));
                continue;
            }
            Next::Done => break,
        };
        let Some(item) = edited.get(&job.image) else { continue };
        if settled.lacking(&job, item) && develop(&cache, &job, item, visible, settled) {
            n += 1;
        }
    }
    OPEN.store(0, Ordering::Relaxed);
    if n > 0 {
        engine::log(&format!("edited thumbnails: {n} developed"));
    }
}

fn run() {
    pools::set_intent(pools::Intent::Idle);
    let mut settled = Settled::default();
    while !upkeep::stopping() {
        let seen = on_screen();
        // nothing on screen yet (start) or nothing may run: the library is not asked
        if (!seen.is_empty() && may_visible()) || may_off_screen() {
            round(&mut settled);
        }
        // a round per minute, sooner when other photos are on screen, at once after "regenerate all previews"
        let mut waited = Duration::ZERO;
        while waited < RESCAN && !RESCAN_NOW.load(Ordering::SeqCst) && !(waited >= LOOK_AGAIN && on_screen() != seen) {
            sysdirs::thread::sleep(Duration::from_secs(1));
            waited += Duration::from_secs(1);
        }
        if RESCAN_NOW.swap(false, Ordering::SeqCst) {
            settled = Settled::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(n: i64) -> Queue<i64> {
        Queue::new(|i| *i, (1..=n).collect())
    }

    #[test]
    fn visible_photos_come_at_once_the_others_only_when_idle() {
        let mut q = queue(5);
        let screen: HashSet<i64> = [3, 4].into();
        assert_eq!(q.next(&screen, false, false), Next::Wait, "the user works");
        // not idle yet: only what is on screen
        assert_eq!([q.next(&screen, true, false), q.next(&screen, true, false), q.next(&screen, true, false)], [Next::Visible(3), Next::Visible(4), Next::Wait]);
        // idle at the mains: one after another, no pause in between
        assert_eq!(q.next(&screen, true, true), Next::Check(vec![1, 2, 5]));
        q.lacks(vec![1, 2, 5]);
        assert_eq!([q.next(&screen, true, true), q.next(&screen, true, true)], [Next::OffScreen(1), Next::OffScreen(2)]);
        // scrolled meanwhile
        assert_eq!(q.next(&[5].into(), true, true), Next::Visible(5));
        assert_eq!(q.next(&screen, true, true), Next::Done);
    }

    #[test]
    fn checks_go_in_pieces_in_the_order_of_the_library() {
        let mut q = queue(CHECK as i64 + 1);
        let none = HashSet::new();
        let Next::Check(a) = q.next(&none, true, true) else { panic!() };
        assert_eq!((a.first(), a.len()), (Some(&1), CHECK));
        q.lacks(a);
        assert_eq!(q.next(&none, true, true), Next::Check(vec![CHECK as i64 + 1]));
        q.lacks(vec![CHECK as i64 + 1]);
        assert_eq!(q.next(&none, true, true), Next::OffScreen(1));
        assert_eq!(q.lacking.first(), Some(&(CHECK as i64 + 1)), "the last one at last");
    }
}
