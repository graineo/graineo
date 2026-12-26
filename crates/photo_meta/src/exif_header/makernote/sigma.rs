//! Sigma / Foveon: "SIGMA\0\0\0" or "FOVEON\0\0", then a version and an IFD (byte 10) with the offsets and byte order of
//! the EXIF block. JPEGs straight from the camera carry an EXIF LensModel; those written by Sigma's own RAW
//! converter do not: there the lens type (0x0027, the same ID as PROP `LENSMODEL` of the X3F) and the focal range
//! (0x000A, "18 to 35") remain.

use super::{lens_spec, Base, Found, Note};

pub(super) fn read(n: &Note, out: &mut Found) -> bool {
    if !n.head.starts_with(b"SIGMA\0") && !n.head.starts_with(b"FOVEON\0") {
        return false;
    }
    let Some(d) = n.dir(10, n.le(), Base::Exif) else { return true };
    out.lens = d.text(0x0027).and_then(|id| crate::sigma_lens::lens_of_id(&id)).or_else(|| {
        let range = d.text(0x000A)?;
        let v: Vec<f64> = range.split(|c: char| !(c.is_ascii_digit() || c == '.')).filter_map(|t| t.parse().ok()).collect();
        let spec = lens_spec((*v.first()?, v.get(1).copied().unwrap_or(0.0)), (0.0, 0.0))?;
        Some(format!("SIGMA {spec}"))
    });
    true
}
