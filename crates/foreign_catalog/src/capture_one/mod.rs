//! Capture One: catalogs (`.cocatalog` / `.cocatalogdb`) and XMP sidecars.
//!
//! Format knowledge comes from public descriptions, used as facts only (no code taken over):
//! darktable `tools/migrate_capture_one_pro.sql` (GPL-3.0-or-later; album membership of old catalogs),
//! lightcraft issue #4250 and PR #4489 (Apache-2.0; schema, value encodings, path rules),
//! c1cmd (MIT) and c1-extractor `doc/FORMAT.md` (MPL-2.0) as further references.
//! Sessions (`.cosessiondb`, `.cos`) are not read yet: where they keep ratings and colors is **[unconfirmed]**.

pub mod catalog;
pub mod collections;
pub mod keywords;
pub mod paths;
pub(crate) mod schema;
pub mod xmp;
