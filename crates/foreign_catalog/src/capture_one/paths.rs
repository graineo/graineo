//! Paths of Capture One originals (`ZPATHLOCATION` + `ZIMAGE.ZIMAGEFILENAME`).
//!
//! - `ZISRELATIVE = 1`: `ZRELATIVEPATH` is relative to the folder holding the `.cocatalogdb`; separators may be `\`,
//!   `..` is allowed. Without `..` the original is *managed* (inside the catalog, usually `Originals/…`).
//! - otherwise: root of this system (`ZMACROOT` on macOS/Linux, `ZWINROOT` on Windows) + `ZRELATIVEPATH` + file name.
//!   If only the other system's root is recorded the photo is offline here; the recorded path is kept as text.
//!   Roots may end in spaces (`/Volumes/NAME   `) and are not trimmed.
//! - absolute parts inside the file name or the relative part are rejected.

use std::path::{Path, PathBuf};

/// One `ZPATHLOCATION` row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Location {
    pub is_relative: bool,
    pub relative: String,
    pub mac_root: Option<String>,
    pub win_root: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// A path on this system.
    Local { path: PathBuf, managed: bool },
    /// Only recorded for the other operating system (`D:\…` on macOS, `/Volumes/…` on Windows): the text as recorded.
    OtherSystem { recorded: String },
    /// The stored path is unusable.
    Rejected { reason: &'static str },
}

/// Which root counts as "this system".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    Windows,
    Posix,
}

impl System {
    pub fn current() -> System {
        if cfg!(windows) {
            System::Windows
        } else {
            System::Posix
        }
    }
}

fn parts(s: &str) -> impl Iterator<Item = &str> {
    s.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".")
}

fn has_drive(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn bad_file_name(name: &str) -> bool {
    name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) || has_drive(name)
}

/// Resolves the original of a photo. `catalog_dir` is the folder that holds the `.cocatalogdb`.
pub fn resolve(catalog_dir: &Path, location: &Location, file_name: &str, system: System) -> Resolved {
    if bad_file_name(file_name) {
        return Resolved::Rejected { reason: "file name contains a path" };
    }
    let rel = location.relative.as_str();
    if location.is_relative {
        if has_drive(rel) || rel.starts_with(['/', '\\']) {
            return Resolved::Rejected { reason: "absolute path in a relative location" };
        }
        let mut path = catalog_dir.to_path_buf();
        let mut managed = true;
        for p in parts(rel) {
            if p == ".." {
                managed = false;
                if !path.pop() {
                    return Resolved::Rejected { reason: "relative path leaves the file system root" };
                }
            } else {
                path.push(p);
            }
        }
        path.push(file_name);
        return Resolved::Local { path, managed };
    }
    if parts(rel).any(|p| p == "..") || has_drive(rel) {
        return Resolved::Rejected { reason: "'..' or drive inside the relative part" };
    }
    let present = |r: &Option<String>| r.as_ref().filter(|r| !r.is_empty()).cloned();
    let (own, other, other_sep) = match system {
        System::Posix => (present(&location.mac_root), present(&location.win_root), '\\'),
        System::Windows => (present(&location.win_root), present(&location.mac_root), '/'),
    };
    if let Some(root) = own {
        let mut path = PathBuf::from(root);
        for p in parts(rel) {
            path.push(p);
        }
        path.push(file_name);
        return Resolved::Local { path, managed: false };
    }
    match other {
        Some(root) => {
            let mut recorded = root;
            for p in parts(rel).chain(std::iter::once(file_name)) {
                if !recorded.ends_with(['/', '\\']) {
                    recorded.push(other_sep);
                }
                recorded.push_str(p);
            }
            Resolved::OtherSystem { recorded }
        }
        None => Resolved::Rejected { reason: "location without a root" },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loc(rel: bool, path: &str, mac: Option<&str>, win: Option<&str>) -> Location {
        Location { is_relative: rel, relative: path.into(), mac_root: mac.map(Into::into), win_root: win.map(Into::into) }
    }

    #[test]
    fn managed_relative_and_dotdot() {
        let cat = Path::new("/x/Cat.cocatalog");
        let r = resolve(cat, &loc(true, "Originals\\2026\\03", None, None), "A.NEF", System::Posix);
        assert_eq!(r, Resolved::Local { path: PathBuf::from("/x/Cat.cocatalog/Originals/2026/03/A.NEF"), managed: true });
        let r = resolve(cat, &loc(true, "..\\ref\\Shoot A", None, None), "A.NEF", System::Posix);
        assert_eq!(r, Resolved::Local { path: PathBuf::from("/x/ref/Shoot A/A.NEF"), managed: false });
        assert!(matches!(resolve(cat, &loc(true, "C:\\x", None, None), "A", System::Posix), Resolved::Rejected { .. }));
        assert!(matches!(resolve(cat, &loc(true, "/abs", None, None), "A", System::Posix), Resolved::Rejected { .. }));
    }

    #[test]
    fn absolute_roots() {
        let cat = Path::new("/x");
        let l = loc(false, "Fotos\\2019", Some("/Volumes/NAS   "), Some("D:\\"));
        assert_eq!(resolve(cat, &l, "A.CR2", System::Posix), Resolved::Local { path: PathBuf::from("/Volumes/NAS   /Fotos/2019/A.CR2"), managed: false });
        let win_only = loc(false, "Fotos\\2019", None, Some("D:\\"));
        assert_eq!(resolve(cat, &win_only, "A.CR2", System::Posix), Resolved::OtherSystem { recorded: "D:\\Fotos\\2019\\A.CR2".into() });
        let mac_only = loc(false, "Fotos/2019", Some("/Volumes/X"), None);
        assert_eq!(resolve(cat, &mac_only, "A.CR2", System::Windows), Resolved::OtherSystem { recorded: "/Volumes/X/Fotos/2019/A.CR2".into() });
        assert!(matches!(resolve(cat, &loc(false, "a/../b", Some("/r"), None), "A", System::Posix), Resolved::Rejected { .. }));
        assert!(matches!(resolve(cat, &loc(false, "a", None, None), "A", System::Posix), Resolved::Rejected { .. }));
    }

    #[test]
    fn rejects_paths_in_file_names() {
        let l = loc(false, "a", Some("/r"), None);
        for bad in ["", "..", "a/b", "a\\b", "C:x", "/etc/passwd"] {
            assert!(matches!(resolve(Path::new("/x"), &l, bad, System::Posix), Resolved::Rejected { .. }), "{bad}");
        }
    }
}
