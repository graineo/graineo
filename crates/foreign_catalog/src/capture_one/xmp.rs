//! XMP sidecars written by Capture One (`NAME.xmp`; `NAME.EXT.xmp` is read too).
//!
//! Stars `xmp:Rating`, keywords `dc:subject` / `lr:hierarchicalSubject`, as in [`crate::generic_xmp`].
//! The color label encoding is **[unconfirmed]**: Capture One is believed to write the color name in `xmp:Label`
//! (language of the user interface, normalized by [`crate::label::from_text`]); older versions reportedly wrote the
//! color index 1–7 (same order as the catalog's `ZCOLOR_TAG_INDEX`) into `photoshop:Urgency`. The reader takes
//! `xmp:Label` when present and falls back to `photoshop:Urgency` 1–7 only without it. A pick/reject flag is read only
//! from `xmp:Rating = -1`; whether Capture One writes that at all is **[unconfirmed]**.

use crate::generic_xmp::read_xmp_sidecars;
use crate::xmp::NS_PHOTOSHOP;
use crate::{label, ForeignImport, Program, ReadOptions, Result, WarningCode};
use std::path::Path;

pub fn read(path: &Path, options: &ReadOptions) -> Result<ForeignImport> {
    read_xmp_sidecars(path, options, Program::CaptureOne, &|packet, photo, import| {
        if photo.label.is_none() {
            if let Some(u) = packet.int(NS_PHOTOSHOP, "Urgency") {
                if let Some(mut l) = label::from_capture_one_index(u) {
                    l.native = format!("urgency:{u}");
                    photo.label = Some(l);
                    import.warn(WarningCode::Unconfirmed, "color read from photoshop:Urgency as Capture One color index");
                }
            }
        }
    })
}
