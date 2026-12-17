//! The framing the camera chose for a Sigma X3F ("As shot", e.g. 21:9 or 4:3 in the camera menu). The sensor image is
//! always stored whole; the chosen format only lives in the embedded JPEG. graineo always shows the whole sensor
//! image; the crop tool offers this framing as a format ("As shot") so that it can be restored at any time.

use std::path::Path;

/// Camera framing of `path` as normalised `[x, y, width, height]` in the upright image (`None`: not an X3F, not
/// readable, or the camera used the whole image). Reads metadata only.
pub fn as_shot_crop(path: &Path) -> Option<[f32; 4]> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if ext != "x3f" && ext != "x3i" {
        return None;
    }
    let crop = x3f_core::read_as_shot_crop(path).ok()??;
    differs_from_whole(crop)
}

/// The framing, unless it is the whole image (then there is nothing to restore).
pub fn differs_from_whole(crop: [f32; 4]) -> Option<[f32; 4]> {
    let [x, y, w, h] = crop;
    let sane = crop.iter().all(|v| v.is_finite()) && w > 0.05 && h > 0.05 && x >= -1e-3 && y >= -1e-3 && x + w <= 1.001 && y + h <= 1.001;
    (sane && (w < 0.995 || h < 0.995)).then_some(crop)
}

/// The crop value of the settings (`[centre x, centre y, width, height]`, relative to the upright image) for a camera
/// framing.
pub fn to_crop_setting(crop: [f32; 4]) -> [f32; 4] {
    let [x, y, w, h] = crop;
    [x + w / 2.0, y + h / 2.0, w, h]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_image_is_no_framing() {
        assert_eq!(differs_from_whole([0.0, 0.0, 1.0, 1.0]), None);
        assert_eq!(differs_from_whole([0.0, 0.0, 0.999, 1.0]), None);
    }

    #[test]
    fn a_centred_21_9_frame_is_kept() {
        // 3:2 photo, 21:9 frame: full width, height 3/2 ÷ 7/3 = 0.643, centred
        let h = (3.0 / 2.0) / (21.0 / 9.0);
        let crop = [0.0, (1.0 - h) / 2.0, 1.0, h];
        assert_eq!(differs_from_whole(crop), Some(crop));
        let s = to_crop_setting(crop);
        assert!((s[0] - 0.5).abs() < 1e-6 && (s[1] - 0.5).abs() < 1e-6 && (s[3] - h).abs() < 1e-6);
    }

    #[test]
    fn nonsense_is_refused() {
        assert_eq!(differs_from_whole([0.0, 0.0, f32::NAN, 0.5]), None);
        assert_eq!(differs_from_whole([0.9, 0.0, 0.5, 0.5]), None);
        assert_eq!(differs_from_whole([0.0, 0.0, 0.01, 0.5]), None);
    }

    #[test]
    fn other_files_have_none() {
        assert_eq!(as_shot_crop(Path::new("/nowhere/photo.jpg")), None);
        assert_eq!(as_shot_crop(Path::new("/nowhere/missing.x3f")), None);
    }
}
