//! Small previews made for a smaller size than the chosen one (the size was raised while the drive of the originals was
//! not connected, or an update kept 512 px): made again in the chosen size. The old preview stays until the new one is
//! there, and what it shows does not change.
//!
//! - [`from_offline`]: reduced from the offline copy, without the original, when both show the same.
//! - [`from_original`]: the camera's picture is read again from the original.
//! - Developments without such an offline copy are developed again elsewhere (the app's `edited_thumbs`).

use std::path::{Path, PathBuf};

use image::RgbImage;

use super::store::{mark_of_bytes, Kind, Look, Mark, Space, Store, Written, EDGE_CHOICES};
use super::{downscale, jpeg_downscaled, load_upright};

/// Was a preview of this long edge made for a smaller choice than `chosen`? Any other edge is the photo's (or its
/// crop's) own: such a preview cannot get larger and is not made again.
pub fn reduced_to_smaller_choice(edge: u32, chosen: u32) -> bool {
    edge + 1 < chosen && EDGE_CHOICES.iter().any(|&c| c < chosen && c.abs_diff(edge) <= 1)
}

/// The small preview of `id` is too small for `chosen`: what it shows. A camera picture that has no more pixels carries
/// the size it was tried for as its revision.
pub fn outgrown(st: &Store, id: i64, chosen: u32) -> Option<Look> {
    if !st.edge(id, Kind::Small).is_some_and(|e| reduced_to_smaller_choice(e, chosen)) {
        return None;
    }
    let m = st.mark(id, Kind::Small)?;
    (m.look == Look::Developed || m.rev < chosen).then_some(m.look)
}

/// A stored preview as read, to notice that somebody else wrote it meanwhile.
pub(super) struct Read {
    path: PathBuf,
    bytes: Vec<u8>,
    pub(super) mark: Mark,
}

impl Read {
    pub(super) fn of(st: &Store, id: i64, kind: Kind) -> Option<Read> {
        if !st.has(id, kind) {
            return None;
        }
        let path = st.path(id, kind);
        let bytes = std::fs::read(&path).ok()?;
        let mark = mark_of_bytes(&bytes[..bytes.len().min(256)]);
        Some(Read { path, bytes, mark })
    }

    pub(super) fn unchanged(&self) -> bool {
        std::fs::read(&self.path).is_ok_and(|b| b == self.bytes)
    }
}

/// Do two pictures show the same (crop, turn, brightness, colour), whatever their size?
fn agree(a: &RgbImage, b: &RgbImage) -> bool {
    const SIDE: u32 = 48;
    let shape = |i: &RgbImage| i.width() as f32 / i.height().max(1) as f32;
    if (shape(a) / shape(b) - 1.0).abs() > 0.02 {
        return false;
    }
    let tiny = |i: &RgbImage| image::imageops::thumbnail(i, SIDE, SIDE);
    let (a, b) = (tiny(a), tiny(b));
    let sum: u64 = a.as_raw().iter().zip(b.as_raw()).map(|(x, y)| x.abs_diff(*y) as u64).sum();
    sum as f32 / a.as_raw().len() as f32 <= 3.0
}

/// Makes the small preview from the offline copy. A development only from a copy of the same development (same
/// fingerprint, or the pictures agree); a camera picture from whatever the copy shows, as for every new preview.
/// Returns: written.
pub fn from_offline(st: &Store, id: i64, chosen: u32) -> bool {
    let (Some(small), Some(copy)) = (Read::of(st, id, Kind::Small), Read::of(st, id, Kind::Offline)) else { return false };
    let Some(img) = jpeg_downscaled(&copy.bytes, chosen).map(|i| downscale(i, chosen)) else { return false };
    let Some(old) = jpeg_downscaled(&small.bytes, chosen) else { return false };
    if img.width().max(img.height()) <= old.width().max(old.height()) {
        return false;
    }
    let mark = match small.mark.look {
        Look::Camera => copy.mark,
        Look::Developed => {
            let same = copy.mark.look == Look::Developed && if small.mark.fp.is_some() && copy.mark.fp.is_some() { small.mark.fp == copy.mark.fp } else { agree(&old, &img) };
            if !same {
                return false;
            }
            small.mark
        }
    };
    small.unchanged() && st.write(id, Kind::Small, &img, &mark, Space::Keep) == Written::Yes
}

/// Reads the camera's picture again from the original. A photo without more pixels keeps its preview, marked as tried.
/// Returns: a larger preview was written.
pub fn from_original(st: &Store, id: i64, chosen: u32, path: &Path, format: &str, orientation: Option<i64>) -> Result<bool, String> {
    let Some(small) = Read::of(st, id, Kind::Small).filter(|s| s.mark.look == Look::Camera) else { return Ok(false) };
    let img = downscale(load_upright(path, format, chosen, orientation)?.0, chosen);
    if !small.unchanged() {
        return Ok(false);
    }
    let mark = Mark { rev: chosen, ..small.mark };
    if st.edge(id, Kind::Small).is_some_and(|e| img.width().max(img.height()) <= e) {
        st.adopt(id, Kind::Small, &small.bytes, &mark);
        return Ok(false);
    }
    match st.write(id, Kind::Small, &img, &mark, Space::Keep) {
        Written::Yes => Ok(true),
        Written::NoSpace => Err("no space".into()),
        Written::Failed => Err("not written".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pic(w: u32, h: u32, v: u8) -> RgbImage {
        RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, v]))
    }

    fn store(name: &str) -> (PathBuf, Store) {
        let dir = std::env::temp_dir().join(format!("graineo-regrow-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut st = Store::open(&dir);
        st.min_free = 0;
        (dir, st)
    }

    fn put(st: &Store, id: i64, kind: Kind, img: &RgbImage, mark: Mark) {
        assert!(st.write(id, kind, img, &mark, Space::Force) == Written::Yes);
    }

    #[test]
    fn only_previews_of_a_smaller_choice_are_made_again() {
        assert!(reduced_to_smaller_choice(1280, 2048) && reduced_to_smaller_choice(512, 1280));
        assert!(!reduced_to_smaller_choice(1280, 1280) && !reduced_to_smaller_choice(2048, 1280));
        assert!(!reduced_to_smaller_choice(1808, 2048), "render of a Quattro");
        assert!(!reduced_to_smaller_choice(700, 2048), "narrow crop");
    }

    #[test]
    fn a_development_grows_from_the_copy_of_the_same_development_only() {
        let (dir, st) = store("dev");
        let unknown = Mark::developed_unknown(None);
        // 1 same picture, 2 brighter meanwhile, 3 another crop, 4 same fingerprint, 5 another fingerprint
        for id in 1..=5 {
            put(&st, id, Kind::Offline, &pic(1800, 1200, 90), if id >= 4 { Mark::developed(7, None, 0) } else { unknown });
        }
        put(&st, 1, Kind::Small, &pic(512, 341, 90), unknown);
        put(&st, 2, Kind::Small, &pic(512, 341, 130), unknown);
        put(&st, 3, Kind::Small, &pic(512, 512, 90), unknown);
        put(&st, 4, Kind::Small, &pic(512, 341, 90), Mark::developed(7, None, 0));
        put(&st, 5, Kind::Small, &pic(512, 341, 90), Mark::developed(8, None, 0));
        let grown: Vec<i64> = (1..=5).filter(|&id| outgrown(&st, id, 1280) == Some(Look::Developed) && from_offline(&st, id, 1280)).collect();
        assert_eq!(grown, [1, 4]);
        assert_eq!(st.edge(1, Kind::Small), Some(1280));
        assert_eq!(st.mark(4, Kind::Small).unwrap().fp, Some(7), "the fingerprint stays");
        assert_eq!(st.edge(2, Kind::Small), Some(512), "the newer one stays");
        assert_eq!(outgrown(&st, 1, 1280), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_camera_picture_is_read_again_and_a_small_original_only_once() {
        let (dir, st) = store("camera");
        let (large, tiny) = (dir.join("large.jpg"), dir.join("tiny.jpg"));
        pic(1600, 1066, 50).save(&large).unwrap();
        pic(512, 341, 50).save(&tiny).unwrap();
        for id in [1, 2, 3] {
            put(&st, id, Kind::Small, &pic(512, 341, 50), Mark::camera(None));
        }
        assert_eq!(outgrown(&st, 1, 1280), Some(Look::Camera));
        assert_eq!(from_original(&st, 1, 1280, &large, "JPG", None), Ok(true));
        assert_eq!((st.edge(1, Kind::Small), outgrown(&st, 1, 1280)), (Some(1280), None));
        assert_eq!(outgrown(&st, 1, 2048), Some(Look::Camera), "a larger choice later asks again");
        assert_eq!(from_original(&st, 2, 1280, &tiny, "JPG", None), Ok(false));
        assert_eq!((st.edge(2, Kind::Small), outgrown(&st, 2, 1280)), (Some(512), None), "tried");
        assert!(from_original(&st, 3, 1280, &dir.join("gone.jpg"), "JPG", None).is_err());
        assert_eq!((st.edge(3, Kind::Small), outgrown(&st, 3, 1280)), (Some(512), Some(Look::Camera)), "drive away: stays, asked again");
        let _ = std::fs::remove_dir_all(dir);
    }
}
