//! Pentax / Ricoh K mount. Two layouts: "PENTAX \0" + byte order + IFD (bodies since about 2007, offsets from the
//! start of the makernote) and "AOC\0" + optional byte order + IFD (older bodies and many JPEGs, offsets of the EXIF
//! block). LensRec (0x003F) holds the lens ID and sub-ID; IDs 0 to 2 (no lens, K/M lens, A series) carry no name.
//!
//! The byte-order mark is not reliable: a K-70 JPEG writes "AOC\0MM" in front of a little-endian IFD. So the marked
//! order is tried first, then the other one; the order that yields the lens record is the right one (a wrong order
//! reads an absurd entry count or no such tag).

use super::{Base, Dir, Found, Note};

pub(super) fn read(n: &Note, out: &mut Found) -> bool {
    let (at, marked, base) = if n.head.starts_with(b"PENTAX \0") {
        (10, n.head.get(8..10) == Some(b"II"), Base::Note(0))
    } else if n.head.starts_with(b"AOC\0") {
        match n.head.get(4..6) {
            Some(b"II") => (6, true, Base::Exif),
            Some(b"MM") => (6, false, Base::Exif),
            _ => (4, n.le(), Base::Exif),
        }
    } else {
        return false;
    };
    let lens_rec = |d: Dir| -> Option<Vec<u8>> {
        let e = d.entry(0x003F).filter(|e| matches!(e.ty, 1 | 7) && e.count >= 2)?;
        d.t.data(e, 4)
    };
    let rec = [marked, !marked].into_iter().find_map(|le| lens_rec(n.dir(at, le, base)?));
    out.pentax_lens_id = rec.filter(|d| d.len() >= 2 && d[0] > 2).map(|d| (d[0], d[1]));
    true
}
