//! Nikon (NX Studio, ViewNX, Capture NX2, cameras): `.nksc` sidecars and XMP inside image files.
//!
//! Facts (functional look at NX Studio's resources and string tables, plus ExifTool's tag documentation):
//! - labels 0–9, 0 = none; default names 1 red, 2 orange, 3 yellow, 4 green, 5 cyan, 6 blue, 7 purple, 8 magenta,
//!   9 pink (no gray). Number ↔ color is confirmed only indirectly (filter icon order and colors). Users can rename
//!   labels; the file stores the number. A label is returned as `native = "<n>"`, `canonical = "label-<n>"` and the
//!   default color as `name`; mapping to graineo labels is left to the caller.
//! - rating 0–5 plus a reject level, read as `-1` like Adobe **[unconfirmed]**; Nikon has no pick flag.
//! - `.nksc` in `NKSC_PARAM/` holds `mdat:rating` / `mdat:label` (namespace `http://ns.nikon.com/mdat/1.0/`,
//!   numbers). Older descriptions name `nine:Rating` / `nine:Label` (`http://ns.nikon.com/nine/1.0/`, written into
//!   originals); both are read, and `xmp:Rating` / `xmp:Label` (digit or English color name).
//! - keywords: `dc:subject` (flat) and `MicrosoftPhoto:LastKeywordXMP` (hierarchy with `/` **[unconfirmed]**); no
//!   `lr:hierarchicalSubject`. IPTC 2:25 is not read.
//!
//! Precedence between `.nksc`, "NIKON APP" trailer and XMP in the file is **[unconfirmed]**. The main fields use
//! `.nksc` > trailer > embedded XMP per value **[assumption]**; every place found is listed in
//! [`crate::ForeignPhoto::value_sources`].

pub mod container;
pub mod embedded;
pub mod nksc;

use crate::generic_xmp::rating_and_flag;
use crate::xmp::{XmpPacket, NS_DC, NS_LR, NS_XMP};
use crate::{label, leaf_keywords, Flag, ForeignImport, ForeignLabel, Program, ValueSource};

pub const NS_NIKON_MDAT: &str = "http://ns.nikon.com/mdat/1.0/";
pub const NS_MICROSOFT_PHOTO: &str = "http://ns.microsoft.com/photo/1.0/";

/// Values one Nikon place holds.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct NikonValues {
    pub rating: Option<u8>,
    pub flag: Option<Flag>,
    pub label: Option<Option<ForeignLabel>>,
}

impl NikonValues {
    pub(crate) fn from_props(rating: Option<i64>, label_text: Option<&str>, import: &mut ForeignImport) -> NikonValues {
        let (rating, flag) = match rating {
            Some(r) => rating_and_flag(r, import),
            None => (None, None),
        };
        NikonValues { rating, flag, label: label_text.map(nikon_label) }
    }

    /// Values of a packet: `mdat:` first, then `nine:`, then `xmp:` (per value).
    pub(crate) fn from_packet(packet: &XmpPacket, import: &mut ForeignImport) -> NikonValues {
        let nine = crate::xmp::NS_NIKON_NINE;
        let rating = packet.int(NS_NIKON_MDAT, "rating").or_else(|| packet.int(nine, "Rating")).or_else(|| packet.int(NS_XMP, "Rating"));
        let label = packet.text(NS_NIKON_MDAT, "label").or_else(|| packet.text(nine, "Label")).or_else(|| packet.text(NS_XMP, "Label"));
        NikonValues::from_props(rating, label, import)
    }

    /// Fills what is still missing from a lower-priority place.
    pub(crate) fn or(self, lower: NikonValues) -> NikonValues {
        NikonValues { rating: self.rating.or(lower.rating), flag: self.flag.or(lower.flag), label: self.label.or(lower.label) }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rating.is_none() && self.flag.is_none() && self.label.is_none()
    }

    pub(crate) fn source(&self, origin: &'static str) -> ValueSource {
        ValueSource { origin, rating: self.rating, flag: self.flag, label: self.label.clone() }
    }
}

/// A Nikon label value: a number 0–9 (0 = none), an English default color name (→ its number), else a text label.
pub(crate) fn nikon_label(text: &str) -> Option<ForeignLabel> {
    let t = text.trim();
    if let Ok(n) = t.parse::<u32>() {
        return if n <= 9 { label::from_nikon_number(n) } else { label::from_text(Program::Nikon, t) };
    }
    match label::nikon_number_of_name(t) {
        Some(n) => label::from_nikon_number(n).map(|mut l| {
            l.native = t.to_string();
            l
        }),
        None => label::from_text(Program::Nikon, t),
    }
}

/// Keyword paths of a Nikon packet: `MicrosoftPhoto:LastKeywordXMP` (levels split at `/`), `lr:hierarchicalSubject`
/// if another program added it (levels at `|`), plus flat `dc:subject` words not already part of a path.
pub(crate) fn keywords(packet: &XmpPacket) -> Vec<Vec<String>> {
    let split = |s: &str, sep: char| s.split(sep).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect::<Vec<_>>();
    let mut paths: Vec<Vec<String>> = packet.list(NS_MICROSOFT_PHOTO, "LastKeywordXMP").iter().map(|k| split(k, '/')).collect();
    paths.extend(packet.list(NS_LR, "hierarchicalSubject").iter().map(|k| split(k, '|')));
    paths.retain(|p| !p.is_empty());
    for word in packet.list(NS_DC, "subject") {
        if !paths.iter().any(|p| p.contains(&word)) {
            paths.push(vec![word]);
        }
    }
    leaf_keywords(paths)
}
