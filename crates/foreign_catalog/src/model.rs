//! The neutral intermediate form every reader produces.

use crate::time::CaptureTime;
use std::fmt;
use std::path::PathBuf;

/// Program that wrote the foreign metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Program {
    CaptureOne,
    DxoPhotoLab,
    Nikon,
    /// XMP of unknown or generic origin (Lightroom, Bridge, others).
    Xmp,
}

impl Program {
    /// Stable English key, e.g. for storing where a value came from.
    pub fn key(self) -> &'static str {
        match self {
            Program::CaptureOne => "capture-one",
            Program::DxoPhotoLab => "dxo-photolab",
            Program::Nikon => "nikon",
            Program::Xmp => "xmp",
        }
    }
}

impl fmt::Display for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Program::CaptureOne => "Capture One",
            Program::DxoPhotoLab => "DxO PhotoLab",
            Program::Nikon => "Nikon",
            Program::Xmp => "XMP",
        })
    }
}

/// Where a set of photos came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignSource {
    pub program: Program,
    /// Program or format version as recorded in the source (e.g. "schema 1621", "DxO PhotoLab 10.0.1").
    pub version: Option<String>,
    /// Stable id of the catalog (Capture One document UUID); `None` for loose sidecars.
    pub catalog_id: Option<String>,
}

/// Pick/reject flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Flag {
    Pick,
    Reject,
}

/// A color label as the foreign program stored it, plus a program-independent key.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ForeignLabel {
    pub program: Program,
    /// Raw stored value: an index ("6"), a name ("Pink", "Rosa"), a digit ("7").
    pub native: String,
    /// Normalized key: a color word (`red`, `orange`, `yellow`, `green`, `blue`, `pink`, `purple`, `cyan`, `brown`,
    /// `gray`), `label-<n>` for numbered labels without a known color, or `text:<lowercased text>` for free names.
    /// See [`crate::label`].
    pub canonical: String,
    /// Default name of the label in the foreign program when known (Nikon: "red" … "pink" for labels 1–9); only
    /// informative, the user may have renamed it there.
    pub name: Option<String>,
}

/// One place that held values for a photo (e.g. Nikon `.nksc`, trailer, embedded XMP) when several exist. Which one
/// wins is not confirmed for every program: the reader fills the photo's main fields by its documented assumption
/// and lists every place here so a caller can decide differently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueSource {
    /// Stable key of the place: `nksc`, `trailer`, `embedded-xmp`, …
    pub origin: &'static str,
    pub rating: Option<u8>,
    pub flag: Option<Flag>,
    /// `Some(None)` = the place says explicitly "no label".
    pub label: Option<Option<ForeignLabel>>,
}

/// How the original file of a photo is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Storage {
    /// Inside the foreign catalog (Capture One "managed" originals in the package).
    Managed,
    /// Somewhere outside the catalog, recorded by path.
    Referenced,
    /// The metadata lies in a sidecar or in the file itself; the photo is at `path`.
    Sidecar,
}

/// Kind of a foreign collection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CollectionKind {
    /// Album with fixed members.
    Album,
    /// Smart album: defined by a rule, no members are read.
    Smart,
}

/// A collection of the foreign program, identified by its path in the collection tree (project > group > album).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ForeignCollection {
    pub path: Vec<String>,
    pub kind: CollectionKind,
    /// Rule of a smart album as stored (Capture One: XML), only to show or report it.
    pub rule: Option<String>,
}

/// One photo (one variant / virtual copy) with the metadata the foreign program stored.
#[derive(Debug, Clone, PartialEq)]
pub struct ForeignPhoto {
    pub source: ForeignSource,
    /// Stable key within the program for re-imports without duplicates (Capture One: "<catalog uuid>/<variant uuid>",
    /// DxO: item uuid, sidecars and embedded XMP: the photo path).
    pub source_key: String,
    /// Path of the original as far as it can be resolved (absolute when resolvable; a path recorded for another
    /// system, e.g. `D:\…` on macOS, is kept as recorded and `online` is false).
    pub path: PathBuf,
    pub file_name: String,
    pub storage: Storage,
    /// The original exists at `path` right now.
    pub online: bool,
    /// 0–5; `None` if the source has no rating for this photo.
    pub rating: Option<u8>,
    /// `None` if the source has no flag (or cannot express one).
    pub flag: Option<Flag>,
    pub label: Option<ForeignLabel>,
    /// Keywords as paths (`["Nature", "Water", "Rain"]`); parents that only exist as part of a deeper path are not
    /// repeated.
    pub keywords: Vec<Vec<String>>,
    /// Albums this photo belongs to.
    pub collections: Vec<ForeignCollection>,
    pub capture_time: Option<CaptureTime>,
    pub title: Option<String>,
    pub caption: Option<String>,
    /// 0 = master / selected variant; > 0 = further variant or virtual copy (only with `all_variants`).
    pub variant_index: Option<u32>,
    pub is_virtual_copy: bool,
    /// Every place that held values, when the reader combines several (empty otherwise).
    pub value_sources: Vec<ValueSource>,
}

impl ForeignPhoto {
    pub(crate) fn new(source: ForeignSource, source_key: String, path: PathBuf, storage: Storage) -> Self {
        let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let online = path.is_file();
        ForeignPhoto {
            source,
            source_key,
            path,
            file_name,
            storage,
            online,
            rating: None,
            flag: None,
            label: None,
            keywords: Vec::new(),
            collections: Vec::new(),
            capture_time: None,
            title: None,
            caption: None,
            variant_index: None,
            is_virtual_copy: false,
            value_sources: Vec::new(),
        }
    }
}

/// What a reader left out on purpose (reported, not imported).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Skipped {
    /// Photos in the foreign trash.
    pub trashed: usize,
    /// Variants / virtual copies other than the selected one (without `all_variants`).
    pub other_variants: usize,
    /// Collections below a system collection (recent imports, trash …) or of an unsupported kind.
    pub collections: usize,
    /// Files that were not readable as the requested kind (details in the warnings).
    pub unreadable_files: usize,
}

/// A non-fatal finding, e.g. an unexpected value that was read as something safe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    pub code: WarningCode,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WarningCode {
    /// Capture One `writelock` present: the catalog may be open (read anyway from a snapshot).
    CatalogMayBeOpen,
    /// A table/column/entity the reader would use is missing; the related values are left out.
    SchemaGap,
    /// A value outside its known range was clamped or ignored.
    ValueOutOfRange,
    /// A list was cut at its safety limit (keywords, collection depth).
    Truncated,
    /// A path stored in the source was rejected (absolute where a relative part was expected, …).
    BadPath,
    /// No image file was found for a sidecar.
    NoImageForSidecar,
    /// A sidecar file could not be read and was skipped.
    UnreadableFile,
    /// The format part is not confirmed by a sample file; the value was read by assumption.
    Unconfirmed,
}

impl Warning {
    pub(crate) fn new(code: WarningCode, detail: impl Into<String>) -> Self {
        Warning { code, detail: detail.into() }
    }
}

/// Result of reading one source.
#[derive(Debug, Clone)]
pub struct ForeignImport {
    pub source: ForeignSource,
    pub photos: Vec<ForeignPhoto>,
    /// All albums and smart albums of the source (also empty ones).
    pub collections: Vec<ForeignCollection>,
    pub skipped: Skipped,
    pub warnings: Vec<Warning>,
}

impl ForeignImport {
    pub(crate) fn new(source: ForeignSource) -> Self {
        ForeignImport { source, photos: Vec::new(), collections: Vec::new(), skipped: Skipped::default(), warnings: Vec::new() }
    }
    pub(crate) fn warn(&mut self, code: WarningCode, detail: impl Into<String>) {
        // the same finding for thousands of photos is one warning with a count, not thousands
        let detail = detail.into();
        if self.warnings.len() < 200 && !self.warnings.iter().any(|w| w.code == code && w.detail == detail) {
            self.warnings.push(Warning::new(code, detail));
        }
    }
}

/// Splits keyword paths and drops entries that are only a prefix (parent) of another entry; keeps the first order.
pub(crate) fn leaf_keywords(paths: Vec<Vec<String>>) -> Vec<Vec<String>> {
    let parents: std::collections::HashSet<&[String]> = paths.iter().flat_map(|q| (1..q.len()).map(move |n| &q[..n])).collect();
    let mut seen: std::collections::HashSet<&[String]> = std::collections::HashSet::new();
    let mut out: Vec<Vec<String>> = Vec::new();
    for p in paths.iter() {
        if !p.is_empty() && !parents.contains(p.as_slice()) && seen.insert(p.as_slice()) {
            out.push(p.clone());
        }
    }
    out
}
