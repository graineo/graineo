//! A text the user emptied (`text_fields::Own::Cleared`) through every reader and writer: shown values, sorting, search,
//! undo, copies, pairs, sidecar, JPEG packet, export. The files are artificial.

use std::path::{Path, PathBuf};

use crate::db::Db;
use crate::embed_writer::{write_one, Outcome};
use crate::meta_fields::FieldId;
use crate::safe_replace::{Flush, Timing};
use crate::text_fields::{self, Own};
use crate::xmp;

struct Lib {
    dir: PathBuf,
    db: Db,
}

impl Drop for Lib {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn lib(name: &str) -> Lib {
    let dir = std::env::temp_dir().join(format!("graineo-cleared-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("photos")).unwrap();
    let db = Db::open(&dir.join("library.sqlite")).unwrap();
    Lib { dir, db }
}

/// A JPEG whose XMP and IPTC carry instructions and a title, as another program saved it.
fn jpeg() -> Vec<u8> {
    let img = image::RgbImage::from_fn(48, 32, |x, y| image::Rgb([(x * 5) as u8, (y * 7) as u8, 90]));
    let mut v = Vec::new();
    img.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut v, 85)).unwrap();
    let prop = |key, v: &str| crate::embed_fields::Prop { key, values: Some(vec![v.to_string()]) };
    let packet = crate::embed_fields::merge_xmp(None, &[prop("dc:title", "Leuchtturm"), prop("photoshop:Instructions", "Sperrfrist beachten"), prop("photoshop:City", "Husum")]).unwrap();
    let iim = vec![(1, 90, vec![0x1B, b'%', b'G']), (2, 5, b"Leuchtturm".to_vec()), (2, 40, b"Sperrfrist beachten".to_vec()), (2, 90, b"Husum".to_vec())];
    photo_meta::jpeg_embed::rewrite(&v, &packet, &iim).unwrap()
}

impl Lib {
    fn add(&self, name: &str, bytes: &[u8]) -> (i64, i64, PathBuf) {
        let p = self.dir.join("photos").join(name);
        std::fs::write(&p, bytes).unwrap();
        crate::reconcile::add_folder(&self.db, &self.dir.join("photos"), &|_| {}).unwrap();
        let (file, image) = self.db.conn.query_row("SELECT d.id, b.id FROM file d JOIN image b ON b.file = d.id AND b.copy IS NULL WHERE d.name = ?1", [name], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        self.db.conn.execute("UPDATE file SET xmp_read = 1, exif = 1 WHERE id = ?1", [file]).unwrap();
        self.read(file, &p);
        (file, image, p)
    }

    fn read(&self, file: i64, p: &Path) {
        text_fields::store_read(&self.db.conn, file, &crate::meta_read::read(p)).unwrap();
        let words = crate::textmeta::search_text(&crate::meta_read::read(p), Vec::new());
        self.db.conn.execute("UPDATE file SET textmeta = ?2, text_read = 1 WHERE id = ?1", rusqlite::params![file, words]).unwrap();
    }

    fn shown(&self, image: i64, id: FieldId) -> Option<String> {
        text_fields::values(&self.db.conn, image).get(id).map(|v| v.0.to_string())
    }

    fn found(&self, word: &str) -> usize {
        crate::search::word_matches(&self.db, word, false, false).len()
    }
}

#[test]
fn search_forgets_an_emptied_text_and_keeps_the_others() {
    let l = lib("search");
    let (_, image, _) = l.add("a.jpg", &jpeg());
    crate::search::build_index(&l.db).unwrap();
    assert_eq!((l.found("sperrfrist"), l.found("husum")), (1, 1));
    let before = text_fields::set(&l.db.conn, &[image], FieldId::Instructions, None).unwrap();
    crate::search::update_images(&l.db, &[image]).unwrap();
    assert_eq!((l.found("sperrfrist"), l.found("husum"), l.found("leuchtturm")), (0, 1, 1));
    text_fields::restore(&l.db.conn, FieldId::Instructions, &before).unwrap();
    crate::search::update_images(&l.db, &[image]).unwrap();
    assert_eq!(l.found("sperrfrist"), 1);
}

/// The three states go through undo unchanged, and a field that is empty everywhere is not marked.
#[test]
fn undo_tells_unset_emptied_and_text_apart() {
    let l = lib("undo");
    let (file, image, _) = l.add("a.jpg", &jpeg());
    let c = &l.db.conn;
    assert_eq!(text_fields::set(c, &[image], FieldId::Instructions, None).unwrap(), vec![(image, Own::Unset)]);
    assert_eq!(text_fields::set(c, &[image], FieldId::Instructions, Some("Neu")).unwrap(), vec![(image, Own::Cleared)]);
    let before = text_fields::set(c, &[image], FieldId::Instructions, Some("  ")).unwrap();
    assert_eq!(before, vec![(image, Own::Text("Neu".into()))]);
    text_fields::restore(c, FieldId::Instructions, &before).unwrap();
    assert_eq!(text_fields::own(c, image, FieldId::Instructions), Own::Text("Neu".into()));
    // nothing to hide: no mark; a file not read yet may hold something: marked
    text_fields::set(c, &[image], FieldId::Source, None).unwrap();
    assert_eq!(text_fields::own(c, image, FieldId::Source), Own::Unset);
    c.execute("UPDATE file SET text_read = 0 WHERE id = ?1", [file]).unwrap();
    text_fields::set(c, &[image], FieldId::Source, None).unwrap();
    assert_eq!(text_fields::own(c, image, FieldId::Source), Own::Cleared);
}

/// Pasting metadata: an emptied field is empty in the source, and undoing a paste brings the emptied state back.
#[test]
fn metadata_copy_and_virtual_copy() {
    let l = lib("copy");
    let (_, a, _) = l.add("a.jpg", &jpeg());
    let (_, b, _) = l.add("b.jpg", &jpeg());
    text_fields::set(&l.db.conn, &[a], FieldId::Instructions, None).unwrap();
    let copy = crate::sync::create_copy(&l.db, a, None).unwrap();
    assert_eq!(l.shown(copy, FieldId::Instructions), None);
    assert_eq!(l.shown(copy, FieldId::City).as_deref(), Some("Husum"));

    let texts = |c: &crate::metadata_copy::Clip| c.texts.iter().map(|t| t.0).collect::<Vec<_>>();
    let from_a = crate::metadata_copy::capture(&l.db, a, &crate::metadata_copy::Scope::everything()).unwrap();
    assert!(!texts(&from_a).contains(&FieldId::Instructions) && texts(&from_a).contains(&FieldId::City));
    let from_b = crate::metadata_copy::capture(&l.db, b, &crate::metadata_copy::Scope::everything()).unwrap();
    let done = crate::metadata_copy::paste(&l.db, &from_b, &[a], false).unwrap();
    assert_eq!(l.shown(a, FieldId::Instructions).as_deref(), Some("Sperrfrist beachten"));
    crate::metadata_copy::undo(&l.db, &done.undo, false).unwrap();
    assert_eq!(text_fields::own(&l.db.conn, a, FieldId::Instructions), Own::Cleared);
}

/// The sidecar names an emptied text; read back it stays empty, in the library and in a folder only viewed. A property
/// that is missing or empty there is no mark, and a text another program sets later wins.
#[test]
fn sidecar_round_trip() {
    let l = lib("sidecar");
    let (file, image, p) = l.add("a.jpg", &jpeg());
    let c = &l.db.conn;
    for id in [FieldId::Title, FieldId::Instructions] {
        text_fields::set(c, &[image], id, None).unwrap();
    }
    let (_, values) = crate::sync::db_values(&l.db, file).unwrap().unwrap();
    let first = xmp::compose(None, &values, None, &xmp::Lightroom::default()).unwrap();
    assert!(first.contains("graineo:ClearedFields=\"dc:title,photoshop:Instructions\""), "{first}");
    assert!(!first.contains("<dc:title") && !first.contains("photoshop:Instructions="), "{first}");
    let sp = p.with_extension("xmp");
    std::fs::write(&sp, &first).unwrap();

    // only viewed, or read into a new library
    let m = crate::meta_read::read(&p);
    assert_eq!((m.text(FieldId::Title), m.text(FieldId::Instructions), m.text(FieldId::City)), (None, None, Some("Husum")));
    l.read(file, &p);
    for id in [FieldId::Title, FieldId::Instructions] {
        text_fields::restore(c, id, &[(image, Own::Unset)]).unwrap();
    }
    c.execute("UPDATE file SET xmp_read = NULL WHERE id = ?1", [file]).unwrap();
    crate::sidecar_import::import_unread(&l.db, 10, &|| {}).unwrap();
    assert_eq!(text_fields::own(c, image, FieldId::Instructions), Own::Cleared);
    assert_eq!(text_fields::own(c, image, FieldId::Title), Own::Cleared);
    assert_eq!(text_fields::own(c, image, FieldId::City), Own::Unset);

    // ⌘Z after the sidecar was written: mark gone, nothing hides the file's value
    text_fields::restore(c, FieldId::Instructions, &[(image, Own::Unset)]).unwrap();
    let (_, values) = crate::sync::db_values(&l.db, file).unwrap().unwrap();
    let side = xmp::compose(Some(&first), &values, None, &xmp::Lightroom::default()).unwrap();
    assert!(side.contains("graineo:ClearedFields=\"dc:title\""), "{side}");
    std::fs::write(&sp, &side).unwrap();
    assert_eq!(crate::meta_read::read(&p).text(FieldId::Instructions), Some("Sperrfrist beachten"));

    // another program's text beats the mark; empty and missing properties say nothing
    let other = first.replace("graineo:ClearedFields=\"dc:title,photoshop:Instructions\"", "graineo:ClearedFields=\"photoshop:Instructions\" photoshop:Instructions=\"Andere\" photoshop:City=\"\"");
    assert_eq!(xmp::cleared_fields(&other), vec![]);
    std::fs::write(&sp, &other).unwrap();
    let m = crate::meta_read::read(&p);
    assert_eq!((m.text(FieldId::Instructions), m.text(FieldId::City)), (Some("Andere"), Some("Husum")));
}

/// A folder only viewed: emptied, restored, set again through the sidecar alone; a rewrite of the sidecar keeps the mark.
#[test]
fn viewed_photo() {
    let l = lib("viewed");
    let p = l.dir.join("photos/v.jpg");
    std::fs::write(&p, jpeg()).unwrap();
    let sp = p.with_extension("xmp");
    let name = text_fields::xmp_name(FieldId::Instructions);
    let shown = || crate::meta_read::read(&p).text(FieldId::Instructions).map(str::to_string);
    let before = text_fields::set_sidecars(std::slice::from_ref(&sp), name, None).unwrap();
    assert_eq!((before[0].1.clone(), shown()), (Own::Unset, None));
    let mut w = xmp::read_text(&std::fs::read_to_string(&sp).unwrap()).unwrap();
    w.stars = 3;
    xmp::write(&sp, &w).unwrap();
    assert_eq!(shown(), None, "a new rating keeps the field empty");
    let again = text_fields::set_sidecars(std::slice::from_ref(&sp), name, Some("Neu")).unwrap();
    assert_eq!((again[0].1.clone(), shown().as_deref()), (Own::Cleared, Some("Neu")));
    text_fields::restore_sidecars(&again, FieldId::Instructions).unwrap();
    assert_eq!(shown(), None);
    text_fields::restore_sidecars(&before, FieldId::Instructions).unwrap();
    assert_eq!(shown().as_deref(), Some("Sperrfrist beachten"));
}

/// The option "write metadata into JPEG files": the text leaves XMP and IPTC, the file read again stays empty, and ⌘Z
/// brings the value back into the file.
#[test]
fn embedded_in_the_jpeg() {
    let l = lib("embed");
    let (file, image, p) = l.add("a.jpg", &jpeg());
    let before = text_fields::set(&l.db.conn, &[image], FieldId::Instructions, None).unwrap();
    let write = || write_one(&l.db, file, Flush::Drive, &mut Timing::default());
    let inside = || {
        let e = photo_meta::jpeg_embed::read(&std::fs::read(&p).unwrap()).unwrap();
        let iim = e.iim.unwrap_or_default().iter().find(|d| d.0 == 2 && d.1 == 40).map(|d| String::from_utf8_lossy(&d.2).into_owned());
        (xmp::named_text(e.xmp.as_deref().unwrap(), "photoshop:Instructions"), iim)
    };
    assert_eq!(write(), Ok(Outcome::Written));
    assert_eq!(inside(), (None, None));
    let m = crate::meta_read::read(&p);
    assert_eq!((m.text(FieldId::Instructions), m.text(FieldId::City)), (None, Some("Husum")));
    assert_eq!(write(), Ok(Outcome::Unchanged));

    text_fields::restore(&l.db.conn, FieldId::Instructions, &before).unwrap();
    assert_eq!(write(), Ok(Outcome::Written));
    assert_eq!(inside(), (Some("Sperrfrist beachten".into()), Some("Sperrfrist beachten".into())));
    let e = photo_meta::jpeg_embed::read(&std::fs::read(&p).unwrap()).unwrap();
    assert!(xmp::cleared_fields(e.xmp.as_deref().unwrap()).is_empty());
    assert_eq!(write(), Ok(Outcome::Unchanged));
}

#[test]
fn export_leaves_an_emptied_text_out() {
    let l = lib("export");
    let (_, image, p) = l.add("a.jpg", &jpeg());
    let texts = || {
        let e = text_fields::for_export(Some(&l.db.conn), image, &p, true);
        format!("{:?} {:?}", e.title, e.extra)
    };
    assert!(texts().contains("Sperrfrist"));
    text_fields::set(&l.db.conn, &[image], FieldId::Instructions, None).unwrap();
    assert!(!texts().contains("Sperrfrist") && texts().contains("Leuchtturm"), "{}", texts());
}

/// Stars, label, flag and keywords read from the packet once and then taken away stay away when it is read again.
#[test]
fn removed_marks_do_not_come_back() {
    let l = lib("marks");
    let (file, image, p) = l.add("a.jpg", &jpeg());
    let w = xmp::Values { stars: 4, label: 2, keywords: vec!["Hafen".into()], rating_time: Some(1_000), keyword_time: Some(1_000), ..Default::default() };
    xmp::write(&p.with_extension("xmp"), &w).unwrap();
    let read = || {
        l.db.conn.execute("UPDATE file SET xmp_read = NULL WHERE id = ?1", [file]).unwrap();
        crate::sidecar_import::import_unread(&l.db, 10, &|| {}).unwrap();
        l.db.conn.query_row("SELECT stars, label, (SELECT count(*) FROM image_keyword WHERE image = b.id) FROM image b WHERE id = ?1", [image], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))).unwrap()
    };
    assert_eq!(read(), (4, 2, 1));
    l.db.set_rating(&[image], Some(0), None, Some(0)).unwrap();
    crate::sync::change_keywords(&l.db, &[image], &[], &["Hafen".into()]).unwrap();
    assert_eq!(read(), (0, 0, 0));
}
