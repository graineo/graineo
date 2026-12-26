//! Makernotes: what a camera maker stores in its private block of the EXIF data and the standard tags do not say,
//! above all the lens of bodies that write no EXIF LensModel.
//!
//! One module per maker, all behind the same interface ([`Reader`]): a reader looks at the start of the block (and
//! the EXIF Make), returns `false` when the layout is not its own, and otherwise fills [`Found`]. [`read`] asks them
//! in turn. Nothing is guessed: a reader takes a name only where the makernote holds it as text or as plain numbers
//! (focal lengths, f-numbers); lens IDs that need a table of names are passed on as IDs (Pentax, resolved by the lens
//! database in `raw::header`) or left alone.
//!
//! The layouts differ in three points, which [`Note::dir`] takes as parameters: where the IFD starts inside the
//! block, which byte order it has, and whether its offsets count from the start of the EXIF block or of the
//! makernote.

use super::{Entry, Tiff};

mod canon;
mod nikon;
mod olympus;
mod panasonic;
mod pentax;
mod sigma;

/// What a makernote told.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Found {
    /// lens name as text
    pub lens: Option<String>,
    /// Pentax LensRec: K-mount lens ID and sub-ID
    pub pentax_lens_id: Option<(u8, u8)>,
    /// ISO of bodies that write it only here
    pub iso: Option<i64>,
}

/// A maker's reader: `false` = not my layout (the next one is asked).
type Reader = fn(&Note, &mut Found) -> bool;

/// Readers with a signature at the start of the block first, those known only by the EXIF Make last.
const READERS: &[Reader] = &[pentax::read, olympus::read, panasonic::read, sigma::read, nikon::read, canon::read];

/// The makernote entry `e` (tag 0x927C) of the EXIF block `t`.
pub(super) fn read(t: &Tiff, e: &Entry, make: &str) -> Found {
    let mut found = Found::default();
    if e.ty != 7 || e.count < 10 {
        return found;
    }
    let start = t.u32_of(&e.field) as u64;
    let Some(head) = t.b.get(start, 12.min(e.count as usize)) else { return found };
    let note = Note { outer: t, start, head, make: make.trim().to_ascii_uppercase() };
    for reader in READERS {
        if reader(&note, &mut found) {
            break;
        }
    }
    found
}

/// The makernote block inside its EXIF block.
struct Note<'a, 'b> {
    outer: &'b Tiff<'a>,
    /// offset of the block in the EXIF block
    start: u64,
    /// its first bytes (up to 12)
    head: Vec<u8>,
    /// EXIF Make, upper case
    make: String,
}

/// Where the offsets of a makernote IFD count from.
#[derive(Clone, Copy, PartialEq)]
enum Base {
    /// start of the EXIF block (the makernote is just another IFD of it)
    Exif,
    /// start of the makernote plus this many bytes (it holds its own TIFF structure)
    Note(u64),
}

/// One IFD of a makernote.
struct Dir<'a> {
    t: Tiff<'a>,
    entries: Vec<Entry>,
}

impl<'a> Note<'a, '_> {
    /// The IFD `at` bytes into the block. `None`: nothing readable there in this byte order.
    fn dir(&self, at: u64, le: bool, base: Base) -> Option<Dir<'a>> {
        let (b, ifd) = match base {
            Base::Exif => (self.outer.b.sub(0)?, self.start + at),
            Base::Note(skip) => (self.outer.b.sub(self.start + skip)?, at.checked_sub(skip)?),
        };
        let t = Tiff { b, le };
        let entries = t.entries(u32::try_from(ifd).ok()?);
        (!entries.is_empty()).then_some(Dir { t, entries })
    }

    /// Byte order of the EXIF block.
    fn le(&self) -> bool {
        self.outer.le
    }
}

impl<'a> Dir<'a> {
    fn entry(&self, tag: u16) -> Option<&Entry> {
        self.entries.iter().find(|e| e.tag == tag)
    }

    /// A text tag, cleaned: printable, not empty.
    fn text(&self, tag: u16) -> Option<String> {
        let s = self.t.text(self.entry(tag).filter(|e| e.ty == 2)?)?;
        let s = s.trim_matches(|c: char| c.is_whitespace() || c.is_control()).to_string();
        (!s.is_empty() && !s.chars().any(char::is_control)).then_some(s)
    }

    /// A sub-IFD the tag points to (same byte order and offset base).
    fn sub(&self, tag: u16) -> Option<Dir<'a>> {
        let e = self.entry(tag).filter(|e| matches!(e.ty, 4 | 13))?;
        let t = Tiff { b: self.t.b.sub(0)?, le: self.t.le };
        let entries = t.entries(self.t.u32_of(&e.field));
        (!entries.is_empty()).then_some(Dir { t, entries })
    }
}

/// "50mm f/1.4", "17-55mm f/2.8", "18-200mm f/3.5-5.6" from the focal range and the largest apertures at both
/// ends. `None` without a focal length.
fn lens_spec(focal: (f64, f64), aperture: (f64, f64)) -> Option<String> {
    let num = |v: f64| if (v - v.round()).abs() < 0.05 { format!("{v:.0}") } else { format!("{v:.1}") };
    let ok = |v: f64| v.is_finite() && v > 0.0;
    let (f0, f1) = focal;
    if !ok(f0) {
        return None;
    }
    let mut s = if ok(f1) && f1 > f0 { format!("{}-{}mm", num(f0), num(f1)) } else { format!("{}mm", num(f0)) };
    let (a0, a1) = aperture;
    if ok(a0) {
        s += &if ok(a1) && a1 > a0 { format!(" f/{}-{}", num(a0), num(a1)) } else { format!(" f/{}", num(a0)) };
    }
    Some(s)
}
