//! Shooting data of a Sigma X3F/X3I file from its properties (Merrill PROP; Quattro and older models: synthesized from
//! the EXIF of the embedded JPEG and the CAMF), for the metadata of an export – with or without a library.

use std::path::Path;

use crate::date::{exif_date_from_secs, normalize_date};
use crate::export_meta::Shot;

/// A trimmed text, `None` when empty.
pub fn text(v: Option<&str>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn number(v: Option<&str>) -> Option<f64> {
    v?.trim().trim_start_matches('+').parse::<f64>().ok().filter(|v| v.is_finite())
}

/// "1/320" or "2.5" → seconds.
fn shutter_text(s: &str) -> Option<f64> {
    let s = s.trim();
    match s.split_once('/') {
        Some((n, d)) => Some(n.trim().parse::<f64>().ok()? / d.trim().parse::<f64>().ok().filter(|d| *d > 0.0)?),
        None => s.parse().ok(),
    }
}

/// From the X3F properties (Merrill PROP; Quattro and older models: synthesized from the EXIF of
/// the embedded JPEG and the CAMF). Lens: name of the fixed lens, otherwise from the focal and aperture range.
pub fn shot_from_x3f(path: &Path) -> Option<Shot> {
    let x = x3f::X3fFile::open(path).ok()?;
    let p = x.properties().ok()?;
    let mut s = shot_from_x3f_props(&p);
    // interchangeable lenses (sd Quattro): the name stands in the EXIF of the embedded JPEG (the dp models
    // with a fixed lens only write a lens number there)
    let fixed = s.model.as_deref().and_then(crate::fixed_lens::fixed_lens).is_some();
    let name = x.exif().and_then(|e| text(e.lens_model.as_deref())).filter(|l| l.chars().any(|c| c.is_alphabetic()));
    if let Some(lens) = name.filter(|_| !fixed) {
        s.lens = Some(lens);
        s.lens_make.get_or_insert_with(|| "SIGMA".into());
    }
    Some(s)
}

pub fn shot_from_x3f_props(p: &x3f::PropList) -> Shot {
    let model = text(p.get("CAMMODEL"));
    let date = p.get("TIME").map(str::trim).and_then(|t| match t.parse::<i64>() {
        Ok(secs) if secs > 0 => Some(exif_date_from_secs(secs)),
        Ok(_) => None,
        Err(_) => normalize_date(t),
    });
    let range = |k: &str| -> Option<(f64, f64)> {
        let v: Vec<f64> = p.get(k)?.split(|c: char| !(c.is_ascii_digit() || c == '.')).filter_map(|s| s.parse().ok()).collect();
        let lo = v.iter().cloned().fold(f64::INFINITY, f64::min);
        let hi = v.iter().cloned().fold(0.0, f64::max);
        (!v.is_empty()).then_some((lo, hi))
    };
    let fmt = |v: f64| if v.fract() == 0.0 { format!("{v:.0}") } else { format!("{v}") };
    let lens = model.as_deref().and_then(crate::fixed_lens::fixed_lens).map(|l| l.trim_end_matches(" (fixed)").to_string()).or_else(|| {
        let (f0, f1) = range("LENSFRANGE")?;
        let focal = if f0 == f1 { format!("{}mm", fmt(f0)) } else { format!("{}-{}mm", fmt(f0), fmt(f1)) };
        Some(match range("LENSARANGE") {
            Some((a, _)) => format!("{focal} f/{}", fmt(a)),
            None => focal,
        })
    });
    let program = match p.get("PMODE").map(str::trim) {
        Some("M") => Some(1),
        Some("P") => Some(2),
        Some("A") => Some(3),
        Some("S") => Some(4),
        _ => None,
    };
    Shot {
        date_detail: Default::default(),
        make: text(p.get("CAMMANUF")).or(Some("SIGMA".into())),
        lens_make: lens.as_ref().map(|_| "SIGMA".to_string()),
        lens,
        model,
        date,
        // the camera's display values ("1/320", "7.1") first: the measured ones are slightly off (0.00301 s, f/7.025)
        exposure_time: p.get("SH_DESC").and_then(shutter_text).or_else(|| number(p.get("SHUTTER"))).filter(|v| *v > 0.0),
        f_number: number(p.get("AP_DESC")).or_else(|| number(p.get("APERTURE")).map(|f| (f * 10.0).round() / 10.0)).filter(|v| *v > 0.0),
        iso: number(p.get("ISO")).filter(|v| *v > 0.0).map(|v| v.round() as u32),
        focal_length: number(p.get("FLENGTH")).filter(|v| *v > 0.0),
        focal_length_35mm: number(p.get("FLEQ35MM")).filter(|v| *v > 0.0).map(|v| v.round() as u32),
        exposure_bias: number(p.get("EXPCOMP")),
        exposure_program: program,
    }
}
