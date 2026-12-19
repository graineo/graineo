//! The life of the stored previews: a change of the sizes (1280 → 512 → 1280), the pause of the background work, an
//! original that is not reachable, a library that starts again (its IDs never name another photo's files), and a
//! preview renewed by a new development. Own temporary folders, synthetic pictures; the tests share the process-wide
//! data folder and run one at a time.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use image::RgbImage;
use library::preview::store::{Kind, Look, Mark, Space, Store, Written};
use library::preview::{self, Cache, Generator, Job};

static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn setup(name: &str) -> (PathBuf, std::sync::MutexGuard<'static, ()>) {
    let guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("graineo-lifecycle-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("GRAINEO_DATA_DIR", &dir);
    std::env::set_var("GRAINEO_PREVIEW_MIN_FREE_GB", "0");
    (dir, guard)
}

fn pic(w: u32, h: u32, v: u8) -> RgbImage {
    RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, v]))
}

fn wait_for(what: &str, ok: &dyn Fn() -> bool) {
    let t = Instant::now();
    while !ok() {
        assert!(t.elapsed() < Duration::from_secs(180), "timed out: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A photo of the library: a JPEG file and its job (the small level).
fn photo(dir: &Path, n: i64) -> Job {
    let path = dir.join(format!("p{n}.jpg"));
    pic(3000, 2000, n as u8).save(&path).unwrap();
    Job { file: n, path, format: "JPG".into(), key: preview::cache_key(&format!("p{n}"), 1, 1), level: preview::small(), orientation: None, image: n, copy: false }
}

#[test]
fn a_change_of_the_sizes_and_back() {
    let (dir, _guard) = setup("sizes");
    preview::set_levels(1280, 2560);
    let cache = Arc::new(Cache::open(&library::cache_folder()));
    let store = cache.store().clone();
    let g = Generator::new(cache.clone(), 1, Box::new(|_| {}));
    let make = |small: u32| {
        let mut j = photo(&dir, 1);
        j.level = small;
        let mut k = photo(&dir, 2);
        k.level = small;
        g.background(vec![j, k]);
        g.background_on(true);
    };
    make(1280);
    wait_for("both made at 1280", &|| store.has(1, Kind::Small) && store.has(2, Kind::Small));
    assert_eq!(store.edge(1, Kind::Small), Some(1280));
    // photo 2 shows a development (an edit): a change of the size does not take it away
    let dev = pic(1280, 853, 9);
    assert_eq!(store.write(2, Kind::Small, &dev, &Mark::developed(5, None, 0), Space::Force), Written::Yes);

    // 1280 → 512: the camera previews go (the library has told which originals are not reachable: none)
    preview::set_levels(512, 2560);
    assert!(preview::take_levels_changed());
    store.set_protection(HashSet::new(), [(1, dir.join("p1.jpg")), (2, dir.join("p2.jpg"))].into_iter().collect());
    assert_eq!(store.clear_cameras(), 1);
    assert!(!store.has(1, Kind::Small) && store.has(2, Kind::Small), "the development stays until it is made again");
    make(512);
    wait_for("made again at 512", &|| store.has(1, Kind::Small));
    assert_eq!(store.edge(1, Kind::Small), Some(512));
    assert_eq!(store.mark(2, Kind::Small).map(|m| m.look), Some(Look::Developed));

    // 512 → 1280: the same the other way round
    preview::set_levels(1280, 2560);
    assert!(preview::take_levels_changed());
    assert_eq!(store.clear_cameras(), 1);
    make(1280);
    wait_for("made again at 1280", &|| store.has(1, Kind::Small));
    assert_eq!(store.edge(1, Kind::Small), Some(1280));
    assert_eq!(store.mark(2, Kind::Small).map(|m| m.look), Some(Look::Developed));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_pause_stops_and_resumes_cleanly() {
    let (dir, _guard) = setup("pause");
    preview::set_levels(512, 2560);
    let cache = Arc::new(Cache::open(&library::cache_folder()));
    let store = cache.store().clone();
    let g = Generator::new(cache.clone(), 1, Box::new(|_| {}));
    let jobs: Vec<Job> = (1..=6).map(|n| photo(&dir, n)).collect();
    let made = || (1..=6).filter(|&n| store.has(n, Kind::Small)).count();

    // paused before the work starts: nothing is made
    library::upkeep::set_paused(true);
    g.background_on(true);
    g.background(jobs.clone());
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(made(), 0, "paused: the background lane stays closed");
    // resumed: everything comes, each photo once
    library::upkeep::set_paused(false);
    wait_for("all made after resuming", &|| made() == 6);

    // paused in the middle: no new piece starts, the one running ends cleanly; resumed: the rest follows
    for n in 1..=6 {
        store.remove(n, Kind::Small);
    }
    g.background(jobs.clone());
    wait_for("one made", &|| made() >= 1);
    library::upkeep::set_paused(true);
    std::thread::sleep(Duration::from_millis(1500));
    let held = made();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(made(), held, "no piece starts while paused");
    for n in 1..=6 {
        // nothing half written
        let p = store.path(n, Kind::Small);
        assert!(!p.with_extension("tmp").exists());
    }
    library::upkeep::set_paused(false);
    g.background_on(true);
    wait_for("the rest after resuming", &|| made() == 6);
    for n in 1..=6 {
        assert!(store.read(n, Kind::Small).is_some(), "every file decodes");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_unreachable_drive_loses_nothing() {
    let (dir, _guard) = setup("unreachable");
    let mut store = Store::open(&dir.join("store"));
    store.min_free = 0;
    let tiny = pic(32, 20, 1);
    let gone = dir.join("drive-not-mounted").join("a.dng");
    // photo 1 and its virtual copy 2 lie on the drive that is away (status 0: the sync has not run yet), 3 is here
    let here = dir.join("here.dng");
    std::fs::write(&here, b"x").unwrap();
    for id in [1, 2, 3] {
        store.write(id, Kind::Small, &tiny, &Mark::camera(None), Space::Keep);
        store.write(id, Kind::Offline, &tiny, &Mark::developed(1, None, 0), Space::Keep);
    }
    // before the library has told anything: nothing goes
    assert_eq!(store.clear_cameras(), 0);
    assert_eq!(store.trim(0, Some(0), &|| true).files, 0);
    store.set_protection(HashSet::new(), [(1, gone.clone()), (2, gone.clone()), (3, here.clone())].into_iter().collect());
    // a change of the sizes, a tidy to nothing, the offline limit, the library's list: the away ones all stay
    store.clear_cameras();
    store.trim(0, Some(0), &|| true);
    store.retain_ids(&[1, 2, 3].into_iter().collect());
    for id in [1, 2] {
        assert!(store.has(id, Kind::Small) && store.has(id, Kind::Offline), "photo {id}: kept while its drive is away");
        assert!(!store.remove_if_reachable(id, Kind::Offline));
    }
    // the same for the sums of the overview: the away offline copies are counted as such
    assert!(store.offline_unreachable_bytes() > 0);
    assert_eq!(store.inventory().iter().filter(|e| e.1 == Kind::Offline && e.0 != 3).count(), 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_library_that_starts_again_never_reuses_an_id_the_store_knows() {
    let (dir, _guard) = setup("rebuild");
    let store = Store::open(&preview::store_folder());
    let tiny = pic(32, 20, 1);
    for id in [4, 17, 250] {
        store.write(id, Kind::Small, &tiny, &Mark::camera(None), Space::Force);
    }
    store.write(library::preview::store::stand_in_id(99), Kind::Small, &tiny, &Mark::camera(None), Space::Force);
    // the highest image ID of the files (a stand-in does not count): the new library starts above it
    assert_eq!(library::preview::store::highest_image_id(&preview::store_folder()), 250);
    // photos of the old numbering that are not in the new library go with the list (the stand-in stays)
    let new_library: HashSet<i64> = [251, 252].into_iter().collect();
    assert_eq!(store.retain_ids(&new_library), 3);
    assert!(store.has(library::preview::store::stand_in_id(99), Kind::Small));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_new_development_replaces_the_preview_and_never_leaves_none() {
    let (dir, _guard) = setup("renew");
    let mut store = Store::open(&dir.join("store"));
    store.min_free = 0;
    // the first development (Foveon, e.g. with the grain model of an older version) and its renewal
    let old = Mark::developed(1, Some((10, 20)), 1);
    let new = Mark::developed(1, Some((10, 20)), 2);
    assert_eq!(old.need(&preview::store::Want { fp: Some(1), src: Some((10, 20)), rev: 2 }), preview::store::Need::Develop, "the old one shows until the new is made");
    assert_eq!(store.write(7, Kind::Small, &pic(512, 340, 10), &old, Space::Force), Written::Yes);
    assert_eq!(store.write(7, Kind::Offline, &pic(2560, 1700, 10), &old, Space::Keep), Written::Yes);
    let before = store.read(7, Kind::Small).unwrap().0;
    // the renewal replaces both (atomic: a reader sees the old or the new, never nothing)
    assert_eq!(store.write(7, Kind::Small, &pic(512, 340, 200), &new, Space::Force), Written::Yes);
    assert_eq!(store.write(7, Kind::Offline, &pic(2560, 1700, 200), &new, Space::Keep), Written::Yes);
    let (after, mark) = store.read(7, Kind::Small).unwrap();
    assert_ne!(before.get_pixel(5, 5), after.get_pixel(5, 5));
    assert_eq!(mark.rev, 2);
    assert_eq!(store.mark(7, Kind::Offline).unwrap().rev, 2);
    assert!(!store.path(7, Kind::Small).with_extension("tmp").exists());
    // a renewal that cannot be written (space) leaves the old one in place
    let mut tight = Store::open(&dir.join("tight"));
    tight.min_free = u64::MAX;
    assert_eq!(tight.write(7, Kind::Offline, &pic(64, 40, 1), &old, Space::Keep), Written::NoSpace);
    assert!(!tight.has(7, Kind::Offline));
    let _ = std::fs::remove_dir_all(dir);
}
