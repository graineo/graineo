//! One-time repair of descriptive texts stored before 1.9.3, when the XMP reader did not decode numeric character
//! references: line breaks written by some tools as `&#xA;` (or `&#10;`, `&#xD;`, `&#x9;`) stood literally in the
//! library. Sidecars are read only once per file, so re-reading would not fix them by itself.
//!
//! Only these whitespace references are decoded (`photo_meta::xml_text::repair_encoded_breaks`); the repair is
//! idempotent and marked done in `info` (`encoded_breaks_repaired`). A failure (e.g. the library is busy) leaves the
//! marker unset, and the next open tries again. The search index entries of the repaired photos are brought up to
//! date afterwards (`search::update_images`; a library without an index builds it in full later anyway).

use rusqlite::{params, Connection, OptionalExtension};

use crate::db::Db;

const DONE: &str = "encoded_breaks_repaired";

/// Text columns holding descriptive texts: (table, key column, value column, SQL giving the image ids of a key `?1`).
const COLUMNS: &[(&str, &str, &str, &str)] = &[
    ("image", "id", "caption", "SELECT ?1"),
    ("image", "id", "lr_text", "SELECT ?1"),
    ("image_meta", "image", "title", "SELECT ?1"),
    ("file", "id", "textmeta", "SELECT id FROM image WHERE file = ?1"),
    ("image_field", "image || char(31) || key", "value", "SELECT image FROM image_field WHERE image || char(31) || key = ?1"),
    ("file_text", "file || char(31) || key", "value", "SELECT i.id FROM image i JOIN file_text t ON t.file = i.file WHERE t.file || char(31) || t.key = ?1"),
];

/// Repair once per library (cheap check of the marker on every later open).
pub(crate) fn run_once(db: &Db) {
    let conn = &db.conn;
    let done = conn.query_row("SELECT value FROM info WHERE name=?1", [DONE], |r| r.get::<_, String>(0)).optional();
    if !matches!(done, Ok(None)) {
        return;
    }
    match repair(conn) {
        Ok(images) if !images.is_empty() => {
            eprintln!("library: texts of {} photos with encoded line breaks repaired", images.len());
            if let Err(e) = crate::search::update_images(db, &images) {
                eprintln!("library: search index after the repair not updated: {e}");
            }
        }
        Ok(_) => {}
        Err(e) => eprintln!("library: encoded line breaks not repaired yet: {e}"),
    }
}

/// Repair all columns in one transaction; returns the ids of the images whose texts changed (sorted, once each).
pub(crate) fn repair(conn: &Connection) -> rusqlite::Result<Vec<i64>> {
    let tx = conn.unchecked_transaction()?;
    let mut images = std::collections::BTreeSet::new();
    for (table, key, col, owners) in COLUMNS {
        let rows: Vec<(String, String)> = {
            let mut st = tx.prepare(&format!("SELECT {key}, {col} FROM {table} WHERE {col} LIKE '%&#%'"))?;
            let r = st.query_map([], |r| Ok((r.get::<_, rusqlite::types::Value>(0)?, r.get::<_, String>(1)?)))?;
            r.filter_map(|r| r.ok())
                .filter_map(|(k, v)| {
                    let k = match k {
                        rusqlite::types::Value::Integer(i) => i.to_string(),
                        rusqlite::types::Value::Text(t) => t,
                        _ => return None,
                    };
                    photo_meta::xml_text::repair_encoded_breaks(&v).map(|v| (k, v))
                })
                .collect()
        };
        let mut up = tx.prepare(&format!("UPDATE {table} SET {col}=?2 WHERE {key}=?1"))?;
        let mut of = tx.prepare(owners)?;
        for (k, v) in rows {
            if up.execute(params![k, v])? > 0 {
                images.extend(of.query_map([&k], |r| r.get::<_, i64>(0))?.filter_map(|r| r.ok()));
            }
        }
    }
    tx.execute("INSERT INTO info(name, value) VALUES(?1, '1') ON CONFLICT(name) DO UPDATE SET value=excluded.value", [DONE])?;
    tx.commit()?;
    Ok(images.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repairs_once_and_keeps_other_texts() {
        let dir = std::env::temp_dir().join(format!("graineo-text-repair-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::Db::open(&dir.join("library.sqlite")).unwrap();
        let c = &db.conn;
        c.execute_batch(
            "INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/x/', 'x', 'own');
             INSERT INTO folder(id, root, path) VALUES(1, 1, '');
             INSERT INTO file(id, folder, name, format, textmeta) VALUES(1, 1, 'a.jpg', 'JPEG', 'Cattle&#xA;Kingdom');
             INSERT INTO image(id, file, caption) VALUES(1, 1, 'A &amp; B &#233;');
             INSERT INTO file_text(file, key, value) VALUES(1, 'description', 'Bœuf / Cattle&#xA;Kingdom : Animalia&#10;x&#xD;&#xA;y');
             INSERT INTO image_field(image, key, value) VALUES(1, 'creator', 'plain');
             DELETE FROM info WHERE name='encoded_breaks_repaired';",
        )
        .unwrap();
        crate::search::build_index(&db).unwrap();
        let hits = |w: &str| crate::search::word_matches(&db, w, false, false);
        assert!(hits("xa").contains(&1), "the reference stood in the index as a word");
        run_once(&db);
        assert!(hits("Kingdom").contains(&1));
        assert!(!hits("xa").contains(&1), "index brought up to date for the repaired photo");
        let s = |q: &str| c.query_row(q, [], |r| r.get::<_, String>(0)).unwrap();
        assert_eq!(s("SELECT value FROM file_text"), "Bœuf / Cattle\nKingdom : Animalia\nx\ny");
        assert_eq!(s("SELECT textmeta FROM file"), "Cattle\nKingdom");
        assert_eq!(s("SELECT caption FROM image"), "A &amp; B &#233;");
        assert!(repair(c).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
