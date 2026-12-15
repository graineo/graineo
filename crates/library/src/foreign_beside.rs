//! Other programs' own sidecar formats beside a photo (scenario A, "Begleitdateien einlesen …" and the first reading of
//! new photos): DxO PhotoLab `NAME.EXT.dop` and Nikon NX Studio `NKSC_PARAM/NAME.EXT.nksc`, read with the readers of
//! crate `foreign_catalog`. XMP sidecars stay with `crate::sidecar_import` (their rule "per field group the newer
//! state wins" is unchanged).
//!
//! What is taken: the foreign label raw (`foreign_label`, mapped by `crate::foreign_label_map`) and the sidecar as the
//! photo's origin. The photo's own values change only where it has none yet and the sidecar was never read before:
//! stars when the photo has 0, "rejected" when the photo has no flag (Nikon `-1`; Nikon has no pick), the label when
//! the photo has none and the mapping is clear. Ambiguous labels become
//! open questions (`crate::foreign_questions`). Only the master of a `.dop` is read (its copies are taken over as
//! virtual copies by the explicit takeover, `crate::foreign_import`). XMP embedded in image files is not read here
//! (one more file read per photo on every pass); the takeover of a folder reads it.

use std::path::{Path, PathBuf};

use foreign_catalog::{ForeignPhoto, ReadOptions, SourceKind};
use rusqlite::{params, Connection, OptionalExtension};

use crate::foreign_import::program_of;
use crate::foreign_label_map::Program;
use crate::sidecar_import::Listings;

type R<T> = Result<T, String>;

/// One foreign sidecar read beside a photo.
pub struct Beside {
    pub program: Program,
    pub sidecar: PathBuf,
    pub photo: ForeignPhoto,
}

/// The `.dop`/`.nksc` files of `photo` (from the folder listing: no disk access per photo unless the folder has a
/// `NKSC_PARAM` folder).
fn sidecars(photo: &Path, lists: &mut Listings) -> Vec<(SourceKind, PathBuf)> {
    let (Some(dir), Some(name)) = (photo.parent(), photo.file_name()) else { return Vec::new() };
    let name = name.to_string_lossy().into_owned();
    let mut out = Vec::new();
    if lists.has(dir, &format!("{name}.dop")) == Some(true) {
        out.push((SourceKind::DxoDop, dir.join(format!("{name}.dop"))));
    }
    if lists.has(dir, "nksc_param") == Some(true) {
        let p = dir.join("NKSC_PARAM").join(format!("{name}.nksc"));
        if p.is_file() {
            out.push((SourceKind::NikonSidecar, p));
        }
    }
    out
}

/// Read the foreign sidecars beside `photo` (disk only, outside any transaction). Unreadable files are skipped.
pub(crate) fn read(photo: &Path, lists: &mut Listings) -> Vec<Beside> {
    let mut out = Vec::new();
    for (kind, file) in sidecars(photo, lists) {
        let Ok(r) = foreign_catalog::read(&file, kind, &ReadOptions { all_variants: false, recursive: false }) else { continue };
        if let Some(p) = r.photos.into_iter().find(|p| !p.is_virtual_copy) {
            out.push(Beside { program: program_of(p.source.program), sidecar: file, photo: p });
        }
    }
    out
}

/// Keep what the sidecars say for the library file `file` (see module docs). Returns the number of sidecars kept.
pub(crate) fn record(conn: &Connection, file: i64, list: &[Beside]) -> R<usize> {
    let f = |e: rusqlite::Error| e.to_string();
    let Some((image, stars, label, flag)): Option<(i64, i64, i64, i64)> = conn
        .query_row("SELECT id, stars, label, flag FROM image WHERE file = ?1 AND copy IS NULL", [file], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .optional()
        .map_err(f)?
    else {
        return Ok(0);
    };
    let names = crate::label_names::active();
    let mut n = 0;
    for b in list {
        let key = b.sidecar.to_string_lossy().into_owned();
        let seen = crate::foreign_store::image_of_source(conn, b.program, "", &key)?.is_some();
        if !seen {
            if let Some(r) = b.photo.rating.filter(|r| *r > 0 && stars == 0) {
                conn.execute("UPDATE image SET stars = ?2, rating_time = ?3, changed = ?3 WHERE id = ?1", params![image, i64::from(r), crate::now()]).map_err(f)?;
            }
            // a pick never comes from a sidecar here (Nikon has none); "rejected" only onto a photo without a flag
            if b.photo.flag == Some(foreign_catalog::Flag::Reject) && flag == 0 {
                conn.execute("UPDATE image SET flag = -1, rating_time = ?2, changed = ?2 WHERE id = ?1", params![image, crate::now()]).map_err(f)?;
            }
        }
        match &b.photo.label {
            Some(l) => {
                let (m, kept, v) = crate::foreign_import::label_value(conn, b.program, &l.native, &names)?;
                let mut applied = None;
                if let Some(t) = v.filter(|t| !seen && *t > 0 && label == 0 && kept.is_none()) {
                    conn.execute("UPDATE image SET label = ?2, rating_time = ?3, changed = ?3 WHERE id = ?1", params![image, i64::from(t), crate::now()]).map_err(f)?;
                    applied = Some(t);
                }
                crate::foreign_store::put_label(conn, image, b.program, "", &l.native, &m, applied)?;
                if let Some(k) = kept {
                    conn.execute("UPDATE foreign_label SET state = ?3 WHERE image_id = ?1 AND program = ?2 AND catalog_id = ''", params![image, b.program.key(), k.state()]).map_err(f)?;
                }
            }
            None => {}
        }
        if crate::foreign_store::image_of_source(conn, b.program, "", &key)?.is_none_or(|i| i == image) {
            let origin = crate::foreign_store::Origin { program: b.program, catalog_id: "", source_key: &key, kind: crate::foreign_store::SourceKind::Sidecar, run: None };
            crate::foreign_store::put_origin(conn, image, &origin)?;
        }
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nksc(rating: &str) -> String {
        format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" xmlns:mdat=\"http://ns.nikon.com/mdat/1.0/\"><mdat:rating>{rating}</mdat:rating></rdf:Description></rdf:RDF></x:xmpmeta>")
    }

    /// Nikon `-1` becomes "rejected", but only on a photo without a flag of its own; never a pick.
    #[test]
    fn nikon_reject_only_onto_unflagged_photo() {
        let dir = std::env::temp_dir().join(format!("graineo-nikon-reject-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let param = dir.join("NKSC_PARAM");
        std::fs::create_dir_all(&param).unwrap();
        for n in ["a.nef", "b.nef", "c.nef"] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        std::fs::write(param.join("a.nef.nksc"), nksc("-1")).unwrap();
        std::fs::write(param.join("b.nef.nksc"), nksc("-1")).unwrap();
        std::fs::write(param.join("c.nef.nksc"), nksc("3")).unwrap();
        let db = crate::db::Db::open(&dir.join("library.sqlite")).unwrap();
        let root = format!("{}/", dir.display());
        db.conn.execute("INSERT INTO root_folder(path, name, origin) VALUES(?1, 'n', 'own')", [&root]).unwrap();
        let s = db.conn.last_insert_rowid();
        db.conn.execute("INSERT INTO folder(root, path) VALUES(?1, '')", [s]).unwrap();
        let o = db.conn.last_insert_rowid();
        let mut lists = Listings::default();
        let mut flags = Vec::new();
        for (n, own) in [("a.nef", 0), ("b.nef", 1), ("c.nef", 0)] {
            db.conn.execute("INSERT INTO file(folder, name, format, status) VALUES(?1, ?2, 'NEF', 0)", params![o, n]).unwrap();
            let file = db.conn.last_insert_rowid();
            db.conn.execute("INSERT INTO image(file, flag) VALUES(?1, ?2)", params![file, own]).unwrap();
            let image = db.conn.last_insert_rowid();
            let list = read(&dir.join(n), &mut lists);
            assert_eq!(list.len(), 1, "{n}");
            record(&db.conn, file, &list).unwrap();
            flags.push(db.conn.query_row("SELECT flag FROM image WHERE id = ?1", [image], |r| r.get::<_, i64>(0)).unwrap());
        }
        assert_eq!(flags, vec![-1, 1, 0], "reject onto unflagged, own pick stays, no flag from a rating");
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
