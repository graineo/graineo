//! Which file is a photo of Apple Photos? An artificial Photos library (`Photos.sqlite` with the columns read, small
//! coloured pictures) goes through the real sync; the grid's previews, the working copies and the stored previews
//! follow the version Apple Photos shows. Blue = original, red = Apple's full edited version, green = its small one.

use image::{ImageFormat, Rgb, RgbImage};
use library::db::Db;
use std::path::{Path, PathBuf};

const BLUE: [u8; 3] = [0, 0, 220];
const RED: [u8; 3] = [220, 0, 0];
const GREEN: [u8; 3] = [0, 220, 0];

/// The library of this program (the previews of the store belong to it); the tests take turns.
static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Photos {
    dir: PathBuf,
    sql: rusqlite::Connection,
}

impl Photos {
    fn new(tag: &str) -> Photos {
        let dir = std::env::temp_dir().join(format!("graineo-versions-{tag}-{}.photoslibrary", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("database")).unwrap();
        let sql = rusqlite::Connection::open(dir.join("database/Photos.sqlite")).unwrap();
        sql.execute_batch(
            "CREATE TABLE Z_PRIMARYKEY (Z_ENT INTEGER, Z_NAME TEXT);
             INSERT INTO Z_PRIMARYKEY VALUES (3,'Asset'),(32,'GenericAlbum'),(33,'Album');
             CREATE TABLE ZASSET (Z_PK INTEGER PRIMARY KEY, ZUUID TEXT, ZDIRECTORY TEXT, ZFILENAME TEXT, ZDATECREATED REAL, ZWIDTH INTEGER, ZHEIGHT INTEGER, ZKIND INTEGER, ZFAVORITE INTEGER, ZHIDDEN INTEGER, ZTRASHEDSTATE INTEGER, ZADJUSTMENTTIMESTAMP REAL, ZDURATION REAL, ZADJUSTMENTSSTATE INTEGER);
             CREATE TABLE ZADDITIONALASSETATTRIBUTES (ZASSET INTEGER, ZORIGINALFILENAME TEXT, ZTIMEZONEOFFSET INTEGER, ZORIGINALFILESIZE INTEGER, ZORIGINALWIDTH INTEGER, ZORIGINALHEIGHT INTEGER, ZORIGINALORIENTATION INTEGER);
             CREATE TABLE ZEXTENDEDATTRIBUTES (ZASSET INTEGER, ZCAMERAMAKE TEXT, ZCAMERAMODEL TEXT, ZLENSMODEL TEXT);
             CREATE TABLE ZGENERICALBUM (Z_PK INTEGER PRIMARY KEY, ZKIND INTEGER, ZTITLE TEXT, ZTRASHEDSTATE INTEGER);
             CREATE TABLE Z_33ASSETS (Z_33ALBUMS INTEGER, Z_3ASSETS INTEGER, Z_FOK_3ASSETS INTEGER);",
        )
        .unwrap();
        Photos { dir, sql }
    }

    /// A photo of 300 × 200 pixels, unedited, its original on this Mac.
    fn add(&self, uuid: &str, ext: &str) -> PathBuf {
        self.sql.execute("INSERT INTO ZASSET(ZUUID, ZDIRECTORY, ZFILENAME, ZDATECREATED, ZWIDTH, ZHEIGHT, ZKIND, ZFAVORITE, ZHIDDEN, ZTRASHEDSTATE, ZADJUSTMENTSSTATE) VALUES(?1, 'A', ?2, 0, 300, 200, 0, 0, 0, 0, 0)", (uuid, format!("{uuid}.{ext}"))).unwrap();
        let pk = self.sql.last_insert_rowid();
        self.sql.execute("INSERT INTO ZADDITIONALASSETATTRIBUTES VALUES(?1, ?2, 0, 1000, 300, 200, 1)", (pk, format!("IMG_{pk}.{ext}"))).unwrap();
        let p = self.dir.join("originals/A").join(format!("{uuid}.{ext}"));
        picture(&p, BLUE, 300, 200);
        p
    }

    /// Edited in Apple Photos at `time` with this size (300 × 200: colour or light only).
    fn edit(&self, uuid: &str, time: f64, w: u32, h: u32) {
        self.sql.execute("UPDATE ZASSET SET ZADJUSTMENTTIMESTAMP = ?2, ZADJUSTMENTSSTATE = 2, ZWIDTH = ?3, ZHEIGHT = ?4 WHERE ZUUID = ?1", (uuid, time, w, h)).unwrap();
    }

    fn render(&self, uuid: &str) -> PathBuf {
        let p = self.dir.join("resources/renders").join(&uuid[..1]).join(format!("{uuid}_1_201_a.jpeg"));
        picture(&p, RED, 300, 200);
        p
    }

    fn small(&self, uuid: &str) -> PathBuf {
        let p = self.dir.join("resources/derivatives").join(&uuid[..1]).join(format!("{uuid}_1_105_c.jpeg"));
        picture(&p, GREEN, 60, 40);
        p
    }
}

impl Drop for Photos {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn picture(p: &Path, colour: [u8; 3], w: u32, h: u32) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    RgbImage::from_pixel(w, h, Rgb(colour)).save_with_format(p, ImageFormat::Jpeg).unwrap();
}

fn colour_of(img: &RgbImage) -> [u8; 3] {
    let p = img.get_pixel(img.width() / 2, img.height() / 2).0;
    [BLUE, RED, GREEN].into_iter().min_by_key(|c| (0..3).map(|i| (p[i] as i32 - c[i] as i32).pow(2)).sum::<i32>()).unwrap()
}

/// What the grid's preview of this photo shows.
fn grid(p: &Path) -> [u8; 3] {
    colour_of(&library::preview::load(p, "JPG", 512).unwrap().0)
}

fn db() -> Db {
    Db::open(&library::db_path()).unwrap()
}

fn image_of(db: &Db, uuid: &str) -> i64 {
    db.conn.query_row("SELECT b.id FROM image b JOIN file d ON d.id = b.file WHERE d.name LIKE ?1 || '.%' AND b.copy IS NULL", [uuid], |r| r.get(0)).unwrap()
}

#[test]
fn colour_edit_shows_apples_version_and_a_reverted_one_the_original() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let m = Photos::new("colour");
    let (edited, plain) = (m.add("C0000001", "jpg"), m.add("C0000002", "jpg"));
    m.render("C0000001");
    m.edit("C0000001", 1000.0, 300, 200);
    let db = db();
    library::apple_photos::reconcile(&db, &m.dir).unwrap();
    assert_eq!(grid(&edited), RED, "edited in colour only: what Apple Photos shows");
    assert_eq!(grid(&plain), BLUE);
    // "Revert to Original": the time of the edit may stay, the state decides
    m.sql.execute("UPDATE ZASSET SET ZADJUSTMENTSSTATE = 0 WHERE ZUUID = 'C0000001'", []).unwrap();
    library::apple_photos::reconcile(&db, &m.dir).unwrap();
    assert_eq!(grid(&edited), BLUE);
}

/// The stored preview is found by the image, not by the version of the file: an edit in Apple Photos has to remove it.
#[test]
fn an_edit_in_apple_photos_renews_the_stored_preview() {
    use library::preview::store::{Kind, Mark, Space};
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let m = Photos::new("renew");
    m.add("D0000001", "jpg");
    m.add("D0000002", "jpg");
    let db = db();
    library::apple_photos::reconcile(&db, &m.dir).unwrap();
    let store = library::preview::standard_store();
    let images = ["D0000001", "D0000002"].map(|u| image_of(&db, u));
    for i in images {
        store.write(i, Kind::Small, &RgbImage::from_pixel(300, 200, Rgb(BLUE)), &Mark::camera(None), Space::Force);
    }
    m.render("D0000001");
    m.edit("D0000001", 2000.0, 300, 200);
    library::apple_photos::reconcile(&db, &m.dir).unwrap();
    assert_eq!(images.map(|i| store.has(i, Kind::Small)), [false, true], "only the edited one is made again");
}

/// Stands in for PhotoKit: red = the edited version, blue = the original, nothing for identifiers with "NONE".
fn fetch(uuid: &str, wanted: library::apple_originals::Wanted, target: &Path) -> Result<(), String> {
    if uuid.contains("NONE") {
        return Err("not there".into());
    }
    picture(target, if wanted == library::apple_originals::Wanted::Edited { RED } else { BLUE }, 300, 200);
    Ok(())
}

fn colour_of_file(p: &Path) -> [u8; 3] {
    colour_of(&image::load_from_memory(&std::fs::read(p).unwrap()).unwrap().to_rgb8())
}

/// The full edited version is only in iCloud: it is fetched (never the original, never the small one in its place),
/// anew after another edit; until then the small one stands in on screen.
#[test]
fn the_edited_version_is_fetched_in_full_size() {
    use library::apple_versions::{file_of, local};
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    library::apple_originals::set_fetcher(fetch);
    let m = Photos::new("fetch");
    let photo = m.add("E0000001", "jpg");
    let none = m.add("E000NONE", "jpg");
    for (u, time) in [("E0000001", 3000.0), ("E000NONE", 3000.0)] {
        m.small(u);
        m.edit(u, time, 200, 200);
    }
    let db = db();
    library::apple_photos::reconcile(&db, &m.dir).unwrap();
    assert_eq!(local(&photo), None);
    assert_eq!(grid(&photo), GREEN);
    let first = file_of(&photo).unwrap();
    assert_eq!(colour_of_file(&first), RED);
    assert_eq!((local(&photo), grid(&photo)), (Some(first.clone()), RED));
    assert!(file_of(&none).is_err(), "no small picture in its place");
    m.edit("E0000001", 4000.0, 200, 200);
    library::apple_photos::reconcile(&db, &m.dir).unwrap();
    assert_eq!(local(&photo), None, "another edit is another picture");
    let second = file_of(&photo).unwrap();
    assert!(second != first && second.is_file() && !first.exists(), "{first:?} {second:?}");
}

/// Developed in graineo on the original, edited in Apple Photos later: crop and masks keep their picture. A RAW edited
/// there in colour only stays the RAW.
#[test]
fn a_development_and_a_raw_keep_the_original() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let m = Photos::new("keep");
    let photo = m.add("F0000001", "jpg");
    let raw = m.add("F0000002", "dng");
    let db = db();
    library::apple_photos::reconcile(&db, &m.dir).unwrap();
    let file: i64 = db.conn.query_row("SELECT file FROM image WHERE id = ?1", [image_of(&db, "F0000001")], |r| r.get(0)).unwrap();
    db.conn.execute("INSERT INTO develop_state(file, copy, settings) VALUES(?1, '', '{\"exposure\":1.0}')", [file]).unwrap();
    for u in ["F0000001", "F0000002"] {
        m.render(u);
    }
    m.edit("F0000001", 5000.0, 200, 200);
    m.edit("F0000002", 5000.0, 300, 200);
    let r = library::apple_photos::reconcile(&db, &m.dir).unwrap();
    assert_eq!(r.renewed, Vec::<i64>::new());
    assert_eq!(library::apple_versions::local(&photo), Some(photo.clone()));
    assert!(library::apple_versions::faces_elsewhere(&photo), "Apple's boxes lie on its cropped version");
    assert_eq!(library::apple_versions::local(&raw), Some(raw.clone()));
    // the development is taken back: Apple's version
    db.conn.execute("DELETE FROM develop_state WHERE file = ?1", [file]).unwrap();
    assert_eq!(library::apple_photos::reconcile(&db, &m.dir).unwrap().renewed, [file]);
    assert_eq!(grid(&photo), RED);
}
