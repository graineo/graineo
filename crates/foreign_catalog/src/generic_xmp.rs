//! Generic XMP sidecars (Lightroom, Bridge, other programs): `xmp:Rating` (−1 = reject), `xmp:Label` (text in any
//! language), `dc:subject`, `lr:hierarchicalSubject`, capture time, title and caption.
//!
//! Also the shared base of the program-specific XMP readers (Capture One, DxO, Nikon), which only adjust what their
//! program writes differently.

use crate::files::{collect, ext_lower, photo_for_sidecar, read_text};
use crate::xmp::{XmpPacket, NS_DC, NS_EXIF, NS_LR, NS_PHOTOSHOP, NS_XMP};
use crate::{label, leaf_keywords, time::CaptureTime, Error, Flag, ForeignImport, ForeignPhoto, ForeignSource, Program, ReadOptions, Result, Storage, WarningCode};
use std::path::Path;

/// Sidecars above this size are refused.
pub(crate) const MAX_SIDECAR: u64 = 16 * 1024 * 1024;

pub fn read(path: &Path, options: &ReadOptions) -> Result<ForeignImport> {
    read_xmp_sidecars(path, options, Program::Xmp, &|_, _, _| {})
}

/// Program-specific adjustment of a photo read from a packet.
pub(crate) type Adjust<'a> = dyn Fn(&XmpPacket, &mut ForeignPhoto, &mut ForeignImport) + 'a;

/// Reads every `.xmp` at `path` (file or folder) as sidecar of `program`.
pub(crate) fn read_xmp_sidecars(path: &Path, options: &ReadOptions, program: Program, adjust: &Adjust) -> Result<ForeignImport> {
    let files = collect(path, options.recursive, &|p| ext_lower(p) == "xmp")?;
    let single = files.len() == 1 && path.is_file();
    let mut import = ForeignImport::new(ForeignSource { program, version: None, catalog_id: None });
    for file in files {
        match read_one(&file, program, &mut import) {
            Ok((mut photo, packet)) => {
                adjust(&packet, &mut photo, &mut import);
                import.photos.push(photo);
            }
            Err(e) if single => return Err(e),
            Err(e) => {
                import.skipped.unreadable_files += 1;
                import.warn(WarningCode::UnreadableFile, e.to_string());
            }
        }
    }
    Ok(import)
}

fn read_one(file: &Path, program: Program, import: &mut ForeignImport) -> Result<(ForeignPhoto, XmpPacket)> {
    let text = read_text(file, MAX_SIDECAR)?;
    let packet = XmpPacket::parse(&text).map_err(|e| Error::malformed(file, e))?;
    let (photo_path, found) = photo_for_sidecar(&file.with_extension(""));
    if !found {
        import.warn(WarningCode::NoImageForSidecar, file.display().to_string());
    }
    let source = import.source.clone();
    let mut photo = ForeignPhoto::new(source, photo_path.to_string_lossy().into_owned(), photo_path, Storage::Sidecar);
    photo.online = found;
    apply_packet(&packet, program, &mut photo, import);
    Ok((photo, packet))
}

/// Fills rating, flag, label, keywords, capture time, title and caption of `photo` from the standard properties.
pub(crate) fn apply_packet(packet: &XmpPacket, program: Program, photo: &mut ForeignPhoto, import: &mut ForeignImport) {
    if let Some(r) = packet.int(NS_XMP, "Rating") {
        let (rating, flag) = rating_and_flag(r, import);
        photo.rating = rating;
        if flag.is_some() {
            photo.flag = flag;
        }
    }
    if let Some(t) = packet.text(NS_XMP, "Label") {
        photo.label = label::from_text(program, t);
    }
    photo.keywords = keywords(packet);
    photo.capture_time = [(NS_EXIF, "DateTimeOriginal"), (NS_PHOTOSHOP, "DateCreated"), (NS_XMP, "CreateDate")]
        .iter()
        .find_map(|(ns, n)| packet.text(ns, n).and_then(CaptureTime::parse));
    photo.title = packet.text(NS_DC, "title").map(str::to_string);
    photo.caption = packet.text(NS_DC, "description").map(str::to_string);
}

/// XMP rating: 0–5 stars, −1 = rejected (Lightroom/Bridge convention). Out of range: clamped / ignored with a warning.
pub(crate) fn rating_and_flag(r: i64, import: &mut ForeignImport) -> (Option<u8>, Option<Flag>) {
    match r {
        0..=5 => (Some(r as u8), None),
        -1 => (Some(0), Some(Flag::Reject)),
        r if r > 5 => {
            import.warn(WarningCode::ValueOutOfRange, format!("rating {r} read as 5"));
            (Some(5), None)
        }
        r => {
            import.warn(WarningCode::ValueOutOfRange, format!("rating {r} ignored"));
            (None, None)
        }
    }
}

/// Keyword paths: `lr:hierarchicalSubject` (levels separated by `|`) plus every flat `dc:subject` word that is not
/// already a level of one of those paths.
pub(crate) fn keywords(packet: &XmpPacket) -> Vec<Vec<String>> {
    let mut paths: Vec<Vec<String>> = packet
        .list(NS_LR, "hierarchicalSubject")
        .iter()
        .map(|h| h.split('|').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>())
        .filter(|p| !p.is_empty())
        .collect();
    for word in packet.list(NS_DC, "subject") {
        if !paths.iter().any(|p| p.contains(&word)) {
            paths.push(vec![word]);
        }
    }
    leaf_keywords(paths)
}
