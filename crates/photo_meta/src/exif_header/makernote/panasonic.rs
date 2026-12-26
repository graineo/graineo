//! Panasonic (and Leica bodies built on them): "Panasonic\0\0\0", then an IFD with the offsets and byte order of
//! the EXIF block. LensType (0x0051) is the lens name as text ("LUMIX G 20/F1.7 II").

use super::{Base, Found, Note};

pub(super) fn read(n: &Note, out: &mut Found) -> bool {
    if !n.head.starts_with(b"Panasonic\0") {
        return false;
    }
    if let Some(d) = n.dir(12, n.le(), Base::Exif) {
        // bodies without a lens attached (or with an adapted one) write a placeholder
        out.lens = d.text(0x0051).filter(|l| !l.eq_ignore_ascii_case("NO-LENS") && l.chars().any(|c| c.is_ascii_alphabetic()));
    }
    true
}
