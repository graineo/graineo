//! Plain data and parsers about photos that both the photo library (`library`) and the engine (`rawdev`) need:
//! file formats, image properties and gain maps, EXIF dates, shooting data, Lightroom codes, merge recipes, and the
//! interface the engine asks the program around it through (`host`).
//!
//! No platform code, no files, no database: only types and pure functions, so the engine can use them without the
//! library (browser version) and both sides keep one definition instead of a copy each.

pub mod capture_detail;
pub mod date;
pub mod exif_header;
pub mod export_meta;
pub mod fixed_lens;
pub mod formats;
pub mod host;
pub mod image;
pub mod jpeg_embed;
pub mod label;
pub mod lightroom;
pub mod merge;
pub mod meta_writer;
pub mod orientation;
pub mod sigma_lens;
pub mod x3f_shot;
pub mod xml_text;
