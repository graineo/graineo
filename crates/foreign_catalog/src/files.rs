//! File helpers shared by the sidecar readers: bounded reads, folder walks, finding the photo of a sidecar.

use crate::{Error, Result};
use std::fs;
use std::path::{Path, PathBuf};

/// Reads a whole file, refusing files above `limit` bytes.
pub(crate) fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let meta = fs::metadata(path).map_err(|e| Error::io(path, e))?;
    if meta.len() > limit {
        return Err(Error::TooLarge { path: path.to_path_buf(), limit });
    }
    fs::read(path).map_err(|e| Error::io(path, e))
}

/// Reads a text file (UTF-8, a BOM is dropped; invalid bytes are replaced).
pub(crate) fn read_text(path: &Path, limit: u64) -> Result<String> {
    let bytes = read_limited(path, limit)?;
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

/// Lower-case extension of a path ("" if none).
pub(crate) fn ext_lower(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Folders deeper than this are not walked (protects against link loops and absurd trees).
const MAX_DEPTH: usize = 32;

/// Files under `root` (or `root` itself if it is a file) accepted by `keep`, sorted. Hidden entries and Capture One
/// catalog packages are skipped; symbolic links are not followed.
pub(crate) fn collect(root: &Path, recursive: bool, keep: &dyn Fn(&Path) -> bool) -> Result<Vec<PathBuf>> {
    let meta = fs::metadata(root).map_err(|e| Error::io(root, e))?;
    if meta.is_file() {
        return Ok(vec![root.to_path_buf()]);
    }
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if dir == root => return Err(Error::io(&dir, e)),
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                if recursive && depth < MAX_DEPTH && ext_lower(&path) != "cocatalog" {
                    stack.push((path, depth + 1));
                }
            } else if ft.is_file() && keep(&path) {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Sidecar extensions that are never the photo itself.
const NOT_PHOTOS: [&str; 6] = ["xmp", "dop", "nksc", "cos", "pp3", "json"];
/// Rendered formats: when a RAW with the same name exists, a `NAME.xmp` belongs to the RAW.
const RENDERED: [&str; 7] = ["jpg", "jpeg", "heic", "heif", "tif", "tiff", "png"];

/// The photo a sidecar belongs to.
///
/// `stripped` is the sidecar path without its sidecar extension: `DSC_1.NEF.xmp` → `DSC_1.NEF` (that file is the
/// photo), `DSC_1.xmp` → `DSC_1` (the photo is a sibling with that stem; a RAW wins over a rendered file). Returns
/// the path and whether a file was found; without a file the best guess is the stripped path.
pub(crate) fn photo_for_sidecar(stripped: &Path) -> (PathBuf, bool) {
    if stripped.extension().is_some() && stripped.is_file() {
        return (stripped.to_path_buf(), true);
    }
    let (Some(dir), Some(stem)) = (stripped.parent(), stripped.file_name()) else { return (stripped.to_path_buf(), false) };
    let stem = stem.to_string_lossy().to_lowercase();
    let mut candidates: Vec<PathBuf> = fs::read_dir(if dir.as_os_str().is_empty() { Path::new(".") } else { dir })
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let ext = ext_lower(p);
            !ext.is_empty()
                && !NOT_PHOTOS.contains(&ext.as_str())
                && p.file_stem().map(|s| s.to_string_lossy().to_lowercase() == stem).unwrap_or(false)
                && p.is_file()
        })
        .collect();
    candidates.sort_by_key(|p| (RENDERED.contains(&ext_lower(p).as_str()), p.clone()));
    match candidates.into_iter().next() {
        Some(p) => (p, true),
        None => (stripped.to_path_buf(), false),
    }
}
