//! When only the orientation of a photo changes, its stored previews are kept (key without orientation) or turned in
//! place – never developed or decoded again. The developer stands in for the app's development and counts its calls.
//! Everything in own temporary folders; the photos are synthetic.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use image::RgbImage;
use library::preview::{self, legacy_keys, turn, Cache, Job};

static CALLS: AtomicUsize = AtomicUsize::new(0);

/// Not square, with a gradient: a wrong turn or a wrong shape shows.
fn image(w: u32, h: u32) -> RgbImage {
    RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, 90]))
}

fn developed_image() -> RgbImage {
    image(3000, 2000)
}

fn job(file: i64, path: &Path, format: &str, key: u64, level: u32, orientation: Option<i64>) -> Job {
    Job { file, path: path.to_path_buf(), format: format.into(), key, level, orientation, image: file, copy: false }
}

/// What the store holds of image 1 (the photo of these tests): the small preview or the offline copy.
fn stored(cache: &Cache, large: bool) -> RgbImage {
    cache.store().read(1, if large { library::preview::store::Kind::Offline } else { library::preview::store::Kind::Small }).unwrap().0
}

/// Mean absolute difference per channel (two JPEG codings of the same picture differ by about 1).
fn mean_diff(a: &RgbImage, b: &RgbImage) -> f64 {
    assert_eq!(a.dimensions(), b.dimensions());
    a.as_raw().iter().zip(b.as_raw()).map(|(x, y)| (*x as f64 - *y as f64).abs()).sum::<f64>() / a.as_raw().len() as f64
}

/// A JPEG stored in landscape with EXIF orientation 6 (taken in portrait).
fn portrait_jpeg(p: &Path) {
    image(640, 400).save_with_format(p, image::ImageFormat::Jpeg).unwrap();
    library::export_meta::write_own(p, &library::export_meta::OwnFields::default()).unwrap();
    let mut b = std::fs::read(p).unwrap();
    let at = b.windows(4).position(|w| w == [0x12, 0x01, 0x03, 0x00]).expect("orientation tag");
    b[at + 8] = 6;
    std::fs::write(p, &b).unwrap();
    assert_eq!(library::exif_header::properties(p).and_then(|e| e.orientation), Some(6));
}

fn setup() -> (PathBuf, Cache) {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir: PathBuf = std::env::temp_dir().join(format!("graineo-turn-{}-{n}", std::process::id()));
    std::fs::create_dir_all(dir.join("photos")).unwrap();
    std::env::set_var("GRAINEO_DATA_DIR", dir.join("data"));
    std::env::set_var("GRAINEO_PREVIEW_MIN_FREE_GB", "0");
    preview::set_developer(Box::new(|p: &Path, _level: u32| {
        CALLS.fetch_add(1, Ordering::SeqCst);
        if !p.is_file() {
            return Err("not reachable".into());
        }
        Ok(developed_image())
    }));
    let mut cache = Cache::open(&library::cache_folder());
    cache.min_free = 0;
    (dir, cache)
}

/// One test function: the developer and the data folder are process-wide.
#[test]
fn only_the_orientation_changes_nothing_is_developed_again() {
    let (dir, cache) = setup();
    let (small, large) = (preview::small(), preview::large());

    // (b) import: the offline copy of a RAW is made while the orientation is not known yet, then the shooting data
    // fill it in (only fills in, the file's own value) – same key, no second development, no second entry
    let raw = dir.join("photos/A.DNG");
    std::fs::write(&raw, b"raw bytes").unwrap();
    let key = preview::cache_key(&raw.to_string_lossy(), 9, 1);
    let calls = CALLS.load(Ordering::SeqCst);
    assert!(preview::ensure_offline(&cache, &job(1, &raw, "DNG", key, large, None)).unwrap());
    assert_eq!(CALLS.load(Ordering::SeqCst), calls + 1);
    assert!(cache.holds_developed(1, key, large) && cache.holds(1, key, small));
    let stored_file = std::fs::read(cache.store().path(1, library::preview::store::Kind::Offline)).unwrap();
    for orientation in [Some(6), Some(8), Some(1)] {
        assert!(!preview::ensure_offline(&cache, &job(1, &raw, "DNG", key, large, orientation)).unwrap(), "{orientation:?}");
        assert!(!preview::ensure(&cache, &job(1, &raw, "DNG", key, small, orientation)).unwrap());
    }
    assert_eq!(CALLS.load(Ordering::SeqCst), calls + 1, "not developed a second time");
    assert_eq!(std::fs::read(cache.store().path(1, library::preview::store::Kind::Offline)).unwrap(), stored_file, "the offline copy is untouched");
    assert!(cache.store().has(1, library::preview::store::Kind::Small) && cache.store().has(1, library::preview::store::Kind::Offline));

    // the same for a portrait JPEG: the preview made before the orientation is known stands upright already, and
    // the one made with it is the same picture
    let jpg = dir.join("photos/P.jpg");
    portrait_jpeg(&jpg);
    let (none, _) = preview::load_upright(&jpg, "JPG", 512, None).unwrap();
    let (six, _) = preview::load_upright(&jpg, "JPG", 512, Some(6)).unwrap();
    assert_eq!(none.dimensions(), (320, 512));
    assert_eq!(none.as_raw(), six.as_raw());
    assert_eq!(turn::orientation_turn(&jpg, "JPG", None, Some(6)), Some(0));

    // (a) a rotation from Lightroom (library orientation 1 → 6 against the file's 1): the stored previews turn
    // once, in place, exactly the old picture turned; nothing is decoded or developed
    let before_large = stored(&cache, true);
    let before_small = stored(&cache, false);
    let q = turn::orientation_turn(&raw, "DNG", Some(1), Some(6)).unwrap();
    assert_eq!(q, 1);
    assert_eq!(cache.store().turn(1, q, false), 2);
    let after_large = stored(&cache, true);
    assert!(mean_diff(&after_large, &preview::rotate(before_large.clone(), 1)) < 1.5, "the old picture turned");
    assert!(cache.holds_developed(1, key, large), "the mark of the development stays");
    assert!(mean_diff(&stored(&cache, false), &preview::rotate(before_small, 1)) < 1.5);
    // … and the same as a fresh development turned (the stand-in developer is deterministic)
    let fresh = preview::rotate(preview::downscale(developed_image(), large), 1);
    assert!(mean_diff(&after_large, &fresh) < 2.0);
    assert!(!preview::ensure_offline(&cache, &job(1, &raw, "DNG", key, large, Some(6))).unwrap());
    assert_eq!(CALLS.load(Ordering::SeqCst), calls + 1);
    // back again (⌘Z of a turn, a rotation undone in Lightroom): the original orientation
    assert_eq!(cache.store().turn(1, 3, false), 2);
    assert!(mean_diff(&stored(&cache, true), &before_large) < 2.0);
    // X3F and videos keep the camera's orientation: nothing to turn even without the file
    assert_eq!(turn::orientation_turn(Path::new("/nowhere/x.X3F"), "X3F", Some(1), Some(6)), Some(0));
    assert_eq!(turn::orientation_turn(Path::new("/nowhere/x.CR2"), "CR2", Some(1), Some(8)), Some(3));
    assert_eq!(turn::orientation_turn(Path::new("/nowhere/x.CR2"), "CR2", None, Some(8)), None, "file's own orientation needed");

    // a rotation from Lightroom taken over (import reports the file with its orientation before): the library looks
    // up path and key and turns its previews
    let db = library::db::Db::open(&dir.join("library.sqlite")).unwrap();
    let root = db.create_root(&format!("{}/photos/", dir.display()), "p", "lightroom", Some(1)).unwrap();
    let folder = db.create_folder(root, "", None).unwrap();
    db.conn.execute("INSERT INTO file(id, folder, name, format, size, mtime, orientation) VALUES(1, ?1, 'A.DNG', 'DNG', 9, 1, 8)", [folder]).unwrap();
    db.conn.execute("INSERT INTO image(id, file) VALUES(1, 1)", []).unwrap();
    let before = stored(&cache, true);
    assert_eq!(turn::follow_orientation(&db, &cache, &[(1, Some(1))]), 2);
    assert_eq!(stored(&cache, true).dimensions(), (before.height(), before.width()));
    assert!(mean_diff(&stored(&cache, true), &preview::rotate(before, 3)) < 1.5, "8 = a quarter to the left");

    // developed grid previews (graineo's own development, by file) turn along
    assert!(preview::write_developed(7, small, &image(512, 341)));
    assert_eq!(turn::turn_developed(7, 1), 1);
    assert_eq!(preview::read_developed(7, small).unwrap().dimensions(), (341, 512));

    // (d) previews stored under the keys with orientation of before 1.8.1 are taken over once (renamed), so the
    // update does not make them again
    let mut legacy = Vec::new();
    for (i, o) in [(20u64, Some(6)), (21, Some(8)), (22, Some(1)), (23, None)] {
        let k = i << 56;
        let old = legacy_keys::legacy_key(k, o);
        assert!(cache.write_marked(old, small, &image(341, 512)));
        legacy.push((k, o));
    }
    // a portrait photo also got a camera preview under the plain key before its orientation was known: the
    // development (old key) wins
    let both = 24u64 << 56;
    assert!(cache.write(both, small, &image(341, 512)));
    assert!(cache.write_marked(legacy_keys::legacy_key(both, Some(6)), small, &image(341, 512)));
    let photos = |list: &[(u64, Option<i64>)], from_lightroom: bool| list.iter().map(|&(key, orientation)| legacy_keys::Photo { key, orientation, from_lightroom, upright: Some((3000, 4500)) }).collect::<Vec<_>>();
    assert!(!legacy_keys::done(&cache));
    let mut all = photos(&legacy, false);
    all.extend(photos(&[(both, Some(6))], false));
    assert_eq!(legacy_keys::adopt(&cache, all), (3, 0));
    assert!(legacy_keys::done(&cache));
    for &(k, _) in &legacy {
        assert!(cache.has(k, small) && cache.is_developed(k, small), "{k:x}");
    }
    assert!(cache.is_developed(both, small), "the development wins over the camera preview");
    assert!(!cache.has(legacy_keys::legacy_key(20 << 56, Some(6)), small));
    // the next start does nothing
    assert_eq!(legacy_keys::adopt(&cache, photos(&legacy, false)), (0, 0));
    // taken over = found by the generator under the new key: nothing is decoded
    let gone = dir.join("photos/gone.DNG");
    assert!(!preview::ensure(&cache, &job(20, &gone, "DNG", 20 << 56, small, Some(6))).unwrap());

    std::fs::remove_dir_all(&dir).unwrap();
}
