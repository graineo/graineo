//! Print size: the photo on paper in a fixed size (e.g. 18 × 24 cm), whatever the paper. The cell of the grid takes
//! that size and the photo fills it; what does not fit is cut away (the visible part can be moved in the preview as
//! with "fill"). Nothing of the photo file changes. Sizes are kept in millimetres; the interface shows them in the
//! unit chosen ([`Unit`]).

use serde::{Deserialize, Serialize};

use crate::template::Orientation;

/// Orientation of a print size that suits a photo of this aspect (width / height on the sheet): upright for a portrait
/// photo, across for a landscape one; `None` for a (nearly) square photo or an unknown aspect (keep the one in use).
/// Same thresholds as the sheet suggestion ([`crate::template::suggest_orientation`]).
pub fn orientation_for_photo(aspect: f64) -> Option<Orientation> {
    if !aspect.is_finite() || aspect <= 0.0 {
        return None;
    }
    crate::template::suggest_orientation([aspect])
}

/// Millimetres per inch.
pub const MM_PER_INCH: f64 = 25.4;
/// Smallest and largest side of a print size (mm).
pub const MIN_MM: f64 = 10.0;
pub const MAX_MM: f64 = 2000.0;

/// The photo's size on paper: short and long side (mm) and which way it stands.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintSize {
    /// the two sides in any order (the short one is the width in portrait)
    pub width_mm: f64,
    pub height_mm: f64,
    pub orientation: Orientation,
}

impl PrintSize {
    pub fn new(a_mm: f64, b_mm: f64, orientation: Orientation) -> PrintSize {
        PrintSize { width_mm: a_mm, height_mm: b_mm, orientation }.sanitized()
    }

    /// Width and height on the sheet (mm) in the chosen orientation.
    pub fn size_mm(&self) -> (f64, f64) {
        let (s, l) = (self.width_mm.min(self.height_mm), self.width_mm.max(self.height_mm));
        match self.orientation {
            Orientation::Portrait => (s, l),
            Orientation::Landscape => (l, s),
        }
    }

    /// Width / height on the sheet.
    pub fn aspect(&self) -> f64 {
        let (w, h) = self.size_mm();
        w / h
    }

    /// The same size (sides in any order, orientation ignored)?
    pub fn same_size(&self, a_mm: f64, b_mm: f64) -> bool {
        let (s, l) = (self.width_mm.min(self.height_mm), self.width_mm.max(self.height_mm));
        (s - a_mm.min(b_mm)).abs() < 0.05 && (l - a_mm.max(b_mm)).abs() < 0.05
    }

    /// Sides brought into [`MIN_MM`] … [`MAX_MM`] (a hand-edited file never breaks the layout).
    pub fn sanitized(mut self) -> PrintSize {
        let pos = |v: f64| if v.is_finite() { v.clamp(MIN_MM, MAX_MM) } else { MIN_MM };
        self.width_mm = pos(self.width_mm);
        self.height_mm = pos(self.height_mm);
        self
    }
}

/// Unit of lengths shown and typed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unit {
    Mm,
    #[default]
    Cm,
    Inch,
}

impl Unit {
    pub const ALL: [Unit; 3] = [Unit::Cm, Unit::Mm, Unit::Inch];

    /// Millimetres per unit.
    pub fn mm(self) -> f64 {
        match self {
            Unit::Mm => 1.0,
            Unit::Cm => 10.0,
            Unit::Inch => MM_PER_INCH,
        }
    }

    pub fn to_mm(self, v: f64) -> f64 {
        v * self.mm()
    }

    pub fn from_mm(self, mm: f64) -> f64 {
        mm / self.mm()
    }

    /// Symbol after a number (international, not translated).
    pub fn symbol(self) -> &'static str {
        match self {
            Unit::Mm => "mm",
            Unit::Cm => "cm",
            Unit::Inch => "in",
        }
    }

    /// Stored id (settings).
    pub fn id(self) -> &'static str {
        match self {
            Unit::Mm => "mm",
            Unit::Cm => "cm",
            Unit::Inch => "inch",
        }
    }

    pub fn from_id(id: &str) -> Option<Unit> {
        Unit::ALL.into_iter().find(|u| u.id() == id)
    }

    /// Decimals worth showing.
    pub fn decimals(self) -> usize {
        match self {
            Unit::Mm => 0,
            Unit::Cm => 1,
            Unit::Inch => 2,
        }
    }
}

/// Print sizes offered (short × long side in mm): the photo sizes of labs and frames.
pub const STANDARD: &[(f64, f64)] = &[
    (90.0, 130.0),
    (100.0, 150.0),
    (130.0, 180.0),
    (150.0, 200.0),
    (180.0, 240.0),
    (200.0, 300.0),
    (240.0, 300.0),
    (300.0, 400.0),
    (300.0, 450.0),
];

/// A size the user saved under a name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NamedSize {
    pub name: String,
    pub width_mm: f64,
    pub height_mm: f64,
}

/// A number without needless zeros ("18", "12.7", "8.5").
fn number(v: f64, decimals: usize) -> String {
    let s = format!("{v:.decimals$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

/// Name of a size in `unit`, short side first: "18 × 24 cm", "8 × 10 in" (decimal point; the interface localises it).
pub fn label(a_mm: f64, b_mm: f64, unit: Unit) -> String {
    let (s, l) = (a_mm.min(b_mm), a_mm.max(b_mm));
    format!("{} × {} {}", number(unit.from_mm(s), unit.decimals()), number(unit.from_mm(l), unit.decimals()), unit.symbol())
}

/// The saved list with `size` added under `name` (an entry of the same size is replaced, so the list has every size
/// once); newest last.
pub fn add_named(list: &[NamedSize], name: &str, a_mm: f64, b_mm: f64) -> Vec<NamedSize> {
    let probe = PrintSize::new(a_mm, b_mm, Orientation::Portrait);
    let mut v: Vec<NamedSize> = list.iter().filter(|n| !probe.same_size(n.width_mm, n.height_mm)).cloned().collect();
    v.push(NamedSize { name: name.trim().to_string(), width_mm: probe.width_mm.min(probe.height_mm), height_mm: probe.width_mm.max(probe.height_mm) });
    v
}

/// The saved list without the entry of this size.
pub fn remove_named(list: &[NamedSize], a_mm: f64, b_mm: f64) -> Vec<NamedSize> {
    let probe = PrintSize::new(a_mm, b_mm, Orientation::Portrait);
    list.iter().filter(|n| !probe.same_size(n.width_mm, n.height_mm)).cloned().collect()
}

/// Is this size one of [`STANDARD`]?
pub fn is_standard(a_mm: f64, b_mm: f64) -> bool {
    let probe = PrintSize::new(a_mm, b_mm, Orientation::Portrait);
    STANDARD.iter().any(|(s, l)| probe.same_size(*s, *l))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orientation_follows_the_photo() {
        assert_eq!(orientation_for_photo(2.0 / 3.0), Some(Orientation::Portrait));
        assert_eq!(orientation_for_photo(1.5), Some(Orientation::Landscape));
        assert_eq!(orientation_for_photo(1.0), None);
        assert_eq!(orientation_for_photo(1.01), None);
        assert_eq!(orientation_for_photo(f64::NAN), None);
        assert_eq!(orientation_for_photo(0.0), None);
    }

    #[test]
    fn units_convert_both_ways() {
        for (unit, v, mm) in [(Unit::Mm, 180.0, 180.0), (Unit::Cm, 18.0, 180.0), (Unit::Inch, 8.0, 203.2), (Unit::Inch, 10.0, 254.0)] {
            assert!((unit.to_mm(v) - mm).abs() < 1e-9, "{unit:?}");
            assert!((unit.from_mm(mm) - v).abs() < 1e-9, "{unit:?}");
        }
        for u in Unit::ALL {
            assert_eq!(Unit::from_id(u.id()), Some(u));
        }
        assert_eq!(Unit::from_id("furlong"), None);
    }

    #[test]
    fn orientation_turns_the_sides() {
        let s = PrintSize::new(240.0, 180.0, Orientation::Portrait);
        assert_eq!(s.size_mm(), (180.0, 240.0));
        assert!((s.aspect() - 0.75).abs() < 1e-12);
        let q = PrintSize { orientation: Orientation::Landscape, ..s };
        assert_eq!(q.size_mm(), (240.0, 180.0));
        assert!((q.aspect() - 4.0 / 3.0).abs() < 1e-12);
    }

    #[test]
    fn sizes_are_kept_in_range() {
        let s = PrintSize::new(-3.0, f64::NAN, Orientation::Portrait);
        assert_eq!((s.width_mm, s.height_mm), (MIN_MM, MIN_MM));
        assert_eq!(PrintSize::new(5000.0, 100.0, Orientation::Portrait).size_mm(), (100.0, MAX_MM));
    }

    #[test]
    fn labels_in_every_unit() {
        assert_eq!(label(240.0, 180.0, Unit::Cm), "18 × 24 cm");
        assert_eq!(label(180.0, 240.0, Unit::Mm), "180 × 240 mm");
        assert_eq!(label(203.2, 254.0, Unit::Inch), "8 × 10 in");
        assert_eq!(label(127.0, 177.8, Unit::Cm), "12.7 × 17.8 cm");
    }

    #[test]
    fn saved_sizes_once_each_and_removable() {
        let l = add_named(&[], "18 × 24", 180.0, 240.0);
        let l = add_named(&l, "Rahmen", 300.0, 400.0);
        // the same size again (sides turned): replaces, no doubles
        let l = add_named(&l, "Galerie", 240.0, 180.0);
        assert_eq!(l.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["Rahmen", "Galerie"]);
        assert_eq!((l[1].width_mm, l[1].height_mm), (180.0, 240.0), "short side first");
        let l = remove_named(&l, 400.0, 300.0);
        assert_eq!(l.len(), 1);
        assert!(is_standard(240.0, 180.0) && !is_standard(181.0, 240.0));
    }
}
