//! While a backup is viewed ("Sicherung ansehen") the open database lists other photos than the shared preview store
//! belongs to: nothing may tidy the store by it (found in the review of 1.11: the tidying after the migration removed
//! the previews and offline copies of every photo newer than the backup). One test function: the view is a
//! process-wide switch read once.

use std::collections::HashSet;

use image::RgbImage;
use library::preview::store::{Kind, Mark, Space, Store};
use library::preview::{self, Cache};

#[test]
fn nothing_is_tidied_while_a_backup_is_viewed() {
    let dir = std::env::temp_dir().join(format!("graineo-view-guard-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("backup-view")).unwrap();
    std::fs::write(dir.join("backup-view/library.sqlite"), b"").unwrap();
    std::env::set_var("GRAINEO_DATA_DIR", &dir);
    std::env::set_var("GRAINEO_BACKUP_VIEW", dir.join("library-2026-01-01.sqlite"));
    assert!(library::backup_view::active().is_some());
    assert!(!preview::store_cleanup_allowed());

    let tiny = RgbImage::from_fn(32, 20, |x, y| image::Rgb([x as u8, y as u8, 7]));
    let mut store = Store::open(&dir.join("store"));
    store.min_free = 0;
    store.set_protection(HashSet::new(), Default::default());
    // photos 1-55: the viewed backup only knows 1-40
    for id in 1..=55 {
        store.write(id, Kind::Small, &tiny, &Mark::camera(None), Space::Keep);
        store.write(id, Kind::Offline, &tiny, &Mark::camera(None), Space::Keep);
    }
    let all = |s: &Store| (1..=55).filter(|&id| s.has(id, Kind::Small)).count() + (1..=55).filter(|&id| s.has(id, Kind::Offline)).count();
    let before = all(&store);
    assert_eq!(before, 110);

    let known: HashSet<i64> = (1..=40).collect();
    assert_eq!(store.retain_ids_older(&known, std::time::Duration::ZERO), 0);
    assert_eq!(store.retain_ids(&known), 0);
    assert_eq!(store.clear_cameras(), 0);
    assert_eq!(store.trim(0, Some(0), &|| true), Default::default());
    assert!(!store.remove_if_reachable(50, Kind::Offline));

    let cache = Cache::open(&dir.join("cache"));
    assert_eq!(cache.clear_unprotected(), 0);
    assert_eq!(cache.tidy_levels(512, 2560, &|| true), (0, 0));
    assert_eq!(cache.trim_offline(1, &|| true), (0, 0));
    assert_eq!(library::storage_usage::clear_folder(&dir.join("store")), 0);
    preview::set_merge_result(51);
    preview::clear_merge_result(51);
    assert!(preview::has_merge_result(51), "the HDR marker stays");
    assert_eq!(all(&store), before, "every file is still there");
}
