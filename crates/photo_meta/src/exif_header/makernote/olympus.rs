//! Olympus / OM System: "OLYMPUS\0" + byte order + version (offsets from the start of the makernote; "OM SYSTEM\0"
//! likewise, four bytes later) or the older "OLYMP\0" + version (offsets of the EXIF block). The Equipment IFD
//! (0x2010) holds LensModel (0x0203) as text.

use super::{Base, Found, Note};

pub(super) fn read(n: &Note, out: &mut Found) -> bool {
    let dir = if n.head.starts_with(b"OLYMPUS\0") {
        n.dir(12, &n.head[8..10] == b"II", Base::Note(0))
    } else if n.head.starts_with(b"OM SYSTEM\0") {
        n.outer.b.get(n.start + 12, 2).and_then(|order| n.dir(16, order == b"II", Base::Note(0)))
    } else if n.head.starts_with(b"OLYMP\0") {
        n.dir(8, n.le(), Base::Exif)
    } else {
        return false;
    };
    out.lens = dir.and_then(|d| d.sub(0x2010)).and_then(|equipment| equipment.text(0x0203));
    true
}
