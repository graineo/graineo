//! Previews of photos without an image ID (a folder viewed without the library) live in the store by image ID under a
//! stand-in ID made from the file version key: one store, one rule for sizes, space and tidying. The older key folders
//! are taken over by the migration; the merge result marker (HDR) is a file of its own. Own temporary folders,
//! synthetic pictures; one test function for the process-wide data folder.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use image::RgbImage;
use library::preview::migrate::{run, Row};
use library::preview::store::{is_stand_in, stand_in_id, store_id, Kind, Look, Mark, Space};
use library::preview::{self, Cache, Generator, Job};

fn pic(w: u32, h: u32, v: u8) -> RgbImage {
    RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, v]))
}

/// The tests share the process-wide data folder: one at a time.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn setup(name: &str) -> (PathBuf, std::sync::MutexGuard<'static, ()>) {
    let guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("graineo-standin-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("GRAINEO_DATA_DIR", &dir);
    std::env::set_var("GRAINEO_PREVIEW_MIN_FREE_GB", "0");
    (dir, guard)
}

fn wait_for(what: &str, ok: &dyn Fn() -> bool) {
    let t = Instant::now();
    while !ok() {
        assert!(t.elapsed() < Duration::from_secs(120), "timed out: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn row(image: i64, file: i64, key: u64) -> Row {
    Row { image, file, original: true, key, src: Some((10, 20)), offline: false, merged: false }
}

#[test]
fn photos_outside_the_library_use_the_store() {
    let (dir, _guard) = setup("main");
    let cache = Arc::new(Cache::open(&library::cache_folder()));
    let store = cache.store().clone();
    let small = preview::small();

    // the stand-in ID: above every library ID, the same for the same key, the image ID where there is one
    assert!(is_stand_in(stand_in_id(0xABCD)) && !is_stand_in(7));
    assert_eq!(stand_in_id(0xABCD), stand_in_id(0xABCD));
    assert_ne!(stand_in_id(1), stand_in_id(2));
    assert_eq!((store_id(7, 99), store_id(-3, 99), store_id(0, 99)), (7, stand_in_id(99), stand_in_id(99)));

    // 1. a job of a viewed photo (image < 0) goes into the store, not into the old key folders
    let file = dir.join("viewed.jpg");
    pic(1600, 1000, 90).save(&file).unwrap();
    let key = preview::cache_key(&file.to_string_lossy(), 1, 1);
    let job = Job { file: -4, path: file.clone(), format: "JPG".into(), key, level: small, orientation: None, image: -4, copy: false };
    assert!(!cache.holds(-4, key, small));
    let g = Generator::new(cache.clone(), 1, Box::new(|_| {}));
    g.soon(vec![job.clone()]);
    wait_for("stand-in preview written", &|| cache.holds(-4, key, small));
    assert!(store.has(stand_in_id(key), Kind::Small), "in the store under the stand-in ID");
    assert!(!cache.has(key, small), "nothing in the old key folders");
    // the same photo under another transient ID (the folder opened again) finds it
    assert!(cache.holds(-77, key, small) && cache.holds(0, key, small));
    // a library photo with the same key has its own ID: not the stand-in
    assert!(!cache.holds(5, key ^ 1, small));

    // 2. a change of the sizes: camera previews of stand-ins go like all others (made again when viewed)
    store.set_protection(HashSet::new(), Default::default());
    assert_eq!(store.clear_cameras(), 1);
    assert!(!cache.holds(-4, key, small));

    // 3. the library's list of photos never removes a stand-in; a library photo not in the list goes
    let tiny = pic(32, 20, 1);
    store.write(stand_in_id(key), Kind::Small, &tiny, &Mark::camera(None), Space::Keep);
    store.write(500, Kind::Small, &tiny, &Mark::camera(None), Space::Keep);
    assert_eq!(store.retain_ids(&HashSet::new()), 1);
    assert!(store.has(stand_in_id(key), Kind::Small) && !store.has(500, Kind::Small));

    // 4. tidying: stand-ins first, then camera previews, developments, offline copies
    let mut st2 = library::preview::store::Store::open(&dir.join("trim"));
    st2.min_free = 0;
    st2.set_protection(HashSet::new(), Default::default());
    // (the 2000 most recent files are never tidied: the ones that may go are written first)
    for id in 2201..=2300 {
        st2.write(id, Kind::Small, &tiny, &Mark::camera(None), Space::Keep);
        st2.write(stand_in_id(id as u64), Kind::Small, &tiny, &Mark::camera(None), Space::Keep);
    }
    for id in 1..=2200 {
        st2.write(id, Kind::Small, &tiny, &Mark::developed_unknown(None), Space::Keep);
    }
    let total = st2.usage().small_bytes;
    let one = total / st2.usage().files as u64;
    // room for 50 files fewer than there are: only stand-ins go
    st2.trim(total - 50 * one, None, &|| true);
    assert!((2201..=2300).all(|id| st2.has(id, Kind::Small)), "camera previews stay while stand-ins can go");
    let gone = (2201..=2300).filter(|&id| !st2.has(stand_in_id(id as u64), Kind::Small)).count();
    assert!(gone >= 40 && gone <= 100, "{gone} stand-ins gone");
    assert!((1..=2200).all(|id| st2.has(id, Kind::Small)));

    // 5. the migration takes the old key folders over: files no library photo owns become stand-ins, with their age
    let old_key = 0x5151u64 << 40;
    let developed_key = 0x5252u64 << 40;
    let owned_key = 0x5353u64 << 40;
    assert!(cache.write(old_key, small, &pic(512, 320, 60)));
    assert!(cache.write_marked(developed_key, small, &pic(512, 320, 70)));
    assert!(cache.write(owned_key, small, &pic(512, 320, 80)));
    let bad = cache.path(0x5454u64 << 40, small);
    std::fs::create_dir_all(bad.parent().unwrap()).unwrap();
    std::fs::write(&bad, b"not a jpeg").unwrap();
    let past = std::time::SystemTime::now() - Duration::from_secs(40 * 86_400);
    std::fs::OpenOptions::new().write(true).open(cache.path(old_key, small)).unwrap().set_modified(past).unwrap();
    let mut cache2 = Cache::open(&library::cache_folder());
    cache2.min_free = 0;
    let rows = vec![row(9, 90, owned_key)];
    let first = run(&cache2, &rows, &|| true);
    assert!(!first.aborted && first.kept == 0, "{first:?}");
    let st = cache2.store();
    assert_eq!(st.mark(stand_in_id(old_key), Kind::Small).unwrap().look, Look::Camera);
    assert_eq!(st.mark(stand_in_id(developed_key), Kind::Small).unwrap().look, Look::Developed);
    assert!(st.has(9, Kind::Small), "the library photo is taken over as before");
    assert!(!cache2.has(old_key, small) && !cache2.has(developed_key, small) && !cache2.has(owned_key, small) && !bad.exists());
    let again = Cache::open(&library::cache_folder());
    let age = again.store().path(stand_in_id(old_key), Kind::Small).metadata().unwrap().modified().unwrap();
    assert!(age < std::time::SystemTime::now() - Duration::from_secs(30 * 86_400), "the age is kept (least recently used goes first)");
    let second = run(&cache2, &rows, &|| true);
    assert_eq!((second.adopted, second.superseded, second.broken, second.orphans, second.kept), (0, 0, 0, 0, 0), "second run does nothing");

    // an interrupted run goes on at the next start
    let k2 = 0x5656u64 << 40;
    assert!(cache2.write(k2, small, &pic(512, 320, 61)));
    let stop = std::cell::Cell::new(0);
    let stopped = run(&cache2, &rows, &|| { stop.set(stop.get() + 1); stop.get() <= 1 });
    assert!(stopped.aborted || cache2.store().has(stand_in_id(k2), Kind::Small));
    run(&cache2, &rows, &|| true);
    assert!(cache2.store().has(stand_in_id(k2), Kind::Small) && !cache2.has(k2, small));

    let _ = std::fs::remove_dir_all(dir);
}

/// The marker that a merged photo has a result: its own file, kept apart from the caches, cleared with the photo;
/// the migration makes it from the older developed preview before that file goes.
#[test]
fn merge_result_marker_and_its_migration() {
    let (dir, _guard) = setup("merge");
    let small = preview::small();
    assert!(!preview::has_merge_result(42));
    preview::set_merge_result(42);
    assert!(preview::has_merge_result(42));
    assert!(preview::merge_result_folder().join("42").is_file());
    assert!(!preview::merge_result_folder().starts_with(library::cache_folder()), "not in the caches");
    preview::remove_all_developed(42);
    assert!(!preview::has_merge_result(42) && !preview::merge_result_folder().join("42").exists());

    // an older merged photo: the developed preview alone says "a result exists"
    assert!(preview::write_developed(77, small, &pic(640, 400, 10)));
    assert!(preview::has_merge_result(77));
    let mut cache = Cache::open(&library::cache_folder());
    cache.min_free = 0;
    let mut merged = row(8, 77, 0x7777);
    merged.merged = true;
    let rep = run(&cache, &[merged], &|| true);
    assert!(!rep.aborted && rep.kept == 0, "{rep:?}");
    assert!(preview::merge_result_folder().join("77").is_file(), "the marker is made first");
    assert!(!preview::has_developed(77, small), "the old file is gone");
    assert_eq!(cache.store().mark(8, Kind::Small).unwrap().look, Look::Developed, "its picture is the small preview");
    assert!(preview::has_merge_result(77));
    // idempotent
    let again = run(&cache, &[row(8, 77, 0x7777)], &|| true);
    assert_eq!((again.adopted, again.kept), (0, 0));
    let _ = std::fs::remove_dir_all(dir);
}

/// Old files are not tidied before the migration has taken them over (an offline photo's only view could be there).
#[test]
fn old_files_are_not_tidied_before_the_migration() {
    let (dir, _guard) = setup("order");
    let mut cache = Cache::open(&library::cache_folder());
    cache.min_free = 0;
    let small = preview::small();
    assert!(cache.write(0x6161u64 << 40, 256, &pic(256, 160, 5)));
    assert!(cache.write(0x6162u64 << 40, 4000, &pic(1000, 600, 6)));
    cache.set_protection(HashSet::new(), HashSet::new());
    assert_eq!(cache.tidy_levels(small, preview::large(), &|| true), (0, 0), "before the migration: nothing");
    assert_eq!(cache.clear_unprotected(), 0);
    assert!(cache.has(0x6161u64 << 40, 256) && cache.has(0x6162u64 << 40, 4000));
    // after it: as before
    library::preview::migrate::finish(&cache, &library::preview::migrate::Report::default());
    assert!(library::preview::migrate::done(&cache));
    let (_, removed) = cache.tidy_levels(small, preview::large(), &|| true);
    assert!(removed >= 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// The marker cannot be written: the old developed preview stays (nothing stands for the result otherwise) and the
/// run is not complete; with the marker written the next run takes it over.
#[test]
fn old_file_stays_when_the_marker_cannot_be_written() {
    let (dir, _guard) = setup("marker-fails");
    let small = preview::small();
    assert!(preview::write_developed(61, small, &pic(640, 400, 10)));
    // a file stands where the marker folder belongs
    std::fs::write(preview::merge_result_folder(), b"in the way").unwrap();
    assert!(!preview::set_merge_result(61));
    let mut cache = Cache::open(&library::cache_folder());
    cache.min_free = 0;
    let mut merged = row(6, 61, 0x6161);
    merged.merged = true;
    let rep = run(&cache, &[merged.clone()], &|| true);
    assert_eq!(rep.kept, 1, "{rep:?}");
    assert!(preview::has_developed(61, small), "the old file stays");
    assert!(preview::has_merge_result(61), "the old file still says there is a result");
    assert!(!library::preview::migrate::done(&cache) || rep.kept > 0);
    std::fs::remove_file(preview::merge_result_folder()).unwrap();
    let rep = run(&cache, &[merged], &|| true);
    assert_eq!(rep.kept, 0, "{rep:?}");
    assert!(preview::merge_result_folder().join("61").is_file() && !preview::has_developed(61, small));
    let _ = std::fs::remove_dir_all(dir);
}

/// The store knows the highest image ID without a walk over its folders, and never lowers it.
#[test]
fn highest_image_id_is_kept_in_memory() {
    let (dir, _guard) = setup("highest");
    let mut store = library::preview::store::Store::open(&dir.join("hs"));
    store.min_free = 0;
    assert_eq!(store.highest_image(), 0);
    store.write(40, Kind::Small, &pic(8, 8, 1), &Mark::camera(None), Space::Force);
    store.write(stand_in_id(5), Kind::Small, &pic(8, 8, 1), &Mark::camera(None), Space::Force);
    assert_eq!(store.highest_image(), 40, "stand-ins do not count");
    store.remove(40, Kind::Small);
    assert_eq!(store.highest_image(), 40, "never lowered");
    assert_eq!(library::preview::store::Store::open(&dir.join("hs")).highest_image(), 0, "a store reads it again when opened");
    store.write(41, Kind::Small, &pic(8, 8, 1), &Mark::camera(None), Space::Force);
    assert_eq!(library::preview::store::Store::open(&dir.join("hs")).highest_image(), 41);
    let _ = std::fs::remove_dir_all(dir);
}

/// A store made empty reads its inventory in a helper thread (the interface does not wait for a slow drive); until it is
/// read it never answers a too low highest ID, a stored preview is found by its file (never counted as missing and made
/// again), and what was written meanwhile stays.
#[test]
fn an_empty_store_is_loaded_later_and_never_answers_too_low() {
    let (dir, _guard) = setup("lazy-store");
    let mut first = library::preview::store::Store::open(&dir.join("ls"));
    first.min_free = 0;
    first.write(70, Kind::Small, &pic(8, 8, 1), &Mark::camera(None), Space::Force);
    first.write(71, Kind::Small, &pic(8, 8, 1), &Mark::camera(None), Space::Force);
    let mut lazy = library::preview::store::Store::empty(&dir.join("ls"));
    lazy.min_free = 0;
    assert!(!lazy.is_loaded(), "the inventory is not read yet");
    assert!(lazy.has(70, Kind::Small) && !lazy.has(99, Kind::Small), "until then the file itself is looked for");
    assert_eq!(lazy.highest_image(), 71, "the folder is looked at, not answered too low");
    // a write while the inventory is not read stays after loading
    lazy.write(72, Kind::Small, &pic(8, 8, 1), &Mark::camera(None), Space::Force);
    lazy.load();
    assert!(lazy.is_loaded() && lazy.wait_loaded(std::time::Duration::from_millis(10)));
    assert!(lazy.has(70, Kind::Small) && lazy.has(71, Kind::Small) && lazy.has(72, Kind::Small));
    assert_eq!(lazy.highest_image(), 72);
    let _ = std::fs::remove_dir_all(dir);
}
