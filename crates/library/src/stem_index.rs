//! The file names of one folder by their stem (name without extension, upper/lower case and Unicode form ignored):
//! which files belong to a photo and whether a new name is free. Files of the same stem count as one photo elsewhere in
//! the app (RAW+JPEG, `NAME.xmp`), so a stem is taken as soon as any other file has it.

use std::collections::HashMap;
use std::path::Path;

/// Comparison key of a file name: file systems may ignore case, the app treats such names as the same everywhere.
pub fn key(name: &str) -> String {
    crate::nfc(name).to_lowercase()
}

/// `name` without its extension; for a sidecar named after the whole file (`IMG_1.CR3.xmp`, `IMG_1.CR3.dop`) without
/// both.
pub fn stem_of(name: &str) -> &str {
    let one = |n: &str| n.rfind('.').filter(|&i| i > 0).unwrap_or(n.len());
    let s = &name[..one(name)];
    if s.len() < name.len() && crate::format_from_extension(s).is_some() {
        return &s[..one(s)];
    }
    s
}

/// `name` split into stem and extension with its dot.
pub fn split(name: &str) -> (&str, &str) {
    name.split_at(name.rfind('.').filter(|&i| i > 0).unwrap_or(name.len()))
}

#[derive(Clone, Debug, Default)]
pub struct StemIndex {
    by_stem: HashMap<String, Vec<String>>,
}

impl StemIndex {
    /// The visible files of `dir`; a folder that does not exist has none.
    pub fn read(dir: &Path) -> std::io::Result<StemIndex> {
        let mut s = StemIndex::default();
        let rd = match std::fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(s),
            Err(e) => return Err(e),
        };
        for e in rd {
            let n = e?.file_name().to_string_lossy().into_owned();
            if !n.starts_with('.') {
                s.add(n);
            }
        }
        Ok(s)
    }

    pub fn add(&mut self, name: String) {
        let v = self.by_stem.entry(key(stem_of(&name))).or_default();
        if !v.contains(&name) {
            v.push(name);
        }
    }

    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.by_stem.values().flatten()
    }

    /// The names with this stem.
    pub fn with_stem(&self, stem: &str) -> &[String] {
        self.by_stem.get(&key(stem)).map(Vec::as_slice).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stems() {
        for (n, want) in [("IMG_1.CR3", "IMG_1"), ("IMG_1.CR3.xmp", "IMG_1"), ("IMG_1.xmp", "IMG_1"), ("a.b.jpg", "a.b"), ("a.b", "a"), ("noext", "noext"), (".hidden", ".hidden"), ("x.jpg.dop", "x")] {
            assert_eq!(stem_of(n), want, "{n}");
        }
        assert_eq!(split("a.b.jpg"), ("a.b", ".jpg"));
        let mut s = StemIndex::default();
        s.add("Img_1.JPG".into());
        s.add("img_1.jpg.xmp".into());
        assert_eq!(s.with_stem("IMG_1").len(), 2);
        assert!(s.with_stem("IMG_2").is_empty());
    }
}
