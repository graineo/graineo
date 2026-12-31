//! Merged photos (HDR, focus stack …): the recipe as plain data and the names the engine shares with the library.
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
    /// JSON of the merge settings (`hdr::Settings`, `focus::Settings`)
    pub settings: String,
    pub algo: u32,
    pub state: String,
    pub created: i64,
}

/// Start of every cache key of the merged file `file` (see `library::merge::cache_key`).
pub fn key_prefix(file: i64) -> String {
    format!("f{file}-")
}

/// Recipe kinds (`merge.kind`).
pub const HDR: &str = "hdr";
pub const FOCUS: &str = "focus";

/// What the name of a merged photo of this kind ends with.
pub fn suffix(kind: &str) -> &'static str {
    match kind {
        FOCUS => "-Focus",
        _ => "-HDR",
    }
}

/// A name of a merged photo without its suffix (`IMG_1-HDR-2` → `IMG_1`); `None`: not such a name.
pub fn plain_stem(stem: &str) -> Option<&str> {
    [HDR, FOCUS].iter().find_map(|kind| {
        let end = suffix(kind);
        let head = stem.strip_suffix(end).or_else(|| {
            let (head, n) = stem.rsplit_once('-')?;
            (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then(|| head.strip_suffix(end)).flatten()
        })?;
        (!head.is_empty()).then_some(head)
    })
}

/// Kind of a merged photo by its name (with or without `.dng`).
pub fn kind_of_name(name: &str) -> &'static str {
    let stem = name.strip_suffix(".dng").unwrap_or(name);
    let stem = stem.rsplit_once('-').filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).map_or(stem, |(s, _)| s);
    if stem.ends_with(suffix(FOCUS)) { FOCUS } else { HDR }
}

/// Can `path` be the path of a merged photo by its name (`<stem>-HDR.dng`, `<stem>-HDR-<n>.dng`, `<stem>-Focus.dng`, as
/// `library::merge::create` names them)? Asked before the library is, so opening an ordinary photo never looks into it.
pub fn has_merge_name(path: &Path) -> bool {
    let dng = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("dng"));
    dng && path.file_stem().is_some_and(|s| plain_stem(&s.to_string_lossy()).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_by_kind() {
        for (name, stem) in [("a-HDR", Some("a")), ("a-HDR-12", Some("a")), ("a-Focus", Some("a")), ("a-Focus-2", Some("a")), ("-Focus", None), ("a-Focus-b", None), ("a-focus", None), ("a", None), ("a-2", None)] {
            assert_eq!(plain_stem(name), stem, "{name}");
        }
        assert_eq!(["a-Focus.dng", "a-Focus-3.dng", "a-Focus-3", "a-HDR-3.dng", "a-HDR"].map(kind_of_name), [FOCUS, FOCUS, FOCUS, HDR, HDR]);
        assert!(has_merge_name(Path::new("/x/a-Focus.dng")) && !has_merge_name(Path::new("/x/a-Focus.jpg")));
    }
}
