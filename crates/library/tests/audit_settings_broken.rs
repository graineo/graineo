//! Audit 1.10: a broken `settings.json` is never lost. Reading is lenient (no settings), the first write puts the
//! unreadable file aside byte for byte and starts a fresh one. One test per process: it sets the data folder.

use std::path::PathBuf;

fn fresh_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("graineo-audit-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn broken_settings_are_set_aside_never_overwritten() {
    let dir = fresh_dir("settings");
    std::env::set_var("GRAINEO_DATA_DIR", &dir);
    let p = library::settings::path();
    assert!(p.starts_with(&dir), "settings must live in the test data folder");
    let broken = b"{\"exportDir\": \"/x\", kaputt";
    std::fs::write(&p, broken).unwrap();

    assert_eq!(library::settings::read(), serde_json::json!({}), "broken file reads as no settings");
    library::settings::set_checked("auditKey", serde_json::json!(1)).expect("write after a broken file");

    let now: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    assert_eq!(now["auditKey"], serde_json::json!(1));
    let aside: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|q| q != &p && q.file_name().unwrap().to_string_lossy().starts_with("settings.json."))
        .collect();
    assert_eq!(aside.len(), 1, "exactly one copy set aside: {aside:?}");
    assert_eq!(std::fs::read(&aside[0]).unwrap(), broken, "the broken file is kept byte for byte");

    // a second write must not set aside the now valid file again
    library::settings::set_checked("auditKey2", serde_json::json!(2)).unwrap();
    let count = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("settings.json.")).count();
    assert_eq!(count, 1);
    let _ = std::fs::remove_dir_all(&dir);
}
