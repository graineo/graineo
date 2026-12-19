//! The move of the earlier preview stores into the store by image ID: idempotent, stoppable, nothing removed before
//! the new file is checked. Own temporary folders, synthetic pictures.

use std::cell::Cell;
use std::path::PathBuf;

use image::RgbImage;
use library::preview::migrate::{run, Row};
use library::preview::store::{Kind, Look};
use library::preview::{self, Cache};

fn pic(w: u32, h: u32, v: u8) -> RgbImage {
    RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, v]))
}

fn jpeg(img: &RgbImage) -> Vec<u8> {
    let mut b = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut b), image::ImageFormat::Jpeg).unwrap();
    b
}

fn setup(name: &str) -> (PathBuf, Cache) {
    let dir = std::env::temp_dir().join(format!("graineo-migrate-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("GRAINEO_DATA_DIR", &dir);
    std::env::set_var("GRAINEO_PREVIEW_MIN_FREE_GB", "0");
    let cache = Cache::open(&library::cache_folder());
    (dir, cache)
}

fn row(image: i64, file: i64, key: u64, offline: bool) -> Row {
    Row { image, file, original: true, key, src: Some((10, 20)), offline, merged: false }
}

/// One test function for the data folder (process-wide).
#[test]
fn old_stores_move_into_the_store_by_image_id() {
    let (dir, cache) = setup("main");
    let _ = &cache;
    let small = preview::small();
    // photo 1: development in the developed grid + camera preview in the key folders
    assert!(preview::write_developed(11, small, &pic(640, 400, 10)));
    assert!(cache.write(0x1111, small, &pic(512, 320, 200)));
    // photo 2: camera preview only
    assert!(cache.write(0x2222, small, &pic(512, 320, 50)));
    // photo 3: offline photo with a marked large copy
    assert!(cache.write_marked(0x3333, 2560, &pic(1000, 700, 90)));
    // photo 4: broken file
    let bad = cache.path(0x4444, small);
    std::fs::create_dir_all(bad.parent().unwrap()).unwrap();
    std::fs::write(&bad, b"not a jpeg").unwrap();
    // an orphan of the developed grid
    assert!(preview::write_developed(99, small, &pic(64, 40, 1)));
    // photo 5: a virtual copy with its last view only
    let views = preview::last_view_folder();
    std::fs::create_dir_all(&views).unwrap();
    std::fs::write(views.join("55.jpg"), jpeg(&pic(300, 200, 33))).unwrap();

    // a new start reads the inventory from the folders (also the file written behind the cache's back)
    let mut cache = Cache::open(&library::cache_folder());
    cache.min_free = 0;
    let store = cache.store().clone();
    let mut rows = vec![row(1, 11, 0x1111, false), row(2, 22, 0x2222, false), row(3, 33, 0x3333, true), row(4, 44, 0x4444, false)];
    let mut copy = row(5, 11, 0x1111, false);
    copy.original = false;
    rows.push(copy);
    // 55.jpg belongs to image 55; make the copy row that image
    rows.last_mut().unwrap().image = 55;
    // stop after two photos: the rest is done by the second run
    let n = Cell::new(0);
    let first = run(&cache, &rows, &|| {
        n.set(n.get() + 1);
        n.get() <= 2
    });
    assert!(first.aborted);
    let second = run(&cache, &rows, &|| true);
    assert!(!second.aborted);
    let third = run(&cache, &rows, &|| true);
    assert_eq!((third.adopted, third.superseded, third.broken, third.orphans, third.kept), (0, 0, 0, 0, 0), "second run does nothing");

    // 1: the development wins over the camera picture, old files gone
    assert_eq!(store.mark(1, Kind::Small).unwrap().look, Look::Developed);
    assert!(store.read(1, Kind::Small).is_some());
    assert!(!preview::has_developed(11, small) && !cache.has(0x1111, small));
    // 2: camera preview adopted
    assert_eq!(store.mark(2, Kind::Small).unwrap().look, Look::Camera);
    assert!(!cache.has(0x2222, small));
    // 3: the marked large copy is the offline copy
    assert_eq!(store.mark(3, Kind::Offline).unwrap().look, Look::Developed);
    assert!(!cache.has(0x3333, 2560));
    // 4: the broken file is gone, nothing in the store
    assert!(!bad.exists() && !store.has(4, Kind::Small));
    // 55: the copy has its own picture; the orphan is gone
    assert!(store.has(55, Kind::Small) && !views.join("55.jpg").exists());
    assert!(!preview::has_developed(99, small));
    assert_eq!(first.broken + second.broken, 1);
    assert_eq!(first.orphans + second.orphans, 1);
    let _ = std::fs::remove_dir_all(dir);
    nothing_is_removed_when_the_old_file_cannot_be_taken();
}

fn nothing_is_removed_when_the_old_file_cannot_be_taken() {
    let dir = std::env::temp_dir().join(format!("graineo-migrate-keep-{}", std::process::id()));
    let mut cache = Cache::open(&dir.join("cache"));
    cache.min_free = 0;
    let small = preview::small();
    assert!(cache.write(0x7777, small, &pic(512, 320, 5)));
    // the store folder cannot be written: a file stands in its place
    let sub = cache.store().path(7, Kind::Small).parent().unwrap().to_path_buf();
    std::fs::create_dir_all(sub.parent().unwrap()).unwrap();
    std::fs::write(&sub, b"in the way").unwrap();
    let rep = run(&cache, &[row(7, 70, 0x7777, false)], &|| true);
    assert_eq!(rep.kept, 1);
    assert!(cache.has(0x7777, small), "the old file stays");
    std::fs::remove_file(&sub).unwrap();
    let rep = run(&cache, &[row(7, 70, 0x7777, false)], &|| true);
    assert_eq!(rep.adopted, 1);
    assert!(!cache.has(0x7777, small) && cache.store().has(7, Kind::Small));
    let _ = std::fs::remove_dir_all(dir);
}

/// Measurement with a large library (`cargo test --release -p library --test preview_migrate -- --ignored --nocapture`,
/// size with `GRAINEO_MIGRATE_N`, default 50 000): synthetic photos, 4 of 5 with a camera preview in the key folders,
/// every second one with a development in the developed grid. Tiny pictures: the number of files counts, not their size.
#[test]
#[ignore]
fn large_library_time_and_memory() {
    let n: i64 = std::env::var("GRAINEO_MIGRATE_N").ok().and_then(|v| v.parse().ok()).unwrap_or(50_000);
    let dir = std::env::temp_dir().join(format!("graineo-migrate-large-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::env::set_var("GRAINEO_DATA_DIR", &dir);
    std::env::set_var("GRAINEO_PREVIEW_MIN_FREE_GB", "0");
    let small = preview::small();
    let bytes = jpeg(&pic(96, 64, 40));
    let t = std::time::Instant::now();
    let mut rows = Vec::new();
    let cache0 = Cache::open(&library::cache_folder());
    for i in 1..=n {
        let key = 0x9000_0000_0000_0000u64 + i as u64;
        if i % 5 != 0 {
            let p = cache0.path(key, small);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, &bytes).unwrap();
        }
        if i % 2 == 0 {
            let p = preview::developed_folder().join(format!("{i}-{small}.jpg"));
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, &bytes).unwrap();
        }
        rows.push(row(i, i, key, false));
    }
    eprintln!("made {n} photos in {:.1} s", t.elapsed().as_secs_f64());
    drop(cache0);
    let mut cache = Cache::open(&library::cache_folder());
    cache.min_free = 0;
    let t = std::time::Instant::now();
    let rep = run(&cache, &rows, &|| true);
    eprintln!("migration: {rep:?} in {:.1} s", t.elapsed().as_secs_f64());
    let t = std::time::Instant::now();
    let rep = run(&cache, &rows, &|| true);
    eprintln!("second run (nothing left): {rep:?} in {:.1} s", t.elapsed().as_secs_f64());
    let _ = std::fs::remove_dir_all(dir);
}
