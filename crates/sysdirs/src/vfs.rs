//! File-system facade: the one place where graineo touches files.
//!
//! Natively these are thin `#[inline]` wrappers and aliases of `std::fs` – the same calls, no run-time difference.
//! In a browser build (`wasm32-unknown-unknown`) `std::fs` only returns `Unsupported`; there this module will route
//! paths to the browser (chosen folders through the I/O worker, the app's own data in OPFS, embedded data in memory;
//! web version, phase 2). Until then the browser build compiles against the same `std::fs`, so callers already go
//! through this module and nothing else has to change later.
//!
//! Engine crates must not call `std::fs` functions or name `std::fs::File`/`OpenOptions` directly (clippy
//! `disallowed_methods`/`disallowed_types`, see `clippy.toml` in those crates and `scripts/check-web.sh`). Methods of
//! the types (`File::open`, `Path::exists`, `Path::is_file` …) are not wrapped: they belong to the type, which a
//! browser implementation replaces as a whole.
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

use std::io;
use std::path::{Path, PathBuf};

pub type File = std::fs::File;
pub type OpenOptions = std::fs::OpenOptions;
pub type Metadata = std::fs::Metadata;
pub type DirEntry = std::fs::DirEntry;
pub type ReadDir = std::fs::ReadDir;
pub type FileType = std::fs::FileType;
pub type Permissions = std::fs::Permissions;
pub type FileTimes = std::fs::FileTimes;

/// Does this build keep its files in memory ([`memory`]: the browser's interface module)? Natively `false`.
pub const IN_MEMORY: bool = cfg!(browser_ui);

#[inline]
pub fn read<P: AsRef<Path>>(path: P) -> io::Result<Vec<u8>> {
    #[cfg(browser_ui)]
    return memory::read(path.as_ref());
    #[cfg(not(browser_ui))]
    std::fs::read(path)
}

/// A regular file of at most `max` bytes, read whole; `None` for anything else (devices, pipes, endless streams,
/// larger files). The size is checked on the opened file and again while reading.
pub fn read_bounded<P: AsRef<Path>>(path: P, max: u64) -> Option<Vec<u8>> {
    #[cfg(browser_ui)]
    return memory::read(path.as_ref()).ok().filter(|b| b.len() as u64 <= max);
    #[cfg(not(browser_ui))]
    read_bounded_fs(path.as_ref(), max)
}

#[cfg(not(browser_ui))]
fn read_bounded_fs(path: &Path, max: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let f = File::open(path).ok()?;
    let meta = f.metadata().ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    let mut b = Vec::with_capacity(meta.len() as usize);
    f.take(max + 1).read_to_end(&mut b).ok()?;
    (b.len() as u64 <= max).then_some(b)
}

/// The text of a file of at most `max` bytes; a larger one gives `InvalidData` (errors as `read_to_string`, e.g.
/// `NotFound`).
pub fn read_to_string_limited<P: AsRef<Path>>(path: P, max: u64) -> io::Result<String> {
    let text = {
        #[cfg(browser_ui)]
        {
            read_to_string(path)?
        }
        #[cfg(not(browser_ui))]
        {
            use std::io::Read;
            let mut text = String::new();
            File::open(path)?.take(max + 1).read_to_string(&mut text)?;
            text
        }
    };
    if text.len() as u64 > max {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "file too large"));
    }
    Ok(text)
}

#[inline]
pub fn read_to_string<P: AsRef<Path>>(path: P) -> io::Result<String> {
    #[cfg(browser_ui)]
    return String::from_utf8(memory::read(path.as_ref())?).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "not UTF-8"));
    #[cfg(not(browser_ui))]
    std::fs::read_to_string(path)
}

#[inline]
pub fn write<P: AsRef<Path>, C: AsRef<[u8]>>(path: P, contents: C) -> io::Result<()> {
    #[cfg(browser_ui)]
    {
        memory::write(path.as_ref(), contents.as_ref().to_vec());
        Ok(())
    }
    #[cfg(not(browser_ui))]
    std::fs::write(path, contents)
}

/// Entries of a folder: (name, is a folder), unsorted. Natively `read_dir`; in the browser's interface module the
/// listing of a folder the user chose ([`mount_listing`]), the files themselves are read by the engine worker.
pub fn list_dir(dir: &Path) -> io::Result<Vec<(String, bool)>> {
    #[cfg(browser_ui)]
    {
        let m = MOUNTED.lock().unwrap_or_else(|e| e.into_inner());
        // a folder the user chose, or one of the interface's own folders while it holds files in memory
        let mut entries = match m.get(dir) {
            Some(e) => e.clone(),
            None if !memory::names_in(dir).is_empty() => Vec::new(),
            None => return Err(io::Error::new(io::ErrorKind::NotFound, "folder not chosen in the browser")),
        };
        // the files kept in memory in it (sidecars)
        for name in memory::names_in(dir) {
            if !entries.iter().any(|(n, _)| *n == name) {
                entries.push((name, false));
            }
        }
        Ok(entries)
    }
    #[cfg(not(browser_ui))]
    Ok(std::fs::read_dir(dir)?.flatten().filter_map(|e| Some((e.file_name().to_str()?.to_string(), e.file_type().ok()?.is_dir()))).collect())
}

#[cfg(browser_ui)]
static MOUNTED: std::sync::Mutex<std::collections::BTreeMap<PathBuf, Vec<(String, bool)>>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Browser interface module: the folder `dir` the user chose holds these entries (name, is a folder); the page's I/O
/// worker serves its files to the engine under the same path.
#[cfg(browser_ui)]
pub fn mount_listing(dir: PathBuf, entries: Vec<(String, bool)>) {
    MOUNTED.lock().unwrap_or_else(|e| e.into_inner()).insert(dir, entries);
}

#[inline]
pub fn read_dir<P: AsRef<Path>>(path: P) -> io::Result<ReadDir> {
    std::fs::read_dir(path)
}

#[inline]
pub fn metadata<P: AsRef<Path>>(path: P) -> io::Result<Metadata> {
    std::fs::metadata(path)
}

#[inline]
pub fn symlink_metadata<P: AsRef<Path>>(path: P) -> io::Result<Metadata> {
    std::fs::symlink_metadata(path)
}

#[inline]
pub fn exists<P: AsRef<Path>>(path: P) -> io::Result<bool> {
    #[cfg(browser_ui)]
    return Ok(browser_exists(path.as_ref()));
    #[cfg(not(browser_ui))]
    std::fs::exists(path)
}

/// In the browser's interface module: a file kept in memory, a chosen folder or a file listed in one.
#[cfg(browser_ui)]
fn browser_exists(p: &Path) -> bool {
    let mounted = MOUNTED.lock().unwrap_or_else(|e| e.into_inner());
    let listed = || p.parent().and_then(|d| mounted.get(d)).is_some_and(|e| e.iter().any(|(n, _)| p.file_name().is_some_and(|f| f == n.as_str())));
    memory::exists(p) || mounted.contains_key(p) || listed()
}

#[inline]
pub fn create_dir<P: AsRef<Path>>(path: P) -> io::Result<()> {
    std::fs::create_dir(path)
}

#[inline]
pub fn create_dir_all<P: AsRef<Path>>(path: P) -> io::Result<()> {
    // in memory a file needs no folder
    #[cfg(browser_ui)]
    {
        let _ = path;
        Ok(())
    }
    #[cfg(not(browser_ui))]
    std::fs::create_dir_all(path)
}

#[inline]
pub fn remove_file<P: AsRef<Path>>(path: P) -> io::Result<()> {
    #[cfg(browser_ui)]
    return memory::remove(path.as_ref());
    #[cfg(not(browser_ui))]
    std::fs::remove_file(path)
}

#[inline]
pub fn remove_dir<P: AsRef<Path>>(path: P) -> io::Result<()> {
    std::fs::remove_dir(path)
}

#[inline]
pub fn remove_dir_all<P: AsRef<Path>>(path: P) -> io::Result<()> {
    std::fs::remove_dir_all(path)
}

#[inline]
pub fn rename<P: AsRef<Path>, Q: AsRef<Path>>(from: P, to: Q) -> io::Result<()> {
    #[cfg(browser_ui)]
    {
        let bytes = memory::read(from.as_ref())?;
        memory::remove(from.as_ref())?;
        memory::write(to.as_ref(), bytes);
        Ok(())
    }
    #[cfg(not(browser_ui))]
    std::fs::rename(from, to)
}

#[inline]
pub fn copy<P: AsRef<Path>, Q: AsRef<Path>>(from: P, to: Q) -> io::Result<u64> {
    std::fs::copy(from, to)
}

#[inline]
pub fn hard_link<P: AsRef<Path>, Q: AsRef<Path>>(original: P, link: Q) -> io::Result<()> {
    std::fs::hard_link(original, link)
}

#[inline]
pub fn canonicalize<P: AsRef<Path>>(path: P) -> io::Result<PathBuf> {
    std::fs::canonicalize(path)
}

#[inline]
pub fn read_link<P: AsRef<Path>>(path: P) -> io::Result<PathBuf> {
    std::fs::read_link(path)
}

#[inline]
pub fn set_permissions<P: AsRef<Path>>(path: P, perm: Permissions) -> io::Result<()> {
    std::fs::set_permissions(path, perm)
}

/// `std::os::unix::fs::symlink` (Unix only).
#[cfg(unix)]
#[inline]
pub fn symlink<P: AsRef<Path>, Q: AsRef<Path>>(original: P, link: Q) -> io::Result<()> {
    std::os::unix::fs::symlink(original, link)
}

/// The browser's interface module has no file system: the files it writes (XMP sidecars of photos in chosen folders)
/// live here in memory. The page preloads what it kept from earlier visits ([`preload`], from the browser's storage or
/// the chosen folder); every change is collected for the page ([`take_changes`]), which keeps it in the browser's
/// storage and, when allowed, writes it into the chosen folder (`crates/web-app/demo/io-worker.js`).
#[cfg(browser_ui)]
pub mod memory {
    use std::collections::{BTreeMap, BTreeSet};
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    static FILES: Mutex<BTreeMap<PathBuf, Vec<u8>>> = Mutex::new(BTreeMap::new());
    static CHANGED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

    fn files() -> std::sync::MutexGuard<'static, BTreeMap<PathBuf, Vec<u8>>> {
        FILES.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn read(p: &Path) -> io::Result<Vec<u8>> {
        files().get(p).cloned().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not kept in the browser"))
    }

    pub(super) fn write(p: &Path, bytes: Vec<u8>) {
        files().insert(p.to_path_buf(), bytes);
        CHANGED.lock().unwrap_or_else(|e| e.into_inner()).insert(p.to_path_buf());
    }

    pub(super) fn remove(p: &Path) -> io::Result<()> {
        files().remove(p).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not kept in the browser"))?;
        CHANGED.lock().unwrap_or_else(|e| e.into_inner()).insert(p.to_path_buf());
        Ok(())
    }

    pub(super) fn exists(p: &Path) -> bool {
        files().contains_key(p)
    }

    pub(super) fn names_in(dir: &Path) -> Vec<String> {
        files().keys().filter(|p| p.parent() == Some(dir)).filter_map(|p| Some(p.file_name()?.to_str()?.to_string())).collect()
    }

    /// A file kept from an earlier visit (not a change).
    pub fn preload(p: PathBuf, bytes: Vec<u8>) {
        files().insert(p, bytes);
    }

    /// The changes since the last call: path and its content now (`None`: removed).
    pub fn take_changes() -> Vec<(PathBuf, Option<Vec<u8>>)> {
        let changed = std::mem::take(&mut *CHANGED.lock().unwrap_or_else(|e| e.into_inner()));
        let f = files();
        changed.into_iter().map(|p| {
            let now = f.get(&p).cloned();
            (p, now)
        }).collect()
    }
}
