//! White balance picker for RAWs and finished images: which light (Kelvin, tint) makes a sampled spot neutral.
//!
//! The sample is a mean of the app's sensor stage around the clicked point (see the app's `wb_picker`), so it is
//! linear and differs per path:
//! - graineo RAW: camera RGB, white-balanced as shot (`info.wb`) → divided by the as-shot gains it is the camera
//!   neutral of the light, converted with the file's matrices ([`wb::temp_from_neutral`]).
//! - finished image (JPEG, HEIC …): linear sRGB; the light is the white whose sRGB value the sample is.
//! - Apple path: linear Rec. 2020 already balanced by the engine for the white balance it was opened with
//!   ([`apple::AppleDev::opened_white`]); the sample's colour is adapted back from D65 to that white (Bradford), so a
//!   neutral sample gives the opened white balance exactly and a coloured one the light it implies.
//!
//! [`Light::exact`] tells whether the result can be reproduced: the white balance is stored as Kelvin and tint, which
//! cover 2000–50 000 K; a light outside that range (or one the matrices cannot reach) would be clamped and the spot
//! would not come out neutral.

use raw::color;

use crate::{wb, RawDoc};

/// Largest deviation per channel of the round trip light → camera neutral for an exact result.
pub const ROUND_TRIP_MAX: f32 = 0.01;

/// The light a neutral sample implies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    pub kelvin: f32,
    pub tint: f32,
    /// the white balance (Kelvin, tint) makes the spot neutral (within [`ROUND_TRIP_MAX`]); `false`: outside the
    /// range of the scale, the spot keeps a cast
    pub exact: bool,
}

/// What the picker needs of a document to turn a sample into a light: plain data, taken once when the photo is
/// opened ([`crate::RawFacts::wb_pick`]), so the live readout under the pointer needs no document.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Basis {
    /// Apple path: the white balance the engine opened the photo with (Kelvin, tint)
    Apple { opened: (f32, f32) },
    /// graineo RAW or finished image: as-shot gains and the file's matrices
    Matrices { gains: [f32; 3], calibration: Vec<color::Calibration>, analog_balance: Option<[f32; 3]> },
}

impl Basis {
    pub fn of(doc: &RawDoc) -> Self {
        match &doc.apple {
            Some(a) => Basis::Apple { opened: a.opened_white() },
            None => Basis::Matrices { gains: doc.info.wb.unwrap_or([1.0; 3]), calibration: doc.info.calibration.clone(), analog_balance: doc.info.analog_balance },
        }
    }

    /// Light of a sample `p` of the document's preview (linear, see the module text). `None` for an unusable sample
    /// (zero or negative channel).
    pub fn light(&self, p: [f64; 3]) -> Option<Light> {
        if !p.iter().all(|v| v.is_finite() && *v > 0.0) {
            return None;
        }
        match self {
            Basis::Apple { opened } => apple_light(*opened, p.map(|v| v as f32)),
            Basis::Matrices { gains, calibration, analog_balance } => {
                let cam = [p[0] as f32 / gains[0], p[1] as f32 / gains[1], p[2] as f32 / gains[2]];
                let n = [cam[0] / cam[1], 1.0, cam[2] / cam[1]];
                let (kelvin, tint) = wb::temp_from_neutral_with(calibration, *analog_balance, n)?;
                let exact = wb::neutral_for_with(calibration, *analog_balance, kelvin, tint).is_some_and(|b| (0..3).all(|i| (b[i] / n[i] - 1.0).abs() <= ROUND_TRIP_MAX));
                Some(Light { kelvin, tint, exact })
            }
        }
    }
}

/// Light of a sample `p` of the document's preview (see [`Basis::light`]).
pub fn light_of(doc: &RawDoc, p: [f64; 3]) -> Option<Light> {
    Basis::of(doc).light(p)
}

/// Apple path: `p` is linear Rec. 2020 rendered for the white balance `opened`; the light that makes it neutral.
pub fn apple_light(opened: (f32, f32), p: [f32; 3]) -> Option<Light> {
    let xyz = color::mulv(&color::rec2020_to_xyz_d65(), p);
    if !(xyz[1] > 0.0) {
        return None;
    }
    // the engine adapted the opened white to D65: adapt back
    let w = color::xy_to_xyz(wb::temp_to_xy(opened.0, opened.1));
    let back = color::mulv(&color::bradford(color::xy_to_xyz(color::D65_XY), w), xyz);
    let xy = color::xyz_to_xy(back);
    if !xy.iter().all(|v| v.is_finite() && *v > 0.0) {
        return None;
    }
    let (kelvin, tint) = wb::xy_to_temp(xy);
    let again = wb::temp_to_xy(kelvin, tint);
    let exact = (again[0] - xy[0]).abs() < 2e-3 && (again[1] - xy[1]).abs() < 2e-3;
    Some(Light { kelvin, tint, exact })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A neutral sample on the Apple path keeps the white balance the preview was rendered with.
    #[test]
    fn apple_neutral_sample_is_the_opened_white() {
        for (k, t) in [(5500.0, 10.0), (3200.0, -5.0), (7500.0, 20.0)] {
            let l = apple_light((k, t), [0.4, 0.4, 0.4]).unwrap();
            assert!((l.kelvin - k).abs() < 15.0 && (l.tint - t).abs() < 0.3 && l.exact, "{k}/{t} → {l:?}");
        }
    }

    /// A warm (orange) sample on the Apple path means warmer light than the opened one.
    #[test]
    fn apple_warm_sample_means_warmer_light() {
        let l = apple_light((5500.0, 10.0), [0.5, 0.4, 0.3]).unwrap();
        assert!(l.kelvin < 4500.0, "{l:?}");
        let l = apple_light((5500.0, 10.0), [0.3, 0.4, 0.5]).unwrap();
        assert!(l.kelvin > 7000.0, "{l:?}");
    }

    #[test]
    fn unusable_samples() {
        assert_eq!(apple_light((5500.0, 10.0), [0.0, 0.0, 0.0]), None);
    }

    /// The picker's data (`Basis`, carried in `RawFacts`) gives the same light as the former reading of the document,
    /// also after a serde round trip. Photos: `GRAINEO_TEST_AUTO_DIR` (e.g. DSCF7106.RAF); a synthetic JPEG always.
    #[test]
    fn basis_equals_the_document_path() {
        let dir = sysdirs::temp_dir().join(format!("graineo-wb-basis-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let jpg = dir.join("grey.jpg");
        image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([120 + (x % 9) as u8, 118, 110 + (y % 7) as u8])).save(&jpg).unwrap();
        let mut files = vec![jpg];
        if let Some(d) = std::env::var_os("GRAINEO_TEST_AUTO_DIR") {
            files.push(std::path::Path::new(&d).join("DSCF7106.RAF"));
        }
        for f in files {
            let doc = RawDoc::open(&f, &|| true).unwrap().unwrap();
            let basis = Basis::of(&doc);
            let back: Basis = serde_json::from_str(&serde_json::to_string(&basis).unwrap()).unwrap();
            assert_eq!(back, basis);
            for p in [[0.2, 0.2, 0.2], [0.5, 0.4, 0.3], [0.3, 0.4, 0.5], [0.9, 0.5, 0.1], [0.0, 0.1, 0.1]] {
                // the former path, reading the document
                let old = (|| {
                    if !p.iter().all(|v: &f64| v.is_finite() && *v > 0.0) {
                        return None;
                    }
                    let gains = doc.info.wb.unwrap_or([1.0; 3]);
                    let n = [p[0] as f32 / gains[0] / (p[1] as f32 / gains[1]), 1.0, p[2] as f32 / gains[2] / (p[1] as f32 / gains[1])];
                    let (kelvin, tint) = wb::temp_from_neutral(&doc.info, n)?;
                    let exact = wb::neutral_for(&doc.info, kelvin, tint).is_some_and(|b| (0..3).all(|i| (b[i] / n[i] - 1.0).abs() <= ROUND_TRIP_MAX));
                    Some(Light { kelvin, tint, exact })
                })();
                assert_eq!(back.light(p), old, "{f:?} {p:?}");
            }
        }
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }
}
