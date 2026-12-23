//! Replaces a file of the person with new content so that at every moment there is either the whole old or the whole
//! new file, with the rights, owner, extended attributes (Finder tags!), ACL and creation date of the old one, and
//! only if nobody else has touched it since it was read. The only way graineo changes a photo
//! ([`crate::embed_writer`]); everything that could go wrong ends in a [`Fail`] and the original stays as it is.
//!
//! Sequence: look at the file ([`Stamp`]) → new file next to it (own name pattern, `create_new`) → take over the old
//! file's attributes → write → flush to the drive → read it back from the drive, streaming, and compare → look at the
//! old file again (changed by someone else: give up) → replace atomically (`rename`; Windows `ReplaceFileW`) → flush the
//! folder. Every failure after the new file exists removes it again. A crash leaves at most a file of the own name
//! pattern, which [`sweep_orphans`] removes later (only those, only when old). What differs per system is in
//! [`crate::safe_replace_sys`].

use crate::safe_replace_sys as sys;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use sysdirs::clock::Instant;

/// What was seen of a file: another program writing to it changes at least one of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub len: u64,
    pub mtime_ns: i128,
    pub ino: u64,
    pub dev: u64,
    /// the time of the last change of the file's state (Unix: ctime, Windows: ChangeTime; a program that sets the modification
    /// time back cannot reset either)
    pub ctime_ns: i128,
    /// Windows only (0 elsewhere): a hash of the content. NTFS may not move the change time of a write whose modification
    /// time is then set explicitly, so a program that writes the same number of bytes and sets the time back would go
    /// unseen by the other fields.
    pub content: u64,
}

impl Stamp {
    pub fn of(p: &Path) -> std::io::Result<Stamp> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // read-only, never in the way of others (FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            let f = std::fs::OpenOptions::new().read(true).share_mode(7).open(p)?;
            Self::of_file(&f)
        }
        #[cfg(not(windows))]
        {
            Ok(Self::from_meta(&std::fs::metadata(p)?))
        }
    }

    /// The stamp of the file this handle refers to (the same file the handle was opened on, whatever happens to its path).
    pub fn of_file(f: &std::fs::File) -> std::io::Result<Stamp> {
        #[cfg(windows)]
        {
            let m = f.metadata()?;
            let (ino, dev, ctime_ns) = windows_identity(f)?;
            let mut st = Self::build(&m, ino, dev, ctime_ns);
            st.content = windows_content_hash(f)?;
            Ok(st)
        }
        #[cfg(not(windows))]
        {
            Ok(Self::from_meta(&f.metadata()?))
        }
    }

    #[cfg(not(windows))]
    pub fn from_meta(m: &std::fs::Metadata) -> Stamp {
        #[cfg(unix)]
        let (ino, dev, ctime_ns) = {
            use std::os::unix::fs::MetadataExt;
            (m.ino(), m.dev(), m.ctime() as i128 * 1_000_000_000 + m.ctime_nsec() as i128)
        };
        #[cfg(not(unix))]
        let (ino, dev, ctime_ns) = (0, 0, 0);
        Self::build(m, ino, dev, ctime_ns)
    }

    fn build(m: &std::fs::Metadata, ino: u64, dev: u64, ctime_ns: i128) -> Stamp {
        let mtime_ns = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i128);
        Stamp { len: m.len(), mtime_ns, ino, dev, ctime_ns, content: 0 }
    }
}

/// Windows: hash of the whole content, read from the start without moving the position of the handle for the caller.
#[cfg(windows)]
fn windows_content_hash(f: &std::fs::File) -> std::io::Result<u64> {
    use std::hash::Hasher;
    use std::io::Seek;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut r = f;
    let pos = r.stream_position()?;
    r.rewind()?;
    let mut buf = vec![0u8; 1 << 20];
    let res = (|| -> std::io::Result<()> {
        loop {
            let n = std::io::Read::read(&mut r, &mut buf)?;
            if n == 0 {
                return Ok(());
            }
            h.write(&buf[..n]);
        }
    })();
    r.seek(std::io::SeekFrom::Start(pos))?;
    res?;
    Ok(h.finish())
}

/// Windows: (file index, volume serial number, change time) of an open file. The change time (NTFS ChangeTime) moves with
/// every change of content or attributes, also when a program sets the modification time back; the file index and volume
/// serial number identify the file (a replacement by another file changes them). Errors are passed on, never zeros.
#[cfg(windows)]
fn windows_identity(f: &std::fs::File) -> std::io::Result<(u64, u64, i128)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{FileBasicInfo, GetFileInformationByHandle, GetFileInformationByHandleEx, BY_HANDLE_FILE_INFORMATION, FILE_BASIC_INFO};
    let h = f.as_raw_handle();
    // SAFETY: plain structs filled by the system for a handle that stays open during the calls
    unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if GetFileInformationByHandle(h as _, &mut info) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut basic: FILE_BASIC_INFO = std::mem::zeroed();
        if GetFileInformationByHandleEx(h as _, FileBasicInfo, (&mut basic as *mut FILE_BASIC_INFO).cast(), std::mem::size_of::<FILE_BASIC_INFO>() as u32) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        // file systems without a change time report 0: then the last write time is the best there is
        let change = if basic.ChangeTime != 0 { basic.ChangeTime } else { basic.LastWriteTime };
        let ino = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        Ok((ino, u64::from(info.dwVolumeSerialNumber), change as i128))
    }
}

/// Why the file was not replaced (it is as it was). The word is the reason shown per file.
#[derive(Debug)]
pub enum Fail {
    /// somebody else changed the file since it was read
    Changed,
    /// the file is no longer at its path (moved or deleted meanwhile): nothing is written, the caller looks again
    Gone,
    /// read-only, locked, other owner, a link, or a folder one cannot write to
    ReadOnly,
    /// not enough room on the drive
    Full,
    /// inside an Apple Photos library
    Apple,
    /// took longer than allowed (a network drive)
    TooSlow,
    /// another program has the file open in a way that does not allow replacing it (Windows: sharing violation);
    /// tried again later
    Busy,
    /// the replacement is not proven on this system (see [`supported`])
    Unsupported,
    /// the exchange stopped in the middle and could not be taken back (Windows): the original lies beside its place under
    /// the backup name, the new file under its temporary name; [`sweep_orphans`] gives the original back
    Stranded,
    Io(String),
}

impl Fail {
    pub fn word(&self) -> &'static str {
        match self {
            Fail::Changed => "geändert",
            Fail::Gone => "verschoben",
            Fail::ReadOnly => "schreibgeschützt",
            Fail::Full => "Laufwerk voll",
            Fail::Apple => "Apple Fotos",
            Fail::TooSlow => "zu langsam",
            Fail::Busy => "in Gebrauch",
            Fail::Unsupported => "nicht unterstützt",
            Fail::Stranded => "Ersetzen unterbrochen",
            Fail::Io(_) => "Fehler",
        }
    }
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Fail {
        use std::io::ErrorKind::*;
        match e.kind() {
            NotFound => Fail::Gone,
            PermissionDenied | ReadOnlyFilesystem => Fail::ReadOnly,
            // Windows: sharing violation / lock violation (another program has the file open)
            _ if cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)) => Fail::Busy,
            StorageFull | QuotaExceeded => Fail::Full,
            _ => Fail::Io(e.to_string()),
        }
    }
}

/// How hard the new file is pushed to the drive before it replaces the old one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flush {
    /// `fsync`: the data are with the drive (its own cache may still hold them)
    Drive,
    /// macOS `F_FULLFSYNC`: the drive's cache is flushed too (slow: 5–50 ms per call on an SSD)
    Full,
}

/// Where the replacement has been run and checked: macOS, Linux (tests in a Linux container: crash after every phase,
/// rights and group, extended attributes, POSIX ACL, links, read-only, changed meanwhile, full drive, `fsync` of the file
/// and of the folder) and Windows (own path with `ReplaceFileW`; the same tests ran on Windows 11 with NTFS, the stamp
/// of a file carries change time, file index and a content hash there). Network drives, exFAT and ReFS are not tried
/// out. A system where it is not proven refuses every file with a reason
/// instead of half doing it ([`Fail::Unsupported`]); the interface shows the row locked there. One value per system.
pub const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "linux", windows));

/// [`SUPPORTED`], or a test run (own data folder) on a system where the replacement is being tried out: the variable
/// `GRAINEO_EMBED_ALLOW_UNPROVEN` switches it on for that run only (the test scripts for Windows set it).
/// `GRAINEO_EMBED_LOCKED=1` (also only in a test run) acts as a system without the proof: the interface shows the row locked.
pub fn supported() -> bool {
    let test_run = std::env::var_os("GRAINEO_DATA_DIR").is_some();
    if test_run && std::env::var_os("GRAINEO_EMBED_LOCKED").is_some() {
        return false;
    }
    SUPPORTED || (test_run && std::env::var_os("GRAINEO_EMBED_ALLOW_UNPROVEN").is_some())
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Marker in the name of the new file: `.NAME.graineo-<pid>-<n>.tmp`.
const MARK: &str = ".graineo-";
/// Marker in the name of the old file while it is exchanged (Windows `ReplaceFileW`): `.NAME.graineo-orig-<pid>-<n>.bak`.
/// Another pattern than the new file's on purpose: this one is a photo of the person, never swept away, only given back.
const BACKUP_MARK: &str = ".graineo-orig-";

fn tail_path(target: &Path, tail: String) -> PathBuf {
    let dir = target.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // names are limited to 255 bytes
    let room = 255usize.saturating_sub(1 + tail.len());
    let mut end = name.len().min(room);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    dir.join(format!(".{}{tail}", &name[..end]))
}

fn temp_path(target: &Path) -> PathBuf {
    tail_path(target, format!("{MARK}{}-{}.tmp", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)))
}

fn backup_path(target: &Path) -> PathBuf {
    tail_path(target, format!("{BACKUP_MARK}{}-{}.bak", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)))
}

/// Position of the marker and the process number of a name of the form `.NAME<mark><pid>-<n><ext>`.
fn pid_counter(name: &str, mark: &str, ext: &str) -> Option<(usize, String)> {
    if !(name.starts_with('.') && name.ends_with(ext)) {
        return None;
    }
    let i = name.rfind(mark)?;
    let rest = name.get(i + mark.len()..name.len() - ext.len())?;
    let mut parts = rest.split('-');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(a), Some(b), None) if !a.is_empty() && !b.is_empty() && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit()) => Some((i, a.to_string())),
        _ => None,
    }
}

/// Looks after what an interrupted replacement left in `dir` (a crash, a pulled network cable, a power cut). Only files
/// of the own name patterns are looked at, and only these things are done:
/// - an **old file kept aside** (`.NAME.graineo-orig-<pid>-<n>.bak`, Windows) of another process is looked at **first**:
///   - the replacement stopped between its two renames (the name is missing **and** the new file of the same name and
///     process still lies there, `.NAME.graineo-<pid>-<m>.tmp`): it is **given back** under its name, never deleted, it
///     may be the only copy of the photo;
///   - the replacement went through and only the removal of the old content failed (the name is there): the leftover is
///     the old version of a photo that now has its new one, and goes;
///   - the name is missing and no new file lies there (the person moved or deleted the photo after the replacement): the
///     old version must not come back as a ghost photo, and it is not ours to decide: it stays;
/// - a **new file** (`.NAME.graineo-<pid>-<n>.tmp`) of another process that is older than an hour **and looks like what we
///   write** (empty, or a JPEG) is removed (after the old files above were looked at: they use it as their mark).
///
/// Returns the number of files removed or restored.
pub fn sweep_orphans(dir: &Path) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    let me = std::process::id().to_string();
    let entries: Vec<_> = rd.flatten().collect();
    let mut n = 0;
    for e in &entries {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some((i, pid)) = pid_counter(&name, BACKUP_MARK, ".bak") else { continue };
        let original = &name[1..i];
        if pid == me || original.is_empty() {
            continue;
        }
        let target = dir.join(original);
        if std::fs::symlink_metadata(&target).is_ok() {
            // done, only the cleanup is missing
            if std::fs::remove_file(e.path()).is_ok() {
                n += 1;
            }
        } else {
            // stopped in the middle: the new file of the same replacement (same name, same process) is still there
            let prefix = format!(".{original}{MARK}{pid}-");
            let unfinished = entries.iter().any(|o| {
                let on = o.file_name().to_string_lossy().into_owned();
                on.starts_with(&prefix) && pid_counter(&on, MARK, ".tmp").is_some()
            });
            if unfinished && std::fs::rename(e.path(), &target).is_ok() {
                n += 1;
            }
        }
    }
    for e in &entries {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some((_, pid)) = pid_counter(&name, MARK, ".tmp") else { continue };
        if pid == me {
            continue;
        }
        let Some(m) = e.metadata().ok().filter(|m| m.is_file()) else { continue };
        let old = m.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d > Duration::from_secs(3600));
        // what we write is empty or starts like a JPEG; anything else with this name is not ours to remove
        let ours = m.len() == 0 || {
            use std::io::Read;
            let mut head = [0u8; 3];
            std::fs::File::open(e.path()).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head == [0xFF, 0xD8, 0xFF]
        };
        if old && ours && std::fs::remove_file(e.path()).is_ok() {
            n += 1;
        }
    }
    n
}

/// Test hooks: where a run stops (the process ends without cleaning up) and a change of the original right before the
/// check, see `GRAINEO_EMBED_TEST` in AGENTS.md.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hooks {
    /// `abort()` after this phase: `created`, `written`, `flushed`, `verified`, `replaced`
    pub crash_after: Option<&'static str>,
    /// touch the original (append nothing, set the modification time) between reading back and the last look
    pub touch_original: bool,
}

fn phase(h: &Hooks, name: &'static str) {
    if h.crash_after == Some(name) {
        std::process::abort();
    }
}

/// Timings of the steps of one replacement (for the measurement of the option).
#[derive(Clone, Copy, Debug, Default)]
pub struct Timing {
    /// read of the file, parsing, planning and building the new bytes, checks (the caller fills these)
    pub read: Duration,
    pub prepare: Duration,
    /// the library's bookkeeping after the replacement
    pub rest: Duration,
    /// of it: the library row before the replacement, the previews after it
    pub db: Duration,
    pub previews: Duration,
    pub write: Duration,
    pub flush: Duration,
    pub verify: Duration,
    pub rename: Duration,
}

/// Replaces `target` with `data`. `expect`: what the file looked like when the new content was made from it.
/// `limit`: the time all of it may take (checked between the steps). `announce` is called with the stamp the new file
/// has just before it replaces the old one (an error stops the replacement). Returns the stamp of the new file.
pub fn replace_preserving(target: &Path, data: &[u8], expect: &Stamp, limit: Duration, how: Flush, hooks: &Hooks, timing: &mut Timing, announce: &mut dyn FnMut(&Stamp) -> Result<(), String>) -> Result<Stamp, Fail> {
    if sysdirs::vfs::IN_MEMORY || !supported() {
        return Err(Fail::Unsupported);
    }
    if crate::apple_photos::in_photos_library(target) {
        return Err(Fail::Apple);
    }
    let started = Instant::now();
    let slow = |at: Instant| if at.duration_since(started) > limit { Err(Fail::TooSlow) } else { Ok(()) };
    let meta = sys::check_replaceable(target)?;
    if Stamp::of(target)? != *expect {
        return Err(Fail::Changed);
    }
    let dir = target.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    if sys::free_bytes(dir).is_some_and(|f| f < data.len() as u64 + (4 << 20)) {
        return Err(Fail::Full);
    }
    let tmp = temp_path(target);
    // the old file while it is exchanged (Windows)
    let backup = backup_path(target);
    let result = (|| -> Result<Stamp, Fail> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        sys::create_options(&mut opts);
        let mut f = opts.open(&tmp)?;
        phase(hooks, "created");
        sys::take_over_attributes(target, &f, &meta)?;
        let t = Instant::now();
        f.write_all(data)?;
        timing.write = t.elapsed();
        phase(hooks, "written");
        let t = Instant::now();
        sys::flush(&f, how)?;
        // what is read back next comes from the drive, not from the pages that were just written
        crate::files::drop_cached_pages(&f);
        timing.flush = t.elapsed();
        phase(hooks, "flushed");
        slow(Instant::now())?;
        let t = Instant::now();
        if std::fs::metadata(&tmp)?.len() != data.len() as u64 || !sys::drive_equals(&tmp, data)? {
            return Err(Fail::Io("Zurücklesen".into()));
        }
        timing.verify = t.elapsed();
        phase(hooks, "verified");
        if hooks.touch_original {
            let o = std::fs::OpenOptions::new().write(true).open(target)?;
            o.set_modified(sysdirs::clock::now() + Duration::from_secs(2))?;
        }
        // The caller notes what the file will be (its bookkeeping must not lag behind the replacement). That can wait for a
        // lock of the library for a long time, so it comes BEFORE the last look: between the last look and the rename lies
        // nothing that can wait. A crash after it leaves the row saying "new" over the old file: the sync reads the file
        // again (same values as the library, nothing is lost) and the queue entry, which is only deleted after a success,
        // writes it again.
        announce(&Stamp::of(&tmp)?).map_err(Fail::Io)?;
        drop(f);
        slow(Instant::now())?;
        // last look: nobody else wrote to, replaced or moved the original (size, modification time, change time, file
        // identity, and it is still there at its path)
        let now = Stamp::of(target).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { Fail::Gone } else { Fail::Changed })?;
        if now != *expect {
            return Err(Fail::Changed);
        }
        let t = Instant::now();
        sys::replace(&tmp, target, &backup)?;
        timing.rename = t.elapsed();
        phase(hooks, "replaced");
        sys::sync_dir(dir);
        Ok(Stamp::of(target)?)
    })();
    // The new file goes, unless the original lies under its backup name and not at its place (the exchange stopped in the
    // middle and the original could not be given its name back): then the new file is the mark by which the sweep knows the backup as the
    // original and gives it back.
    let stranded = std::fs::symlink_metadata(target).is_err() && std::fs::symlink_metadata(&backup).is_ok();
    if result.is_err() && !stranded {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
#[path = "safe_replace_tests.rs"]
mod tests;
