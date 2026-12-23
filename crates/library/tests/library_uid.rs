//! The identity of a library: created once, stable over reopening, different for another library.

use library::db::Db;

fn open(dir: &std::path::Path) -> Db {
    Db::open(&dir.join("library.sqlite")).unwrap()
}

#[test]
fn library_uid_is_created_once_and_stays() {
    let base = std::env::temp_dir().join(format!("graineo-uid-{}", std::process::id()));
    let (a, b) = (base.join("a"), base.join("b"));
    let _ = std::fs::remove_dir_all(&base);
    let first = library::library_uid(&open(&a));
    assert_eq!(first.len(), 32);
    assert!(first.bytes().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(library::library_uid(&open(&a)), first, "stable over reopening");
    assert_ne!(library::library_uid(&open(&b)), first, "another library, another identity");
    let _ = std::fs::remove_dir_all(&base);
}
