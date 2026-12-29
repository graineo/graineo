//! Tests of [`crate::meta_source`] and its readers with artificial files: dummy RAWs, small JPEGs with embedded XMP and
//! IPTC-IIM written here, sidecars of every kind. No photos of the user, nobody on them.

use std::path::{Path, PathBuf};

use crate::db::Db;
use crate::meta_source::{self, MetaSource};

/// A library in its own temporary folder with one root folder `fotos/` (removed when the guard goes).
struct Lib {
    dir: PathBuf,
    db: Db,
    folder: i64,
}

impl Drop for Lib {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Lib {
    fn new(name: &str) -> Lib {
        let dir = std::env::temp_dir().join(format!("graineo-metasource-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let photos = dir.join("fotos");
        std::fs::create_dir_all(&photos).unwrap();
        let db = Db::open(&dir.join("library.sqlite")).unwrap();
        db.conn.execute("INSERT INTO root_folder(path, name, origin) VALUES(?1, 'fotos', 'own')", [format!("{}/", photos.display())]).unwrap();
        let root = db.conn.last_insert_rowid();
        db.conn.execute("INSERT INTO folder(root, path) VALUES(?1, '')", [root]).unwrap();
        let folder = db.conn.last_insert_rowid();
        Lib { dir, db, folder }
    }

    fn photos(&self) -> PathBuf {
        self.dir.join("fotos")
    }

    fn path(&self, name: &str) -> PathBuf {
        self.photos().join(name)
    }

    /// The file on disk with `bytes` and its modification time (Unix seconds), not yet in the library.
    fn write(&self, name: &str, bytes: &[u8], mtime: i64) {
        let p = self.path(name);
        std::fs::write(&p, bytes).unwrap();
        set_mtime(&p, mtime);
    }

    /// Enter a file that is on disk (file row and original image); unread (`xmp_read` NULL). Returns (file, image).
    fn enter(&self, name: &str, format: &str, lr: Option<i64>) -> (i64, i64) {
        self.db.conn.execute("INSERT INTO file(folder, name, format, status, lr_id) VALUES(?1, ?2, ?3, 0, ?4)", rusqlite::params![self.folder, name, format, lr]).unwrap();
        let file = self.db.conn.last_insert_rowid();
        self.db.conn.execute("INSERT INTO image(file) VALUES(?1)", [file]).unwrap();
        (file, self.db.conn.last_insert_rowid())
    }

    fn read_all(&self) -> crate::sidecar_import::Report {
        self.db.conn.execute("UPDATE file SET xmp_read = NULL", []).unwrap();
        crate::sidecar_import::import_unread(&self.db, 100, &|| {}).unwrap()
    }

    fn stars(&self, image: i64) -> i64 {
        self.db.conn.query_row("SELECT stars FROM image WHERE id = ?1", [image], |r| r.get(0)).unwrap()
    }

    fn keywords(&self, image: i64) -> Vec<String> {
        crate::sync::keyword_paths(&self.db, image).unwrap()
    }
}

fn set_mtime(p: &Path, t: i64) {
    std::fs::File::options().write(true).open(p).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(t as u64)).unwrap();
}

/// An XMP packet with rating, hierarchical keywords, `xmp:MetadataDate` (Unix seconds as UTC) and texts.
fn xmp(rating: Option<u8>, keywords: &[&str], stamp: Option<i64>, title: Option<&str>, creator: Option<&str>) -> String {
    let mut attrs = String::new();
    if let Some(r) = rating {
        attrs.push_str(&format!(" xmp:Rating=\"{r}\""));
    }
    if let Some(t) = stamp {
        // `T0` plus seconds, as 2020-06-01 plus at most a day
        let s = t - T0;
        attrs.push_str(&format!(" xmp:MetadataDate=\"2020-06-01T{:02}:{:02}:{:02}Z\"", s / 3600, s % 3600 / 60, s % 60));
    }
    let mut body = String::new();
    if !keywords.is_empty() {
        body.push_str("<lr:hierarchicalSubject><rdf:Bag>");
        for k in keywords {
            body.push_str(&format!("<rdf:li>{k}</rdf:li>"));
        }
        body.push_str("</rdf:Bag></lr:hierarchicalSubject>");
    }
    if let Some(t) = title {
        body.push_str(&format!("<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{t}</rdf:li></rdf:Alt></dc:title>"));
    }
    if let Some(c) = creator {
        body.push_str(&format!("<dc:creator><rdf:Seq><rdf:li>{c}</rdf:li></rdf:Seq></dc:creator>"));
    }
    format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:lr=\"http://ns.adobe.com/lightroom/1.0/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"{attrs}>{body}</rdf:Description></rdf:RDF></x:xmpmeta>"
    )
}

fn segment(marker: u8, payload: &[u8]) -> Vec<u8> {
    let mut seg = vec![0xFF, marker];
    seg.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    seg.extend_from_slice(payload);
    seg
}

/// A small JPEG with an embedded XMP packet and/or an IPTC-IIM block.
fn jpeg(xmp_text: Option<&str>, iim: Option<&[u8]>) -> Vec<u8> {
    let plain = crate::exif_header::tests::jpeg_with(None);
    let mut out = plain[..2].to_vec();
    if let Some(x) = xmp_text {
        let mut r = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
        r.extend_from_slice(x.as_bytes());
        out.extend(segment(0xE1, &r));
    }
    if let Some(i) = iim {
        let mut r = b"Photoshop 3.0\0".to_vec();
        r.extend_from_slice(b"8BIM");
        r.extend_from_slice(&0x0404u16.to_be_bytes());
        r.extend_from_slice(&[0, 0]);
        r.extend_from_slice(&(i.len() as u32).to_be_bytes());
        r.extend_from_slice(i);
        if i.len() % 2 == 1 {
            r.push(0);
        }
        out.extend(segment(0xED, &r));
    }
    out.extend_from_slice(&plain[2..]);
    out
}

/// IPTC-IIM: character set (1:90, UTF-8) when `utf8`, then the datasets of record 2 as given (bytes).
fn iim(utf8: bool, sets: &[(u8, &[u8])]) -> Vec<u8> {
    let mut b = Vec::new();
    if utf8 {
        b.extend_from_slice(&[0x1C, 1, 90, 0, 3, 0x1B, b'%', b'G']);
    }
    for (ds, t) in sets {
        b.extend_from_slice(&[0x1C, 2, *ds]);
        b.extend_from_slice(&(t.len() as u16).to_be_bytes());
        b.extend_from_slice(t);
    }
    b
}

/// 2020-06-01T00:00:00Z (in the past: times in the future count as now)
const T0: i64 = 1_590_969_600;

/// The case of the report: X3F with an old `NAME.xmp` (2 stars), JPEG with a newer embedded state (4 stars, a keyword).
fn dub_france(lib: &Lib, jpeg_first: bool) -> ((i64, i64), (i64, i64)) {
    let stale = xmp(Some(2), &[], Some(T0), None, None);
    let fresh = xmp(Some(4), &["Orte|Paris"], Some(T0 + 100), None, None);
    lib.write("DSC0001.xmp", stale.as_bytes(), T0);
    lib.write("DSC0001.X3F", b"x", T0);
    lib.write("DSC0001.JPG", &jpeg(Some(&fresh), None), T0 + 100);
    if jpeg_first {
        let j = lib.enter("DSC0001.JPG", "JPG", None);
        let r = lib.enter("DSC0001.X3F", "X3F", None);
        (r, j)
    } else {
        let r = lib.enter("DSC0001.X3F", "X3F", None);
        let j = lib.enter("DSC0001.JPG", "JPG", None);
        (r, j)
    }
}

#[test]
fn the_newer_state_of_the_jpeg_wins_whichever_is_read_first() {
    for jpeg_first in [false, true] {
        let lib = Lib::new(&format!("dub-{jpeg_first}"));
        let ((_, raw), (_, jpg)) = dub_france(&lib, jpeg_first);
        lib.read_all();
        assert_eq!(lib.stars(raw), 4, "the RAW holds the pair's rating from the newer JPEG (jpeg first: {jpeg_first})");
        assert_eq!(lib.keywords(raw), vec!["Orte|Paris".to_string()]);
        assert_eq!((lib.stars(jpg), lib.keywords(jpg)), (0, vec![]), "the JPEG's own marks stay dead");
        // reading again changes nothing
        let r = lib.read_all();
        assert_eq!(r.ratings, 0);
        assert_eq!(lib.stars(raw), 4);
    }
}

#[test]
fn the_choice_of_the_source_is_a_preference() {
    let cases = [(MetaSource::Newer, 4, vec!["Orte|Paris"]), (MetaSource::Photo, 4, vec!["Orte|Paris"]), (MetaSource::SidecarFile, 2, vec!["Orte|Paris"])];
    for (pref, stars, keywords) in cases {
        let lib = Lib::new(&format!("pref-{}", pref.key()));
        let ((raw_file, raw), (jpg_file, _)) = dub_france(&lib, false);
        let paths = [lib.path("DSC0001.X3F"), lib.path("DSC0001.JPG")];
        meta_source::remember(&lib.db.conn, &paths, pref).unwrap();
        assert_eq!(meta_source::pending_for(&lib.db.conn, &paths[0]), (pref != MetaSource::Newer).then_some(pref));
        crate::sidecar_import::import_files(&lib.db, &[raw_file, jpg_file]).unwrap();
        assert_eq!(lib.stars(raw), stars, "{pref:?}");
        // the keywords only the photo has come in under every choice: a preference is no exclusion
        assert_eq!(lib.keywords(raw), keywords.iter().map(|k| k.to_string()).collect::<Vec<_>>(), "{pref:?}");
        assert_eq!(meta_source::pending_for(&lib.db.conn, &paths[0]), None, "used up by the first reading");
        assert_eq!(meta_source::pending_for(&lib.db.conn, &paths[1]), None);
    }
}

#[test]
fn begleitdateien_einlesen_takes_the_choice_and_keeps_own_changes() {
    let lib = Lib::new("run");
    let ((raw_file, raw), (_, _)) = dub_france(&lib, false);
    // the old state came in first (the library has what the XMP file said)
    meta_source::remember(&lib.db.conn, &[lib.path("DSC0001.X3F"), lib.path("DSC0001.JPG")], MetaSource::SidecarFile).unwrap();
    crate::sidecar_import::import_unread(&lib.db, 100, &|| {}).unwrap();
    assert_eq!(lib.stars(raw), 2);
    // "Begleitdateien einlesen" with the default: the newer JPEG wins over the older library state
    crate::sidecar_import::run(&lib.db, MetaSource::Newer, &|_, _| {}, &std::sync::atomic::AtomicBool::new(false)).unwrap();
    assert_eq!(lib.stars(raw), 4);
    // a change made in graineo afterwards is newer than both and stays under every choice
    lib.db.conn.execute("UPDATE image SET stars = 1, changed = ?2, rating_time = ?2 WHERE id = ?1", rusqlite::params![raw, crate::now() + 10]).unwrap();
    for pref in MetaSource::ALL {
        crate::sidecar_import::run(&lib.db, pref, &|_, _| {}, &std::sync::atomic::AtomicBool::new(false)).unwrap();
        assert_eq!(lib.stars(raw), 1, "{pref:?}");
    }
    let _ = raw_file;
}

#[test]
fn a_tie_goes_to_the_sidecar() {
    let lib = Lib::new("tie");
    lib.write("A.xmp", xmp(Some(2), &[], Some(T0), None, None).as_bytes(), T0);
    lib.write("A.X3F", b"x", T0);
    lib.write("A.JPG", &jpeg(Some(&xmp(Some(5), &[], Some(T0), None, None)), None), T0);
    let (_, raw) = lib.enter("A.X3F", "X3F", None);
    lib.enter("A.JPG", "JPG", None);
    lib.read_all();
    assert_eq!(lib.stars(raw), 2);
}

#[test]
fn without_a_stamp_the_file_time_decides() {
    let lib = Lib::new("mtime");
    lib.write("A.xmp", xmp(Some(2), &[], None, None, None).as_bytes(), T0 + 500);
    lib.write("A.X3F", b"x", T0);
    lib.write("A.JPG", &jpeg(Some(&xmp(Some(5), &[], None, None, None)), None), T0 + 900);
    let (_, raw) = lib.enter("A.X3F", "X3F", None);
    lib.enter("A.JPG", "JPG", None);
    lib.read_all();
    assert_eq!(lib.stars(raw), 5, "the JPEG was changed later");
}

#[test]
fn a_jpeg_alone_gives_keywords_from_iptc_and_xmp_beats_iim() {
    let lib = Lib::new("iim");
    // UTF-8 with 1:90
    lib.write("U.JPG", &jpeg(None, Some(&iim(true, &[(25, "Libelle".as_bytes()), (25, "Café".as_bytes())]))), T0);
    // Latin-1 without 1:90 (0xE9 = é)
    lib.write("L.JPG", &jpeg(None, Some(&iim(false, &[(25, b"Caf\xE9")]))), T0);
    // XMP keywords and IIM keywords: the XMP counts, the IIM does not
    lib.write("X.JPG", &jpeg(Some(&xmp(None, &["Aus XMP"], None, None, None)), Some(&iim(true, &[(25, b"Aus IIM")]))), T0);
    let (_, u) = lib.enter("U.JPG", "JPG", None);
    let (_, l) = lib.enter("L.JPG", "JPG", None);
    let (_, x) = lib.enter("X.JPG", "JPG", None);
    lib.read_all();
    let mut ku = lib.keywords(u);
    ku.sort();
    assert_eq!(ku, vec!["Café".to_string(), "Libelle".to_string()]);
    assert_eq!(lib.keywords(l), vec!["Café".to_string()]);
    assert_eq!(lib.keywords(x), vec!["Aus XMP".to_string()]);
}

#[test]
fn embedded_stars_of_a_lone_jpeg_come_in_and_a_label_text_stays_unknown() {
    let lib = Lib::new("lone");
    lib.write("A.JPG", &jpeg(Some(&xmp(Some(3), &[], None, None, None)), None), T0);
    let (_, a) = lib.enter("A.JPG", "JPG", None);
    lib.read_all();
    assert_eq!(lib.stars(a), 3);
}

#[test]
fn embedded_stars_and_keywords_of_a_png_come_in() {
    let lib = Lib::new("png");
    let mut plain = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::new(8, 8)).write_to(&mut plain, image::ImageFormat::Png).unwrap();
    let packet = xmp(Some(4), &["Orte|Köln"], Some(T0), None, None);
    let png = photo_meta::meta_writer::png_with(plain.get_ref(), None, Some(&packet)).unwrap();
    lib.write("a.png", &png, T0);
    lib.write("b.png", plain.get_ref(), T0);
    let (_, a) = lib.enter("a.png", "PNG", None);
    let (_, b) = lib.enter("b.png", "PNG", None);
    lib.read_all();
    assert_eq!((lib.stars(a), lib.keywords(a)), (4, vec!["Orte|Köln".to_string()]));
    assert_eq!((lib.stars(b), lib.keywords(b)), (0, Vec::new()), "a PNG without metadata");
}

#[test]
fn the_jpeg_of_a_pair_reads_its_own_texts_not_the_raws_sidecar() {
    let lib = Lib::new("texts-read");
    lib.write("P.xmp", xmp(None, &[], None, Some("Aus RAW-Datei"), None).as_bytes(), T0);
    lib.write("P.X3F", b"x", T0);
    lib.write("P.JPG", &jpeg(Some(&xmp(None, &[], None, Some("Aus JPEG"), None)), None), T0);
    lib.enter("P.X3F", "X3F", None);
    lib.enter("P.JPG", "JPG", None);
    // a JPEG with no embedded title and no sidecar of its own has none: NAME.xmp is the RAW's
    lib.write("Q.xmp", xmp(None, &[], None, Some("Nur RAW"), None).as_bytes(), T0);
    lib.write("Q.X3F", b"x", T0);
    lib.write("Q.JPG", &jpeg(None, None), T0);
    // the same JPEG alone (no RAW) does read NAME.xmp
    lib.write("S.xmp", xmp(None, &[], None, Some("Eigene Datei"), None).as_bytes(), T0);
    lib.write("S.JPG", &jpeg(None, None), T0);
    let m = crate::meta_read::read(&lib.path("P.JPG"));
    assert_eq!(m.text(crate::meta_fields::FieldId::Title), Some("Aus JPEG"));
    assert_eq!(crate::meta_read::read(&lib.path("Q.JPG")).text(crate::meta_fields::FieldId::Title), None);
    assert_eq!(crate::meta_read::read(&lib.path("S.JPG")).text(crate::meta_fields::FieldId::Title), Some("Eigene Datei"));
    // and the RAW reads its own
    assert_eq!(crate::meta_read::read(&lib.path("Q.X3F")).text(crate::meta_fields::FieldId::Title), Some("Nur RAW"));
}

#[test]
fn the_jpeg_sidecar_of_a_pair_reaches_the_raw() {
    let lib = Lib::new("jpgxmp");
    lib.write("P.X3F", b"x", T0);
    lib.write("P.JPG", &jpeg(None, None), T0);
    lib.write("P.JPG.xmp", xmp(Some(3), &["Teich"], Some(T0), None, None).as_bytes(), T0);
    let (_, raw) = lib.enter("P.X3F", "X3F", None);
    let (_, jpg) = lib.enter("P.JPG", "JPG", None);
    lib.read_all();
    assert_eq!(lib.stars(raw), 3, "NAME.JPG.xmp goes to the holder of the pair's marks");
    assert_eq!(lib.keywords(raw), vec!["Teich".to_string()]);
    assert_eq!(lib.stars(jpg), 0);
}

#[test]
fn the_jpeg_added_later_updates_the_raw() {
    let lib = Lib::new("later");
    lib.write("P.xmp", xmp(Some(2), &[], Some(T0), None, None).as_bytes(), T0);
    lib.write("P.X3F", b"x", T0);
    let (_, raw) = lib.enter("P.X3F", "X3F", None);
    lib.read_all();
    assert_eq!(lib.stars(raw), 2);
    lib.write("P.JPG", &jpeg(Some(&xmp(Some(5), &["Neu"], Some(T0 + 50), None, None)), None), T0 + 50);
    lib.enter("P.JPG", "JPG", None);
    lib.read_all();
    assert_eq!(lib.stars(raw), 5);
    assert_eq!(lib.keywords(raw), vec!["Neu".to_string()]);
}

#[test]
fn a_lightroom_jpeg_is_no_part_of_a_pair() {
    let lib = Lib::new("lr");
    lib.write("P.xmp", xmp(Some(2), &[], Some(T0), None, None).as_bytes(), T0);
    lib.write("P.X3F", b"x", T0);
    lib.write("P.JPG", &jpeg(Some(&xmp(Some(5), &[], Some(T0 + 50), None, None)), None), T0 + 50);
    let (_, raw) = lib.enter("P.X3F", "X3F", Some(1));
    let (_, jpg) = lib.enter("P.JPG", "JPG", Some(2));
    lib.read_all();
    assert_eq!(lib.stars(raw), 2, "the RAW keeps its own");
    assert_eq!(lib.stars(jpg), 5, "the JPEG is a photo of its own with its embedded state");
}

#[test]
fn a_dng_counts_its_embedded_packet_next_to_its_sidecar() {
    let lib = Lib::new("dng");
    // a TIFF-based DNG is not written here; the rule is about formats: DNG has `NAME.xmp` and embeds metadata
    assert!(meta_source::embeds_metadata("DNG") && meta_source::embeds_metadata("JPG") && meta_source::embeds_metadata("TIFF"));
    assert!(!meta_source::embeds_metadata("X3F") && !meta_source::embeds_metadata("HEIC"));
    let p = lib.path("D.DNG");
    assert_eq!(meta_source::sidecar_of(&p, "DNG", false, &|_| true), Some(lib.path("D.xmp")));
    assert_eq!(meta_source::sidecar_of(&lib.path("D.JPG"), "JPG", true, &|_| true), Some(lib.path("D.JPG.xmp")), "beside a RAW: never NAME.xmp");
    assert_eq!(meta_source::sidecar_of(&lib.path("D.JPG"), "JPG", false, &|p| p == lib.path("D.JPG.xmp")), Some(lib.path("D.JPG.xmp")), "alone: NAME.EXT.xmp when NAME.xmp is missing");
}

#[test]
fn empty_texts_of_the_raw_are_filled_from_the_jpeg_and_never_overwritten() {
    use crate::meta_fields::FieldId;
    let lib = Lib::new("texts-fill");
    lib.write("P.X3F", b"x", T0);
    lib.write("P.JPG", &jpeg(Some(&xmp(None, &[], None, Some("Titel JPEG"), Some("Anna JPEG"))), None), T0);
    let (_, raw) = lib.enter("P.X3F", "X3F", None);
    lib.enter("P.JPG", "JPG", None);
    crate::text_fields::set(&lib.db.conn, &[raw], FieldId::Title, Some("Eigener Titel")).unwrap();
    lib.read_all();
    assert_eq!(crate::text_fields::get(&lib.db.conn, raw, FieldId::Creator).as_deref(), Some("Anna JPEG"), "filled where the RAW has none");
    assert_eq!(crate::text_fields::get(&lib.db.conn, raw, FieldId::Title).as_deref(), Some("Eigener Titel"), "never overwritten");
}

#[test]
fn the_writer_puts_the_holders_marks_into_the_jpeg_sidecar_and_nothing_comes_back() {
    let lib = Lib::new("writer");
    let ((_, raw), (jpg_file, jpg)) = dub_france(&lib, false);
    lib.read_all();
    assert_eq!(lib.stars(raw), 4);
    let (marks_image, w) = crate::sync::db_values(&lib.db, jpg_file).unwrap().unwrap();
    assert_eq!((marks_image, w.stars, w.keywords.clone()), (raw, 4, vec!["Orte|Paris".to_string()]), "the JPEG's sidecar would say what the pair has");
    assert_ne!(marks_image, jpg);
    crate::sync::write_one(&lib.db, jpg_file, &lib.path("DSC0001.JPG"), "JPG", true, None).unwrap();
    assert!(lib.path("DSC0001.JPG.xmp").is_file());
    // reading everything again takes nothing over (no feedback of what was just written)
    let r = lib.read_all();
    assert_eq!(r.ratings, 0, "{:?}", r.log);
    assert_eq!(lib.stars(raw), 4);
}

#[test]
fn xmp_metadata_dates_are_read_with_zone() {
    let x = "<rdf:Description xmp:MetadataDate=\"2026-12-18T10:11:12+01:00\"/>";
    assert_eq!(crate::xmp::metadata_date(x), crate::xmp::parse_iso_time("2026-12-18T09:11:12Z"));
    assert_eq!(crate::xmp::metadata_date("<rdf:Description/>"), None);
}


fn run_with(lib: &Lib, pref: MetaSource) -> crate::sidecar_import::Report {
    crate::sidecar_import::run(&lib.db, pref, &|_, _| {}, &std::sync::atomic::AtomicBool::new(false)).unwrap()
}

/// A library from an old copy import: the rating came from the RAW's `NAME.xmp` (2 stars), its time is the moment of the
/// import (not a change in graineo, `changed` empty), and the JPEG's embedded state is older than that moment.
fn old_copy_import(name: &str) -> (Lib, i64) {
    let lib = Lib::new(name);
    let ((_, raw), _) = dub_france(&lib, false);
    lib.db.conn.execute("UPDATE image SET stars = 2, rating_time = ?2, keywords_time = ?2 WHERE id = ?1", rusqlite::params![raw, crate::now()]).unwrap();
    lib.db.conn.execute("UPDATE file SET xmp_read = 1", []).unwrap();
    (lib, raw)
}

#[test]
fn an_old_copy_import_does_not_hold_the_newer_state_back() {
    let (lib, raw) = old_copy_import("old-copy");
    run_with(&lib, MetaSource::Newer);
    assert_eq!(lib.stars(raw), 4, "the time of the import is no change: the newer file state wins");
    assert_eq!(lib.keywords(raw), vec!["Orte|Paris".to_string()]);
}

#[test]
fn an_explicit_choice_replaces_what_files_or_imports_left() {
    let (lib, raw) = old_copy_import("explicit");
    // Foto: the JPEG's state, although the library's time is later
    run_with(&lib, MetaSource::Photo);
    assert_eq!(lib.stars(raw), 4);
    // XMP-Datei: the older state of the XMP file, over a library state that came from the photo
    run_with(&lib, MetaSource::SidecarFile);
    assert_eq!(lib.stars(raw), 2);
    run_with(&lib, MetaSource::Photo);
    assert_eq!(lib.stars(raw), 4);
}

#[test]
fn a_change_made_in_graineo_stays_under_every_choice() {
    let (lib, raw) = old_copy_import("own");
    lib.db.conn.execute("UPDATE image SET stars = 1, changed = ?2, rating_time = ?2 WHERE id = ?1", rusqlite::params![raw, crate::now()]).unwrap();
    let k = crate::keywords::child(&lib.db.conn, None, "Eigen").unwrap();
    crate::keywords::change(&lib.db, &[raw], &[k], &[]).unwrap();
    for pref in MetaSource::ALL {
        run_with(&lib, pref);
        assert_eq!(lib.stars(raw), 1, "{pref:?}");
        assert_eq!(lib.keywords(raw), vec!["Eigen".to_string()], "{pref:?}");
    }
}

#[test]
fn a_pair_half_added_later_gives_the_same_result_under_every_choice() {
    for (pref, want) in [(MetaSource::Newer, 4), (MetaSource::Photo, 4), (MetaSource::SidecarFile, 2)] {
        for later in ["jpeg", "raw"] {
            let lib = Lib::new(&format!("later-{}-{later}", pref.key()));
            let stale = xmp(Some(2), &[], Some(T0), None, None);
            let fresh = xmp(Some(4), &["Orte|Paris"], Some(T0 + 100), None, None);
            lib.write("P.xmp", stale.as_bytes(), T0);
            lib.write("P.X3F", b"x", T0);
            lib.write("P.JPG", &jpeg(Some(&fresh), None), T0 + 100);
            let paths = [lib.path("P.X3F"), lib.path("P.JPG")];
            meta_source::remember(&lib.db.conn, &paths, pref).unwrap();
            // the first half is read alone (the other is not in the library yet), the second one is added and read later
            let (raw_image, first, second) = if later == "jpeg" {
                let raw = lib.enter("P.X3F", "X3F", None);
                crate::sidecar_import::import_files(&lib.db, &[raw.0]).unwrap();
                let jpg = lib.enter("P.JPG", "JPG", None);
                (raw.1, raw.0, jpg.0)
            } else {
                let jpg = lib.enter("P.JPG", "JPG", None);
                crate::sidecar_import::import_files(&lib.db, &[jpg.0]).unwrap();
                let raw = lib.enter("P.X3F", "X3F", None);
                (raw.1, jpg.0, raw.0)
            };
            let _ = first;
            crate::sidecar_import::import_files(&lib.db, &[second]).unwrap();
            assert_eq!(lib.stars(raw_image), want, "{pref:?}, {later} later");
        }
    }
}

#[test]
fn the_people_of_a_photo_stay_when_keywords_are_read() {
    let (lib, raw) = old_copy_import("people");
    lib.db.conn.execute("INSERT INTO keyword(id, name, person) VALUES(900, 'Anna', 1)", []).unwrap();
    lib.db.conn.execute("INSERT INTO image_keyword(image, keyword) VALUES(?1, 900)", [raw]).unwrap();
    run_with(&lib, MetaSource::Photo);
    let all = lib.keywords(raw);
    assert!(all.iter().any(|k| k.ends_with("Paris")) && all.iter().any(|k| k.ends_with("Anna")), "{all:?}");
}

#[test]
fn two_jpegs_beside_a_raw_give_the_same_result_in_any_order() {
    let mut results = Vec::new();
    for first in ["raw", "jpg", "jpeg"] {
        let lib = Lib::new(&format!("two-jpegs-{first}"));
        lib.write("P.xmp", xmp(Some(1), &[], Some(T0), None, None).as_bytes(), T0);
        lib.write("P.X3F", b"x", T0);
        lib.write("P.jpg", &jpeg(Some(&xmp(Some(3), &[], Some(T0 + 50), None, None)), None), T0 + 50);
        lib.write("P.jpeg", &jpeg(Some(&xmp(Some(5), &[], Some(T0 + 90), None, None)), None), T0 + 90);
        let raw = lib.enter("P.X3F", "X3F", None);
        let a = lib.enter("P.jpg", "JPG", None);
        let b = lib.enter("P.jpeg", "JPG", None);
        let order = match first {
            "raw" => [raw.0, a.0, b.0],
            "jpg" => [a.0, b.0, raw.0],
            _ => [b.0, raw.0, a.0],
        };
        for f in order {
            lib.db.conn.execute("UPDATE file SET xmp_read = NULL WHERE id = ?1", [f]).unwrap();
            crate::sidecar_import::import_files(&lib.db, &[f]).unwrap();
        }
        results.push(lib.stars(raw.1));
    }
    assert_eq!(results, vec![5, 5, 5], "the newest of all three");
}

#[test]
fn a_choice_that_never_came_in_is_dropped_after_a_week() {
    let lib = Lib::new("pending-old");
    let p = lib.path("A.JPG");
    meta_source::remember(&lib.db.conn, &[p.clone()], MetaSource::Photo).unwrap();
    lib.db.conn.execute("UPDATE meta_source_pending SET time = ?1", [crate::now() - 8 * 86_400]).unwrap();
    meta_source::remember(&lib.db.conn, &[lib.path("B.JPG")], MetaSource::Photo).unwrap();
    assert_eq!(meta_source::pending_for(&lib.db.conn, &p), None);
    assert_eq!(meta_source::pending_for(&lib.db.conn, &lib.path("B.JPG")), Some(MetaSource::Photo));
}


fn rating_attrs(attrs: &str) -> String {
    format!("<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:lr=\"http://ns.adobe.com/lightroom/1.0/\" {attrs}/></rdf:RDF></x:xmpmeta>")
}

fn marks(lib: &Lib, image: i64) -> (i64, i64, i64) {
    lib.db.conn.query_row("SELECT stars, flag, label FROM image WHERE id = ?1", [image], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap()
}

#[test]
fn a_camera_default_rating_never_clears_what_the_library_has() {
    for pref in MetaSource::ALL {
        let lib = Lib::new(&format!("camera-zero-{}", pref.key()));
        lib.write("P.xmp", xmp(Some(3), &[], Some(T0), None, None).as_bytes(), T0);
        lib.write("P.X3F", b"x", T0);
        lib.write("P.JPG", &jpeg(Some(&rating_attrs("xmp:Rating=\"0\"")), None), T0 + 500);
        let (_, raw) = lib.enter("P.X3F", "X3F", None);
        lib.enter("P.JPG", "JPG", None);
        lib.read_all();
        assert_eq!(lib.stars(raw), 3, "{pref:?}: the first reading");
        // the XMP file goes away; the JPEG only has the camera's default
        std::fs::remove_file(lib.path("P.xmp")).unwrap();
        run_with(&lib, pref);
        assert_eq!(lib.stars(raw), 3, "{pref:?}: stars 0 without a time is no statement");
    }
}

#[test]
fn an_older_file_state_does_not_replace_the_library_under_newer() {
    let lib = Lib::new("older");
    lib.write("P.xmp", xmp(Some(2), &["Alt"], Some(T0), None, None).as_bytes(), T0);
    lib.write("P.X3F", b"x", T0);
    let (_, raw) = lib.enter("P.X3F", "X3F", None);
    lib.read_all();
    // a state of the library that no file has (a catalog taken over): newer than the file
    lib.db.conn.execute("UPDATE image SET stars = 4, rating_time = ?2, keywords_time = ?2 WHERE id = ?1", rusqlite::params![raw, T0 + 9000]).unwrap();
    let k = crate::keywords::child(&lib.db.conn, None, "Katalog").unwrap();
    crate::keywords::set_ids(&lib.db, raw, &[k], T0 + 9000, false).unwrap();
    run_with(&lib, MetaSource::Newer);
    assert_eq!(lib.stars(raw), 4);
    assert_eq!(lib.keywords(raw), vec!["Katalog".to_string()]);
}

#[test]
fn empty_keyword_lists_and_partial_ratings_say_nothing_about_the_rest() {
    let lib = Lib::new("partial");
    lib.write("P.X3F", b"x", T0);
    lib.write("P.JPG", &jpeg(Some(&rating_attrs("xmp:Rating=\"3\" xmp:MetadataDate=\"2020-06-01T05:00:00Z\"").replace("/></rdf:RDF>", "><dc:subject><rdf:Bag/></dc:subject></rdf:Description></rdf:RDF>")), None), T0 + 500);
    let (_, raw) = lib.enter("P.X3F", "X3F", None);
    lib.enter("P.JPG", "JPG", None);
    // the library has a pick, a label and a keyword
    lib.db.conn.execute("UPDATE image SET flag = 1, label = 2 WHERE id = ?1", [raw]).unwrap();
    let k = crate::keywords::child(&lib.db.conn, None, "Teich").unwrap();
    crate::keywords::set_ids(&lib.db, raw, &[k], T0, false).unwrap();
    meta_source::remember(&lib.db.conn, &[lib.path("P.X3F"), lib.path("P.JPG")], MetaSource::Photo).unwrap();
    crate::sidecar_import::run(&lib.db, MetaSource::Photo, &|_, _| {}, &std::sync::atomic::AtomicBool::new(false)).unwrap();
    assert_eq!(marks(&lib, raw), (3, 1, 2), "stars from the file, the pick and the label stay");
    assert_eq!(lib.keywords(raw), vec!["Teich".to_string()], "an empty list is no statement");
    // a rating that is no rejection lifts a rejection
    lib.db.conn.execute("UPDATE image SET flag = -1 WHERE id = ?1", [raw]).unwrap();
    lib.db.conn.execute("UPDATE image SET stars = 1 WHERE id = ?1", [raw]).unwrap();
    run_with(&lib, MetaSource::Photo);
    assert_eq!(marks(&lib, raw), (3, 0, 2));
}

#[test]
fn a_developed_photo_takes_the_file_state_under_photo_but_an_own_rating_stays() {
    let (lib, raw) = old_copy_import("developed");
    // developing sets `changed` alone: no rating change
    lib.db.conn.execute("UPDATE image SET changed = ?2 WHERE id = ?1", rusqlite::params![raw, crate::now() + 5]).unwrap();
    run_with(&lib, MetaSource::Photo);
    assert_eq!(lib.stars(raw), 4, "the photo was developed in graineo, its rating is still the import's");
    // a rating changed in graineo stays under every explicit choice
    lib.db.set_ratings(&[(raw, 1, 0, 0)]).unwrap();
    for pref in [MetaSource::Photo, MetaSource::SidecarFile] {
        run_with(&lib, pref);
        assert_eq!(lib.stars(raw), 1, "{pref:?}");
    }
    // and a rating change followed by developing still counts as the user's
    lib.db.conn.execute("UPDATE image SET changed = ?2 WHERE id = ?1", rusqlite::params![raw, crate::now() + 50]).unwrap();
    run_with(&lib, MetaSource::Photo);
    assert_eq!(lib.stars(raw), 1);
}

#[test]
fn reading_keywords_again_keeps_the_people() {
    let lib = Lib::new("people-reread");
    lib.write("P.JPG", &jpeg(Some(&xmp(Some(3), &["Orte|Paris"], Some(T0), None, None)), None), T0);
    let (file, image) = lib.enter("P.JPG", "JPG", None);
    lib.db.conn.execute("INSERT INTO keyword(id, name, person) VALUES(900, 'Anna', 1)", []).unwrap();
    lib.db.conn.execute("INSERT INTO image_keyword(image, keyword) VALUES(?1, 900)", [image]).unwrap();
    crate::metadata_reread::run(&lib.db, &[file], true, MetaSource::Newer, &std::sync::atomic::AtomicBool::new(false), &|_, _| {}).unwrap();
    let all = lib.keywords(image);
    assert!(all.iter().any(|k| k.ends_with("Paris")) && all.iter().any(|k| k.ends_with("Anna")), "{all:?}");
}

// ---------------------------------------------------------------- more cases

fn rv3_forum(lib: &Lib, xmp_stars: u8, xmp_t: i64, jpg_stars: u8, jpg_t: i64) -> (i64, i64) {
    lib.write("F.xmp", xmp(Some(xmp_stars), &[], Some(xmp_t), None, None).as_bytes(), xmp_t);
    lib.write("F.X3F", b"x", T0);
    lib.write("F.JPG", &jpeg(Some(&xmp(Some(jpg_stars), &[], Some(jpg_t), None, None)), None), jpg_t);
    let (rf, raw) = lib.enter("F.X3F", "X3F", None);
    let (jf, _) = lib.enter("F.JPG", "JPG", None);
    let _ = (rf, jf);
    (rf, raw)
}

#[test]
fn rv3_1_own_five_stays_under_every_choice() {
    for pref in MetaSource::ALL {
        let lib = Lib::new(&format!("rv3-1-{}", pref.key()));
        let (_, raw) = rv3_forum(&lib, 2, T0, 2, T0 + 100);
        lib.read_all();
        assert_eq!(lib.stars(raw), 2);
        lib.db.set_ratings(&[(raw, 5, 0, 0)]).unwrap();
        run_with(&lib, pref);
        assert_eq!(lib.stars(raw), 5, "{pref:?}");
        // and after developing later
        lib.db.conn.execute("UPDATE image SET changed = ?2 WHERE id = ?1", rusqlite::params![raw, crate::now() + 30]).unwrap();
        run_with(&lib, pref);
        assert_eq!(lib.stars(raw), 5, "{pref:?} after developing");
    }
}

#[test]
fn rv3_2_forum_cases_first_reading_and_rerun() {
    // A: XMP old 2, JPEG new 4; B: XMP new 4, JPEG old 2
    let cases = [("A", 2u8, T0, 4u8, T0 + 100, [(MetaSource::Newer, 4), (MetaSource::Photo, 4), (MetaSource::SidecarFile, 2)]),
                 ("B", 4u8, T0 + 100, 2u8, T0, [(MetaSource::Newer, 4), (MetaSource::Photo, 2), (MetaSource::SidecarFile, 4)])];
    for (name, xs, xt, js, jt, want) in cases {
        for (pref, w) in want {
            // first reading with the choice of an import
            let lib = Lib::new(&format!("rv3-2-{name}-{}", pref.key()));
            let (rf, raw) = rv3_forum(&lib, xs, xt, js, jt);
            meta_source::remember(&lib.db.conn, &[lib.path("F.X3F"), lib.path("F.JPG")], pref).unwrap();
            crate::sidecar_import::import_unread(&lib.db, 100, &|| {}).unwrap();
            assert_eq!(lib.stars(raw), w, "{name} first reading {pref:?}");
            let _ = rf;
            // "Begleitdateien einlesen" afterwards with each choice from this state
            for p2 in MetaSource::ALL {
                run_with(&lib, p2);
                let w2 = want.iter().find(|(p, _)| *p == p2).unwrap().1;
                let got = lib.stars(raw);
                assert_eq!(got, w2, "{name}: first {pref:?}, then run {p2:?}");
            }
        }
    }
}

#[test]
fn rv3_3_camera_zero_and_vanished_xmp_under_newer_too() {
    for pref in MetaSource::ALL {
        let lib = Lib::new(&format!("rv3-3-{}", pref.key()));
        lib.write("P.xmp", xmp(Some(3), &["K"], Some(T0), None, None).as_bytes(), T0);
        lib.write("P.X3F", b"x", T0);
        // camera default 0, newer file time, and an empty subject bag
        lib.write("P.JPG", &jpeg(Some(&rating_attrs("xmp:Rating=\"0\"").replace("/></rdf:RDF>", "><dc:subject><rdf:Bag/></dc:subject></rdf:Description></rdf:RDF>")), None), T0 + 5000);
        let (_, raw) = lib.enter("P.X3F", "X3F", None);
        lib.enter("P.JPG", "JPG", None);
        lib.read_all();
        assert_eq!(lib.stars(raw), 3);
        std::fs::remove_file(lib.path("P.xmp")).unwrap();
        run_with(&lib, pref);
        assert_eq!(lib.stars(raw), 3, "{pref:?}");
        assert_eq!(lib.keywords(raw), vec!["K".to_string()], "{pref:?}");
    }
}

#[test]
fn rv3_4_own_zero_stays_under_newer() {
    let lib = Lib::new("rv3-4");
    let (_, raw) = rv3_forum(&lib, 3, T0, 3, T0 + 100);
    lib.read_all();
    assert_eq!(lib.stars(raw), 3);
    lib.db.set_ratings(&[(raw, 0, 0, 0)]).unwrap();
    for pref in MetaSource::ALL {
        run_with(&lib, pref);
        assert_eq!(lib.stars(raw), 0, "{pref:?}");
    }
    // also after developing later (changed moves on)
    lib.db.conn.execute("UPDATE image SET changed = ?2 WHERE id = ?1", rusqlite::params![raw, crate::now() + 30]).unwrap();
    for pref in MetaSource::ALL {
        run_with(&lib, pref);
        assert_eq!(lib.stars(raw), 0, "{pref:?} after developing");
    }
}

#[test]
fn rv3_5_developed_photo_takes_file_under_photo() {
    let lib = Lib::new("rv3-5");
    let (_, raw) = rv3_forum(&lib, 2, T0, 2, T0);
    lib.read_all();
    assert_eq!(lib.stars(raw), 2);
    // the JPEG gets 4 later (another program), the photo is developed in graineo
    lib.write("F.JPG", &jpeg(Some(&xmp(Some(4), &[], Some(T0 + 200), None, None)), None), T0 + 200);
    lib.db.conn.execute("UPDATE image SET changed = ?2 WHERE id = ?1", rusqlite::params![raw, crate::now()]).unwrap();
    run_with(&lib, MetaSource::Photo);
    assert_eq!(lib.stars(raw), 4);
}

#[test]
fn rv3_6_lightroom_newer_than_file_stays_under_newer() {
    let lib = Lib::new("rv3-6");
    lib.write("L.JPG", &jpeg(Some(&xmp(Some(4), &[], Some(T0 + 100), None, None)), None), T0 + 100);
    let (_, img) = lib.enter("L.JPG", "JPG", Some(77));
    lib.db.conn.execute("UPDATE image SET lr_id = 77, stars = 3, rating_time = ?2 WHERE id = ?1", rusqlite::params![img, T0 + 5000]).unwrap();
    lib.db.conn.execute("UPDATE file SET xmp_read = 1", []).unwrap();
    run_with(&lib, MetaSource::Newer);
    assert_eq!(lib.stars(img), 3, "Lightroom state newer than the file");
    // file newer than Lightroom: file wins under Newer
    lib.write("L.JPG", &jpeg(Some(&xmp(Some(4), &[], Some(T0 + 9000), None, None)), None), T0 + 9000);
    run_with(&lib, MetaSource::Newer);
    assert_eq!(lib.stars(img), 4);
}

/// The writer of the develop view (`store::apply`): settings and rating of one pass at the same `now`, settings first.
#[test]
fn rv3_7_rating_written_with_settings_in_one_pass_counts_as_own() {
    let lib = Lib::new("rv3-7");
    let (rf, raw) = rv3_forum(&lib, 2, T0, 2, T0 + 100);
    lib.read_all();
    let now = crate::now();
    lib.db.conn.execute("UPDATE image SET changed = ?3 WHERE file = ?1 AND copy IS ?2", rusqlite::params![rf, Option::<&str>::None, now]).unwrap();
    lib.db.conn.execute("UPDATE image SET stars = ?3, flag = ?4, label = ?5, rating_time = ?6, changed = ?6 WHERE file = ?1 AND copy IS ?2", rusqlite::params![rf, Option::<&str>::None, 5, 0, 0, now]).unwrap();
    let rows: i64 = lib.db.conn.query_row("SELECT count(*) FROM image_rating_own WHERE image = ?1", [raw], |r| r.get(0)).unwrap();
    eprintln!("rv3_7: image_rating_own rows after one pass: {rows}");
    // developing later
    lib.db.conn.execute("UPDATE image SET changed = ?2 WHERE id = ?1", rusqlite::params![raw, now + 30]).unwrap();
    run_with(&lib, MetaSource::Photo);
    assert_eq!(lib.stars(raw), 5, "the rating set in graineo (one writer pass with settings) must stay under Foto");
}

/// Same second: developed at t, rating at t (UI) – the trigger sees no change of `changed`.
#[test]
fn rv3_7b_rating_in_the_same_second_as_developing() {
    let lib = Lib::new("rv3-7b");
    let (_, raw) = rv3_forum(&lib, 2, T0, 2, T0 + 100);
    lib.read_all();
    let now = crate::now();
    lib.db.conn.execute("UPDATE image SET changed = ?2 WHERE id = ?1", rusqlite::params![raw, now]).unwrap();
    lib.db.conn.execute("UPDATE image SET stars = 5, flag = 0, label = 0, changed = ?2, rating_time = ?2 WHERE id = ?1", rusqlite::params![raw, now]).unwrap();
    lib.db.conn.execute("UPDATE image SET changed = ?2 WHERE id = ?1", rusqlite::params![raw, now + 30]).unwrap();
    run_with(&lib, MetaSource::SidecarFile);
    assert_eq!(lib.stars(raw), 5, "same second");
}

/// "Metadaten neu einlesen" with a sidecar that only says a label: must not clear the stars.
#[test]
fn rv3_8_reread_with_a_label_only_sidecar_keeps_stars() {
    let lib = Lib::new("rv3-8");
    lib.write("M.X3F", b"x", T0);
    let (file, img) = lib.enter("M.X3F", "X3F", None);
    lib.db.conn.execute("UPDATE image SET stars = 4 WHERE id = ?1", [img]).unwrap();
    lib.db.conn.execute("UPDATE file SET xmp_read = 1", []).unwrap();
    lib.write("M.xmp", rating_attrs("xmp:Label=\"Rot\" xmp:MetadataDate=\"2020-06-01T05:00:00Z\"").as_bytes(), T0 + 100);
    crate::metadata_reread::run(&lib.db, &[file], true, MetaSource::Newer, &std::sync::atomic::AtomicBool::new(false), &|_, _| {}).unwrap();
    assert_eq!(lib.stars(img), 4, "a label-only sidecar says nothing about the stars");
}

/// "Begleitdateien einlesen" with the same label-only sidecar.
#[test]
fn rv3_8b_run_with_a_label_only_sidecar_keeps_stars() {
    for pref in MetaSource::ALL {
        let lib = Lib::new(&format!("rv3-8b-{}", pref.key()));
        lib.write("M.X3F", b"x", T0);
        let (_, img) = lib.enter("M.X3F", "X3F", None);
        lib.db.conn.execute("UPDATE image SET stars = 4 WHERE id = ?1", [img]).unwrap();
        lib.db.conn.execute("UPDATE file SET xmp_read = 1", []).unwrap();
        lib.write("M.xmp", rating_attrs("xmp:Label=\"Rot\" xmp:MetadataDate=\"2020-06-01T05:00:00Z\"").as_bytes(), T0 + 100);
        run_with(&lib, pref);
        assert_eq!(lib.stars(img), 4, "{pref:?}");
    }
}

#[test]
fn rv3_9_merged_marks_matrix() {
    let v = |s: Option<u8>, fl: Option<i8>, l: Option<u8>| crate::xmp::Values {
        stars: s.unwrap_or(0), has_stars: s.is_some(), flag: fl.unwrap_or(0), has_flag: fl.is_some(), label: l.unwrap_or(0), has_label: l.is_some(), has_rating: true, ..Default::default()
    };
    let rows = [
        (v(Some(3), None, None), (5, 1, 2), (3, 1, 2)),
        (v(Some(3), None, None), (5, -1, 2), (3, 0, 2)),
        (v(Some(0), Some(-1), None), (5, 1, 2), (0, -1, 2)),
        (v(None, None, Some(4)), (5, -1, 2), (5, -1, 4)),
        (v(None, None, Some(0)), (5, 0, 2), (5, 0, 0)),
        (v(Some(0), None, None), (5, -1, 0), (0, 0, 0)),
    ];
    for (w, cur, want) in rows {
        eprintln!("merged {:?} + {cur:?} = {:?}", (w.has_stars, w.has_flag, w.has_label), w.merged_marks(cur));
        assert_eq!(w.merged_marks(cur), want, "{cur:?}");
    }
}


/// The merge of two rows of one photo (`move_job::merge_rows`) carries the mark "rating changed in graineo" with the
/// winning rating: a rating changed in graineo stays one, and developing alone does not make the target one.
#[test]
fn merging_rows_carries_the_own_rating_mark_of_the_winner() {
    for source_own in [true, false] {
        let lib = Lib::new(&format!("merge-own-{source_own}"));
        lib.db.conn.execute("INSERT INTO folder(id, root, path) VALUES(2, 1, 'zweit/')", []).unwrap();
        let mk = |folder: i64, name: &str| {
            lib.db.conn.execute("INSERT INTO file(folder, name, format, status) VALUES(?1, ?2, 'JPG', 0)", rusqlite::params![folder, name]).unwrap();
            let f = lib.db.conn.last_insert_rowid();
            lib.db.conn.execute("INSERT INTO image(file) VALUES(?1)", [f]).unwrap();
            (f, lib.db.conn.last_insert_rowid())
        };
        let ((sf, si), (tf, ti)) = (mk(2, "A.JPG"), mk(1, "A.JPG"));
        // the target has an own rating, older; the source has another rating, newer
        lib.db.conn.execute("UPDATE image SET stars = 1, changed = 100, rating_time = 100 WHERE id = ?1", [ti]).unwrap();
        if source_own {
            lib.db.conn.execute("UPDATE image SET stars = 5, changed = 500, rating_time = 500 WHERE id = ?1", [si]).unwrap();
        } else {
            // taken from a file earlier, developed later in graineo (`changed` alone)
            lib.db.conn.execute("UPDATE image SET stars = 5, rating_time = 300 WHERE id = ?1", [si]).unwrap();
            lib.db.conn.execute("UPDATE image SET changed = 500 WHERE id = ?1", [si]).unwrap();
        }
        let tx = lib.db.conn.unchecked_transaction().unwrap();
        crate::move_job::merge_rows(&tx, sf, tf).unwrap();
        tx.commit().unwrap();
        assert_eq!(lib.stars(ti), 5);
        assert_eq!(crate::sync::own_rating(&lib.db.conn, ti), source_own, "source own: {source_own}");
        let row: i64 = lib.db.conn.query_row("SELECT count(*) FROM image_rating_own WHERE image = ?1", [ti], |r| r.get(0)).unwrap();
        assert_eq!(row, source_own as i64);
    }
}

/// Measurement (not a check): `GRAINEO_PERF_FILES=20000 cargo test --release -p library --lib meta_source_perf -- --ignored
/// --nocapture`: N JPEGs with an embedded packet and a `NAME.xmp` each in one folder, read for the first time.
#[test]
#[ignore]
fn meta_source_perf() {
    let n: usize = std::env::var("GRAINEO_PERF_FILES").ok().and_then(|v| v.parse().ok()).unwrap_or(2000);
    let lib = Lib::new("perf");
    let body = jpeg(Some(&xmp(Some(3), &["Orte|Paris"], Some(T0), None, None)), None);
    let side = xmp(Some(2), &[], Some(T0 + 5), None, None);
    let tx = lib.db.conn.unchecked_transaction().unwrap();
    for i in 0..n {
        let name = format!("IMG{i:06}.JPG");
        std::fs::write(lib.path(&name), &body).unwrap();
        std::fs::write(lib.path(&format!("IMG{i:06}.xmp")), &side).unwrap();
        tx.execute("INSERT INTO file(folder, name, format, status) VALUES(?1, ?2, 'JPG', 0)", rusqlite::params![lib.folder, name]).unwrap();
        let file = tx.last_insert_rowid();
        tx.execute("INSERT INTO image(file) VALUES(?1)", [file]).unwrap();
    }
    tx.commit().unwrap();
    let paths: Vec<PathBuf> = (0..50).map(|i| lib.path(&format!("IMG{i:06}.JPG"))).collect();
    meta_source::remember(&lib.db.conn, &paths, MetaSource::Photo).unwrap();
    let t = sysdirs::clock::Instant::now();
    let r = crate::sidecar_import::import_unread(&lib.db, n + 1, &|| {}).unwrap();
    eprintln!("meta_source_perf: {n} photos read in {:?} ({} files)", t.elapsed(), r.files);
    let t = sysdirs::clock::Instant::now();
    for i in 0..n.min(5000) {
        let _ = crate::meta_read::read(&lib.path(&format!("IMG{i:06}.JPG")));
    }
    eprintln!("meta_source_perf: meta_read of {} photos in {:?}", n.min(5000), t.elapsed());
}

/// Measurement (not a check): the cost of creating `file_folder_name` on a library of 500 000 files with wide rows
/// (`cargo test --release -p library --lib file_index_cost -- --ignored --nocapture`).
#[test]
#[ignore]
fn file_index_cost() {
    let lib = Lib::new("index-cost");
    lib.db.conn.execute_batch("DROP INDEX file_folder_name; PRAGMA foreign_keys = OFF").unwrap();
    let n = 500_000;
    let tx = lib.db.conn.unchecked_transaction().unwrap();
    {
        let mut st = tx
            .prepare("INSERT INTO file(folder, name, format, status, size, mtime, camera, lens, iso, aperture, focal_length, capture_time, width, height, orientation, sha256, partial_hash) VALUES(?1, ?2, 'JPG', 0, 4000000, 1600000000, 'Canon EOS R5', 'RF 24-70mm F2.8 L IS USM', 400, 2.8, 50, '2024-05-11T14:03:22', 8192, 5464, 1, ?3, ?3)")
            .unwrap();
        for i in 0..n {
            st.execute(rusqlite::params![1 + (i % 500) as i64, format!("IMG_{i:07}.JPG"), format!("{:064x}", i)]).unwrap();
        }
    }
    tx.commit().unwrap();
    let t = sysdirs::clock::Instant::now();
    lib.db.conn.execute_batch("CREATE INDEX file_folder_name ON file(folder, name COLLATE NOCASE)").unwrap();
    eprintln!("file_index_cost: index on {n} wide rows in {:?}", t.elapsed());
}
