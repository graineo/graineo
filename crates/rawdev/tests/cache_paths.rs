//! Locks the places of every cache kind (what the app has created at these paths since 1.x; a changed path would
//! orphan the caches of all users). Runs the real functions with the switches `GRAINEO_DATA_DIR`,
//! `GRAINEO_PREVIEW_DIR` and `GRAINEO_CACHE_DIR` in all combinations; expectations are written out here, not
//! derived from the code under test. The standard place of an installed app is covered by the table test in
//! `sysdirs::cache_root`.

use std::path::PathBuf;
use std::sync::Mutex;

static ENV: Mutex<()> = Mutex::new(());

const PREVIEWS: &str = if cfg!(target_os = "macos") { "graineo Previews.graineopreviews" } else { "previews" };

fn set(k: &str, v: Option<&PathBuf>) {
    // SAFETY: serialised by ENV, no other thread of this test binary reads the environment concurrently
    unsafe {
        match v {
            Some(v) => std::env::set_var(k, v),
            None => std::env::remove_var(k),
        }
    }
}

struct Seen {
    previews: PathBuf,
    developed_grid: PathBuf,
    store: PathBuf,
    last_view: PathBuf,
    legacy: Option<PathBuf>,
    bases: Option<PathBuf>,
    merges: PathBuf,
    faces: PathBuf,
    apple: PathBuf,
}

fn seen() -> Seen {
    Seen {
        previews: library::cache_folder(),
        developed_grid: library::preview::developed_folder(),
        store: library::preview::store_folder(),
        last_view: library::preview::last_view_folder(),
        legacy: library::legacy_cache_folder(),
        bases: develop::diskcache::dir(),
        merges: rawdev::merged::cache_dir(),
        faces: library::face_index::thumb_folder(),
        apple: library::apple_originals::cache(),
    }
}

#[test]
fn cache_places_are_unchanged() {
    let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = std::env::temp_dir();
    let test_dir = tmp.join(format!("graineo-test-{}", std::process::id()));
    let data = tmp.join("graineo-cache-paths-data");
    let prev = tmp.join("graineo-cache-paths-prev").join("pv");
    let cdir = tmp.join("graineo-cache-paths-spp");
    for k in ["GRAINEO_DATA_DIR", "GRAINEO_PREVIEW_DIR", "GRAINEO_CACHE_DIR"] {
        set(k, None);
    }

    // 1. cargo test program without switches: everything in its own temp folder (the Sigma bases and merges too since
    //    step 2: they used to land in the real cache of the user)
    let s = seen();
    assert_eq!(s.previews, test_dir.join(PREVIEWS));
    assert_eq!(s.store, test_dir.join(PREVIEWS).join("images"));
    assert_eq!(s.developed_grid, test_dir.join(PREVIEWS).join("developed-grid"));
    assert_eq!(s.last_view, test_dir.join(PREVIEWS).join("developed"));
    assert_eq!(s.legacy, Some(test_dir.join("previews")).filter(|p| *p != s.previews));
    assert_eq!(s.bases, Some(test_dir.join("cache").join("spp")));
    assert_eq!(s.merges, test_dir.join("cache").join("merge"));
    assert_eq!(s.faces, test_dir.join("faces"));
    assert_eq!(s.apple, test_dir.join("apple-photos-originals"));

    // 2. own data folder: previews, faces and copies directly in it, Sigma bases and merges in `<DATA>/cache`
    set("GRAINEO_DATA_DIR", Some(&data));
    let s = seen();
    assert_eq!(s.previews, data.join(PREVIEWS));
    assert_eq!(s.store, data.join(PREVIEWS).join("images"));
    assert_eq!(s.developed_grid, data.join(PREVIEWS).join("developed-grid"));
    assert_eq!(s.last_view, data.join(PREVIEWS).join("developed"));
    assert_eq!(s.legacy, Some(data.join("previews")).filter(|p| *p != s.previews));
    assert_eq!(s.bases, Some(data.join("cache").join("spp")));
    assert_eq!(s.merges, data.join("cache").join("merge"));
    assert_eq!(s.faces, data.join("faces"));
    assert_eq!(s.apple, data.join("apple-photos-originals"));

    // 3. preview switch: the package moves, faces and copies follow it (siblings), the rest stays
    set("GRAINEO_PREVIEW_DIR", Some(&prev));
    let s = seen();
    assert_eq!(s.previews, prev);
    assert_eq!(s.store, prev.join("images"));
    assert_eq!(s.developed_grid, prev.join("developed-grid"));
    assert_eq!(s.last_view, prev.join("developed"));
    assert_eq!(s.legacy, None);
    assert_eq!(s.bases, Some(data.join("cache").join("spp")));
    assert_eq!(s.merges, data.join("cache").join("merge"));
    assert_eq!(s.faces, prev.with_file_name("faces"));
    assert_eq!(s.apple, prev.parent().unwrap().join("apple-photos-originals"));

    // 4. cache switch: only the Sigma bases move
    set("GRAINEO_CACHE_DIR", Some(&cdir));
    let s = seen();
    assert_eq!(s.bases, Some(cdir.clone()));
    assert_eq!(s.merges, data.join("cache").join("merge"));
    assert_eq!(s.previews, prev);
    set("GRAINEO_PREVIEW_DIR", None);
    let s = seen();
    assert_eq!(s.previews, data.join(PREVIEWS));
    assert_eq!(s.bases, Some(cdir));

    for k in ["GRAINEO_DATA_DIR", "GRAINEO_PREVIEW_DIR", "GRAINEO_CACHE_DIR"] {
        set(k, None);
    }
}
