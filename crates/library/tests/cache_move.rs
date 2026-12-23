//! Moving the cache: the whole way (copy, final pass, switch, clearing the old place), cancelling, resuming from the
//! journal, and the standard place coming back. Own data folder in the temp directory, small files.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use library::cache_location as place;
use library::cache_move::{self, Phase, Plan};
use sysdirs::cache_root::{self, CacheArea};

static ONE: Mutex<()> = Mutex::new(());

fn data() -> PathBuf {
    let d = std::env::temp_dir().join(format!("graineo-cmove-it-{}", std::process::id()));
    // SAFETY: set once before the first use, all tests of this file take the lock
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        std::env::set_var("GRAINEO_DATA_DIR", &d);
        std::env::set_var("GRAINEO_CACHE_MOVE_TEST", "step=15");
        std::env::set_var("GRAINEO_PREVIEW_MIN_FREE_GB", "0");
    });
    d
}

fn file(p: &Path, n: usize) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, vec![3u8; n]).unwrap();
}

fn fill(places: Option<&Path>) -> u64 {
    let mut sum = 0;
    for (i, a) in [CacheArea::Previews, CacheArea::Faces, CacheArea::Bases].into_iter().enumerate() {
        let d = cache_root::dir_in(a, places).unwrap();
        for k in 0..6 {
            file(&d.join(format!("sub{i}/f{k}.jpg")), 200 + k * 10);
            sum += 200 + k as u64 * 10;
        }
    }
    sum
}

fn wait_idle() {
    let t = Instant::now();
    while cache_move::active() && t.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!cache_move::active(), "move did not end: {:?}", cache_move::status());
}

fn plan(parent: Option<PathBuf>) -> Plan {
    Plan { to_parent: parent, library_id: "lib-it".into(), library_roots: Vec::new() }
}

#[test]
fn a_move_goes_the_whole_way_and_back() {
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = data();
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("library.sqlite"), "keep").unwrap();
    std::fs::write(d.join("settings.json"), "{}").unwrap();
    cache_root::init(None);
    let bytes = fill(None);
    assert_eq!(cache_move::size_at(None), bytes);
    let target = d.join("elsewhere");
    std::fs::create_dir_all(&target).unwrap();
    cache_move::start(plan(Some(target.clone()))).unwrap();
    assert!(cache_move::read_journal().is_some());
    assert!(cache_move::start(plan(Some(target.clone()))).is_err(), "one move at a time");
    wait_idle();
    // switched: the new place holds everything, with its identity; the old place's cache folders are gone
    let folder = place::folder_in(&target);
    assert_eq!(cache_root::root(), folder);
    assert!(place::read_marker(&folder).is_some());
    assert_eq!(cache_move::size_at(Some(&folder)), bytes);
    assert!(!cache_root::dir_in(CacheArea::Previews, None).unwrap().exists());
    // library, settings: never touched; journal gone; the setting names the new place
    assert_eq!(std::fs::read_to_string(d.join("library.sqlite")).unwrap(), "keep");
    assert!(cache_move::read_journal().is_none());
    assert_eq!(place::chosen_parent(), Some(target.clone()));
    // back to the standard place, with a move
    cache_move::start(plan(None)).unwrap();
    wait_idle();
    assert!(!cache_root::is_custom());
    assert_eq!(cache_move::size_at(None), bytes);
    assert!(!folder.exists(), "the old place with an identity file is deleted as a whole");
    assert_eq!(place::chosen_parent(), None);
    assert!(d.join("library.sqlite").exists() && d.join("settings.json").exists());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn cancelling_keeps_the_old_place_and_removes_the_half_copy() {
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = data();
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    cache_root::init(None);
    let bytes = fill(None);
    let target = d.join("elsewhere2");
    std::fs::create_dir_all(&target).unwrap();
    cache_move::start(plan(Some(target.clone()))).unwrap();
    let t = Instant::now();
    while cache_move::status().is_none_or(|s| s.done == 0) && t.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(20));
    }
    cache_move::cancel();
    wait_idle();
    assert!(!cache_root::is_custom());
    assert_eq!(cache_move::size_at(None), bytes, "the old place is untouched");
    assert!(!place::folder_in(&target).exists(), "the half copy is gone");
    assert!(cache_move::read_journal().is_none());
    assert!(cache_root::usable());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn an_interrupted_move_waits_and_goes_on_from_its_journal() {
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = data();
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    cache_root::init(None);
    let bytes = fill(None);
    let target = d.join("elsewhere3");
    std::fs::create_dir_all(&target).unwrap();
    // what a crash in the middle of the copy leaves: the target with its identity, a part of the files, the journal
    let folder = place::adopt(&target, "lib-it", false).unwrap();
    let src = cache_root::dir_in(CacheArea::Previews, None).unwrap().join("sub0/f0.jpg");
    let dst = cache_root::dir_in(CacheArea::Previews, Some(&folder)).unwrap().join("sub0/f0.jpg");
    file(&dst, 200);
    assert!(src.exists());
    let j = cache_move::Journal { from: None, to: Some(folder.clone()), to_parent: Some(target.clone()), library_id: "lib-it".into(), phase: Phase::Copy, bytes_total: bytes, bytes_done: 200, fresh: true };
    std::fs::write(d.join("cache-move.json"), serde_json::to_string(&j).unwrap()).unwrap();
    cache_move::resume_at_start();
    let s = cache_move::status().expect("waits");
    assert!(s.paused && s.waiting == Some(cache_move::Wait::Interrupted));
    assert!(!cache_root::is_custom(), "until the switch the old place is the valid one");
    cache_move::resume();
    wait_idle();
    assert_eq!(cache_root::root(), folder);
    assert_eq!(cache_move::size_at(Some(&folder)), bytes);
    assert!(cache_move::read_journal().is_none());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_move_after_the_switch_finishes_the_clearing_by_itself() {
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = data();
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    cache_root::init(None);
    fill(None);
    let target = d.join("elsewhere4");
    std::fs::create_dir_all(&target).unwrap();
    let folder = place::adopt(&target, "lib-it", false).unwrap();
    // the copy was complete (the old place is only deleted after a counter-check)
    fill(Some(&folder));
    // the state after a crash between the switch and the clearing: settings and place are the new ones
    library::settings::set_checked(place::SETTING, serde_json::Value::String(target.to_string_lossy().to_string())).unwrap();
    cache_root::switch(Some(folder.clone()));
    let j = cache_move::Journal { from: None, to: Some(folder.clone()), to_parent: Some(target.clone()), library_id: "lib-it".into(), phase: Phase::Switch, bytes_total: 0, bytes_done: 0, fresh: true };
    std::fs::write(d.join("cache-move.json"), serde_json::to_string(&j).unwrap()).unwrap();
    cache_move::resume_at_start();
    wait_idle();
    assert!(!cache_root::dir_in(CacheArea::Previews, None).unwrap().exists(), "the old place is cleared");
    assert!(cache_move::read_journal().is_none());
    assert_eq!(cache_root::root(), folder);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_resumed_move_can_be_cancelled_too() {
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = data();
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    cache_root::init(None);
    let bytes = fill(None);
    let target = d.join("elsewhere5");
    std::fs::create_dir_all(&target).unwrap();
    let folder = place::adopt(&target, "lib-it", false).unwrap();
    let j = cache_move::Journal { from: None, to: Some(folder.clone()), to_parent: Some(target.clone()), library_id: "lib-it".into(), phase: Phase::Copy, bytes_total: bytes, bytes_done: 0, fresh: true };
    std::fs::write(d.join("cache-move.json"), serde_json::to_string(&j).unwrap()).unwrap();
    cache_move::resume_at_start();
    cache_move::resume();
    std::thread::sleep(Duration::from_millis(100));
    cache_move::cancel();
    wait_idle();
    assert!(!folder.exists() && cache_move::read_journal().is_none());
    assert_eq!(cache_move::size_at(None), bytes);
    let _ = std::fs::remove_dir_all(&d);
}

/// Makes `parent/graineo Cache` the place in use (switched without a move), the way the settings do it.
fn use_place(parent: &Path, lib: &str) -> PathBuf {
    let folder = place::adopt(parent, lib, false).unwrap();
    library::settings::set_checked(place::SETTING, serde_json::Value::String(parent.to_string_lossy().to_string())).unwrap();
    cache_root::switch(Some(folder.clone()));
    folder
}

fn fresh_data() -> PathBuf {
    let d = data();
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    cache_root::init(None);
    d
}

#[test]
fn a_target_in_the_place_in_use_is_refused_and_nothing_is_deleted() {
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = fresh_data();
    let parent = d.join("elsewhere6");
    std::fs::create_dir_all(&parent).unwrap();
    let folder = use_place(&parent, "lib-it");
    let bytes = fill(Some(&folder));
    // the cache folder itself picked as the parent: `<folder>/graineo Cache` would lie in the place in use
    assert!(cache_move::start(plan(Some(folder.clone()))).is_err());
    // the same place again, and a parent that contains it
    assert!(cache_move::start(plan(Some(parent.clone()))).is_err());
    assert!(cache_move::start(plan(Some(d.clone()))).is_err());
    // a folder of a kind (its own `spp`) and a folder inside it
    let spp = cache_root::dir_in(CacheArea::Bases, Some(&folder)).unwrap();
    assert!(cache_move::start(plan(Some(spp.clone()))).is_err());
    assert!(cache_move::start(plan(Some(spp.join("inner")))).is_err());
    assert!(place::switch_without_move(&folder, "lib-it", false).is_err());
    assert!(!cache_move::active() && cache_move::read_journal().is_none());
    // the same place under another path (a link): refused as well, deleting it as "previous place" does nothing
    #[cfg(unix)]
    {
        let link = d.join("link-to-place");
        std::os::unix::fs::symlink(&parent, &link).unwrap();
        assert!(cache_move::start(plan(Some(link.clone()))).is_err());
        assert!(place::switch_without_move(&link, "lib-it", false).is_err());
        library::settings::set(place::SETTING_PREVIOUS, serde_json::Value::String(link.join(place::FOLDER).to_string_lossy().to_string()));
        assert!(place::previous_place().is_none(), "the place in use is never offered for deleting");
        assert!(place::remove_place(&link.join(place::FOLDER)).is_err());
    }
    assert!(place::remove_place(&folder).is_err(), "refused right before deleting");
    assert_eq!(cache_move::size_at(Some(&folder)), bytes);
    assert!(place::read_marker(&folder).is_some());
    cache_root::switch(None);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_target_in_a_kind_folder_of_the_standard_place_is_refused() {
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = fresh_data();
    fill(None);
    // the copy would run into itself
    let inside = cache_root::dir_in(CacheArea::Bases, None).unwrap().join("sub0");
    assert!(cache_move::start(plan(Some(inside))).is_err());
    assert!(cache_move::read_journal().is_none());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_place_in_a_library_folder_is_refused() {
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = fresh_data();
    let root = d.join("Fotos");
    std::fs::create_dir_all(root.join("2026")).unwrap();
    let roots = vec![root.clone()];
    let fs: &dyn Fn(&Path) -> Option<String> = &|_| None;
    assert_eq!(place::check_target_with(&root.join("2026"), "lib", &roots, fs).unwrap_err(), place::TargetError::InLibrary);
    assert_eq!(place::check_target_with(&root, "lib", &roots, fs).unwrap_err(), place::TargetError::InLibrary);
    // beside the library folder it is fine
    std::fs::create_dir_all(d.join("Beside")).unwrap();
    assert!(place::check_target_with(&d.join("Beside"), "lib", &roots, fs).is_ok());
    // and a move names it as well
    let mut p = plan(Some(root.join("2026")));
    p.library_roots = roots;
    assert!(cache_move::start(p).is_err());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_move_never_starts_from_another_librarys_place_or_a_missing_one() {
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = fresh_data();
    let parent = d.join("elsewhere7");
    std::fs::create_dir_all(&parent).unwrap();
    let folder = place::adopt(&parent, "lib-other", false).unwrap();
    file(&folder.join("images/1.jpg"), 50);
    library::settings::set_checked(place::SETTING, serde_json::Value::String(parent.to_string_lossy().to_string())).unwrap();
    cache_root::switch(Some(folder.clone()));
    cache_root::set_state(cache_root::CacheState::Missing);
    // not carried to the standard place of this library, and never deleted
    assert!(cache_move::start(plan(None)).is_err());
    cache_root::set_state(cache_root::CacheState::Ready);
    assert!(cache_move::start(plan(None)).is_err(), "the identity says another library");
    assert!(folder.join("images/1.jpg").exists() && place::read_marker(&folder).is_some());
    assert!(cache_move::read_journal().is_none() && !cache_move::active());
    // the way out is switching without a move; the other library's folder stays and is not offered for deleting
    place::set_library_id("lib-it");
    place::switch_to_standard().unwrap();
    assert!(place::previous_place().is_none());
    assert!(place::remove_place(&folder).is_err());
    assert!(folder.join("images/1.jpg").exists());
    let _ = std::fs::remove_dir_all(&d);
}

#[cfg(unix)]
#[test]
fn an_unreadable_source_stops_the_move_instead_of_counting_as_empty() {
    use std::os::unix::fs::PermissionsExt;
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = fresh_data();
    let bytes = fill(None);
    let hidden = cache_root::dir_in(CacheArea::Faces, None).unwrap().join("sub1");
    std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o000)).unwrap();
    let target = d.join("elsewhere8");
    std::fs::create_dir_all(&target).unwrap();
    cache_move::start(plan(Some(target.clone()))).unwrap();
    let t = Instant::now();
    while cache_move::status().is_none_or(|s| s.error.is_none()) && t.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let s = cache_move::status().expect("waits with its message");
    assert!(s.error.is_some(), "the unreadable folder is an error");
    assert!(!cache_root::is_custom(), "not switched");
    std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(cache_move::size_at(None), bytes, "the old place is untouched");
    cache_move::cancel();
    wait_idle();
    assert!(!place::folder_in(&target).exists());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn clearing_after_the_switch_keeps_an_old_place_the_new_one_does_not_hold() {
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = fresh_data();
    let bytes = fill(None);
    let target = d.join("elsewhere9");
    std::fs::create_dir_all(&target).unwrap();
    let folder = place::adopt(&target, "lib-it", false).unwrap();
    library::settings::set_checked(place::SETTING, serde_json::Value::String(target.to_string_lossy().to_string())).unwrap();
    cache_root::switch(Some(folder.clone()));
    // the journal says "switched", but the new place is empty (an incomplete copy): the old place must stay
    let j = cache_move::Journal { from: None, to: Some(folder.clone()), to_parent: Some(target.clone()), library_id: "lib-it".into(), phase: Phase::Clear, bytes_total: bytes, bytes_done: bytes, fresh: true };
    std::fs::write(d.join("cache-move.json"), serde_json::to_string(&j).unwrap()).unwrap();
    cache_move::resume_at_start();
    wait_idle();
    assert_eq!(cache_move::size_at(None), bytes, "the old place is kept");
    assert!(cache_move::read_journal().is_none());
    assert!(place::previous_place().is_some(), "and offered as the previous place");
    cache_root::switch(None);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_journal_in_the_clearing_phase_never_deletes_the_place_in_use() {
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = fresh_data();
    let parent = d.join("elsewhere10");
    std::fs::create_dir_all(&parent).unwrap();
    let folder = use_place(&parent, "lib-it");
    let bytes = fill(Some(&folder));
    // the settings name the old place (reset after a crash): the journal wants it cleared after the switch to the new one
    let other = d.join("elsewhere11");
    std::fs::create_dir_all(&other).unwrap();
    let to = place::adopt(&other, "lib-it", false).unwrap();
    fill(Some(&to));
    let j = cache_move::Journal { from: Some(folder.clone()), to: Some(to.clone()), to_parent: Some(other.clone()), library_id: "lib-it".into(), phase: Phase::Clear, bytes_total: bytes, bytes_done: bytes, fresh: true };
    std::fs::write(d.join("cache-move.json"), serde_json::to_string(&j).unwrap()).unwrap();
    cache_move::resume_at_start();
    wait_idle();
    // the switch is made again, then the old place (no longer in use) is cleared
    assert_eq!(cache_root::root(), to);
    assert!(!folder.exists());
    // a journal that names the place in use as its source: nothing is deleted
    let again = cache_move::Journal { from: Some(to.clone()), to: Some(to.clone()), to_parent: Some(other.clone()), library_id: "lib-it".into(), phase: Phase::Clear, bytes_total: 0, bytes_done: 0, fresh: false };
    std::fs::write(d.join("cache-move.json"), serde_json::to_string(&again).unwrap()).unwrap();
    cache_move::resume_at_start();
    wait_idle();
    assert!(place::read_marker(&to).is_some());
    assert_eq!(cache_move::size_at(Some(&to)), bytes);
    cache_root::switch(None);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn cancelling_an_interrupted_move_does_not_wait_for_the_deleting() {
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let d = fresh_data();
    let bytes = fill(None);
    let target = d.join("elsewhere12");
    std::fs::create_dir_all(&target).unwrap();
    let folder = place::adopt(&target, "lib-it", false).unwrap();
    for k in 0..3000 {
        file(&folder.join(format!("images/{:02x}/f{k}.jpg", k % 200)), 10);
    }
    let j = cache_move::Journal { from: None, to: Some(folder.clone()), to_parent: Some(target.clone()), library_id: "lib-it".into(), phase: Phase::Copy, bytes_total: bytes, bytes_done: 0, fresh: true };
    std::fs::write(d.join("cache-move.json"), serde_json::to_string(&j).unwrap()).unwrap();
    cache_move::resume_at_start();
    let t = Instant::now();
    cache_move::cancel();
    // the call returns at once (a helper thread deletes the half copy); afterwards everything is gone
    assert!(t.elapsed() < Duration::from_millis(200), "cancel() took {:?}", t.elapsed());
    wait_idle();
    assert!(!folder.exists() && cache_move::read_journal().is_none());
    assert_eq!(cache_move::size_at(None), bytes);
    let _ = std::fs::remove_dir_all(&d);
}
