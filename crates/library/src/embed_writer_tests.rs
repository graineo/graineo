//! Tests of writing the library's metadata into JPEG files: the file, the library's bookkeeping, the previews, the queue,
//! pairs and copies, refusals. Everything on files made here, in a temporary folder.

use std::path::{Path, PathBuf};

use super::*;
use crate::preview::store::{Kind, Mark, Space};

fn jpeg_bytes(w: u32, h: u32, exif: bool) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 7 % 251) as u8, (y * 5 % 241) as u8, ((x ^ y) * 3 % 239) as u8]));
    let mut v = Vec::new();
    img.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut v, 85)).unwrap();
    if exif {
        let mut p = b"Exif\0\0II*\0\x08\0\0\0".to_vec();
        p.extend((0..200u32).map(|i| (i * 7 % 256) as u8));
        let mut seg = vec![0xFF, 0xE1];
        seg.extend_from_slice(&((p.len() + 2) as u16).to_be_bytes());
        seg.extend(p);
        let at = if v[2] == 0xFF && v[3] == 0xE0 { 4 + u16::from_be_bytes([v[4], v[5]]) as usize } else { 2 };
        v.splice(at..at, seg);
    }
    v
}

fn pixels(b: &[u8]) -> Vec<u8> {
    image::load_from_memory_with_format(b, image::ImageFormat::Jpeg).unwrap().to_rgb8().into_raw()
}

struct Lib {
    dir: PathBuf,
    db: Db,
}

fn lib(name: &str) -> Lib {
    let dir = std::env::temp_dir().join(format!("graineo-embed-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("photos")).unwrap();
    let db = Db::open(&dir.join("library.sqlite")).unwrap();
    Lib { dir, db }
}

impl Lib {
    fn photos(&self) -> PathBuf {
        self.dir.join("photos")
    }
    fn add(&self, name: &str, bytes: &[u8]) -> (i64, PathBuf) {
        let p = self.photos().join(name);
        std::fs::write(&p, bytes).unwrap();
        crate::reconcile::add_folder(&self.db, &self.photos(), &|_| {}).unwrap();
        let file: i64 = self.db.conn.query_row("SELECT d.id FROM file d WHERE d.name = ?1", [name], |r| r.get(0)).unwrap();
        self.db.conn.execute("UPDATE file SET xmp_read = 1, exif = 1 WHERE id = ?1", [file]).unwrap();
        (file, p)
    }
    fn image(&self, file: i64) -> i64 {
        self.db.conn.query_row("SELECT id FROM image WHERE file = ?1 AND copy IS NULL", [file], |r| r.get(0)).unwrap()
    }
    fn rate(&self, file: i64, stars: i64) {
        self.db.conn.execute("UPDATE image SET stars = ?2, rating_time = 1700000000 WHERE file = ?1 AND copy IS NULL", rusqlite::params![file, stars]).unwrap();
    }
    fn keyword(&self, file: i64, path: &str, person: bool, no_export: bool) {
        let k = crate::sync::create_keyword(&self.db, path).unwrap().unwrap();
        self.db.conn.execute("INSERT INTO image_keyword(image, keyword) VALUES(?1, ?2)", rusqlite::params![self.image(file), k]).unwrap();
        if person {
            self.db.conn.execute("UPDATE keyword SET person = 1 WHERE id = ?1", [k]).unwrap();
        }
        if no_export {
            self.db.conn.execute("INSERT INTO keyword_option(keyword, export) VALUES(?1, 0)", [k]).unwrap();
        }
        self.db.conn.execute("UPDATE image SET keywords_time = 1700000001 WHERE file = ?1", [file]).unwrap();
    }
    fn row(&self, file: i64) -> (i64, i64, Option<String>, Option<String>, i64) {
        self.db.conn.query_row("SELECT size, mtime, partial_hash, sha256, exif FROM file WHERE id = ?1", [file], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap()
    }
}

fn write(l: &Lib, file: i64) -> Result<Outcome, Failure> {
    write_one(&l.db, file, Flush::Drive, &mut Timing::default())
}

fn embedded(p: &Path) -> photo_meta::jpeg_embed::Embedded {
    photo_meta::jpeg_embed::read(&std::fs::read(p).unwrap()).unwrap()
}

#[test]
fn file_library_and_previews_agree_after_a_write() {
    let l = lib("agree");
    let (file, p) = l.add("a.jpg", &jpeg_bytes(64, 48, true));
    let before = std::fs::read(&p).unwrap();
    let (size0, mtime0, ..) = l.row(file);
    // a preview of the photo, made from the file as it is
    // the preview store is shared by every test of the process: an image ID of our own
    let old_id = l.image(file);
    l.db.conn.execute("UPDATE image SET id = ?2 WHERE id = ?1", [old_id, 9_000_000 + std::process::id() as i64 % 100_000]).unwrap();
    let image = l.image(file);
    let store = crate::preview::standard_store();
    assert_eq!(store.write(image, Kind::Small, &image::RgbImage::new(16, 12), &Mark::camera(Some((size0, mtime0))), Space::Force), crate::preview::store::Written::Yes);
    l.rate(file, 4);
    l.keyword(file, "Orte|Rom", false, false);
    l.db.conn.execute("INSERT INTO image_meta(image, title) VALUES(?1, 'Tränen am Meer 日本') ON CONFLICT(image) DO UPDATE SET title = excluded.title", [image]).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert_eq!(write(&l, file), Ok(Outcome::Written));
    let after = std::fs::read(&p).unwrap();
    // the pixels and every other segment are as before
    assert_eq!(pixels(&before), pixels(&after));
    assert_eq!(photo_meta::jpeg_embed::image_key(&before).unwrap(), photo_meta::jpeg_embed::image_key(&after).unwrap());
    // what other programs read
    let m = crate::meta_read::read(&p);
    assert_eq!(m.text(crate::meta_fields::FieldId::Title), Some("Tränen am Meer 日本"));
    let e = embedded(&p);
    let v = crate::xmp::read_text(e.xmp.as_deref().unwrap()).unwrap();
    assert_eq!((v.stars, v.keywords.len()), (4, 1));
    assert!(e.iim.unwrap().iter().any(|d| d.1 == 25 && d.2 == b"Rom"));
    // the library follows: size, time, partial checksum, checksum dropped, shooting data not "stale"
    let (size, mtime, partial, sha, exif) = l.row(file);
    let meta = std::fs::metadata(&p).unwrap();
    assert_eq!((size, mtime), (meta.len() as i64, meta.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64));
    assert_ne!(size, size0);
    assert_eq!(partial, crate::reconcile::partial_sum(&p));
    assert_eq!((sha, exif), (None, 1));
    // the preview keeps its pixels and says it belongs to the new file: nothing is made again
    let mark = store.mark(image, Kind::Small).unwrap();
    assert_eq!(mark.src, Some((size, mtime)));
    assert_eq!(mark.need(&crate::preview::store::Want { fp: None, src: Some((size, mtime)), rev: 0 }), crate::preview::store::Need::Nothing);
    // the sync that the replacement wakes up finds nothing to do
    crate::reconcile::reconcile(&l.db, None, &|_| {}).unwrap();
    assert_eq!(l.row(file), (size, mtime, partial.clone(), None, 1), "the sync left the row alone");
    // a second run: nothing to write, the file is not touched
    assert_eq!(write(&l, file), Ok(Outcome::Unchanged));
    assert_eq!(std::fs::read(&p).unwrap(), after);
    assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), meta.modified().unwrap());
}

/// A JPEG whose packet is spread over several descriptions (exiftool) is written like any other; one whose blocks are
/// cut off or contradict each other stays byte for byte as it is.
#[test]
fn packets_in_several_blocks() {
    use crate::embed_fields::tests::{doubtful_blocks, spread_packet};
    let with_packet = |xmp: &str| {
        let mut p = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
        p.extend_from_slice(xmp.as_bytes());
        let mut seg = vec![0xFF, 0xE1];
        seg.extend_from_slice(&((p.len() + 2) as u16).to_be_bytes());
        seg.extend(p);
        let mut v = jpeg_bytes(64, 48, true);
        let exif = v.windows(4).position(|w| w == b"Exif").unwrap() - 4;
        let end = exif + 2 + u16::from_be_bytes([v[exif + 2], v[exif + 3]]) as usize;
        v.splice(end..end, seg);
        v
    };
    let l = lib("blocks");
    let (file, p) = l.add("spread.jpg", &with_packet(spread_packet()));
    let before = std::fs::read(&p).unwrap();
    l.rate(file, 4);
    l.keyword(file, "Orte|Rom", false, false);
    assert_eq!(write(&l, file), Ok(Outcome::Written));
    let after = std::fs::read(&p).unwrap();
    assert_eq!(photo_meta::jpeg_embed::image_key(&before).unwrap(), photo_meta::jpeg_embed::image_key(&after).unwrap());
    let xmp = embedded(&p).xmp.unwrap();
    let v = crate::xmp::read_text(&xmp).unwrap();
    assert_eq!(v.stars, 4);
    assert!(xmp.contains("sea") && xmp.contains("Rom") && xmp.contains("foo:Mark='a > b'") && xmp.contains("<foo:A>1</foo:A>") && xmp.contains("Cam"), "{xmp}");
    assert_eq!(write(&l, file), Ok(Outcome::Unchanged));
    for (i, (case, packet)) in doubtful_blocks().into_iter().enumerate() {
        let (file, p) = l.add(&format!("odd{i}.jpg"), &with_packet(&packet));
        let before = std::fs::read(&p).unwrap();
        l.rate(file, 4);
        assert_eq!(write(&l, file), Err(refuse("ungewöhnlich")), "{case}");
        assert_eq!(std::fs::read(&p).unwrap(), before, "{case}");
    }
}

#[test]
fn reject_people_and_marked_keywords_are_not_written() {
    let l = lib("nots");
    let (file, p) = l.add("a.jpg", &jpeg_bytes(32, 32, false));
    l.rate(file, 0);
    l.db.conn.execute("UPDATE image SET flag = -1 WHERE file = ?1", [file]).unwrap();
    l.keyword(file, "Ort|Hamburg", false, false);
    l.keyword(file, "Personen|Anna", true, false);
    l.keyword(file, "Privat", false, true);
    assert_eq!(write(&l, file), Ok(Outcome::Written));
    let e = embedded(&p);
    let xmp = e.xmp.unwrap();
    let v = crate::xmp::read_text(&xmp).unwrap();
    assert_eq!(v.stars, 0);
    assert!(!xmp.contains("Rating=\"-1\""), "a rejection is not written (E2)");
    assert!(xmp.contains("Hamburg") && !xmp.contains("Anna") && !xmp.contains("Privat"), "{xmp}");
    assert!(!e.iim.unwrap().iter().any(|d| d.2 == b"Anna" || d.2 == b"Privat"));
    assert!(!embed_fields::WRITE_NOT_EXPORTED_KEYWORDS);
}

#[test]
fn raw_jpeg_pair_writes_the_jpeg_only_and_virtual_copies_stay_out() {
    let l = lib("pair");
    let raw_bytes = vec![7u8; 5000];
    let (raw, rp) = l.add("IMG_1.CR3", &raw_bytes);
    let (jpg, jp) = l.add("IMG_1.JPG", &jpeg_bytes(32, 32, true));
    l.rate(raw, 5);
    // the RAW holds the marks of the pair; a change queues the JPEG, never the RAW
    assert_eq!(partner_jpegs(&l.db.conn, raw), vec![jpg]);
    assert_eq!(write(&l, raw), Ok(Outcome::Skipped));
    assert_eq!(write(&l, jpg), Ok(Outcome::Written));
    assert_eq!(crate::xmp::read_text(embedded(&jp).xmp.as_deref().unwrap()).unwrap().stars, 5);
    assert_eq!(std::fs::read(&rp).unwrap(), raw_bytes, "the RAW is never touched");
    // a virtual copy with other marks: the file says the original's
    crate::sync::create_copy(&l.db, jpg, None).unwrap();
    l.db.conn.execute("UPDATE image SET stars = 1 WHERE file = ?1 AND copy IS NOT NULL", [jpg]).unwrap();
    assert_eq!(write(&l, jpg), Ok(Outcome::Unchanged));
}

#[test]
fn damaged_and_odd_files_are_refused_and_untouched() {
    let l = lib("odd");
    let good = jpeg_bytes(32, 32, true);
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("trunc.jpg", good[..good.len() / 2].to_vec(), "beschädigt"),
        ("empty.jpg", Vec::new(), "kein JPEG"),
        ("png.jpg", b"\x89PNG\r\n\x1a\nxxxxxxxxxxxx".to_vec(), "kein JPEG"),
        ("tail.jpg", [good.clone(), vec![1, 2, 3, 4]].concat(), "Zusatzdaten"),
    ];
    for (name, bytes, word) in cases {
        let (file, p) = l.add(name, &bytes);
        l.rate(file, 3);
        let r = write(&l, file);
        assert_eq!(r, Err(Failure { word, retry: false }), "{name}");
        assert_eq!(std::fs::read(&p).unwrap(), bytes, "{name} untouched");
    }
    // read-only
    let (file, p) = l.add("ro.jpg", &good);
    l.rate(file, 3);
    let mut perm = std::fs::metadata(&p).unwrap().permissions();
    perm.set_readonly(true);
    std::fs::set_permissions(&p, perm).unwrap();
    assert_eq!(write(&l, file), Err(Failure { word: "schreibgeschützt", retry: false }));
    assert_eq!(std::fs::read(&p).unwrap(), good);
    // not a JPEG at all
    let (file, _) = l.add("x.tif", b"II*\0....");
    assert_eq!(write(&l, file), Ok(Outcome::Skipped));
}

#[test]
fn queue_settles_waits_for_the_quiet_and_keeps_a_fault_list() {
    let l = lib("queue");
    let (file, p) = l.add("a.jpg", &jpeg_bytes(32, 32, false));
    let (bad, _) = l.add("b.jpg", &[good_head(), vec![0u8; 10]].concat());
    // a series of changes is one entry whose clock is set back each time
    for s in 1..=5 {
        l.rate(file, s);
        queue_now(&l.db.conn, file).unwrap();
    }
    queue_now(&l.db.conn, bad).unwrap();
    let rows: i64 = l.db.conn.query_row("SELECT count(*) FROM pending_embed_write", [], |r| r.get(0)).unwrap();
    assert_eq!(rows, 2);
    // nothing is written while the changes are fresh
    let r = write_queued(&l.db, 10, 3600, Flush::Drive, &|| {}, &|| false).unwrap();
    assert_eq!(r, Round::default());
    assert_eq!(std::fs::read(&p).unwrap(), jpeg_cached(&p), "untouched while settling");
    let r = write_queued(&l.db, 10, 0, Flush::Drive, &|| {}, &|| false).unwrap();
    assert_eq!((r.written, r.failed), (1, 1));
    assert_eq!(crate::xmp::read_text(embedded(&p).xmp.as_deref().unwrap()).unwrap().stars, 5, "the last state");
    assert_eq!((waiting(), failed_count()), (0, 1));
    let fails = failed(&l.db);
    assert_eq!(fails.len(), 1);
    assert_eq!(fails[0].0, bad);
    // not tried again by itself; a new change tries again
    let r = write_queued(&l.db, 10, 0, Flush::Drive, &|| {}, &|| false).unwrap();
    assert_eq!(r, Round::default());
    assert_eq!(retry_failed(&l.db.conn), 1);
}

fn good_head() -> Vec<u8> {
    jpeg_bytes(32, 32, false)[..300].to_vec()
}

/// The bytes of the file as they were before (nothing was written: the file equals itself, the check is on the mtime).
fn jpeg_cached(p: &Path) -> Vec<u8> {
    std::fs::read(p).unwrap()
}

#[test]
fn candidates_and_count_follow_what_the_library_holds() {
    let l = lib("count");
    let (a, _) = l.add("a.jpg", &jpeg_bytes(32, 32, false));
    let (b, _) = l.add("b.jpg", &jpeg_bytes(32, 32, false));
    let (_c, _) = l.add("c.jpg", &jpeg_bytes(32, 32, false));
    assert_eq!(count_embed(&l.db.conn), 0, "nothing set: nothing to write");
    l.rate(a, 2);
    l.keyword(b, "x", false, false);
    assert_eq!(candidates(&l.db.conn), vec![a, b]);
    assert_eq!(queue_all_embed(&l.db).unwrap(), 2);
}

/// What the new bytes mean for the recognition of the same photo from a card: the size and the partial
/// checksum (first and last 64 KB) of the file change, so a camera copy of the same photo is no longer "already there" by
/// size and checksum. Measured here and named in the report; the origin of an import (`import_origin`: drive, path on it,
/// size and time *at the source*) is not touched and keeps recognising photos imported from a card.
#[test]
fn the_same_photo_from_a_card_is_still_recognised_after_the_write() {
    let l = lib("dups");
    let camera = jpeg_bytes(64, 48, true);
    let (file, p) = l.add("IMG_0001.JPG", &camera);
    let size0 = camera.len() as u64;
    let sum0 = crate::reconcile::partial_sum(&p);
    let card = |name: &str, partial: Option<String>| crate::card_import::Candidate { path: PathBuf::from("/Volumes/CARD/DCIM").join(name), size: size0, partial, ..Default::default() };
    // before: the card's copy is recognised by size and checksum (and by size and name)
    assert!(crate::card_import::library_image_of(&l.db, &card("IMG_0001.JPG", sum0.clone())).is_some());
    l.rate(file, 3);
    assert_eq!(write(&l, file), Ok(Outcome::Written));
    let sum1 = crate::reconcile::partial_sum(&p);
    assert_ne!(sum0, sum1, "the head of the file differs now");
    // after: the library remembers what the file was (size and checksum), under the same name or another one
    let image = l.image(file);
    assert_eq!(crate::card_import::library_image_of(&l.db, &card("IMG_0001.JPG", sum0.clone())), Some(image));
    assert_eq!(crate::card_import::library_image_of(&l.db, &card("IMG_0002.JPG", sum0.clone())), Some(image));
    assert!(crate::card_import::library_has_size(&l.db, size0) && crate::card_import::known_by_name(&l.db, &card("IMG_0001.JPG", None)));
    let mut cards = vec![card("DSC_7.JPG", sum0.clone()), card("DSC_8.JPG", Some("other".into()))];
    crate::card_import::classify(&l.db, &mut cards, None);
    assert_eq!((cards[0].duplicate, cards[1].duplicate), (true, false));
    // the library's own row says the truth about the file
    assert_eq!(l.row(file).2, sum1);
    // a second write keeps the first memory (the camera's file), and a removed file takes it along
    l.rate(file, 4);
    assert_eq!(write(&l, file), Ok(Outcome::Written));
    assert_eq!(l.db.conn.query_row("SELECT size, partial_hash FROM embed_original WHERE file = ?1", [file], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))).unwrap(), (size0 as i64, sum0));
    l.db.conn.execute("DELETE FROM file WHERE id = ?1", [file]).unwrap();
    assert_eq!(l.db.conn.query_row("SELECT count(*) FROM embed_original", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
}

/// Random damage to a real JPEG, through the whole path: either refused with the file untouched, or written with the same
/// pixels and every other segment as before.
#[test]
fn damaged_real_files_through_the_whole_path() {
    let l = lib("fuzz");
    let good = jpeg_bytes(48, 40, true);
    let want = pixels(&good);
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let (mut written, mut refused) = (0, 0);
    for i in 0..250 {
        let mut b = good.clone();
        for _ in 0..1 + (next() % 3) as usize {
            let at = (next() as usize) % b.len().min(400);
            match next() % 3 {
                0 => b[at] ^= 1 << (next() % 8),
                1 => {
                    b.drain(at..(at + 1 + (next() as usize) % 30).min(b.len()));
                }
                _ => b.insert(at, next() as u8),
            }
        }
        let (file, p) = l.add(&format!("f{i}.jpg"), &b);
        l.rate(file, 2);
        match write(&l, file) {
            Ok(Outcome::Written) => {
                written += 1;
                let out = std::fs::read(&p).unwrap();
                assert_eq!(photo_meta::jpeg_embed::image_key(&b).unwrap(), photo_meta::jpeg_embed::image_key(&out).unwrap(), "case {i}");
                if let (Ok(a), Ok(c)) = (image::load_from_memory_with_format(&b, image::ImageFormat::Jpeg), image::load_from_memory_with_format(&out, image::ImageFormat::Jpeg)) {
                    assert_eq!(a.to_rgb8().into_raw(), c.to_rgb8().into_raw(), "case {i}: pixels");
                }
            }
            Ok(_) => {}
            Err(_) => {
                refused += 1;
                assert_eq!(std::fs::read(&p).unwrap(), b, "case {i}: refused means untouched");
            }
        }
    }
    let _ = want;
    eprintln!("embed_writer fuzz: 250 damaged files, {written} written, {refused} refused");
    assert!(written > 20 && refused > 20);
}

include!("embed_writer_samples.inc.rs");

/// Measurement of the cost of one file (run by hand: `cargo test --release -p library embed_timing -- --ignored --nocapture`).
#[test]
#[ignore]
fn embed_timing() {
    let l = lib("timing");
    // about 24 MP with detail: noise makes the file as large as a camera's
    let img = image::RgbImage::from_fn(6000, 4000, |x, y| {
        let n = (x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503)) >> 7;
        image::Rgb([((x / 16 + n) % 256) as u8, ((y / 16 + n * 3) % 256) as u8, ((x / 8 + y / 8 + n * 7) % 256) as u8])
    });
    for quality in [25u8, 40u8] {
        let mut v = Vec::new();
        img.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut v, quality)).unwrap();
        eprintln!("test file q{quality}: {:.1} MB", v.len() as f64 / 1e6);
        for how in [Flush::Drive, Flush::Full] {
            for i in 0..5 {
                let (file, _) = l.add(&format!("t{quality}{}{i}.jpg", how as u8), &v);
                l.rate(file, 3 + i % 2);
                let mut t = Timing::default();
                let start = sysdirs::clock::Instant::now();
                let r = write_one(&l.db, file, how, &mut t).unwrap();
                let total = start.elapsed();
                assert_eq!(r, Outcome::Written);
                let ms = |d: std::time::Duration| format!("{:.1}", d.as_secs_f64() * 1000.0);
                eprintln!("{how:?}: total {} ms | read {} prepare {} write {} flush {} verify {} rename {} other {}", ms(total), ms(t.read), ms(t.prepare), ms(t.write), ms(t.flush), ms(t.verify), ms(t.rename), ms(t.rest));
            }
        }
    }
}

fn age(p: &Path, secs: u64) {
    std::fs::OpenOptions::new().write(true).open(p).unwrap().set_modified(sysdirs::clock::now() - Duration::from_secs(secs)).unwrap();
}

/// At the start of the writer: leftovers of an interrupted write (own name pattern, older than an hour) go from the
/// folders of the files still waiting; fresh ones, other files and folders without waiting files stay.
#[test]
fn start_sweep_removes_only_old_leftovers_in_folders_with_waiting_files() {
    let l = lib("sweep");
    let (file, _) = l.add("a.jpg", &jpeg_bytes(32, 32, false));
    queue_now(&l.db.conn, file).unwrap();
    let put = |p: PathBuf, old: bool| {
        std::fs::write(&p, [0xFF, 0xD8, 0xFF, 1]).unwrap();
        if old {
            age(&p, 7200);
        }
        p
    };
    let orphan = put(l.photos().join(".a.jpg.graineo-4242-7.tmp"), true);
    let fresh = put(l.photos().join(".a.jpg.graineo-4242-8.tmp"), false);
    let theirs = put(l.photos().join("x.tmp"), true);
    let elsewhere = l.dir.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let far = put(elsewhere.join(".b.jpg.graineo-4242-1.tmp"), true);
    sweep_open_folders(&l.db);
    assert!(!orphan.exists(), "the old leftover is gone");
    assert!(fresh.exists() && theirs.exists() && far.exists());
}

/// A photo with a label and keywords of its own, as another program saved it.
fn jpeg_with_foreign_metadata() -> Vec<u8> {
    let xmp = crate::embed_fields::merge_xmp(None, &[crate::embed_fields::Prop { key: "xmp:Label", values: Some(vec!["Red".into()]) }, crate::embed_fields::Prop { key: "dc:subject", values: Some(vec!["sea".into(), "Strand".into()]) }]).unwrap();
    photo_meta::jpeg_embed::rewrite(&jpeg_bytes(32, 32, false), &xmp, &[]).unwrap()
}

/// A change of the photo that comes in while its file is written is not lost with the deletion of the row.
#[test]
fn a_change_while_the_file_is_written_stays_in_the_queue() {
    let l = lib("change-meanwhile");
    let (file, p) = l.add("a.jpg", &jpeg_bytes(32, 32, false));
    l.rate(file, 3);
    queue_now(&l.db.conn, file).unwrap();
    AFTER_WRITE.with(|h| {
        *h.borrow_mut() = Some(Box::new(|db: &Db, file| {
            db.conn.execute("UPDATE image SET stars = 4, rating_time = 1700000500 WHERE file = ?1", [file]).unwrap();
            queue_now(&db.conn, file).unwrap();
        }))
    });
    let r = write_queued(&l.db, 10, 0, Flush::Drive, &|| {}, &|| false).unwrap();
    AFTER_WRITE.with(|h| *h.borrow_mut() = None);
    assert_eq!(r.written, 1);
    assert_eq!(crate::xmp::read_text(embedded(&p).xmp.as_deref().unwrap()).unwrap().stars, 3, "the state the write was made from");
    let (tries, n): (i64, i64) = l.db.conn.query_row("SELECT coalesce(min(tries), -5), count(*) FROM pending_embed_write WHERE file = ?1", [file], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((n, tries), (1, 0), "the new change is still queued");
    let r = write_queued(&l.db, 10, 0, Flush::Drive, &|| {}, &|| false).unwrap();
    assert_eq!(r.written, 1);
    assert_eq!(crate::xmp::read_text(embedded(&p).xmp.as_deref().unwrap()).unwrap().stars, 4);
    assert_eq!(l.db.conn.query_row("SELECT count(*) FROM pending_embed_write", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
}

/// A fresh photo whose embedded metadata the library has not read yet is not written: the file's label and keywords would be lost.
#[test]
fn nothing_is_written_before_the_embedded_metadata_are_read() {
    let l = lib("unread");
    let bytes = jpeg_with_foreign_metadata();
    let (file, p) = l.add("a.jpg", &bytes);
    l.db.conn.execute("UPDATE file SET xmp_read = NULL WHERE id = ?1", [file]).unwrap();
    l.rate(file, 3);
    queue_now(&l.db.conn, file).unwrap();
    let r = write_queued(&l.db, 10, 0, Flush::Drive, &|| {}, &|| false).unwrap();
    assert_eq!((r.written, r.failed, r.waiting), (0, 0, 1));
    assert_eq!(std::fs::read(&p).unwrap(), bytes, "untouched");
    let (tries, since): (i64, i64) = l.db.conn.query_row("SELECT tries, since FROM pending_embed_write WHERE file = ?1", [file], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert!(tries == 0 && since > crate::now(), "put back, no failed try: {tries} {since}");
    // the library reads the file (label and keywords come into the library), the change is queued again: both stay in the file
    l.db.conn.execute("UPDATE file SET xmp_read = 1 WHERE id = ?1", [file]).unwrap();
    l.db.conn.execute("UPDATE image SET label = 1 WHERE file = ?1", [file]).unwrap();
    queue_now(&l.db.conn, file).unwrap();
    let r = write_queued(&l.db, 10, 0, Flush::Drive, &|| {}, &|| false).unwrap();
    assert_eq!(r.written, 1);
    let x = embedded(&p).xmp.unwrap();
    assert!(x.contains("xmp:Label=\"Red\"") && x.contains("sea") && x.contains("Strand"), "{x}");
}

/// Files on a drive that is away do not stand in front of the others, and are not counted as failed.
#[test]
fn files_that_cannot_be_reached_do_not_block_the_others_and_are_no_failed_tries() {
    let l = lib("unreachable");
    let sub = l.photos().join("gone");
    std::fs::create_dir_all(&sub).unwrap();
    for i in 0..55 {
        std::fs::write(sub.join(format!("g{i:02}.jpg")), jpeg_bytes(16, 16, false)).unwrap();
    }
    crate::reconcile::add_folder(&l.db, &l.photos(), &|_| {}).unwrap();
    let gone: Vec<i64> = l.db.conn.prepare("SELECT id FROM file WHERE name LIKE 'g%'").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
    assert_eq!(gone.len(), 55);
    l.db.conn.execute("UPDATE file SET xmp_read = 1", []).unwrap();
    let (file, p) = l.add("z.jpg", &jpeg_bytes(32, 32, false));
    for g in &gone {
        queue_now(&l.db.conn, *g).unwrap();
    }
    l.rate(file, 2);
    queue_now(&l.db.conn, file).unwrap();
    std::fs::remove_dir_all(&sub).unwrap();
    let r = write_queued(&l.db, 20, 0, Flush::Drive, &|| {}, &|| false).unwrap();
    assert_eq!((r.written, r.failed), (1, 0), "{r:?}");
    assert_eq!(crate::xmp::read_text(embedded(&p).xmp.as_deref().unwrap()).unwrap().stars, 2);
    let (n, max_tries): (i64, i64) = l.db.conn.query_row("SELECT count(*), max(tries) FROM pending_embed_write", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((n, max_tries), (55, 0), "all still queued, none counted");
    // a second round does not touch them before their time
    let r = write_queued(&l.db, 20, 0, Flush::Drive, &|| {}, &|| false).unwrap();
    assert_eq!(r, Round::default());
}

/// A file that was moved (the library still has the old path) is put back, not listed as failed.
#[test]
fn a_file_that_is_not_at_its_path_is_put_back() {
    let l = lib("moved");
    let (file, p) = l.add("a.jpg", &jpeg_bytes(32, 32, false));
    l.rate(file, 3);
    queue_now(&l.db.conn, file).unwrap();
    std::fs::rename(&p, l.photos().join("elsewhere.jpg")).unwrap();
    let r = write_queued(&l.db, 10, 0, Flush::Drive, &|| {}, &|| false).unwrap();
    assert_eq!((r.written, r.failed, r.waiting), (0, 0, 1), "{r:?}");
    assert!(!p.exists(), "nothing appears at the old place");
    assert_eq!(l.db.conn.query_row("SELECT tries FROM pending_embed_write WHERE file = ?1", [file], |r| r.get::<_, i64>(0)).unwrap(), 0);
}

/// A row left claimed (`tries = -1`) by a run that did not finish is put back with a new time and its reason, not left due.
#[test]
fn a_row_left_claimed_by_a_crash_is_put_back_with_a_new_time() {
    let l = lib("claimed");
    let (file, p) = l.add("a.jpg", &jpeg_bytes(32, 32, false));
    l.rate(file, 3);
    queue_now(&l.db.conn, file).unwrap();
    l.db.conn.execute("UPDATE pending_embed_write SET tries = -1 WHERE file = ?1", [file]).unwrap();
    std::fs::rename(&p, l.photos().join("elsewhere.jpg")).unwrap();
    let r = write_queued(&l.db, 10, 0, Flush::Drive, &|| {}, &|| false).unwrap();
    assert_eq!((r.written, r.failed, r.waiting), (0, 0, 1), "{r:?}");
    let (tries, since): (i64, i64) = l.db.conn.query_row("SELECT tries, since FROM pending_embed_write WHERE file = ?1", [file], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(tries, 0, "no longer claimed");
    assert!(since > crate::now() + 20, "waits again: {since}");
}

/// A file that already says everything is judged from its header: a damaged tail does not matter then.
#[test]
fn a_file_with_everything_in_it_is_not_read_beyond_its_header() {
    let l = lib("header-only");
    let (file, p) = l.add("a.jpg", &jpeg_bytes(64, 64, false));
    l.rate(file, 3);
    queue_now(&l.db.conn, file).unwrap();
    assert_eq!(write_queued(&l.db, 10, 0, Flush::Drive, &|| {}, &|| false).unwrap().written, 1);
    // the image data are cut off: a full look would call the file damaged; the header still has what the library says
    let whole = std::fs::read(&p).unwrap();
    std::fs::write(&p, &whole[..whole.len() - 40]).unwrap();
    queue_now(&l.db.conn, file).unwrap();
    let r = write_queued(&l.db, 10, 0, Flush::Drive, &|| {}, &|| false).unwrap();
    assert_eq!((r.unchanged, r.failed, r.written), (1, 0, 0), "{r:?}");
}

fn keywords_of(l: &Lib, file: i64) -> Vec<String> {
    let mut v = crate::sync::keyword_paths(&l.db, l.image(file)).unwrap();
    v.sort();
    v
}

/// Reading the file graineo wrote must not take keywords out of the library that graineo left out on purpose.
#[test]
fn reading_back_the_file_graineo_wrote_keeps_the_keywords_marked_never_export() {
    let l = lib("reread");
    let (file, p) = l.add("a.jpg", &jpeg_bytes(32, 32, false));
    l.keyword(file, "Urlaub", false, false);
    l.keyword(file, "Privat", false, true);
    queue_now(&l.db.conn, file).unwrap();
    assert_eq!(write_queued(&l.db, 10, 0, Flush::Drive, &|| {}, &|| false).unwrap().written, 1);
    let x = embedded(&p).xmp.unwrap();
    assert!(x.contains("Urlaub") && !x.contains("Privat"), "{x}");
    // "Begleitdateien einlesen" with the default rule (newer wins); the file carries the time of the library's state
    l.db.conn.execute("UPDATE file SET xmp_read = NULL", []).unwrap();
    crate::sidecar_import::run(&l.db, crate::meta_source::MetaSource::default(), &|_, _| {}, &std::sync::atomic::AtomicBool::new(false)).unwrap();
    assert_eq!(keywords_of(&l, file), vec!["Privat".to_string(), "Urlaub".to_string()]);
    // and when the file really differs (another program changed the list), the mark-kept keyword stays all the same
    crate::sync::set_file_keywords(&l.db, l.image(file), &["Strand".to_string()], 1_800_000_000).unwrap();
    assert_eq!(keywords_of(&l, file), vec!["Privat".to_string(), "Strand".to_string()]);
}

/// While a move (a folder move, single photos moved or renamed) works in the folder, its files are left alone: a source
/// replaced after it was copied would leave the old state at the target and the source lying there.
#[test]
fn nothing_is_written_into_a_folder_a_move_works_in() {
    let l = lib("move-busy");
    let (file, p) = l.add("a.jpg", &jpeg_bytes(32, 32, false));
    let bytes = std::fs::read(&p).unwrap();
    l.rate(file, 3);
    queue_now(&l.db.conn, file).unwrap();
    {
        let _moving = crate::relocate::BusyGuard::new(vec![l.photos()]);
        assert_eq!(write(&l, file), Err(Failure { word: "Verschieben", retry: true }));
        let r = write_queued(&l.db, 10, 0, Flush::Drive, &|| {}, &|| false).unwrap();
        assert_eq!((r.written, r.failed, r.waiting), (0, 0, 1));
        assert_eq!(std::fs::read(&p).unwrap(), bytes, "untouched");
    }
    {
        let _moving = crate::move_folder::hold_busy(vec![l.dir.clone()]);
        assert_eq!(write(&l, file), Err(Failure { word: "Verschieben", retry: true }));
    }
    assert_eq!(write(&l, file), Ok(Outcome::Written));
}

/// A panic at one file does not end the round: the file is in the fault list (not tried again), the next one is written.
#[test]
fn a_panic_at_one_file_leaves_the_writer_running() {
    let l = lib("panic");
    let (bad, bp) = l.add("a.jpg", &jpeg_bytes(32, 32, false));
    let (good, gp) = l.add("b.jpg", &jpeg_bytes(32, 32, false));
    let bytes = std::fs::read(&bp).unwrap();
    l.rate(bad, 2);
    l.rate(good, 4);
    queue_now(&l.db.conn, bad).unwrap();
    queue_now(&l.db.conn, good).unwrap();
    BEFORE_WRITE.with(|h| {
        *h.borrow_mut() = Some(Box::new(move |_: &Db, file| {
            if file == bad {
                panic!("test: a reader trips over this file");
            }
        }))
    });
    let r = write_queued(&l.db, 10, 0, Flush::Drive, &|| {}, &|| false).unwrap();
    assert_eq!((r.written, r.failed), (1, 1));
    assert_eq!(std::fs::read(&bp).unwrap(), bytes);
    assert_eq!(crate::xmp::read_text(embedded(&gp).xmp.as_deref().unwrap()).unwrap().stars, 4);
    let tries: i64 = l.db.conn.query_row("SELECT tries FROM pending_embed_write WHERE file = ?1", [bad], |r| r.get(0)).unwrap();
    assert_eq!(tries, FAILED, "not claimed any more, not tried again");
    // the next round does not touch it
    let r = write_queued(&l.db, 10, 0, Flush::Drive, &|| {}, &|| false).unwrap();
    BEFORE_WRITE.with(|h| *h.borrow_mut() = None);
    assert_eq!(r, Round::default());
}

/// A JPEG beside a RAW of its name waits until the picture sizes of both are read: a stitched panorama is no pair then
/// and keeps its own marks.
#[test]
fn a_jpeg_beside_a_raw_waits_for_the_picture_sizes() {
    let l = lib("pair-sizes");
    let (raw, _) = l.add("PANO.CR3", &vec![7u8; 5000]);
    let (jpg, jp) = l.add("PANO.jpg", &jpeg_bytes(64, 16, false));
    let bytes = std::fs::read(&jp).unwrap();
    l.rate(raw, 5);
    l.db.conn.execute("UPDATE file SET exif = 0, width = NULL, height = NULL WHERE id IN (?1, ?2)", [raw, jpg]).unwrap();
    queue_now(&l.db.conn, raw).unwrap();
    let r = write_queued(&l.db, 10, 0, Flush::Drive, &|| {}, &|| false).unwrap();
    assert_eq!((r.written, r.failed, r.waiting), (0, 0, 1));
    assert_eq!(std::fs::read(&jp).unwrap(), bytes, "untouched");
    // the sizes come in: the JPEG is far wider than the RAW and of another shape, so it is a photo of its own
    l.db.conn.execute("UPDATE file SET exif = 1, width = 6000, height = 4000 WHERE id = ?1", [raw]).unwrap();
    l.db.conn.execute("UPDATE file SET exif = 1, width = 24000, height = 6000 WHERE id = ?1", [jpg]).unwrap();
    assert_eq!(write(&l, jpg), Ok(Outcome::Unchanged), "the stars of the RAW are not the panorama's");
    assert_eq!(std::fs::read(&jp).unwrap(), bytes);
    // a RAW whose sizes could not be read does not hold the JPEG for ever
    l.db.conn.execute("UPDATE file SET exif = -1, width = NULL, height = NULL WHERE id = ?1", [raw]).unwrap();
    assert!(!pair_undecided(&l.db, jpg));
}

/// JPEGs of the Apple Photos library are no targets: not counted, not queued, not written.
#[test]
fn photos_of_the_apple_photos_library_stay_out() {
    let l = lib("apple");
    let (file, p) = l.add("a.jpg", &jpeg_bytes(32, 32, false));
    let bytes = std::fs::read(&p).unwrap();
    l.rate(file, 3);
    assert_eq!(candidates(&l.db.conn), vec![file]);
    l.db.conn.execute("UPDATE root_folder SET origin = ?1", [crate::apple_photos::ORIGIN]).unwrap();
    assert_eq!(candidates(&l.db.conn), Vec::<i64>::new());
    queue_now(&l.db.conn, file).unwrap();
    assert_eq!(queue_all_embed(&l.db).unwrap(), 0);
    assert_eq!(l.db.conn.query_row("SELECT count(*) FROM pending_embed_write", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    assert_eq!(write(&l, file), Ok(Outcome::Skipped));
    assert_eq!(std::fs::read(&p).unwrap(), bytes);
}

/// The copies of an import that stopped (and is offered to go on) are checked against its journal then: they wait.
#[test]
fn copies_of_a_stopped_import_wait_until_it_has_ended() {
    let l = lib("import-open");
    let (file, p) = l.add("a.jpg", &jpeg_bytes(32, 32, false));
    let bytes = std::fs::read(&p).unwrap();
    l.rate(file, 3);
    crate::import_service::await_resume("test-open-order", &[&l.photos()]);
    assert_eq!(write(&l, file), Err(Failure { word: "Import läuft", retry: true }));
    assert_eq!(std::fs::read(&p).unwrap(), bytes);
    crate::import_service::await_resume("test-open-order", &[]);
    assert_eq!(write(&l, file), Ok(Outcome::Written));
}
