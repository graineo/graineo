//! graineo's develop settings → Camera Raw settings (`crs:`) for the sidecar ([`library::xmp_crs`]), so that a photo
//! edited here opens in Lightroom or Camera Raw with similar settings.
//!
//! The mapping is the inverse of the handover from Lightroom ([`crate::lightroom::to_settings`], process 2012): the
//! same factors, so that graineo reads its own values back (round trip, tests below) and Lightroom shows about the
//! look the handover was tuned to. Only settings with a clear counterpart are written: basic tone, white balance,
//! presence, colour mixer, black & white mix, colour grading, tone curve, detail (sharpening, noise reduction),
//! lens corrections, effects (vignette, grain) and crop/straighten. Not written (no counterpart in Camera Raw):
//! looks and camera profiles, film simulation, darkroom, local adjustments (masks), retouching, perspective, Sigma's
//! own settings. Lightroom develops with its own camera profile, so the result is similar, not identical.
//!
//! Only RAW files of the general path: Lightroom does not open Sigma X3F, and for finished images (JPEG, TIFF …) it
//! reads the metadata inside the file, never a sidecar.

use develop::Settings;
use library::xmp_crs::{Crs, Source};

use crate::lightroom::{LR_CLARITY, LR_CONTRAST, LR_DEHAZE, LR_HIGHLIGHTS, LR_SHADOWS};

/// Version fields: settings format and process version 2012 ("11.0"), as graineo's DNG export writes them; Lightroom
/// takes them as an edit and offers to update the process itself.
const VERSION: &str = "15.0";
const PROCESS: &str = "11.0";

const BANDS: [&str; 8] = ["Red", "Orange", "Yellow", "Green", "Aqua", "Blue", "Purple", "Magenta"];

/// The mapper registered with the library ([`library::xmp_crs::register`]).
pub fn mapper(src: &Source) -> Option<Crs> {
    if !library::is_raw(src.format) || matches!(src.format, "X3F" | "X3I") {
        return None;
    }
    let s: Settings = serde_json::from_str(src.settings).ok()?;
    let name = src.path.file_name().map(|n| n.to_string_lossy().into_owned());
    Some(from_settings(&s, camera_quarters(src.orientation), name.as_deref()))
}

/// Quarter turns clockwise of an EXIF orientation (mirrored ones count as upright).
pub fn camera_quarters(exif: Option<i64>) -> u8 {
    match exif {
        Some(6) => 1,
        Some(3) => 2,
        Some(8) => 3,
        _ => 0,
    }
}

fn int(v: f64) -> String {
    format!("{}", v.round() as i64)
}

/// −1 … +1 → −100 … +100.
fn pct(v: f32) -> String {
    int((v as f64 * 100.0).clamp(-100.0, 100.0))
}

/// Inverse of `lightroom::tuned` (v = sign · factor · |x|^exponent), as −100 … +100.
fn untuned(v: f64, (factor, exponent): (f64, f64)) -> String {
    int((v.signum() * (v.abs() / factor).powf(1.0 / exponent) * 100.0).clamp(-100.0, 100.0))
}

/// Camera Raw settings of `s`. `camera_q`: the camera's orientation in quarter turns (Lightroom's crop refers to the
/// image before turning); `file`: name of the RAW (`crs:RawFileName`).
pub fn from_settings(s: &Settings, camera_q: u8, file: Option<&str>) -> Crs {
    let mut a: Vec<(&str, String)> = vec![("Version", VERSION.into()), ("ProcessVersion", PROCESS.into())];
    if let Some(f) = file {
        a.push(("RawFileName", f.to_string()));
    }
    a.extend([
        ("HasSettings", "True".into()),
        ("AlreadyApplied", "False".into()),
        // basic tone
        ("Exposure2012", format!("{:+.2}", s.exposure.clamp(-5.0, 5.0))),
        ("Contrast2012", int((s.contrast / LR_CONTRAST * 100.0).clamp(-100.0, 100.0))),
        ("Highlights2012", untuned(s.highlight, LR_HIGHLIGHTS)),
        ("Shadows2012", untuned(s.shadow, LR_SHADOWS)),
        ("Whites2012", pct(s.raw.whites)),
        ("Blacks2012", pct(s.raw.blacks)),
        // presence
        ("Texture", pct(s.raw.texture)),
        ("Clarity2012", int((s.clarity as f64 / LR_CLARITY * 100.0).clamp(-100.0, 100.0))),
        ("Dehaze", int((s.dehaze as f64 / LR_DEHAZE * 100.0).clamp(-100.0, 100.0))),
        ("Vibrance", pct(s.vibrance)),
        ("Saturation", pct(s.saturation)),
    ]);
    // white balance
    match s.raw.wb_mode.as_str() {
        "custom" => {
            a.push(("WhiteBalance", "Custom".into()));
            a.push(("Temperature", int(s.raw.temperature as f64)));
            a.push(("Tint", int(s.raw.tint as f64)));
        }
        mode => a.push((
            "WhiteBalance",
            match mode {
                "auto" => "Auto",
                "daylight" => "Daylight",
                "cloudy" => "Cloudy",
                "shade" => "Shade",
                "tungsten" => "Tungsten",
                "fluorescent" => "Fluorescent",
                "flash" => "Flash",
                _ => "As Shot",
            }
            .into(),
        )),
    }
    // detail: Lightroom's default sharpening (40) is "no additional sharpening" in the handover
    a.extend([
        ("Sharpness", int((40.0 + s.sharpen as f64 / 1.5 * 100.0).clamp(0.0, 150.0))),
        ("SharpenRadius", format!("{:+.1}", s.sharpen_radius.clamp(0.5, 3.0))),
        ("SharpenEdgeMasking", int((s.sharpen_mask as f64 * 100.0).clamp(0.0, 100.0))),
        ("LuminanceSmoothing", int(s.raw.nr_luma.clamp(0.0, 100.0) as f64)),
        ("LuminanceNoiseReductionDetail", int(s.raw.nr_luma_detail.clamp(0.0, 100.0) as f64)),
        ("ColorNoiseReduction", int(s.raw.nr_color.clamp(0.0, 100.0) as f64)),
        ("ColorNoiseReductionDetail", int(s.raw.nr_color_detail.clamp(0.0, 100.0) as f64)),
    ]);
    // lens corrections (Lightroom chooses its own profile for the lens)
    a.extend([
        ("LensProfileEnable", if s.raw.lens { "1" } else { "0" }.into()),
        ("LensProfileDistortionScale", int((s.raw.lens_distortion as f64 * 100.0).clamp(0.0, 200.0))),
        ("LensProfileVignettingScale", int((s.raw.lens_vignette as f64 * 100.0).clamp(0.0, 200.0))),
        ("AutoLateralCA", if s.raw.lens_ca { "1" } else { "0" }.into()),
        ("DefringePurpleAmount", int((s.defringe_purple_amount as f64 * 20.0).clamp(0.0, 20.0))),
        ("DefringePurpleHueLo", int(s.defringe_purple_hue[0].min(s.defringe_purple_hue[1]) as f64)),
        ("DefringePurpleHueHi", int(s.defringe_purple_hue[0].max(s.defringe_purple_hue[1]) as f64)),
        ("DefringeGreenAmount", int((s.defringe_green_amount as f64 * 20.0).clamp(0.0, 20.0))),
        ("DefringeGreenHueLo", int(s.defringe_green_hue[0].min(s.defringe_green_hue[1]) as f64)),
        ("DefringeGreenHueHi", int(s.defringe_green_hue[0].max(s.defringe_green_hue[1]) as f64)),
    ]);
    // effects
    a.extend([
        ("PostCropVignetteAmount", pct(s.vignette)),
        ("PostCropVignetteMidpoint", int((s.vignette_mid as f64 * 100.0).clamp(0.0, 100.0))),
        ("PostCropVignetteStyle", "1".into()),
        ("GrainAmount", int((s.grain_amount as f64 * 100.0).clamp(0.0, 100.0))),
        ("GrainSize", int((s.grain_size as f64 * 25.0).clamp(0.0, 100.0))),
        ("GrainFrequency", int((s.grain_rough as f64 * 100.0).clamp(0.0, 100.0))),
    ]);
    let mut attrs: Vec<(String, String)> = a.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    // colour mixer and black & white mix
    for (k, kind) in ["Hue", "Saturation", "Luminance"].iter().enumerate() {
        for (i, band) in BANDS.iter().enumerate() {
            attrs.push((format!("{kind}Adjustment{band}"), pct(s.hsl[i][k])));
        }
    }
    attrs.push(("ConvertToGrayscale".into(), if s.monochrome { "True" } else { "False" }.into()));
    if s.monochrome {
        for (i, band) in BANDS.iter().enumerate() {
            attrs.push((format!("GrayMixer{band}"), pct(s.gray_mix[i])));
        }
    }
    // colour grading (the same keys graineo's DNG export writes)
    attrs.extend(develop::xmp::lightroom_color_grade(s).into_iter().map(|(k, v)| (k.trim_start_matches("crs:").to_string(), v)));
    // crop and straighten, in the image before turning
    let q = (camera_q + s.rotate) % 4;
    let cropped = s.crop != Settings::default().crop || s.crop_angle != 0.0;
    let edges = crop_edges(s.crop, q).filter(|_| cropped);
    attrs.push(("HasCrop".into(), if edges.is_some() { "True" } else { "False" }.into()));
    if let Some([l, t, r, b]) = edges {
        attrs.extend([
            ("CropLeft".to_string(), format!("{l:.6}")),
            ("CropTop".to_string(), format!("{t:.6}")),
            ("CropRight".to_string(), format!("{r:.6}")),
            ("CropBottom".to_string(), format!("{b:.6}")),
            ("CropAngle".to_string(), format!("{:.3}", s.crop_angle)),
        ]);
    }
    // tone curve: point lists 0 … 255
    let mut seqs = Vec::new();
    if !s.tone_curve.is_identity() {
        attrs.push(("ToneCurveName2012".into(), "Custom".into()));
        for (i, suffix) in ["", "Red", "Green", "Blue"].iter().enumerate() {
            let p = s.tone_curve.channel(i);
            let pts: Vec<[f32; 2]> = if p.len() < 2 { vec![[0.0, 0.0], [1.0, 1.0]] } else { p.clone() };
            let entries = pts.iter().map(|q| format!("{}, {}", (q[0].clamp(0.0, 1.0) * 255.0).round() as i32, (q[1].clamp(0.0, 1.0) * 255.0).round() as i32)).collect();
            seqs.push((format!("ToneCurvePV2012{suffix}"), entries));
        }
    }
    // a rotation made in graineo: as orientation of the photo (the camera's own is not repeated)
    let orientation = (s.rotate % 4 != 0).then(|| match q {
        1 => 6,
        2 => 3,
        3 => 8,
        _ => 1,
    });
    Crs { attrs, seqs, orientation }
}

/// Our frame (centre x/y, width, height in the upright image) → Lightroom's edges (left, top, right, bottom) in the
/// image before `q` quarter turns: inverse of [`crate::lightroom::crop`].
fn crop_edges(c: [f32; 4], q: u8) -> Option<[f32; 4]> {
    // clamped to the photo: Camera Raw has no area outside it (a crop over the edge, see `develop::xmp::crs_crop_edges`)
    let [l2, t2, r2, b2] = develop::xmp::crs_crop_edges(c)?;
    Some(match q % 4 {
        1 => [t2, 1.0 - r2, b2, 1.0 - l2],
        2 => [1.0 - r2, 1.0 - b2, 1.0 - l2, 1.0 - t2],
        3 => [1.0 - b2, l2, 1.0 - t2, r2],
        _ => [l2, t2, r2, b2],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lightroom::{from_xmp, to_settings, ImageContext};

    fn packet(c: &Crs) -> String {
        let base = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  <rdf:Description rdf:about=\"\">\n  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n";
        library::xmp_crs::apply(base, Some(c)).unwrap()
    }

    fn back(s: &Settings, q: u8) -> Settings {
        let c = from_settings(s, q, Some("IMG_0001.CR3"));
        let img = ImageContext { camera_short: "", looks: &[], orientation: (q + s.rotate) % 4, finished: false, size: [6000, 4000], as_shot: None };
        to_settings(&from_xmp(&packet(&c)), &img, &Settings::default())
    }

    fn get<'a>(c: &'a Crs, k: &str) -> &'a str {
        c.attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str()).unwrap_or_else(|| panic!("{k} missing"))
    }

    fn edited() -> Settings {
        let mut s = Settings::default();
        s.exposure = 0.7;
        s.contrast = 0.2 * LR_CONTRAST;
        s.highlight = -0.2;
        s.shadow = 0.3;
        s.raw.whites = 0.1;
        s.raw.blacks = -0.15;
        s.raw.texture = 0.25;
        s.clarity = 0.03;
        s.dehaze = 0.2;
        s.vibrance = 0.3;
        s.saturation = -0.1;
        s.raw.wb_mode = "custom".into();
        s.raw.temperature = 5300.0;
        s.raw.tint = 12.0;
        s.sharpen = 0.3;
        s.sharpen_radius = 1.2;
        s.sharpen_mask = 0.4;
        s.raw.nr_luma = 20.0;
        s.raw.nr_color = 30.0;
        s.raw.lens = true;
        s.raw.lens_ca = true;
        s.vignette = -0.25;
        s.vignette_mid = 0.4;
        s.grain_amount = 0.3;
        s.grain_size = 1.0;
        s.grain_rough = 0.6;
        s.hsl[0] = [0.1, -0.2, 0.3];
        s.hsl[5] = [-0.05, 0.4, -0.1];
        s.grade_shadows = [220.0, 0.2];
        s.grade_highlights = [45.0, 0.15];
        s.crop = [0.45, 0.55, 0.6, 0.7];
        s.crop_angle = 2.5;
        s.tone_curve.rgb = vec![[0.0, 0.0], [0.25, 0.2], [0.75, 0.82], [1.0, 1.0]];
        s
    }

    /// Every slider with its key, value and way back through our own Lightroom reading.
    #[test]
    fn mapping_per_slider_and_round_trip() {
        let s = edited();
        let c = from_settings(&s, 0, Some("IMG_0001.CR3"));
        for (k, v) in [
            ("Exposure2012", "+0.70"), ("Contrast2012", "20"), ("Whites2012", "10"), ("Blacks2012", "-15"), ("Texture", "25"), ("Clarity2012", "24"), ("Dehaze", "20"),
            ("Vibrance", "30"), ("Saturation", "-10"), ("WhiteBalance", "Custom"), ("Temperature", "5300"), ("Tint", "12"), ("Sharpness", "60"), ("SharpenRadius", "+1.2"),
            ("SharpenEdgeMasking", "40"), ("LuminanceSmoothing", "20"), ("ColorNoiseReduction", "30"), ("LensProfileEnable", "1"), ("PostCropVignetteAmount", "-25"),
            ("PostCropVignetteMidpoint", "40"), ("GrainAmount", "30"), ("GrainSize", "25"), ("GrainFrequency", "60"), ("HueAdjustmentRed", "10"), ("SaturationAdjustmentBlue", "40"),
            ("LuminanceAdjustmentRed", "30"), ("SplitToningShadowHue", "220"), ("SplitToningShadowSaturation", "20"), ("HasCrop", "True"), ("CropAngle", "2.500"),
            ("ProcessVersion", "11.0"), ("HasSettings", "True"), ("RawFileName", "IMG_0001.CR3"), ("ConvertToGrayscale", "False"), ("ToneCurveName2012", "Custom"),
        ] {
            assert_eq!(get(&c, k), v, "{k}");
        }
        let r = back(&s, 0);
        let near = |a: f64, b: f64, tol: f64, what: &str| assert!((a - b).abs() <= tol, "{what}: {a} vs {b}");
        near(r.exposure, s.exposure, 0.005, "exposure");
        near(r.contrast, s.contrast, 0.01, "contrast");
        near(r.highlight, s.highlight, 0.01, "highlights");
        near(r.shadow, s.shadow, 0.01, "shadows");
        near(r.raw.whites as f64, s.raw.whites as f64, 0.006, "whites");
        near(r.raw.blacks as f64, s.raw.blacks as f64, 0.006, "blacks");
        near(r.raw.texture as f64, s.raw.texture as f64, 0.006, "texture");
        near(r.clarity as f64, s.clarity as f64, 0.001, "clarity");
        near(r.dehaze as f64, s.dehaze as f64, 0.006, "dehaze");
        near(r.vibrance as f64, s.vibrance as f64, 0.006, "vibrance");
        near(r.saturation as f64, s.saturation as f64, 0.006, "saturation");
        assert_eq!((r.raw.wb_mode.as_str(), r.raw.temperature, r.raw.tint), ("custom", 5300.0, 12.0));
        near(r.sharpen as f64, s.sharpen as f64, 0.01, "sharpen");
        near(r.sharpen_radius as f64, s.sharpen_radius as f64, 0.05, "radius");
        near(r.sharpen_mask as f64, s.sharpen_mask as f64, 0.006, "mask");
        assert_eq!((r.raw.nr_luma, r.raw.nr_color), (20.0, 30.0));
        assert!(r.raw.lens && r.raw.lens_ca);
        near(r.vignette as f64, s.vignette as f64, 0.006, "vignette");
        near(r.grain_amount as f64, s.grain_amount as f64, 0.006, "grain");
        for i in 0..8 {
            for k in 0..3 {
                near(r.hsl[i][k] as f64, s.hsl[i][k] as f64, 0.006, "hsl");
            }
        }
        assert_eq!(r.grade_shadows, s.grade_shadows);
        for i in 0..4 {
            near(r.crop[i] as f64, s.crop[i] as f64, 1e-4, "crop");
        }
        near(r.crop_angle as f64, s.crop_angle as f64, 1e-3, "angle");
        for (a, b) in r.tone_curve.rgb.iter().zip(&s.tone_curve.rgb) {
            near(a[1] as f64, b[1] as f64, 0.003, "curve");
        }
    }

    /// The crop comes back for every camera orientation and a rotation made in graineo.
    #[test]
    fn crop_round_trip_all_orientations() {
        for q in 0..4u8 {
            for rotate in 0..4u8 {
                let mut s = Settings::default();
                s.crop = [0.4, 0.6, 0.5, 0.3];
                s.rotate = rotate;
                let r = back(&s, q);
                for i in 0..4 {
                    assert!((r.crop[i] - s.crop[i]).abs() < 1e-4, "q {q} rotate {rotate}: {:?} vs {:?}", r.crop, s.crop);
                }
                let c = from_settings(&s, q, None);
                assert_eq!(c.orientation.is_some(), rotate != 0, "q {q} rotate {rotate}");
            }
        }
    }

    /// A crop over the edge of the photo (⌘-drag at a grip) goes to Camera Raw clamped to the photo; one entirely off
    /// the photo writes no crop.
    #[test]
    fn crop_over_the_edge_is_clamped_to_the_photo() {
        let mut s = Settings::default();
        s.crop = [0.3, 0.5, 1.0, 1.4];
        let r = back(&s, 0);
        let want = [0.4, 0.5, 0.8, 1.0];
        for i in 0..4 {
            assert!((r.crop[i] - want[i]).abs() < 1e-4, "{:?}", r.crop);
        }
        s.crop = [-0.6, 0.5, 0.5, 0.5];
        assert_eq!(back(&s, 0).crop, Settings::default().crop);
        assert_eq!(develop::xmp::crs_crop_edges([-0.6, 0.5, 0.5, 0.5]), None);
    }

    #[test]
    fn white_balance_and_monochrome() {
        for (mode, lr) in [("as_shot", "As Shot"), ("auto", "Auto"), ("daylight", "Daylight"), ("tungsten", "Tungsten")] {
            let mut s = Settings::default();
            s.raw.wb_mode = mode.into();
            let c = from_settings(&s, 0, None);
            assert_eq!(get(&c, "WhiteBalance"), lr);
            assert!(c.attrs.iter().all(|(k, _)| k != "Temperature"));
            assert_eq!(back(&s, 0).raw.wb_mode, mode);
        }
        let mut s = Settings::default();
        s.monochrome = true;
        s.gray_mix[2] = 0.35;
        let c = from_settings(&s, 0, None);
        assert_eq!((get(&c, "ConvertToGrayscale"), get(&c, "GrayMixerYellow")), ("True", "35"));
        let r = back(&s, 0);
        assert!(r.monochrome && (r.gray_mix[2] - 0.35).abs() < 1e-6);
    }

    /// Strong graineo values beyond what the handover reaches are clamped to Lightroom's range.
    #[test]
    fn clamped_to_lightroom_range() {
        let mut s = Settings::default();
        s.highlight = -1.0;
        s.shadow = 1.0;
        s.clarity = 0.5;
        let c = from_settings(&s, 0, None);
        assert_eq!((get(&c, "Highlights2012"), get(&c, "Shadows2012"), get(&c, "Clarity2012")), ("-100", "100", "100"));
        // an unedited photo: neutral values, no crop, no curve
        let c = from_settings(&Settings::default(), 0, None);
        assert_eq!((get(&c, "Exposure2012"), get(&c, "Contrast2012"), get(&c, "HasCrop")), ("+0.00", "0", "False"));
        assert!(c.seqs.is_empty() && c.orientation.is_none());
    }

    #[test]
    fn only_raw_files_of_the_general_path() {
        let json = serde_json::to_string(&Settings::default()).unwrap();
        let src = |format: &'static str| Source { path: std::path::Path::new("/x/IMG_1.CR3"), format, orientation: Some(6), settings: &json };
        assert!(mapper(&src("CR3")).is_some());
        assert!(mapper(&src("RAF")).is_some());
        assert!(mapper(&src("X3F")).is_none());
        assert!(mapper(&src("JPG")).is_none());
        assert!(mapper(&Source { settings: "{nonsense", ..src("CR3") }).is_none());
    }
}
