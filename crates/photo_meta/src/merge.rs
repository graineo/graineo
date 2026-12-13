//! Merged photos (HDR, panorama …): the recipe as plain data and the names the engine shares with the library.
//!
//! What needs the database (current paths of the sources, cache keys) is in `library::merge` as free functions over
//! these types.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// One source photo of a merge, as it was when the merge was created.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub file: i64,
    /// absolute path at creation time (the file id is authoritative; the path is the fallback when it is gone)
    pub path: String,
    pub size: Option<i64>,
    pub mtime: Option<i64>,
}

/// Recipe of a merged photo.
#[derive(Debug, Clone, PartialEq)]
pub struct Recipe {
    pub file: i64,
    pub kind: String,
    pub sources: Vec<Source>,
    /// JSON of the merge settings (`hdr::Settings`)
    pub settings: String,
    pub algo: u32,
    pub state: String,
    pub created: i64,
}

/// Start of every cache key of the merged file `file` (see `library::merge::cache_key`).
pub fn key_prefix(file: i64) -> String {
    format!("f{file}-")
}

/// Can `path` be the path of a merged photo by its name (`<stem>-HDR.dng`, `<stem>-HDR-<n>.dng`, as
/// `library::merge::create` names them)? Asked before the library is, so opening an ordinary photo never looks into it.
pub fn has_merge_name(path: &Path) -> bool {
    let dng = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("dng"));
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let numbered = stem.rsplit_once("-HDR-").is_some_and(|(head, n)| !head.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    dng && (stem.strip_suffix("-HDR").is_some_and(|head| !head.is_empty()) || numbered)
}
