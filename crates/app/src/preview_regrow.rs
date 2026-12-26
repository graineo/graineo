//! Previews that are smaller than the chosen size are made again in the background, one after the other
//! ([`library::preview::regrow`] decides how): first those an offline copy serves, then the camera pictures whose
//! original can be reached. The library view asks at the start, after a change of the size and whenever a drive comes or
//! goes ([`start`]). Developments without a fitting offline copy are left to [`crate::edited_thumbs`].

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use library::preview::{self, regrow, store::Look, Cache};
use library::upkeep::{self, Chore};

pub struct Candidate {
    pub image: i64,
    pub file: i64,
    pub path: PathBuf,
    pub format: String,
    pub orientation: Option<i64>,
}

/// The run that counts; an older one ends at its next photo.
static ROUND: AtomicU64 = AtomicU64::new(0);
static OPEN: AtomicUsize = AtomicUsize::new(0);
/// What the last run was started for: size, photos not reachable, all photos.
static ASKED: Mutex<Option<(u32, usize, usize)>> = Mutex::new(None);

/// Previews still to be made (activity list).
pub fn open() -> usize {
    OPEN.load(Ordering::Relaxed)
}

/// Is a run for this state of the library still to be started?
pub fn wanted(size: u32, away: usize, photos: usize) -> bool {
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    asked.replace((size, away, photos)) != Some((size, away, photos))
}

/// Looks through `list` (visible photos first) in a thread of its own; replaces a run still going.
pub fn start(cache: Arc<Cache>, list: Vec<Candidate>) {
    let round = ROUND.fetch_add(1, Ordering::SeqCst) + 1;
    sysdirs::thread::background("preview-regrow", move || run(&cache, list, round));
}

fn run(cache: &Cache, list: Vec<Candidate>, round: u64) {
    pools::set_intent(pools::Intent::Idle);
    let store = cache.store();
    let store = store.as_ref();
    let chosen = preview::small();
    let over = || upkeep::stopping() || ROUND.load(Ordering::SeqCst) != round || preview::small() != chosen;
    let free = || pools::foreground::idle() && !upkeep::quiet() && upkeep::may_run(Chore::Developed).is_ok() && !cache.paused_now();
    // the user first: nothing begins while they work
    let turn = || {
        while !over() && !free() {
            sysdirs::thread::sleep(Duration::from_millis(500));
        }
        !over()
    };
    let mut due = Vec::new();
    for (n, c) in list.into_iter().enumerate() {
        if n % 200 == 0 && !turn() {
            return;
        }
        if let Some(look) = regrow::outgrown(store, c.image, chosen) {
            due.push((c, look));
        }
    }
    let (total, mut made) = (due.len(), 0);
    if total == 0 {
        OPEN.store(0, Ordering::Relaxed);
        return;
    }
    let mut camera = Vec::new();
    for (n, (c, look)) in due.into_iter().enumerate() {
        OPEN.store(total - n + camera.len(), Ordering::Relaxed);
        if !turn() {
            return;
        }
        if regrow::from_offline(store, c.image, chosen) {
            made += 1;
            crate::sigma_refresh::push_finished(c.file);
            sysdirs::thread::sleep(Duration::from_millis(30));
        } else if look == Look::Camera {
            camera.push(c);
        }
    }
    let read = camera.len();
    for (n, c) in camera.into_iter().enumerate() {
        OPEN.store(read - n, Ordering::Relaxed);
        if !turn() {
            return;
        }
        // drive not connected: asked again when it is back
        if !c.path.is_file() {
            continue;
        }
        match regrow::from_original(store, c.image, chosen, &c.path, &c.format, c.orientation) {
            Ok(true) => {
                made += 1;
                crate::sigma_refresh::push_finished(c.file);
            }
            Ok(false) => {}
            Err(e) => engine::log(&format!("preview {} not made larger: {e}", c.path.display())),
        }
        sysdirs::thread::sleep(Duration::from_millis(150));
    }
    OPEN.store(0, Ordering::Relaxed);
    engine::log(&format!("previews made larger ({chosen} px): {made} of {total}, {read} asked for their original"));
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_run_is_asked_for_once_per_size_drives_and_photos() {
        assert!(super::wanted(1280, 4, 10));
        assert!(!super::wanted(1280, 4, 10));
        assert!(super::wanted(1280, 0, 10), "a drive came back");
        assert!(super::wanted(2048, 0, 10), "another size");
    }
}
