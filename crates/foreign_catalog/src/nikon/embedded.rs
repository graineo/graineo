//! Nikon values of image files (NEF, NRW, JPEG, TIFF) from `.nksc`, "NIKON APP" trailer and XMP in the file.
//!
//! Main fields: `.nksc` > trailer > embedded XMP per value **[assumption]**; all places in `value_sources`.
//! Files without any Nikon value are left out (not every photo in a folder was rated).

use super::container::{jpeg_xmp, tiff_xmp, trailer_xmp};
use super::nksc::{self, sidecar_of};
use super::{keywords, NikonValues};
use crate::files::{collect, ext_lower};
use crate::xmp::XmpPacket;
use crate::{Error, ForeignImport, ForeignPhoto, ForeignSource, Program, ReadOptions, Result, Storage, WarningCode};
use std::path::Path;

/// Image extensions this reader looks at.
pub const EXTENSIONS: [&str; 6] = ["nef", "nrw", "jpg", "jpeg", "tif", "tiff"];

pub fn read(path: &Path, options: &ReadOptions) -> Result<ForeignImport> {
    let files = collect(path, options.recursive, &|p| EXTENSIONS.contains(&ext_lower(p).as_str()))?;
    let single = path.is_file();
    let mut import = ForeignImport::new(ForeignSource { program: Program::Nikon, version: None, catalog_id: None });
    for file in files {
        match read_photo(&file, &mut import) {
            Ok(Some(photo)) => import.photos.push(photo),
            Ok(None) => {}
            Err(e) if single => return Err(e),
            Err(e) => {
                import.skipped.unreadable_files += 1;
                import.warn(WarningCode::UnreadableFile, e.to_string());
            }
        }
    }
    Ok(import)
}

/// Values of one image file, `None` if it holds none.
pub(crate) fn read_photo(file: &Path, import: &mut ForeignImport) -> Result<Option<ForeignPhoto>> {
    let io = |e: std::io::Error| Error::io(file, e);
    // places in assumed precedence order
    let mut places: Vec<(&'static str, NikonValues, Vec<Vec<String>>)> = Vec::new();
    if let Some(sc) = sidecar_of(file) {
        match nksc::read_values(&sc, import) {
            Ok((v, words)) => places.push(("nksc", v, words)),
            Err(e) => import.warn(WarningCode::UnreadableFile, e.to_string()),
        }
    }
    match trailer_xmp(file) {
        Ok(Some(bytes)) => match XmpPacket::from_bytes(&bytes) {
            Ok(p) => places.push(("trailer", NikonValues::from_packet(&p, import), keywords(&p))),
            Err(e) => import.warn(WarningCode::UnreadableFile, format!("{}: trailer XMP: {e}", file.display())),
        },
        Ok(None) => {}
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => import.warn(WarningCode::UnreadableFile, format!("{}: {e}", file.display())),
        Err(e) => return Err(io(e)),
    }
    let inner = match ext_lower(file).as_str() {
        "jpg" | "jpeg" => jpeg_xmp(file).map_err(io)?,
        _ => tiff_xmp(file).map_err(io)?,
    };
    if let Some(bytes) = inner {
        match XmpPacket::from_bytes(&bytes) {
            Ok(p) => places.push(("embedded-xmp", NikonValues::from_packet(&p, import), keywords(&p))),
            Err(e) => import.warn(WarningCode::UnreadableFile, format!("{}: embedded XMP: {e}", file.display())),
        }
    }
    places.retain(|(_, v, w)| !v.is_empty() || !w.is_empty());
    if places.is_empty() {
        return Ok(None);
    }
    let mut photo = ForeignPhoto::new(import.source.clone(), file.to_string_lossy().into_owned(), file.to_path_buf(), Storage::Sidecar);
    let mut values = NikonValues::default();
    for (origin, v, words) in &places {
        photo.value_sources.push(v.source(origin));
        values = values.or(v.clone());
        if photo.keywords.is_empty() {
            photo.keywords = words.clone();
        }
    }
    nksc::apply(&mut photo, values);
    Ok(Some(photo))
}
