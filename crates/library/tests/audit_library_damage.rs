//! Audit 1.10: a damaged `library.sqlite` is refused and left exactly as it is (never replaced by an empty
//! library), whatever the damage: truncated in the middle, header destroyed.

use std::path::PathBuf;

fn fresh_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("graineo-audit-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A library with some rows, checkpointed and closed (everything in the main file).
fn filled_library(dir: &std::path::Path) -> PathBuf {
    let p = dir.join("library.sqlite");
    {
        let db = library::db::Db::open(&p).unwrap();
        for i in 0..400 {
            db.set_info(&format!("audit{i}"), &"x".repeat(200)).unwrap();
        }
        db.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
    }
    for side in ["library.sqlite-wal", "library.sqlite-shm"] {
        let _ = std::fs::remove_file(dir.join(side));
    }
    p
}

fn refused_and_unchanged(p: &std::path::Path, what: &str) {
    let before = std::fs::read(p).unwrap();
    let r = library::db::Db::open(p);
    let after = std::fs::read(p).unwrap();
    assert_eq!(before.len(), after.len(), "{what}: the file must keep its size");
    assert!(before == after, "{what}: the file must stay byte for byte");
    if let Ok(db) = r {
        let ok: String = db.conn.query_row("PRAGMA quick_check", [], |r| r.get(0)).unwrap_or_else(|e| e.to_string());
        panic!("{what}: damaged library opened without error (quick_check: {ok})");
    }
}

#[test]
fn truncated_library_is_refused_and_kept() {
    let dir = fresh_dir("trunc");
    let p = filled_library(&dir);
    let len = std::fs::metadata(&p).unwrap().len();
    assert!(len > 8 * 4096, "library big enough: {len}");
    let f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
    f.set_len(len / 2).unwrap();
    drop(f);
    refused_and_unchanged(&p, "truncated");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn destroyed_header_is_refused_and_kept() {
    let dir = fresh_dir("header");
    let p = filled_library(&dir);
    let mut bytes = std::fs::read(&p).unwrap();
    for b in bytes.iter_mut().take(100) {
        *b = 0xAB;
    }
    std::fs::write(&p, &bytes).unwrap();
    refused_and_unchanged(&p, "header");
    let _ = std::fs::remove_dir_all(&dir);
}
