//! Colour grading between Lightroom and graineo: Lightroom's keys (split toning keys for shadows, highlights and
//! balance; `ColorGrade…` for midtones, luminance and blending) are read, written back with the same keys and read
//! again unchanged. The XMP below is synthetic, written after the pattern of a Lightroom Classic sidecar.

use develop::Settings;
use rawdev::lightroom::{from_catalog, from_xmp, to_settings, ImageContext};

const LR_XMP: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Adobe XMP Core 7.0-c000">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   crs:Version="15.1"
   crs:ProcessVersion="11.0"
   crs:WhiteBalance="As Shot"
   crs:Exposure2012="0.00"
   crs:SplitToningShadowHue="210"
   crs:SplitToningShadowSaturation="18"
   crs:SplitToningHighlightHue="48"
   crs:SplitToningHighlightSaturation="22"
   crs:SplitToningBalance="-15"
   crs:ColorGradeMidtoneHue="35"
   crs:ColorGradeMidtoneSat="9"
   crs:ColorGradeShadowLum="-12"
   crs:ColorGradeMidtoneLum="6"
   crs:ColorGradeHighlightLum="10"
   crs:ColorGradeBlending="70"
   crs:ColorGradeGlobalHue="200"
   crs:ColorGradeGlobalSat="12"
   crs:ColorGradeGlobalLum="0"
   crs:HasSettings="True"/>
 </rdf:RDF>
</x:xmpmeta>"#;

fn ctx() -> ImageContext<'static> {
    ImageContext { camera_short: "eos-rp", looks: &[], orientation: 0, finished: false, size: [600, 400], as_shot: None }
}

/// Sidecar with only the colour grading keys of `s`, as graineo writes them.
fn export(s: &Settings) -> String {
    let attrs: String = develop::xmp::lightroom_color_grade(s).iter().map(|(k, v)| format!("\n   {k}=\"{v}\"")).collect();
    format!("<rdf:Description rdf:about=\"\" xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\"{attrs}/>")
}

#[test]
fn import_uses_lightroom_keys() {
    let s = to_settings(&from_xmp(LR_XMP), &ctx(), &Settings::default());
    assert_eq!(s.grade_shadows, [210.0, 0.18]);
    assert_eq!(s.grade_highlights, [48.0, 0.22]);
    assert_eq!(s.grade_midtones, [35.0, 0.09]);
    assert_eq!(s.grade_global, [200.0, 0.12]);
    assert_eq!(s.grade_balance, -0.15);
    assert_eq!(s.grade_fine.brilliance, [-0.12, 0.06, 0.10]);
    assert!((s.grade_fine.transition + 0.4).abs() < 1e-6, "blending 70 = softer");
}

#[test]
fn round_trip_keeps_lightroom_values() {
    let w = from_xmp(LR_XMP);
    let s = to_settings(&w, &ctx(), &Settings::default());
    // every written key is a key of the original sidecar and carries its value
    for (k, v) in develop::xmp::lightroom_color_grade(&s) {
        let key = k.trim_start_matches("crs:");
        let orig = w.get(key).and_then(|x| x.number()).unwrap_or_else(|| panic!("{key} not in the original"));
        assert_eq!(v.parse::<f64>().unwrap(), orig, "{key}");
    }
    let again = to_settings(&from_xmp(&export(&s)), &ctx(), &Settings::default());
    assert_eq!(again.grade_shadows, s.grade_shadows);
    assert_eq!(again.grade_midtones, s.grade_midtones);
    assert_eq!(again.grade_highlights, s.grade_highlights);
    assert_eq!(again.grade_global, s.grade_global);
    assert_eq!(again.grade_balance, s.grade_balance);
    assert_eq!(again.grade_fine, s.grade_fine);
}

/// Catalog of a Lightroom before colour grading (before version 10): only the split toning keys.
#[test]
fn old_catalog_split_toning_only() {
    let t = "s = { SplitToningBalance = 20,\nSplitToningHighlightHue = 55,\nSplitToningHighlightSaturation = 30,\nSplitToningShadowHue = 230,\nSplitToningShadowSaturation = 15,\nWhiteBalance = \"As Shot\" }";
    let s = to_settings(&from_catalog(t).unwrap(), &ctx(), &Settings::default());
    assert_eq!(s.grade_shadows, [230.0, 0.15]);
    assert_eq!(s.grade_highlights, [55.0, 0.30]);
    assert_eq!(s.grade_balance, 0.2);
    assert_eq!(s.grade_midtones, Settings::default().grade_midtones);
    assert_eq!(s.grade_global, Settings::default().grade_global, "no global wheel before Lightroom 10");
    assert!(s.grade_fine.is_default(), "no luminance, blending default");
    let again = to_settings(&from_xmp(&export(&s)), &ctx(), &Settings::default());
    assert_eq!((again.grade_shadows, again.grade_highlights, again.grade_balance), (s.grade_shadows, s.grade_highlights, s.grade_balance));
}
