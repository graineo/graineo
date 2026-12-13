//! 35 mm equivalent focal length of Sigma (Foveon) files.

/// 35 mm equivalent focal length of a Sigma file: the X3F property `FLEQ35MM`; the sd Quattro (H) write none, there
/// the real focal length (PROP list or EXIF, `develop::lens::foveon_lens`) times the crop factor of the camera
/// (lensfun, else 1.5 for the sd Quattro and 1.35 for the sd Quattro H). Reads the file: only off the UI thread.
pub fn sigma_focal35(p: &x3f::PropList, path: &std::path::Path) -> Option<f32> {
    let ok = |v: f32| (v.is_finite() && v > 0.0).then_some(v);
    if let Some(v) = p.get("FLEQ35MM").and_then(|v| v.trim().replace(',', ".").parse::<f32>().ok()).and_then(ok) {
        return Some(v);
    }
    let id = develop::lens::foveon_lens(path)?;
    let f = id.focal.and_then(ok)?;
    let crop = raw::lensfun::Database::try_active().and_then(|db| db.camera("SIGMA", &id.model).map(|c| c.crop)).filter(|c| *c > 0.0).unwrap_or_else(|| sigma_crop(&id.model));
    Some(f * crop)
}

/// Crop factor of a Sigma camera without lensfun data: the sd Quattro H (APS-H) 1.35, other Foveon cameras with an
/// APS-C sensor 1.5.
pub fn sigma_crop(model: &str) -> f32 {
    let m = model.to_ascii_lowercase();
    if m.contains("quattro h") { 1.35 } else { 1.5 }
}

