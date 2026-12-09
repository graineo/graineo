//! The descriptive texts editable in the Info panel: title, description, creator, copyright. One owner per value:
//! title in `image_meta.title`, description in `image.caption`, copyright in `image.copyright`, creator in the table
//! `image_field` (added without a version step). Writing happens on a background thread of the app; every write
//! returns the values before, for ⌘Z.

use rusqlite::{params, Connection, OptionalExtension};

use crate::meta_fields::FieldId;

type R<T> = Result<T, String>;

/// The fields editable in graineo.
pub const EDITABLE: [FieldId; 4] = [FieldId::Title, FieldId::Description, FieldId::Creator, FieldId::Copyright];

/// Can `id` be edited? ("Bildtext" is the description under its Lightroom name.)
pub fn editable(id: FieldId) -> bool {
    EDITABLE.contains(&id) || id == FieldId::Caption
}

/// The field that owns the value of `id` (the caption is the description).
pub fn owner(id: FieldId) -> FieldId {
    if id == FieldId::Caption { FieldId::Description } else { id }
}

/// The value of `id` stored for `image` (empty texts count as none).
pub fn get(conn: &Connection, image: i64, id: FieldId) -> Option<String> {
    let sql = match owner(id) {
        FieldId::Title => "SELECT title FROM image_meta WHERE image=?1",
        FieldId::Description => "SELECT caption FROM image WHERE id=?1",
        FieldId::Copyright => "SELECT copyright FROM image WHERE id=?1",
        FieldId::Creator => "SELECT value FROM image_field WHERE image=?1 AND key='creator'",
        _ => return None,
    };
    conn.query_row(sql, [image], |r| r.get::<_, Option<String>>(0)).optional().ok().flatten().flatten().filter(|t| !t.trim().is_empty())
}

/// Set `id` of these images to `value` (`None` or blank: removed), in one transaction. Returns the values before
/// (for ⌘Z, [`restore`]).
pub fn set(conn: &Connection, images: &[i64], id: FieldId, value: Option<&str>) -> R<Vec<(i64, Option<String>)>> {
    let value = value.map(str::trim).filter(|v| !v.is_empty());
    let before: Vec<(i64, Option<String>)> = images.iter().map(|&b| (b, get(conn, b, id))).collect();
    let items: Vec<(i64, Option<String>)> = images.iter().map(|&b| (b, value.map(str::to_string))).collect();
    put(conn, id, &items)?;
    Ok(before)
}

/// Put the values of [`set`] back.
pub fn restore(conn: &Connection, id: FieldId, before: &[(i64, Option<String>)]) -> R<()> {
    put(conn, id, before)
}

fn put(conn: &Connection, id: FieldId, items: &[(i64, Option<String>)]) -> R<()> {
    let f = |e: rusqlite::Error| e.to_string();
    let tx = conn.unchecked_transaction().map_err(f)?;
    for (image, v) in items {
        put_quiet(&tx, *image, id, v.as_deref())?;
        // the sidecar carries the texts (only when writing sidecars is on)
        if let Some(file) = tx.query_row("SELECT file FROM image WHERE id=?1", [image], |r| r.get::<_, i64>(0)).optional().map_err(f)? {
            crate::store::queue_sidecar(&tx, file)?;
        }
    }
    tx.commit().map_err(f)?;
    Ok(())
}

/// Write one value inside the caller's transaction (no sidecar queued, no search update): the reading of a sidecar.
pub fn put_quiet(conn: &Connection, image: i64, id: FieldId, v: Option<&str>) -> R<()> {
    let f = |e: rusqlite::Error| e.to_string();
    let now = crate::now();
    let v = v.map(str::trim).filter(|v| !v.is_empty());
    match owner(id) {
        FieldId::Title => {
            conn.execute("INSERT INTO image_meta(image, title) VALUES(?1, ?2) ON CONFLICT(image) DO UPDATE SET title=excluded.title", params![image, v]).map_err(f)?;
        }
        FieldId::Description => {
            conn.execute("UPDATE image SET caption=?2, changed=?3 WHERE id=?1", params![image, v, now]).map_err(f)?;
        }
        FieldId::Copyright => {
            conn.execute("UPDATE image SET copyright=?2, changed=?3 WHERE id=?1", params![image, v, now]).map_err(f)?;
        }
        FieldId::Creator => match v {
            Some(v) => {
                conn.execute("INSERT INTO image_field(image, key, value, time) VALUES(?1, 'creator', ?2, ?3) ON CONFLICT(image, key) DO UPDATE SET value=excluded.value, time=excluded.time", params![image, v, now]).map_err(f)?;
            }
            None => {
                conn.execute("DELETE FROM image_field WHERE image=?1 AND key='creator'", [image]).map_err(f)?;
            }
        },
        _ => return Err(format!("field {id:?} is not editable")),
    }
    Ok(())
}

/// The XMP name of an editable field in a sidecar.
pub fn xmp_name(id: FieldId) -> &'static str {
    match owner(id) {
        FieldId::Title => "dc:title",
        FieldId::Description => "dc:description",
        FieldId::Creator => "dc:creator",
        _ => "dc:rights",
    }
}

/// Set a text in these sidecars (photos only viewed, with the switch for XMP on); returns the values before.
pub fn set_sidecars(paths: &[std::path::PathBuf], xmp: &str, value: Option<&str>) -> R<Vec<(std::path::PathBuf, Option<String>)>> {
    let mut before = Vec::new();
    for p in paths {
        let old = crate::xmp::read_limited(p).ok().and_then(|t| crate::xmp::named_text(&t, xmp));
        crate::xmp::set_texts(p, &[(xmp, value)])?;
        before.push((p.clone(), old));
    }
    Ok(before)
}

/// Put the sidecar texts of [`set_sidecars`] back.
pub fn restore_sidecars(before: &[(std::path::PathBuf, Option<String>)], id: FieldId) -> R<()> {
    for (p, v) in before {
        crate::xmp::set_texts(p, &[(xmp_name(id), v.as_deref())])?;
    }
    Ok(())
}

/// Copy the own fields (`image_field`) of `from` to `to` where `to` has none (pairs, merging moved photos, copies).
pub fn copy_missing(conn: &Connection, from: i64, to: i64) -> rusqlite::Result<usize> {
    conn.execute("INSERT OR IGNORE INTO image_field(image, key, value, time) SELECT ?2, key, value, time FROM image_field WHERE image=?1", params![from, to])
}

/// The descriptive texts of an exported file: the value set in graineo (library photos, `image > 0`), else the one
/// of the original (its EXIF/IPTC/XMP and its sidecar, [`crate::meta_read`]). Creator and copyright always, title and
/// description only with the level "Alles" (`personal`). Serial numbers and other fields never.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExportTexts {
    pub creator: Option<String>,
    pub copyright: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
}

pub fn for_export(conn: Option<&Connection>, image: i64, original: &std::path::Path, personal: bool) -> ExportTexts {
    let file = crate::meta_read::read(original);
    let pick = |id: FieldId| conn.filter(|_| image > 0).and_then(|c| get(c, image, id)).or_else(|| file.text(id).map(str::to_string));
    ExportTexts {
        creator: pick(FieldId::Creator),
        copyright: pick(FieldId::Copyright),
        title: personal.then(|| pick(FieldId::Title)).flatten(),
        description: personal.then(|| pick(FieldId::Description)).flatten(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_restore_every_field() {
        let d = std::env::temp_dir().join(format!("graineo-text-fields-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let db = crate::db::Db::open(&d.join("library.sqlite")).unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/fotos/', 'fotos', 'own');
                 INSERT INTO folder(id, root, path) VALUES(1, 1, '');
                 INSERT INTO file(id, folder, name, format) VALUES(10, 1, 'a.jpg', 'JPG'), (11, 1, 'b.jpg', 'JPG');
                 INSERT INTO image(id, file) VALUES(20, 10), (21, 11);",
            )
            .unwrap();
        let (a, b) = (20, 21);
        for id in EDITABLE {
            let before = set(&db.conn, &[a, b], id, Some(" Wert ")).unwrap();
            assert_eq!(before, vec![(a, None), (b, None)]);
            assert_eq!(get(&db.conn, a, id).as_deref(), Some("Wert"));
            let before2 = set(&db.conn, &[a], id, Some("")).unwrap();
            assert_eq!(get(&db.conn, a, id), None);
            restore(&db.conn, id, &before2).unwrap();
            assert_eq!(get(&db.conn, a, id).as_deref(), Some("Wert"));
            restore(&db.conn, id, &before).unwrap();
            assert_eq!(get(&db.conn, b, id), None);
        }
        assert_eq!(get(&db.conn, a, FieldId::Caption), get(&db.conn, a, FieldId::Description));
        set(&db.conn, &[a], FieldId::Creator, Some("C")).unwrap();
        assert_eq!(copy_missing(&db.conn, a, b).unwrap(), 1);
        assert_eq!(get(&db.conn, b, FieldId::Creator).as_deref(), Some("C"));
        assert!(set(&db.conn, &[a], FieldId::Software, Some("x")).is_err());
        // RAW+JPEG pair: the JPEG's creator goes to the RAW that has none; a virtual copy starts with the texts
        set(&db.conn, &[b], FieldId::Creator, None).unwrap();
        let t = crate::pairs::transfer_of(&db, a, b).unwrap();
        assert!(t.texts.contains(&(FieldId::Creator, "C".to_string())), "{t:?}");
        crate::pairs::apply_transfer(&db, b, 11, &t).unwrap();
        assert_eq!(get(&db.conn, b, FieldId::Creator).as_deref(), Some("C"));
        let copy = crate::sync::create_copy(&db, a, None).unwrap();
        assert_eq!(get(&db.conn, copy, FieldId::Creator).as_deref(), Some("C"));
        // the search finds the texts set in graineo
        crate::search::build_index(&db).unwrap();
        set(&db.conn, &[a], FieldId::Creator, Some("Zauberfotograf")).unwrap();
        crate::search::update_images(&db, &[a]).unwrap();
        assert!(crate::search::word_matches(&db, "zauberfotograf", false, false).contains(&a));
        set(&db.conn, &[a], FieldId::Creator, Some("C")).unwrap();
        // the sidecar written from the library carries the texts (option "write sidecars")
        set(&db.conn, &[a], FieldId::Title, Some("T")).unwrap();
        let (_, w) = crate::sync::db_values(&db, 10).unwrap().unwrap();
        assert_eq!((w.title.as_deref(), w.creator.as_deref()), (Some("T"), Some("C")));
        let text = crate::xmp::insert_into(&crate::xmp::set_texts_in("<x><rdf:Description rdf:about=\"\"></rdf:Description></x>", &[]).unwrap(), &w).unwrap();
        assert_eq!(crate::xmp::named_text(&text, "dc:creator").as_deref(), Some("C"));
        drop(db);
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// Stage 3 of the metadata fields: the exported file carries creator, copyright (and with "Alles" title and
/// description), graineo's value before the original's, for a library photo and a photo only viewed; JPEG and TIFF.
#[cfg(test)]
mod export_tests {
    use super::*;
    use crate::exif_header::tests as tf;

    fn original(dir: &std::path::Path) -> std::path::PathBuf {
        let t = tf::TiffBuilder::new(true);
        let exif = t.build(vec![t.ascii(0x010F, "SIGMA"), t.ascii(0x0110, "DP3 Merrill"), t.ascii(0x013B, "Kamera-Urheber"), t.ascii(0x8298, "© Kamera")], vec![t.ascii(0xA431, "SERIAL-1")], vec![]);
        let p = dir.join("orig.jpg");
        std::fs::write(&p, tf::jpeg_with(Some(&exif))).unwrap();
        // the original's sidecar names title and description (read for a viewed photo)
        crate::xmp::set_texts(&p.with_extension("xmp"), &[("dc:title", Some("Titel Datei")), ("dc:description", Some("Beschreibung Datei"))]).unwrap();
        p
    }

    fn export(dir: &std::path::Path, orig: &std::path::Path, ext: &str, texts: &ExportTexts, personal: bool) -> crate::meta_read::FileMeta {
        let out = dir.join(format!("out-{}-{personal}.{ext}", texts.creator.as_deref().unwrap_or("-").len()));
        if ext == "tif" {
            std::fs::write(&out, small_tiff()).unwrap();
        } else {
            image::RgbImage::from_pixel(8, 8, image::Rgb([120, 90, 60])).save(&out).unwrap();
        }
        let f = crate::imageio::ExportFields { personal, creator: texts.creator.clone(), copyright: texts.copyright.clone(), title: texts.title.clone(), description: texts.description.clone(), ..Default::default() };
        crate::export_meta::write(&out, orig, &f).unwrap();
        crate::meta_read::read(&out)
    }

    /// A 4×3 RGB TIFF, one strip, written by hand.
    fn small_tiff() -> Vec<u8> {
        let mut t = b"II*\0".to_vec();
        t.extend_from_slice(&44u32.to_le_bytes());
        t.extend_from_slice(&[7u8; 36]);
        let entries: [(u16, u16, u32); 7] = [(256, 3, 4), (257, 3, 3), (262, 3, 2), (273, 4, 8), (277, 3, 3), (278, 3, 3), (279, 4, 36)];
        t.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, ty, v) in entries {
            t.extend_from_slice(&tag.to_le_bytes());
            t.extend_from_slice(&ty.to_le_bytes());
            t.extend_from_slice(&1u32.to_le_bytes());
            if ty == 3 {
                t.extend_from_slice(&(v as u16).to_le_bytes());
                t.extend_from_slice(&[0, 0]);
            } else {
                t.extend_from_slice(&v.to_le_bytes());
            }
        }
        t.extend_from_slice(&0u32.to_le_bytes());
        t
    }

    #[test]
    fn exported_files_carry_the_texts() {
        let dir = std::env::temp_dir().join(format!("graineo-export-texts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // XMP writing next to files is allowed in this test (temp folder)
        let orig = original(&dir);
        // a photo only viewed: everything from the original
        let viewed = for_export(None, 0, &orig, true);
        assert_eq!(viewed.creator.as_deref(), Some("Kamera-Urheber"));
        assert_eq!(viewed.title.as_deref(), Some("Titel Datei"));
        assert_eq!(for_export(None, 0, &orig, false).title, None, "title only with \"Alles\"");
        // a library photo: graineo's value first
        let db = crate::db::Db::open(&dir.join("library.sqlite")).unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/fotos/', 'fotos', 'own');
                 INSERT INTO folder(id, root, path) VALUES(1, 1, '');
                 INSERT INTO file(id, folder, name, format) VALUES(10, 1, 'a.jpg', 'JPG');
                 INSERT INTO image(id, file) VALUES(20, 10);",
            )
            .unwrap();
        set(&db.conn, &[20], FieldId::Creator, Some("Bibliothek-Urheber")).unwrap();
        set(&db.conn, &[20], FieldId::Description, Some("Beschreibung Bibliothek")).unwrap();
        let lib = for_export(Some(&db.conn), 20, &orig, true);
        assert_eq!(lib.creator.as_deref(), Some("Bibliothek-Urheber"));
        assert_eq!(lib.copyright.as_deref(), Some("© Kamera"));
        assert_eq!(lib.description.as_deref(), Some("Beschreibung Bibliothek"));
        for ext in ["jpg", "tif"] {
            for (texts, personal) in [(&viewed, true), (&lib, true)] {
                let m = export(&dir, &orig, ext, texts, personal);
                assert_eq!(m.text(FieldId::Creator), texts.creator.as_deref(), "{ext} creator");
                assert_eq!(m.text(FieldId::Copyright), texts.copyright.as_deref(), "{ext} copyright");
                assert_eq!(m.text(FieldId::Title), texts.title.as_deref(), "{ext} title");
                assert_eq!(m.text(FieldId::Description), texts.description.as_deref(), "{ext} description");
                assert_eq!(m.text(FieldId::CameraSerial), None, "{ext}: never serial numbers");
                // the XMP of the file names creator and rights as well (not only EXIF)
                let out = crate::exif_header::read(&dir.join(format!("out-{}-{personal}.{ext}", texts.creator.as_deref().unwrap_or("-").len()))).unwrap();
                // EXIF Artist and Copyright in the file's IFD0 (not only XMP)
                assert_eq!(out.texts.artist.as_deref(), texts.creator.as_deref(), "{ext} EXIF Artist");
                assert_eq!(out.texts.copyright.as_deref(), texts.copyright.as_deref(), "{ext} EXIF Copyright");
                let x = String::from_utf8_lossy(out.xmp.as_deref().unwrap_or_default()).into_owned();
                assert_eq!(crate::xmp::named_text(&x, "dc:creator").as_deref(), texts.creator.as_deref(), "{ext} dc:creator");
                assert_eq!(crate::xmp::named_text(&x, "dc:rights").as_deref(), texts.copyright.as_deref(), "{ext} dc:rights");
                assert_eq!(crate::xmp::named_text(&x, "dc:title").as_deref(), texts.title.as_deref(), "{ext} dc:title");
                assert_eq!(crate::xmp::named_text(&x, "dc:description").as_deref(), texts.description.as_deref(), "{ext} dc:description");
            }
        }
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
