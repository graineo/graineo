//! Turning stored previews by quarter turns instead of making them again.
//!
//! When only the orientation of a photo changes – a rotation from Lightroom taken over, a 90° turn by hand – its
//! stored previews (all levels in the store, the developed grid previews, the offline copy) are decoded, turned with
//! [`super::rotate`] and written back under the same name: milliseconds per level instead of decoding the original
//! or developing the photo again (minutes for the offline copy of a Sigma RAW). The pixels are turned exactly; the
//! JPEG is encoded once more at the quality of its store. A preview marked as the development keeps its mark.
//!
//! Who calls what:
//! - library orientation changed (Lightroom): [`follow_orientation`] → [`turn_photo`] (everything stored);
//! - the photo's own 90° turns changed (develop settings, `Settings::rotate`): the app turns only what shows the
//!   development ([`Cache::turn`] with `developed_only`, [`turn_developed`]); the camera previews in the store do
//!   not carry those turns.

use std::path::Path;

use super::{developed_index, developed_path, encode_jpeg, extra_rotation, follows_library_orientation, has_mark, quarter, remove_developed, rotate, with_mark, Cache, DEVELOPED_QUALITY, QUALITY};

/// What became of a stored preview.
enum Turned {
    /// turned and written back (new size in bytes)
    Done(u64),
    /// not a readable JPEG: better made again than shown the wrong way round
    Unreadable,
    /// could not be written (volume full …): the old one stays
    NotWritten,
}

/// Turn one stored JPEG in place (atomic rename), at the quality of its store; keeps the mark of a developed preview.
fn turn_jpeg(path: &Path, quarters: u8, quality: u8) -> Turned {
    let Ok(bytes) = std::fs::read(path) else { return Turned::Unreadable };
    let Ok(img) = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg) else { return Turned::Unreadable };
    let Some(out) = encode_jpeg(&rotate(img.to_rgb8(), quarters), quality) else { return Turned::NotWritten };
    let out = if bytes.len() >= 32 && has_mark(&bytes[..32]) { with_mark(out) } else { out };
    let part = path.with_extension("turn");
    if std::fs::write(&part, &out).is_err() || std::fs::rename(&part, path).is_err() {
        let _ = std::fs::remove_file(&part);
        return Turned::NotWritten;
    }
    Turned::Done(out.len() as u64)
}

impl Cache {
    /// Turn the stored levels of `key` by `quarters` clockwise. `developed_only`: only the previews marked as the
    /// development (the camera previews do not carry the photo's own turns). Returns: levels turned.
    pub fn turn(&self, key: u64, quarters: u8, developed_only: bool) -> usize {
        if quarters % 4 == 0 {
            return 0;
        }
        self.levels_of(key).into_iter().filter(|&l| (!developed_only || self.is_developed(key, l)) && self.turn_level(key, l, quarters)).count()
    }

    /// Turn one stored level by `quarters` clockwise. An unreadable one is removed (made again rather than shown
    /// the wrong way round). Returns: turned.
    pub fn turn_level(&self, key: u64, level: u32, quarters: u8) -> bool {
        if !self.has(key, level) {
            return false;
        }
        if quarters % 4 == 0 {
            return true;
        }
        match turn_jpeg(&self.path(key, level), quarters, QUALITY) {
            Turned::Done(bytes) => {
                let mut s = self.state.lock().unwrap();
                if let Some(last) = s.files.get(&(key, level)).map(|e| e.last) {
                    s.add((key, level), bytes, last);
                }
                true
            }
            Turned::Unreadable => {
                self.remove(key, level);
                false
            }
            Turned::NotWritten => false,
        }
    }
}

/// Turn a JPEG preview kept elsewhere (e.g. the app's last developed view) in place, at the quality of the developed
/// previews. Returns: turned.
pub fn turn_file(path: &Path, quarters: u8) -> bool {
    quarters % 4 == 0 || matches!(turn_jpeg(path, quarters, DEVELOPED_QUALITY), Turned::Done(_))
}

/// Turn every developed grid preview of `file` by `quarters` clockwise. Returns: levels turned.
pub fn turn_developed(file: i64, quarters: u8) -> usize {
    if quarters % 4 == 0 {
        return 0;
    }
    let levels = developed_index().lock().unwrap().get(&file).cloned().unwrap_or_default();
    levels.into_iter().filter(|&l| turn_developed_level(file, l, quarters)).count()
}

/// Turn the developed grid preview of `file` in this level (if there) by `quarters` clockwise. Returns: turned.
pub fn turn_developed_level(file: i64, level: u32, quarters: u8) -> bool {
    if !super::has_developed(file, level) {
        return false;
    }
    match turn_jpeg(&developed_path(file, level), quarters, DEVELOPED_QUALITY) {
        Turned::Done(_) => true,
        Turned::Unreadable => {
            remove_developed(file, &[level]);
            false
        }
        Turned::NotWritten => false,
    }
}

/// The library orientation of a photo changed: everything stored of it turns along – the store under `key` (camera
/// previews and offline copy) and its developed grid previews. Returns: previews turned.
pub fn turn_photo(cache: &Cache, key: u64, file: i64, quarters: u8) -> usize {
    cache.turn(key, quarters, false) + turn_developed(file, quarters)
}

/// Image IDs of a file (the original and its virtual copies).
pub fn images_of_file(db: &crate::db::Db, file: i64) -> Vec<i64> {
    let Ok(mut st) = db.conn.prepare_cached("SELECT id FROM image WHERE file = ?1") else { return Vec::new() };
    st.query_map([file], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
}

/// Quarter turns (clockwise) the previews of a photo need when its library orientation changes from `old` to `new`:
/// the change of [`extra_rotation`]. `None`: not knowable here (the file's own orientation would be needed and the
/// file is not reachable).
pub fn orientation_turn(path: &Path, format: &str, old: Option<i64>, new: Option<i64>) -> Option<u8> {
    if old == new || !follows_library_orientation(format) {
        return Some(0);
    }
    if path.is_file() {
        return Some((extra_rotation(path, format, new) + 4 - extra_rotation(path, format, old)) % 4);
    }
    // both pure rotations: the file's own orientation cancels out
    let (a, b) = (old.and_then(quarter)?, new.and_then(quarter)?);
    Some((b + 4 - a) % 4)
}

/// After the library orientation of these files changed (`(file, orientation before)`; the database holds the new
/// one): turn their stored previews. A photo whose turn cannot be known (file not reachable, orientation unknown
/// before) keeps its previews. Returns: previews turned.
pub fn follow_orientation(db: &crate::db::Db, cache: &Cache, changed: &[(i64, Option<i64>)]) -> usize {
    let Ok(mut st) = db.conn.prepare_cached(
        "SELECT s.path || o.path || d.name, d.format, coalesce(d.size, 0), coalesce(d.mtime, 0), d.orientation FROM file d JOIN folder o ON o.id = d.folder JOIN root_folder s ON s.id = o.root WHERE d.id = ?1",
    ) else {
        return 0;
    };
    let mut n = 0;
    for &(file, before) in changed {
        let Ok((path, format, size, mtime, now)) = st.query_row([file], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, Option<i64>>(4)?))) else { continue };
        match orientation_turn(Path::new(&path), &format, before, now) {
            Some(q) => {
                n += turn_photo(cache, super::cache_key(&path, size, mtime), file, q);
                // the store by image ID: the original and every virtual copy of the file
                for image in images_of_file(db, file) {
                    n += cache.store().turn(image, q, false);
                }
            }
            None => eprintln!("previews: orientation of {path} changed ({before:?} → {now:?}), turn not knowable while the file is not reachable"),
        }
    }
    n
}
