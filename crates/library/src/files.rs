//! Safe file writing: never into an existing path (not via a link either),
//! but into a newly created, unpredictable side file that then replaces the target name.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Runs a rename or delete of `path`, retrying briefly while another program holds the file.
///
/// Windows: an image viewer, thumbnailer, indexer, virus scanner or cloud client that opens a freshly written file
/// without delete sharing makes `MoveFileEx`/`DeleteFile` fail with "access denied" or "sharing violation" until it
/// lets go – usually within a fraction of a second. Without the retry an export kept its unfinished side file
/// (`.<process>-<counter>-<time>-NAME.jpg`) and its metadata step failed. Every other error returns at once; on other
/// systems nothing is retried (renames there do not depend on other open handles).
pub fn retry_while_busy<T>(path: &Path, mut op: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut wait = std::time::Duration::from_millis(10);
    let mut waited = std::time::Duration::ZERO;
    loop {
        let r = match busy_test::take(path) {
            Some(e) => Err(e),
            None => op(),
        };
        match r {
            Err(e) if is_busy(&e) && waited < BUSY_BUDGET => {
                std::thread::sleep(wait);
                waited += wait;
                wait = (wait * 2).min(std::time::Duration::from_millis(250));
            }
            r => return r,
        }
    }
}

/// How long [`retry_while_busy`] waits at most for another program to release a file.
const BUSY_BUDGET: std::time::Duration = std::time::Duration::from_secs(3);

/// Is `e` the error of a file another program holds open (Windows), not a real failure?
fn is_busy(e: &std::io::Error) -> bool {
    if busy_test::is_simulated(e) {
        return true;
    }
    // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

/// Test aid: makes the next operations on files in a folder fail as if another program held them (the Windows case
/// of [`retry_while_busy`]), so the export path can be checked on every system.
pub mod busy_test {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    #[derive(Debug)]
    struct Simulated;

    impl std::fmt::Display for Simulated {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("file in use by another program (simulated)")
        }
    }

    impl std::error::Error for Simulated {}

    /// Folder, failures per file, failures already given per file.
    static FOLDERS: Mutex<Vec<(PathBuf, u32, Vec<(PathBuf, u32)>)>> = Mutex::new(Vec::new());

    /// From now on, every file directly in `dir` fails its first `times` renames/deletes as held by another program.
    pub fn hold(dir: &Path, times: u32) {
        let mut f = FOLDERS.lock().unwrap_or_else(|e| e.into_inner());
        f.retain(|(d, ..)| d != dir);
        f.push((dir.to_path_buf(), times, Vec::new()));
    }

    /// Ends [`hold`] for `dir`.
    pub fn release(dir: &Path) {
        FOLDERS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(d, ..)| d != dir);
    }

    pub(super) fn take(path: &Path) -> Option<std::io::Error> {
        let mut f = FOLDERS.lock().unwrap_or_else(|e| e.into_inner());
        let (_, times, given) = f.iter_mut().find(|(d, ..)| path.parent() == Some(d.as_path()))?;
        let n = match given.iter_mut().find(|(p, _)| p == path) {
            Some((_, n)) => n,
            None => {
                given.push((path.to_path_buf(), 0));
                &mut given.last_mut()?.1
            }
        };
        (*n < *times).then(|| {
            *n += 1;
            std::io::Error::other(Simulated)
        })
    }

    pub(super) fn is_simulated(e: &std::io::Error) -> bool {
        e.get_ref().is_some_and(|i| i.is::<Simulated>())
    }
}

/// Removes the file `p`, retrying while another program holds it ([`retry_while_busy`]).
pub fn remove_file(p: &Path) -> std::io::Result<()> {
    retry_while_busy(p, || std::fs::remove_file(p))
}

/// Writes `content` atomically to `target`: create the side file exclusively (`create_new`, follows no link),
/// write to disk, then rename over `target`. On errors `target` stays unchanged
/// and the side file is removed.
pub fn write_atomic(target: &Path, content: &[u8]) -> std::io::Result<()> {
    write_atomic_with(target, content, true)
}

/// Is `p` really gone (moved to the trash or deleted)? Only when the system says `NotFound` **and** its folder is
/// still reachable: a drive that went away, a stale network mount or a permission error must never count as "gone"
/// (the library entry would be removed while the photo is still there).
pub fn is_gone(p: &Path) -> bool {
    match std::fs::symlink_metadata(p) {
        Ok(_) => false,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => p.parent().is_some_and(|d| std::fs::metadata(d).is_ok_and(|m| m.is_dir())),
        Err(_) => false,
    }
}

/// Put an unreadable file aside as `<name>.broken-<time>` (never replacing anything) instead of overwriting it, so
/// nothing is lost. Returns the new path.
pub fn set_aside_broken(p: &Path) -> std::io::Result<PathBuf> {
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let base = format!("{name}.broken-{}", crate::now());
    let mut target = p.with_file_name(&base);
    let mut n = 2;
    while target.exists() {
        target = p.with_file_name(format!("{base}-{n}"));
        n += 1;
    }
    rename_no_replace(p, &target)?;
    Ok(target)
}

/// Like [`write_atomic`] without forcing the content to disk first (`fsync`) – for background copies such as the
/// sidecars next to the photos (the library holds the truth; a lost write is repeated).
pub fn write_atomic_no_sync(target: &Path, content: &[u8]) -> std::io::Result<()> {
    write_atomic_with(target, content, false)
}

fn write_atomic_with(target: &Path, content: &[u8], sync: bool) -> std::io::Result<()> {
    // the browser's interface module keeps its files in memory (`sysdirs::vfs::memory`): one write replaces them whole
    if sysdirs::vfs::IN_MEMORY {
        return sysdirs::vfs::write(target, content);
    }
    // protection: never write into an Apple Photos library (sidecars are redirected by `xmp::path`)
    if crate::apple_photos::in_photos_library(target) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "nie in die Bibliothek von Apple Fotos schreiben"));
    }
    let dir = target.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    if target.starts_with(crate::apple_photos::sidecar_folder()) {
        std::fs::create_dir_all(dir)?;
    }
    let name = target.file_name().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "kein Dateiname"))?.to_string_lossy().into_owned();
    let nanos = sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    for _ in 0..8 {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let marker = format!(".{}-{n}-{:x}.tmp", std::process::id(), nanos);
        let tmp = dir.join(format!(".{}{marker}", fit_name(&name, 1 + marker.len())));
        let mut f = match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let r = f.write_all(content).and_then(|_| if sync { f.sync_all() } else { Ok(()) }).and_then(|_| {
            drop(f);
            retry_while_busy(target, || std::fs::rename(&tmp, target))
        });
        if r.is_err() {
            let _ = remove_file(&tmp);
        }
        return r;
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "keine freie Nebendatei"))
}

/// Name of a new, unpredictable side file next to `target` (`.NAME.<process>-<counter>-<time>.<ext>`).
/// Extension of the side file of a copy in progress (`.NAME.<process>-<counter>-<time>.copying`).
pub const PARTIAL_COPY: &str = "copying";

/// Name of a side file of an interrupted copy without the leading dot and the extension (`NAME.<marker>`); also the
/// names graineo 1.0 used ([`legacy_names::files::PARTIAL_COPY`]).
pub fn partial_copy_stem(name: &str) -> Option<&str> {
    let rest = name.strip_prefix('.')?;
    std::iter::once(PARTIAL_COPY).chain(std::iter::once(legacy_names::files::PARTIAL_COPY)).find_map(|ext| rest.strip_suffix(ext)?.strip_suffix('.'))
}

fn side_name(target: &Path, extension_of: &str) -> std::io::Result<std::path::PathBuf> {
    let dir = target.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = target.file_name().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "kein Dateiname"))?.to_string_lossy().into_owned();
    let nanos = sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let marker = format!(".{}-{n}-{:x}.{extension_of}", std::process::id(), nanos);
    Ok(dir.join(format!(".{}{marker}", fit_name(&name, 1 + marker.len()))))
}

/// Longest name a file system takes (bytes; APFS, NTFS and ext4 take 255).
const NAME_MAX: usize = 255;

/// `name` shortened (at a character boundary) so that `extra` more bytes still fit into one file name: a side file of
/// a photo with a long name must not fail for its own longer name.
fn fit_name(name: &str, extra: usize) -> &str {
    let room = NAME_MAX.saturating_sub(extra);
    if name.len() <= room {
        return name;
    }
    let mut end = room;
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    &name[..end]
}

/// Path for a side file that another writer creates itself (e.g. an image export): next to `target`,
/// with an unpredictable prefix (`.<process>-<counter>-<time>-NAME.EXT`) and the same extension as `target`.
/// The file is not created; but the name is free and practically impossible to guess in advance.
pub fn side_path(target: &Path) -> std::io::Result<std::path::PathBuf> {
    let dir = target.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = target.file_name().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "kein Dateiname"))?.to_string_lossy().into_owned();
    let nanos = sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let prefix = format!(".{}-{n}-{:x}-", std::process::id(), nanos);
    // keep the extension (the writer chooses its format by it), shorten the stem
    let ext = target.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let stem = name.strip_suffix(ext.as_str()).unwrap_or(&name);
    Ok(dir.join(format!("{prefix}{}{ext}", fit_name(stem, prefix.len() + ext.len()))))
}

/// Open a new side file for a copy whose bytes are checked afterwards (`create_new`). On macOS the written pages do
/// not stay in the file cache (`F_NOCACHE`): the check that reads the copy back ([`crate::card_import::sha256_uncached`])
/// must get its bytes from the drive, not from the memory that just wrote them.
fn create_copy_file(tmp: &Path) -> std::io::Result<std::fs::File> {
    let f = std::fs::OpenOptions::new().write(true).create_new(true).open(tmp)?;
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: plain fcntl on an open descriptor
        unsafe { libc::fcntl(f.as_raw_fd(), libc::F_NOCACHE, 1) };
    }
    Ok(f)
}

/// Flush a written copy to the drive (`sync_all`, on macOS `F_FULLFSYNC`) and drop its pages from the file cache,
/// so reading it again reads the drive ([`drop_cached_pages`]).
fn finish_copy_file(f: &std::fs::File) -> std::io::Result<()> {
    f.sync_all()?;
    drop_cached_pages(f);
    Ok(())
}

/// Drop the cached pages of the open file `f` (best effort): a following read comes from the drive.
/// - macOS: a mapping of the file is invalidated (`msync` with `MS_INVALIDATE` discards its cached pages);
/// - Linux: written pages are flushed (`fdatasync`), then dropped (`POSIX_FADV_DONTNEED` only drops clean pages);
/// - Windows: nothing to do, the check reads with `FILE_FLAG_NO_BUFFERING`, which bypasses the cache.
pub(crate) fn drop_cached_pages(f: &std::fs::File) {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::os::fd::AsRawFd;
        let fd = f.as_raw_fd();
        #[cfg(target_os = "linux")]
        // SAFETY: plain calls on an open descriptor
        unsafe {
            libc::fdatasync(fd);
            libc::posix_fadvise(fd, 0, 0, libc::POSIX_FADV_DONTNEED);
        }
        #[cfg(target_os = "macos")]
        {
            let len = f.metadata().map(|m| m.len()).unwrap_or(0);
            if len == 0 || len > isize::MAX as u64 {
                return;
            }
            // a read-only shared mapping of the whole file; `MS_INVALIDATE` discards the cached pages of the file
            // SAFETY: the mapping is created, invalidated and removed here; nothing reads through it
            unsafe {
                let m = libc::mmap(std::ptr::null_mut(), len as usize, libc::PROT_READ, libc::MAP_SHARED, fd, 0);
                if m != libc::MAP_FAILED {
                    libc::msync(m, len as usize, libc::MS_INVALIDATE);
                    libc::munmap(m, len as usize);
                }
            }
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let _ = f;
}

/// Creates a new side file next to `target` (`create_new`: follows no existing link, overwrites nothing)
/// and copies the content of `source` into it, flushed to disk. Returns: path of the side file;
/// on errors it is removed.
pub fn side_copy(source: &Path, target: &Path) -> std::io::Result<std::path::PathBuf> {
    for _ in 0..8 {
        let tmp = side_name(target, PARTIAL_COPY)?;
        let mut out = match create_copy_file(&tmp) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let r = std::fs::File::open(source).and_then(|mut entry| std::io::copy(&mut entry, &mut out)).and_then(|_| finish_copy_file(&out));
        if let Err(e) = r {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        return Ok(tmp);
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "keine freie Nebendatei"))
}

/// Like [`side_copy`], but reads the source only once and computes its SHA-256 (hex) along the way. `bytes` receives
/// the amount copied so far, continuously.
pub fn side_copy_with_sum(source: &Path, target: &Path, bytes: &mut dyn FnMut(u64)) -> std::io::Result<(std::path::PathBuf, String)> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    for _ in 0..8 {
        let tmp = side_name(target, PARTIAL_COPY)?;
        let mut out = match create_copy_file(&tmp) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let mut h = Sha256::new();
        let r = (|| {
            let mut entry = std::fs::File::open(source)?;
            let mut buf = vec![0u8; 1 << 20];
            let mut n = 0u64;
            loop {
                let k = entry.read(&mut buf)?;
                if k == 0 {
                    break;
                }
                h.update(&buf[..k]);
                out.write_all(&buf[..k])?;
                n += k as u64;
                bytes(n);
            }
            finish_copy_file(&out)
        })();
        if let Err(e) = r {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        return Ok((tmp, h.finalize().iter().map(|b| format!("{b:02x}")).collect()));
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "keine freie Nebendatei"))
}

/// Give the copy `to` the modification time of its source `from` (best effort): a copy keeps the time its original
/// has, as the Finder and Lightroom do. Reading the metadata of a photo and its sidecar ("the newer one", see
/// [`crate::meta_source`]) compares these times, and the copy order of an import must not decide that. `to` is opened
/// for writing (Windows needs write access to set the time).
pub(crate) fn keep_modified(from: &Path, to: &Path) {
    if let Ok(t) = std::fs::metadata(from).and_then(|m| m.modified()) {
        let _ = std::fs::File::options().write(true).open(to).and_then(|f| f.set_modified(t));
    }
}

/// Renames `from` to `by_key` without ever replacing anything existing (no link, no empty folder either).
/// If `by_key` already exists – or appears at the same moment – `AlreadyExists` is returned and nothing changes.
/// macOS: `renamex_np` with `RENAME_EXCL` (atomic). File systems without this support (e.g. some network drives):
/// files via a hard link, else check and rename. A file another program holds open is retried ([`retry_while_busy`]).
pub fn rename_no_replace(from: &Path, by_key: &Path) -> std::io::Result<()> {
    retry_while_busy(from, || rename_no_replace_once(from, by_key))
}

fn rename_no_replace_once(from: &Path, by_key: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let a = std::ffi::CString::new(from.as_os_str().as_bytes()).map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "Pfad mit NUL"))?;
        let b = std::ffi::CString::new(by_key.as_os_str().as_bytes()).map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "Pfad mit NUL"))?;
        // SAFETY: both pointers point to valid NUL-terminated strings that live until the call returns.
        let r = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) };
        if r == 0 {
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::ENOTSUP) | Some(libc::EINVAL) => {} // the file system cannot do it: fallback below
            _ => return Err(e),
        }
    }
    #[cfg(windows)]
    {
        // `MoveFileExW` without `MOVEFILE_REPLACE_EXISTING` fails with ERROR_ALREADY_EXISTS / ERROR_FILE_EXISTS
        // instead of replacing (`std::fs::rename` would replace). Without `MOVEFILE_COPY_ALLOWED` it only renames on
        // the same volume, like `rename`. Atomic: the check and the move are one call.
        use std::os::windows::ffi::OsStrExt;
        let wide = |p: &Path| p.as_os_str().encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (a, b) = (wide(from), wide(by_key));
        // SAFETY: both buffers are NUL-terminated UTF-16 strings that live until the call returns.
        let ok = unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileExW(a.as_ptr(), b.as_ptr(), 0) };
        if ok != 0 {
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        return match e.raw_os_error() {
            Some(80) | Some(183) => Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists)), // ERROR_FILE_EXISTS, ERROR_ALREADY_EXISTS
            _ => Err(e),
        };
    }
    #[allow(unreachable_code)]
    if std::fs::symlink_metadata(from).is_ok_and(|m| m.is_file()) {
        match std::fs::hard_link(from, by_key) {
            Ok(()) => return remove_file(from),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(e),
            Err(_) => {}
        }
    }
    if std::fs::symlink_metadata(by_key).is_ok() {
        return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists));
    }
    std::fs::rename(from, by_key)
}

/// Installs a finished side file `tmp` under the name `target`: without overwriting; on errors `tmp` is removed.
pub fn place_sibling_file(tmp: &Path, target: &Path) -> std::io::Result<()> {
    let r = rename_no_replace(tmp, target);
    if r.is_err() {
        let _ = remove_file(tmp);
    }
    r
}

/// Flush a folder's entries to disk, so names just given to files there survive a power cut. Best effort: some file
/// systems (SMB shares) refuse it, and Windows cannot open a folder as a file; there it does nothing.
pub fn sync_dir_best_effort(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    fn tmp() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("graineo-atomar-{}-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(), TEST_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// I8 (review 1.9.0): a photo with a long name (244 bytes, also with multi-byte characters) is copied; the side
    /// file of the copy does not fail for its own longer name, and is still recognised as a partial copy.
    #[test]
    fn long_names_get_side_files_that_fit() {
        let d = tmp();
        for name in ["a".repeat(240) + ".JPG", "ä".repeat(120) + ".JPG"] {
            assert!(name.len() >= 244);
            let src = d.join(&name);
            std::fs::write(&src, b"Inhalt").unwrap();
            let target = d.join("ziel").join(&name);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            let (part, _) = side_copy_with_sum(&src, &target, &mut |_| {}).unwrap();
            let part_name = part.file_name().unwrap().to_string_lossy().into_owned();
            assert!(part_name.len() <= NAME_MAX && partial_copy_stem(&part_name).is_some(), "{part_name}");
            rename_no_replace(&part, &target).unwrap();
            assert_eq!(std::fs::read(&target).unwrap(), b"Inhalt");
            write_atomic(&target.with_extension("xmp"), b"x").unwrap();
            let p = side_path(&target).unwrap();
            assert!(p.file_name().unwrap().len() <= NAME_MAX && p.extension().unwrap() == "JPG");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn gone_only_with_reachable_folder() {
        let d = tmp();
        let f = d.join("A.JPG");
        std::fs::write(&f, b"x").unwrap();
        assert!(!is_gone(&f));
        std::fs::remove_file(&f).unwrap();
        assert!(is_gone(&f));
        assert!(!is_gone(&d.join("weg/A.JPG")), "folder not reachable: not gone");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn broken_file_is_set_aside_not_replaced() {
        let d = tmp();
        let p = d.join("presets.json");
        std::fs::write(&p, b"{kaputt").unwrap();
        let a = set_aside_broken(&p).unwrap();
        assert!(!p.exists() && a.file_name().unwrap().to_string_lossy().starts_with("presets.json.broken-"));
        std::fs::write(&p, b"{kaputt2").unwrap();
        let b = set_aside_broken(&p).unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read(&a).unwrap(), b"{kaputt");
        assert_eq!(std::fs::read(&b).unwrap(), b"{kaputt2");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn replaces_atomically_and_leaves_nothing() {
        let d = tmp();
        let z = d.join("a.json");
        write_atomic(&z, b"eins").unwrap();
        write_atomic(&z, b"zwei").unwrap();
        assert_eq!(std::fs::read(&z).unwrap(), b"zwei");
        let rest: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(rest, ["a.json"], "no side files left");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn does_not_write_through_a_planted_link() {
        let d = tmp();
        let foreign = d.join("fremd.txt");
        std::fs::write(&foreign, b"fremd").unwrap();
        let z = d.join("a.json");
        // the former, predictable side file name points to a foreign file
        std::os::unix::fs::symlink(&foreign, d.join(".a.json.tmp")).unwrap();
        write_atomic(&z, b"neu").unwrap();
        assert_eq!(std::fs::read(&foreign).unwrap(), b"fremd");
        assert_eq!(std::fs::read(&z).unwrap(), b"neu");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn missing_folder_is_an_error_without_trace() {
        let d = tmp();
        assert!(write_atomic(&d.join("nicht/da/a.json"), b"x").is_err());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn rename_never_replaces_anything() {
        let d = tmp();
        let (a, b) = (d.join("a.txt"), d.join("b.txt"));
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        let e = rename_no_replace(&a, &b).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!((std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap()), (b"a".to_vec(), b"b".to_vec()));
        // a broken link at the target also counts as taken
        let l = d.join("l.txt");
        std::os::unix::fs::symlink(d.join("gibt-es-nicht"), &l).unwrap();
        assert_eq!(rename_no_replace(&a, &l).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        // free target: the file moves
        let c = d.join("c.txt");
        rename_no_replace(&a, &c).unwrap();
        assert!(!a.exists() && c.exists());
        // folders: not onto an existing (even empty) folder
        let (o1, o2) = (d.join("o1"), d.join("o2"));
        std::fs::create_dir(&o1).unwrap();
        std::fs::create_dir(&o2).unwrap();
        assert_eq!(rename_no_replace(&o1, &o2).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn side_copy_follows_no_planted_link() {
        let d = tmp();
        let q = d.join("q.bin");
        std::fs::write(&q, b"inhalt").unwrap();
        let foreign = d.join("fremd.txt");
        std::fs::write(&foreign, b"fremd").unwrap();
        let target = d.join("z.bin");
        std::os::unix::fs::symlink(&foreign, d.join(".z.bin.teil")).unwrap();
        std::os::unix::fs::symlink(&foreign, d.join(".z.bin.copying")).unwrap();
        let t = side_copy(&q, &target).unwrap();
        assert_eq!(std::fs::read(&t).unwrap(), b"inhalt");
        place_sibling_file(&t, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"inhalt");
        assert_eq!(std::fs::read(&foreign).unwrap(), b"fremd");
        // second install fails and cleans up the side file
        let t2 = side_copy(&q, &target).unwrap();
        assert!(place_sibling_file(&t2, &target).is_err());
        assert!(!t2.exists());
        std::fs::remove_dir_all(d).unwrap();
    }
}
