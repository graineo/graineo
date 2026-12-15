//! Photos and labels from other programs in the library (tables `foreign_origin`, `foreign_label`,
//! `foreign_label_map`, schema 24).
//!
//! - **Origin** ([`put_origin`], [`image_of_source`]): where a photo came from (program, catalog, the program's key of
//!   the photo). One row per (photo, program, catalog), and one photo per (program, catalog, key): importing the same
//!   source again finds the photo instead of making a duplicate.
//! - **Label** ([`put_label`]): the label as the program stores it (raw text or number, never lost), the canonical
//!   colour, what graineo made of it ([`crate::foreign_label_map::map`]) and which graineo label was last applied from
//!   it (`applied`). The pattern is `image.label_lr`/`lr_state` of the Lightroom import (that column stays as it is).
//! - **Remembered choices** ([`save_choice`], [`saved_choice`], [`save_kept`]); mapping again is
//!   `crate::foreign_questions::remap`: a new choice only
//!   changes photos whose graineo label is still the one last applied from the foreign label (a label set in graineo
//!   since then stays).

use rusqlite::{params, Connection, OptionalExtension};

use crate::foreign_label_map::{self, Mapping, Program};

type R<T> = Result<T, String>;
fn f(e: rusqlite::Error) -> String {
    e.to_string()
}

/// How the photo was found in the other program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Catalog,
    Sidecar,
    /// metadata inside the photo file (e.g. XMP in a NEF)
    Embedded,
}

impl SourceKind {
    pub fn key(self) -> &'static str {
        match self {
            SourceKind::Catalog => "catalog",
            SourceKind::Sidecar => "sidecar",
            SourceKind::Embedded => "embedded",
        }
    }
}

/// Where a photo came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin<'a> {
    pub program: Program,
    /// '' = no catalog (sidecar, embedded)
    pub catalog_id: &'a str,
    pub source_key: &'a str,
    pub kind: SourceKind,
    pub run: Option<i64>,
}

/// The photo already taken over from this source, if any.
pub fn image_of_source(conn: &Connection, program: Program, catalog_id: &str, source_key: &str) -> R<Option<i64>> {
    conn.query_row(
        "SELECT image_id FROM foreign_origin WHERE program = ?1 AND catalog_id = ?2 AND source_key = ?3",
        params![program.key(), catalog_id, source_key],
        |r| r.get(0),
    )
    .optional()
    .map_err(f)
}

/// Remember (or refresh) where `image` came from. A source already belonging to another photo is an error (the
/// caller looks it up with [`image_of_source`] first); a photo's key in the same catalog may change (it is replaced).
pub fn put_origin(conn: &Connection, image: i64, o: &Origin) -> R<()> {
    if let Some(other) = image_of_source(conn, o.program, o.catalog_id, o.source_key)?.filter(|&i| i != image) {
        return Err(format!("source {} already belongs to photo {other}", o.source_key));
    }
    conn.execute(
        "INSERT INTO foreign_origin(image_id, program, catalog_id, source_key, source_kind, run, seen_at) VALUES(?1,?2,?3,?4,?5,?6,?7)
         ON CONFLICT(image_id, program, catalog_id) DO UPDATE SET source_key = excluded.source_key, source_kind = excluded.source_kind,
            run = COALESCE(excluded.run, foreign_origin.run), seen_at = excluded.seen_at",
        params![image, o.program.key(), o.catalog_id, o.source_key, o.kind.key(), o.run, crate::now()],
    )
    .map_err(f)?;
    Ok(())
}

/// A stored foreign label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    pub native: String,
    pub canonical: Option<String>,
    pub applied: Option<u8>,
    pub state: String,
}

/// The foreign label of `image` from (program, catalog).
pub fn label(conn: &Connection, image: i64, program: Program, catalog_id: &str) -> R<Option<Stored>> {
    conn.query_row(
        "SELECT native, canonical, applied, state FROM foreign_label WHERE image_id = ?1 AND program = ?2 AND catalog_id = ?3",
        params![image, program.key(), catalog_id],
        |r| Ok(Stored { native: r.get(0)?, canonical: r.get(1)?, applied: r.get::<_, Option<i64>>(2)?.map(|v| v.clamp(0, 5) as u8), state: r.get(3)? }),
    )
    .optional()
    .map_err(f)
}

/// Keep the foreign label `native` of `image` with what graineo makes of it. `applied`: the graineo label that was set
/// on the photo from it now (`None`: the photo's label was not touched). A row that exists already keeps its earlier
/// `applied` when nothing is applied now and the raw value is the same (reading the same sidecar again changes nothing).
pub fn put_label(conn: &Connection, image: i64, program: Program, catalog_id: &str, native: &str, mapping: &Mapping, applied: Option<u8>) -> R<()> {
    let canonical = foreign_label_map::canonical(program, native).map(|c| c.key());
    conn.execute(
        "INSERT INTO foreign_label(image_id, program, catalog_id, native, canonical, applied, state, updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
         ON CONFLICT(image_id, program, catalog_id) DO UPDATE SET
            applied = CASE WHEN excluded.applied IS NULL AND foreign_label.native = excluded.native THEN foreign_label.applied ELSE excluded.applied END,
            native = excluded.native, canonical = excluded.canonical, state = excluded.state, updated_at = excluded.updated_at",
        params![image, program.key(), catalog_id, native, canonical, applied.map(i64::from), mapping.state(), crate::now()],
    )
    .map_err(f)?;
    Ok(())
}

/// The user's remembered choice for the foreign label value `native` of `program`.
pub fn saved_choice(conn: &Connection, program: Program, native: &str) -> R<Option<u8>> {
    conn.query_row("SELECT target FROM foreign_label_map WHERE program = ?1 AND native = ?2", params![program.key(), foreign_label_map::saved_key(native)], |r| r.get::<_, i64>(0))
        .optional()
        .map(|t| t.filter(|t| (0..=5).contains(t)).map(|t| t as u8))
        .map_err(f)
}

/// Remember the user's choice `target` (0–5) for the foreign label value `native` of `program`.
pub fn save_choice(conn: &Connection, program: Program, native: &str, target: u8) -> R<()> {
    if target > 5 {
        return Err(format!("label {target} out of range"));
    }
    conn.execute(
        "INSERT INTO foreign_label_map(program, native, target) VALUES(?1,?2,?3) ON CONFLICT(program, native) DO UPDATE SET target = excluded.target",
        params![program.key(), foreign_label_map::saved_key(native), i64::from(target)],
    )
    .map_err(f)?;
    Ok(())
}

/// Keep the `xmp:Label` text of a sidecar written by another program (`program`, from
/// [`crate::foreign_sidecar::owner`]) for `image`, and the sidecar as its origin. `applied`: the graineo label the
/// reading set on the photo from this text (`None`: not changed). Nothing about the photo's own values changes here.
pub fn record_sidecar_label(conn: &Connection, image: i64, program: Program, sidecar: &str, native: &str, applied: Option<u8>) -> R<()> {
    let saved = saved_choice(conn, program, native)?;
    let mapping = foreign_label_map::map(program, native, saved, &crate::label_names::active());
    put_label(conn, image, program, "", native, &mapping, applied)?;
    // one sidecar belongs to one photo; a sidecar recorded for another photo (moved, renamed) keeps its first owner
    if image_of_source(conn, program, "", sidecar)?.is_none_or(|i| i == image) {
        put_origin(conn, image, &Origin { program, catalog_id: "", source_key: sidecar, kind: SourceKind::Sidecar, run: None })?;
    }
    Ok(())
}

/// A remembered answer for a foreign label value that is not a graineo label (stored in `foreign_label_map.target`
/// below 0, which [`saved_choice`] and [`crate::foreign_label_map::map`] never see).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// kept as the keyword "Program › value"
    AsKeyword,
    /// only the raw value is kept; no label, no question
    RawOnly,
    /// ignored; no label, no question
    Ignored,
}

impl Kept {
    fn target(self) -> i64 {
        match self {
            Kept::AsKeyword => -1,
            Kept::RawOnly => -2,
            Kept::Ignored => -3,
        }
    }

    fn from_target(t: i64) -> Option<Kept> {
        [Kept::AsKeyword, Kept::RawOnly, Kept::Ignored].into_iter().find(|k| k.target() == t)
    }

    /// Persistent state of the label rows (column `foreign_label.state`).
    pub fn state(self) -> &'static str {
        match self {
            Kept::AsKeyword => "kept_as_keyword",
            Kept::RawOnly => "kept_raw",
            Kept::Ignored => "ignored",
        }
    }
}

/// The remembered answer for `native` of `program` when it is not a graineo label.
pub fn saved_kept(conn: &Connection, program: Program, native: &str) -> R<Option<Kept>> {
    conn.query_row("SELECT target FROM foreign_label_map WHERE program = ?1 AND native = ?2", params![program.key(), foreign_label_map::saved_key(native)], |r| r.get::<_, i64>(0))
        .optional()
        .map(|t| t.and_then(Kept::from_target))
        .map_err(f)
}

/// Remember an answer for `native` of `program` that is not a graineo label (replaces a remembered label).
pub fn save_kept(conn: &Connection, program: Program, native: &str, kept: Kept) -> R<()> {
    conn.execute(
        "INSERT INTO foreign_label_map(program, native, target) VALUES(?1,?2,?3) ON CONFLICT(program, native) DO UPDATE SET target = excluded.target",
        params![program.key(), foreign_label_map::saved_key(native), kept.target()],
    )
    .map_err(f)?;
    Ok(())
}

/// Merging photo row `from` into `into` (the same photo found twice): its origins, foreign labels and catalog states
/// move over; where `into` has a row for the same program and catalog, that one stays and the one of `from` goes with
/// `from` (ON DELETE CASCADE).
pub fn move_rows(conn: &Connection, from: i64, into: i64) -> R<()> {
    for table in ["foreign_origin", "foreign_label", "foreign_state"] {
        conn.execute(&format!("UPDATE OR IGNORE {table} SET image_id = ?2 WHERE image_id = ?1"), params![from, into]).map_err(f)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    pub(crate) fn library() -> (std::path::PathBuf, Db) {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("graineo-foreign-store-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let db = Db::open(&d.join("library.sqlite")).unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/x/', 'x', 'own');
                 INSERT INTO folder(id, root, path) VALUES(1, 1, '');
                 INSERT INTO file(id, folder, name, format) VALUES(1, 1, 'a.NEF', 'NEF'), (2, 1, 'b.NEF', 'NEF'), (3, 1, 'c.NEF', 'NEF');
                 INSERT INTO image(id, file) VALUES(1, 1), (2, 2), (3, 3);",
            )
            .unwrap();
        (d, db)
    }

    #[test]
    fn importing_again_finds_the_photo() {
        let (d, db) = library();
        let c = &db.conn;
        let o = Origin { program: Program::CaptureOne, catalog_id: "cat-1", source_key: "doc/variant-1", kind: SourceKind::Catalog, run: Some(7) };
        assert_eq!(image_of_source(c, o.program, o.catalog_id, o.source_key).unwrap(), None);
        put_origin(c, 1, &o).unwrap();
        put_origin(c, 1, &Origin { run: None, ..o.clone() }).unwrap();
        assert_eq!(image_of_source(c, o.program, o.catalog_id, o.source_key).unwrap(), Some(1));
        let n: i64 = c.query_row("SELECT count(*) FROM foreign_origin", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1, "no duplicate");
        let run: Option<i64> = c.query_row("SELECT run FROM foreign_origin", [], |r| r.get(0)).unwrap();
        assert_eq!(run, Some(7), "run kept");
        // the same key cannot belong to a second photo
        assert!(put_origin(c, 2, &o).is_err());
        // the same key in another catalog is another source
        put_origin(c, 2, &Origin { catalog_id: "cat-2", ..o.clone() }).unwrap();
        // a deleted photo takes its rows along
        c.execute("DELETE FROM image WHERE id = 1", []).unwrap();
        assert_eq!(image_of_source(c, o.program, o.catalog_id, o.source_key).unwrap(), None);
        drop(db);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn labels_are_kept_raw() {
        let (d, db) = library();
        let c = &db.conn;
        let m = foreign_label_map::map(Program::CaptureOne, "6", None, &Default::default());
        put_label(c, 1, Program::CaptureOne, "cat", "6", &m, None).unwrap();
        let s = label(c, 1, Program::CaptureOne, "cat").unwrap().unwrap();
        assert_eq!(s, Stored { native: "6".into(), canonical: Some("pink".into()), applied: None, state: "ambiguous".into() });
        // a mapped one with its applied value; reading it again without applying keeps the value
        let m = foreign_label_map::map(Program::Xmp, "Red", None, &Default::default());
        put_label(c, 2, Program::Xmp, "", "Red", &m, Some(1)).unwrap();
        put_label(c, 2, Program::Xmp, "", "Red", &m, None).unwrap();
        assert_eq!(label(c, 2, Program::Xmp, "").unwrap().unwrap().applied, Some(1));
        drop(db);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn remap_changes_only_untouched_photos() {
        let (d, db) = library();
        let c = &db.conn;
        let ask = foreign_label_map::map(Program::DxO, "Pink", None, &Default::default());
        // 1: pink, nothing applied, no label → follows the choice
        put_label(c, 1, Program::DxO, "", "Pink", &ask, None).unwrap();
        // 2: pink, nothing applied, the user set green in graineo since → stays
        put_label(c, 2, Program::DxO, "", " pink ", &ask, None).unwrap();
        c.execute("UPDATE image SET label = 3 WHERE id = 2", []).unwrap();
        // 3: orange → another value, untouched
        put_label(c, 3, Program::DxO, "", "Orange", &ask, None).unwrap();
        save_choice(c, Program::DxO, "PINK", 5).unwrap();
        assert_eq!(saved_choice(c, Program::DxO, "pink").unwrap(), Some(5));
        let remap = |n: u8| crate::foreign_questions::remap(&db, Program::DxO, "Pink", crate::foreign_questions::Choice::Label(n), &|| false).unwrap().iter().map(|c| c.0).collect::<Vec<_>>();
        assert_eq!(remap(5), vec![1]);
        let lab = |i: i64| c.query_row("SELECT label FROM image WHERE id = ?1", [i], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!((lab(1), lab(2), lab(3)), (5, 3, 0));
        assert_eq!(label(c, 1, Program::DxO, "").unwrap().unwrap().applied, Some(5));
        // a second remap follows only where the label is still the applied one
        assert_eq!(remap(1), vec![1]);
        c.execute("UPDATE image SET label = 4 WHERE id = 1", []).unwrap();
        assert!(remap(2).is_empty());
        save_kept(c, Program::DxO, "pink", Kept::Ignored).unwrap();
        assert_eq!((saved_choice(c, Program::DxO, "Pink").unwrap(), saved_kept(c, Program::DxO, "Pink").unwrap()), (None, Some(Kept::Ignored)));
        assert_eq!(lab(1), 4);
        assert!(save_choice(c, Program::DxO, "Pink", 6).is_err());
        drop(db);
        let _ = std::fs::remove_dir_all(&d);
    }
}
