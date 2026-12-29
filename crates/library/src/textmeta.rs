//! Text stored in the files (IPTC, EXIF comment, XMP: title, description, keywords, location,
//! creator, copyright …) – for search only. Read once per file in the background (`file.text_stand = 1`);
//! nothing in the files is changed.

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::params;

use crate::db::Db;

/// What one look at a file gives: the words for the search and the fields of the catalogue
/// (`crate::text_fields::store_read`).
#[derive(Clone)]
pub struct Read {
    pub search: String,
    pub fields: crate::meta_read::FileMeta,
}

/// The text fields of a file: the own header reader on every platform ([`crate::meta_read`]: XMP of the sidecar
/// and the file, IPTC-IIM, EXIF), plus the texts ImageIO found when it looked at the header anyway (`header`, macOS:
/// `crate::header_pass`; PNG texts, HEIF).
pub fn read_with(path: &Path, header: Vec<String>) -> Read {
    let fields = crate::meta_read::read(path);
    Read { search: search_text(&fields, header), fields }
}

/// [`read_with`]; on the Mac with ImageIO's texts (as the header pass).
pub fn read(path: &Path) -> Read {
    #[cfg(target_os = "macos")]
    let header = crate::imageio::text_fields(path);
    #[cfg(not(target_os = "macos"))]
    let header = Vec::new();
    read_with(path, header)
}

/// Formats whose text fields ImageIO reads.
pub(crate) fn uses_imageio(format: &str) -> bool {
    format != "X3F" && format != "X3I" && format != "VIDEO"
}

/// The words for the search: deduplicated, without the texts cameras insert by themselves; serial numbers and
/// software are no search words.
pub fn search_text(m: &crate::meta_read::FileMeta, header: Vec<String>) -> String {
    use crate::meta_fields::FieldId as F;
    let mut parts: Vec<String> = header;
    // what the file holds, emptied fields included: the search leaves them out per image (`search::without_emptied`)
    parts.extend(m.texts.iter().filter(|(id, _)| !matches!(id, F::CameraSerial | F::LensSerial | F::Software | F::DateCreated)).map(|(_, v)| v.clone()));
    parts.extend(m.search.iter().cloned());
    let mut seen = HashSet::new();
    parts.retain(|t| !filler_text(t) && seen.insert(crate::search::fold_text(t)));
    parts.join(" ")
}

/// Texts that cameras and programs insert by themselves ("OLYMPUS DIGITAL CAMERA") and that describe nothing.
fn filler_text(t: &str) -> bool {
    let k = t.trim().to_lowercase();
    k.is_empty()
        || k.len() < 2
        || k.contains("digital camera")
        || k.contains("exif_jpeg_picture")
        || k.contains("(c) by")
        || k.starts_with("created with")
        || ["sony dsc", "dsc", "canon", "nikon", "fujifilm", "pentax", "samsung", "apple", "ricoh", "panasonic", "leica", "casio", "olympus", "kodak"].contains(&k.as_str())
}

/// Files not readable at an earlier run (network drive asleep): tried again once per program start.
pub(crate) fn retry_unreadable_once(db: &Db) {
    static RETRY: std::sync::Once = std::sync::Once::new();
    RETRY.call_once(|| {
        let _ = db.conn.execute("UPDATE file SET text_read = 0 WHERE text_read = -1", []);
    });
}

/// Store the texts read from one file: the search words and the fields.
pub(crate) fn store(c: &rusqlite::Connection, id: i64, t: Read, readable: bool) -> rusqlite::Result<()> {
    // not readable right now: -1 (again at the next start) instead of "read, no text"
    let state = if t.search.is_empty() && !readable { -1 } else { 1 };
    let there = c.execute("UPDATE file SET text_read=?3, textmeta=?2 WHERE id=?1", params![id, Some(t.search).filter(|t| !t.is_empty()), state])? > 0;
    // removed from the library meanwhile: nothing to keep its texts at
    if readable && there {
        crate::text_fields::store_read(c, id, &t.fields)?;
    }
    Ok(())
}

/// Fill in text fields of files that lack them (at most `max`). Returns: processed.
pub fn backfill(db: &Db, max: usize, cancel: &AtomicBool) -> Result<usize, String> {
    let f = |e: rusqlite::Error| e.to_string();
    retry_unreadable_once(db);
    crate::text_fields::mark_reread_once(db);
    let open_set: Vec<(i64, String, String)> = {
        let mut st = db
            .conn
            .prepare(
                "SELECT d.id, s.path || o.path || d.name, d.format FROM file d JOIN folder o ON o.id=d.folder JOIN root_folder s ON s.id=o.root
                 WHERE d.text_read = 0 AND d.status = 0 AND d.format <> 'VIDEO' LIMIT ?1",
            )
            .map_err(f)?;
        let r = st.query_map([max as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(f)?.collect::<rusqlite::Result<_>>().map_err(f)?;
        r
    };
    let mut n = 0;
    for chunk in open_set.chunks(64) {
        let read_result: Vec<(i64, Read, bool)> = chunk.iter().map(|(id, p, _)| (*id, read(Path::new(p)), std::fs::File::open(p).is_ok())).collect();
        db.write_block(|tx, _| -> Result<(), String> {
            for (id, t, readable) in &read_result {
                store(tx, *id, t.clone(), *readable).map_err(f)?;
            }
            Ok(())
        })?;
        n += read_result.len();
        if cancel.load(Ordering::Relaxed) {
            break;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xmp_fields_and_jpeg_header() {
        let xmp = r#"<x:xmpmeta><rdf:RDF><rdf:Description photoshop:City="Oia" photoshop:Country="Griechenland">
            <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Sonnenuntergang</rdf:li></rdf:Alt></dc:title>
            <dc:subject><rdf:Bag><rdf:li>Santorini</rdf:li><rdf:li>Meer</rdf:li></rdf:Bag></dc:subject>
            </rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let t = crate::xmp::text_fields(xmp);
        for w in ["Sonnenuntergang", "Santorini", "Meer", "Oia", "Griechenland"] {
            assert!(t.iter().any(|x| x == w), "{w} missing in {t:?}");
        }
        // JPEG with XMP in the APP1 segment
        let mut j = vec![0xff, 0xd8];
        let payload_len: Vec<u8> = [&b"http://ns.adobe.com/xap/1.0/\0"[..], xmp.as_bytes()].concat();
        j.extend([0xff, 0xe1]);
        j.extend(((payload_len.len() + 2) as u16).to_be_bytes());
        j.extend(payload_len);
        j.extend([0xff, 0xda, 0, 2]);
        let p = std::env::temp_dir().join(format!("graineo-textmeta-{}.jpg", std::process::id()));
        std::fs::write(&p, &j).unwrap();
        let x = crate::xmp::jpeg_xmp(&p).expect("XMP found");
        assert!(crate::xmp::text_fields(&x).iter().any(|w| w == "Santorini"));
        let all = read(&p).search;
        assert!(all.contains("Sonnenuntergang") && all.contains("Oia"), "{all}");
        std::fs::remove_file(p).unwrap();
    }
}

/// 1.9.1: reading the texts again (once per library) never finds fewer search words than before: on the Mac the
/// texts ImageIO knows (here a PNG description, which the own reader does not read) stay in the search.
#[cfg(all(test, target_os = "macos"))]
mod imageio_tests {
    #[test]
    fn png_text_stays_searchable() {
        let p = std::env::temp_dir().join(format!("graineo-textmeta-png-{}.png", std::process::id()));
        image::RgbImage::from_pixel(4, 4, image::Rgb([10, 200, 30])).save(&p).unwrap();
        // a tEXt chunk "Description" right after IHDR
        let mut b = std::fs::read(&p).unwrap();
        let data = b"Description\0Leuchtturm am Deich".to_vec();
        let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
        let mut crc_in = b"tEXt".to_vec();
        crc_in.extend_from_slice(&data);
        chunk.extend_from_slice(&crc_in);
        chunk.extend_from_slice(&crc32(&crc_in).to_be_bytes());
        let at = 8 + 25;
        b.splice(at..at, chunk);
        std::fs::write(&p, &b).unwrap();
        let r = super::read(&p);
        assert!(r.search.contains("Leuchtturm am Deich"), "{:?}", r.search);
        let _ = std::fs::remove_file(&p);
    }

    fn crc32(b: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for &x in b {
            c ^= x as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
}
