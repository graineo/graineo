//! Nikon. Type 3 (every DSLR and Z body): "Nikon\0", version, then a TIFF header of its own at byte 10. Type 2 (D1,
//! early Coolpix): no signature, an IFD at the start with the offsets and byte order of the EXIF block. Both share
//! the tags read here. Type 1 ("Nikon\0\x01", Coolpix 700 … 950) has other tags and names no lens.
//!
//! - ISO (0x0002: [0, ISO]; else ISOInfo 0x0025): older DSLRs write no EXIF ISO.
//! - Lens (0x0084): shortest and longest focal length and the largest aperture at both ends, as numbers. The name
//!   "17-55mm f/2.8" is built from them; the product name needs a lens database (`raw::header` asks it for RAWs).

use super::super::{nominal_iso, positive};
use super::{lens_spec, Base, Dir, Found, Note};

pub(super) fn read(n: &Note, out: &mut Found) -> bool {
    let dir = if n.head.starts_with(b"Nikon\0") {
        if n.head.get(6) == Some(&1) {
            return true;
        }
        own_tiff(n)
    } else if n.make.starts_with("NIKON") {
        n.dir(0, n.le(), Base::Exif)
    } else {
        return false;
    };
    let Some(d) = dir else { return true };
    out.iso = iso(&d);
    out.lens = lens(&d);
    true
}

/// The IFD of a type 3 makernote: byte order and IFD offset from its own TIFF header.
fn own_tiff<'a>(n: &Note<'a, '_>) -> Option<Dir<'a>> {
    let h = n.outer.b.get(n.start + 10, 8)?;
    let le = match &h[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let ifd = if le { u32::from_le_bytes([h[4], h[5], h[6], h[7]]) } else { u32::from_be_bytes([h[4], h[5], h[6], h[7]]) };
    n.dir(10 + ifd as u64, le, Base::Note(10))
}

fn iso(d: &Dir) -> Option<i64> {
    let direct = d.entry(0x0002).filter(|e| e.ty == 3).and_then(|e| positive(d.t.number_at(e, 1))).map(|v| v.round() as i64);
    // ISOInfo: first byte n, ISO = 100 · 2^((n − 60) / 12), shown as the nominal value (n = 68 → 160)
    direct.or_else(|| {
        let e = d.entry(0x0025).filter(|e| e.ty == 7)?;
        let n = *d.t.data(e, 1)?.first()?;
        (n > 0).then(|| nominal_iso(100.0 * 2f64.powf((n as f64 - 60.0) / 12.0)))
    })
}

fn lens(d: &Dir) -> Option<String> {
    let e = d.entry(0x0084).filter(|e| e.ty == 5 && e.count >= 4)?;
    let v = |i| d.t.number_at(e, i).unwrap_or(0.0);
    lens_spec((v(0), v(1)), (v(2), v(3)))
}
