//! Read-only readers for photo metadata written by other programs.
//!
//! Every reader turns a foreign file (a Capture One catalog, a DxO PhotoLab `.dop`, a Nikon `.nksc`, an image with
//! embedded XMP, an XMP sidecar) into the same neutral form ([`ForeignImport`] with [`ForeignPhoto`]s). Nothing here
//! knows the graineo library: mapping foreign labels to graineo labels and writing to the library is done elsewhere.
//!
//! Rules all readers follow:
//! - foreign files are only read, never written; catalogs are read from a private snapshot copy;
//! - every failure is an [`Error`], never a panic, also for truncated or hostile input;
//! - values a source cannot express are `None` (e.g. Capture One catalogs know no pick/reject flag);
//! - format knowledge that is not confirmed by a sample file is marked `[unconfirmed]` in the module docs.
//!
//! Entry points: [`detect`] (which program wrote what lies at a path), [`read`] (read one source),
//! [`ForeignScan::of`] (summary for a preview before importing).

pub mod capture_one;
pub mod detect;
pub mod dxo;
mod error;
mod files;
pub mod generic_xmp;
pub mod label;
mod model;
pub mod nikon;
mod scan;
pub mod time;
pub mod xmp;

pub use detect::{detect, Confidence, Detected};
pub use error::{Error, Result};
pub use model::*;
pub use scan::ForeignScan;

use std::path::Path;

/// What kind of source a reader handles. One reader per kind; [`read`] dispatches on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SourceKind {
    /// Capture One catalog: a `.cocatalog` package/folder or the `.cocatalogdb` inside it.
    CaptureOneCatalog,
    /// XMP sidecars written by Capture One (file or folder).
    CaptureOneXmp,
    /// DxO PhotoLab `.dop` sidecars (file or folder).
    DxoDop,
    /// XMP sidecars written by DxO PhotoLab (file or folder).
    DxoXmp,
    /// Nikon NX Studio `.nksc` sidecars (`NKSC_PARAM/<file>.nksc`; file or folder).
    NikonSidecar,
    /// XMP inside Nikon image files (IFD0 tag 700, JPEG APP1, "NIKON APP" trailer; file or folder).
    NikonEmbedded,
    /// Any XMP sidecar (Lightroom, Bridge, others).
    GenericXmp,
}

impl SourceKind {
    pub fn program(self) -> Program {
        match self {
            SourceKind::CaptureOneCatalog | SourceKind::CaptureOneXmp => Program::CaptureOne,
            SourceKind::DxoDop | SourceKind::DxoXmp => Program::DxoPhotoLab,
            SourceKind::NikonSidecar | SourceKind::NikonEmbedded => Program::Nikon,
            SourceKind::GenericXmp => Program::Xmp,
        }
    }
}

/// Options shared by all readers.
#[derive(Debug, Clone)]
pub struct ReadOptions {
    /// Also return variants / virtual copies other than the selected one (default: only the selected one, the others
    /// are only counted in [`Skipped::other_variants`]).
    pub all_variants: bool,
    /// Descend into subfolders when a folder is given for a sidecar kind (default on).
    pub recursive: bool,
}

impl Default for ReadOptions {
    fn default() -> Self {
        ReadOptions { all_variants: false, recursive: true }
    }
}

/// Reads one source of the given kind at `path` (a file, or a folder for the sidecar kinds).
pub fn read(path: &Path, kind: SourceKind, options: &ReadOptions) -> Result<ForeignImport> {
    match kind {
        SourceKind::CaptureOneCatalog => capture_one::catalog::read(path, options),
        SourceKind::CaptureOneXmp => capture_one::xmp::read(path, options),
        SourceKind::DxoDop => dxo::dop::read(path, options),
        SourceKind::DxoXmp => dxo::xmp::read(path, options),
        SourceKind::NikonSidecar => nikon::nksc::read(path, options),
        SourceKind::NikonEmbedded => nikon::embedded::read(path, options),
        SourceKind::GenericXmp => generic_xmp::read(path, options),
    }
}
