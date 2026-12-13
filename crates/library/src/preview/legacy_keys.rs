//! Preview keys up to 1.8.1 carried the library orientation: a photo whose orientation became known after the import
//! (the shooting data are read after the preview was made) got a new key, and its previews – the offline copy of a
//! RAW included – were made a second time, although they looked the same (forum report: previews of a large import
//! got slow towards the end). Since then the key names the file version only ([`super::cache_key`]).
//!
//! [`adopt`] moves the entries of such old keys to the plain key once (rename, nothing is decoded or developed), so
//! nothing is made again after the update. A marker in the store folder says it ran.

use std::collections::HashMap;

use super::Cache;

/// Marker file in the store folder: the old keys were moved.
const MARKER: &str = "keys-without-orientation";

/// The key of a preview as it was up to 1.8.1 (`key` = [`super::cache_key`]).
pub fn legacy_key(key: u64, orientation: Option<i64>) -> u64 {
    match orientation {
        Some(o) if o != 1 => key ^ (o as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15),
        _ => key,
    }
}

/// One photo of the library as far as moving its old key needs it.
pub struct Photo {
    /// key now ([`super::cache_key`])
    pub key: u64,
    pub orientation: Option<i64>,
    /// file from the Lightroom catalog: its orientation may differ from the file's own (a rotation in Lightroom)
    pub from_lightroom: bool,
    /// width × height as the library shows the photo (stored size turned by the orientation), if known
    pub upright: Option<(u32, u32)>,
}

/// Has the move run for this store?
pub fn done(cache: &Cache) -> bool {
    cache.folder().join(MARKER).exists()
}

/// Does a stored preview contradict the shape the library knows (portrait against landscape)? Reads only the JPEG
/// header in the store. Unknown shape, square photo or unreadable header: no contradiction.
fn wrong_shape(cache: &Cache, key: u64, level: u32, upright: Option<(u32, u32)>) -> bool {
    let Some((w, h)) = upright.filter(|&(w, h)| w != h) else { return false };
    match image::image_dimensions(cache.path(key, level)) {
        Ok((pw, ph)) if pw != ph => (pw > ph) != (w > h),
        _ => false,
    }
}

/// Move the entries of old keys to the plain key, once per store (a marker in its folder). Nothing is decoded and
/// nothing is made again, except where an entry would show the photo turned the wrong way:
/// - an entry of the old key always moves (it was the one shown); per level it replaces the one under the plain key,
///   except that a preview showing the development is never replaced by a camera preview;
/// - an entry already under the plain key was made while the orientation was not known yet. It shows the same as
///   the old key, unless the library orientation differs from the file's own – which only a rotation in Lightroom
///   does. For a photo from Lightroom such an entry goes only if its shape contradicts the library's
///   (portrait against landscape); a turn by 180° cannot be told apart this way and stays.
///
/// Returns: (entries moved, entries removed because turned the wrong way).
pub fn adopt(cache: &Cache, photos: impl IntoIterator<Item = Photo>) -> (usize, usize) {
    if done(cache) {
        return (0, 0);
    }
    let t = sysdirs::clock::Instant::now();
    let mut by_key: HashMap<u64, Vec<u32>> = HashMap::new();
    for &(k, l) in cache.state.lock().unwrap().files.keys() {
        by_key.entry(k).or_default().push(l);
    }
    let (mut moved, mut removed) = (0, 0);
    for p in photos {
        let old = legacy_key(p.key, p.orientation);
        if old == p.key {
            continue;
        }
        let levels = by_key.remove(&old).unwrap_or_default();
        let plain = by_key.get(&p.key).cloned().unwrap_or_default();
        for &l in &levels {
            let keep_plain = plain.contains(&l) && cache.is_developed(p.key, l) && !cache.is_developed(old, l) && !wrong_shape(cache, p.key, l, p.upright);
            if keep_plain {
                cache.remove(old, l);
            } else if cache.move_level(old, p.key, l, true) {
                moved += 1;
            }
        }
        if p.from_lightroom {
            for &l in plain.iter().filter(|l| !levels.contains(l)) {
                if wrong_shape(cache, p.key, l, p.upright) {
                    cache.remove(p.key, l);
                    removed += 1;
                }
            }
        }
    }
    let _ = std::fs::write(cache.folder().join(MARKER), b"");
    eprintln!("previews: {moved} entries moved from keys with orientation, {removed} turned the wrong way removed, in {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    (moved, removed)
}
