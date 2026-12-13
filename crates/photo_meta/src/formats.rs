//! Every file extension graineo reads and the format behind it (RAW, finished image, video).

use std::path::Path;

/// Format identifier from the file extension (upper case, normalized). `None` = not an image/video.
pub fn format_from_extension(name: &str) -> Option<&'static str> {
    let ext = Path::new(name).extension()?.to_str()?;
    extension_format(ext)
}

/// Format identifier of a bare extension ("orf", "ORI", "jpeg" …, any case). `None` = not an image/video.
pub fn extension_format(ext: &str) -> Option<&'static str> {
    EXTENSIONS.iter().find(|(e, _)| e.eq_ignore_ascii_case(ext)).map(|(_, f)| *f)
}

/// Every file extension graineo reads (lower case) with its format: the one list behind [`format_from_extension`]
/// and everything derived from it (import, folder view, sync, editability in the app, the Explorer menu on Windows,
/// the document types of the Mac bundle). RAW formats are those of [`is_raw`]; each of them is read by the RAW
/// decoder (preview, metadata, development). Check a new entry with `scripts/format-check.sh` (docs: formats).
pub const EXTENSIONS: &[(&str, &str)] = &[
    ("x3f", "X3F"),
    // sd Quattro H SFD bracket (seven exposures in one file): one photo, developed from the merge of its exposures
    ("x3i", "X3I"),
    ("cr3", "CR3"),
    ("cr2", "CR2"),
    ("crw", "CRW"),
    ("raf", "RAF"),
    ("dng", "DNG"),
    ("arw", "ARW"),
    ("srf", "ARW"),
    ("sr2", "ARW"),
    ("nef", "NEF"),
    ("nrw", "NEF"),
    ("orf", "ORF"),
    // OM System / Olympus high-resolution shot: the single frame next to the composite, an ORF by content
    ("ori", "ORF"),
    ("rw2", "RW2"),
    // Leica compacts built by Panasonic: RW2 by content
    ("rwl", "RW2"),
    // older Panasonic and Leica cameras (FZ50, LX1, Digilux 3 …): RW2 by content
    ("raw", "RW2"),
    ("pef", "PEF"),
    ("srw", "SRW"),
    ("mrw", "MRW"),
    ("erf", "ERF"),
    ("3fr", "3FR"),
    ("fff", "3FR"),
    ("iiq", "IIQ"),
    ("mos", "MOS"),
    ("dcr", "DCR"),
    ("kdc", "KDC"),
    ("mef", "MEF"),
    ("jpg", "JPG"),
    ("jpeg", "JPG"),
    ("jpe", "JPG"),
    ("heic", "HEIC"),
    ("heif", "HEIC"),
    ("hif", "HEIC"),
    ("tif", "TIFF"),
    ("tiff", "TIFF"),
    ("png", "PNG"),
    ("psd", "PSD"),
    ("mov", "VIDEO"),
    ("mp4", "VIDEO"),
    ("m4v", "VIDEO"),
    ("avi", "VIDEO"),
    ("mts", "VIDEO"),
];

/// RAW formats (embedded preview via rawler or x3f).
pub fn is_raw(format: &str) -> bool {
    matches!(format, "X3F" | "X3I" | "CR3" | "CR2" | "CRW" | "RAF" | "DNG" | "ARW" | "NEF" | "ORF" | "RW2" | "PEF" | "SRW" | "MRW" | "ERF" | "3FR" | "IIQ" | "MOS" | "DCR" | "KDC" | "MEF")
}

/// Finished image formats the general path edits (JPEG, HEIC, TIFF, PNG).
pub fn is_finished_image(format: &str) -> bool {
    matches!(format, "JPG" | "HEIC" | "TIFF" | "PNG")
}

/// RAW of the general RAW path (every RAW except Sigma X3F), by extension (any case).
pub fn is_raw_extension(ext: &str) -> bool {
    extension_format(ext).is_some_and(|f| f != "X3F" && f != "X3I" && is_raw(f))
}

/// Finished image the general path edits, by extension (any case).
pub fn is_finished_image_extension(ext: &str) -> bool {
    extension_format(ext).is_some_and(is_finished_image)
}
