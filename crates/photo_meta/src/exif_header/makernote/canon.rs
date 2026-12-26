//! Canon: no signature, an IFD right at the start with the offsets and byte order of the EXIF block.
//! LensModel (0x0095) is the lens name as text ("EF50mm f/1.8 II"); bodies before about 2004 do not write it.

use super::{Base, Found, Note};

pub(super) fn read(n: &Note, out: &mut Found) -> bool {
    if !n.make.starts_with("CANON") {
        return false;
    }
    if let Some(d) = n.dir(0, n.le(), Base::Exif) {
        out.lens = d.text(0x0095);
    }
    true
}
