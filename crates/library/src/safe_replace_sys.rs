//! The parts of [`crate::safe_replace`] that differ per system: what is refused beforehand, free room, taking over the
//! attributes of the old file, flushing, reading back from the drive, and the replacement itself.
//!
//! - macOS: `fcopyfile` (mode, ACL, extended attributes), creation date by `fsetattrlist`, `F_FULLFSYNC`, `rename`.
//! - Linux: mode, group, extended attributes (`user.*`, POSIX ACLs live in `system.posix_acl_*`), `fsync` of file and
//!   folder, `rename`. The creation date (`statx` birth time) cannot be set by any call and is not kept.
//! - Windows: `ReplaceFileW` takes attributes, ACL, alternate data streams and the creation date of the old file; a
//!   backup name is always given, so that a failed replacement never leaves the folder without the original.

use std::path::Path;
use crate::safe_replace::{Fail, Flush};

/// Folder syncs done (tests look at it).
#[cfg(test)]
pub(crate) static DIR_SYNCS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// What cannot be kept by a replacement is refused: links, other owners, locks, files that are not really there.
pub(crate) fn check_replaceable(target: &Path) -> Result<std::fs::Metadata, Fail> {
    let link = std::fs::symlink_metadata(target)?;
    if link.file_type().is_symlink() || !link.is_file() {
        return Err(Fail::ReadOnly);
    }
    let m = std::fs::metadata(target)?;
    if m.permissions().readonly() {
        return Err(Fail::ReadOnly);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        // user/system immutable ("locked" in the Finder)
        if m.st_flags() & (libc::UF_IMMUTABLE | libc::SF_IMMUTABLE) != 0 {
            return Err(Fail::ReadOnly);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // another owner would change hands with the new file
        if m.uid() != unsafe { libc::geteuid() } {
            return Err(Fail::ReadOnly);
        }
        // hard links: the other names would keep the old content
        if m.nlink() > 1 {
            return Err(Fail::ReadOnly);
        }
    }
    #[cfg(target_os = "linux")]
    {
        // append-only / immutable (`chattr +a`, `+i`)
        use std::os::fd::AsRawFd;
        let f = std::fs::File::open(target)?;
        let mut flags: libc::c_long = 0;
        // SAFETY: FS_IOC_GETFLAGS writes one `long`
        if unsafe { libc::ioctl(f.as_raw_fd(), libc::FS_IOC_GETFLAGS as _, &mut flags) } == 0 && flags & (0x0000_0010 | 0x0000_0020) != 0 {
            return Err(Fail::ReadOnly);
        }
    }
    #[cfg(windows)]
    win::check(target)?;
    Ok(m)
}

/// Free room in the folder, where it can be told.
pub(crate) fn free_bytes(dir: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: c is a valid C string, s a valid out parameter
        (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| s.f_bavail as u64 * s.f_frsize as u64)
    }
    #[cfg(windows)]
    {
        win::free_bytes(dir)
    }
    // Other targets (the browser build): not known
    #[cfg(not(any(unix, windows)))]
    {
        let _ = dir;
        None
    }
}

/// The new file is created by this: hidden on Windows (a stray one does not show up in Explorer).
pub(crate) fn create_options(o: &mut std::fs::OpenOptions) {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.attributes(windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN);
    }
    let _ = o;
}

/// Takes over the attributes of the old file to the (empty) new one.
pub(crate) fn take_over_attributes(old: &Path, new_file: &std::fs::File, meta: &std::fs::Metadata) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        let src = std::fs::File::open(old)?;
        // SAFETY: two open descriptors; no state object
        let r = unsafe { libc::fcopyfile(src.as_raw_fd(), new_file.as_raw_fd(), std::ptr::null_mut(), libc::COPYFILE_SECURITY | libc::COPYFILE_XATTR) };
        if r != 0 {
            let e = std::io::Error::last_os_error();
            // A file system that cannot hold ACLs or extended attributes (SMB shares of other servers, FAT/exFAT) has none to
            // keep: then the mode is all there is, and it must be the old one. Anything else is an error.
            if !attr_unsupported(e.raw_os_error()) {
                return Err(e);
            }
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            new_file.set_permissions(std::fs::Permissions::from_mode(meta.mode() & 0o7777))?;
            if new_file.metadata()?.mode() & 0o777 != meta.mode() & 0o777 {
                return Err(e);
            }
        }
        // the creation date (a new file has today's)
        if let Ok(created) = meta.created() {
            if let Ok(d) = created.duration_since(std::time::UNIX_EPOCH) {
                let mut al: libc::attrlist = unsafe { std::mem::zeroed() };
                al.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
                al.commonattr = libc::ATTR_CMN_CRTIME;
                let mut ts = libc::timespec { tv_sec: d.as_secs() as libc::time_t, tv_nsec: d.subsec_nanos() as _ };
                // SAFETY: attribute list and one timespec buffer as the call wants them
                let r = unsafe { libc::fsetattrlist(new_file.as_raw_fd(), &mut al as *mut _ as *mut _, &mut ts as *mut _ as *mut _, std::mem::size_of::<libc::timespec>(), 0) };
                if r != 0 {
                    let e = std::io::Error::last_os_error();
                    // a file system without a settable creation date (network drives, FAT/exFAT): it is not kept there
                    // (the file shows the day of the replacement); content, mode and name are right
                    if !attr_unsupported(e.raw_os_error()) {
                        return Err(e);
                    }
                }
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let mode = meta.mode() & 0o7777;
        new_file.set_permissions(std::fs::Permissions::from_mode(mode))?;
        // the group of the old file (a new file gets the group of the process or of the folder); refused if it cannot be
        // given (the person is not a member of it)
        if new_file.metadata()?.gid() != meta.gid() {
            // SAFETY: plain call on an open descriptor
            if unsafe { libc::fchown(new_file.as_raw_fd(), u32::MAX, meta.gid()) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        copy_xattrs_linux(old, new_file)?;
        // an ACL carries its own mask over the group bits: the mode must be what the old file had
        let got = new_file.metadata()?;
        if got.mode() & 0o7777 != mode || got.gid() != meta.gid() {
            return Err(std::io::Error::other("mode or group not taken over"));
        }
    }
    #[cfg(windows)]
    {
        // `ReplaceFileW` takes ACL, alternate data streams, creation date, short name and encryption from the old file itself
        // but not the plain attributes (hidden, system, archive): they are set here, so that the new file, which was created
        // hidden, does not hide the photo
        let _ = old;
        win::set_attributes(new_file, meta)?;
    }
    Ok(())
}

/// Is this the answer of a file system that cannot take the attribute (as opposed to a real error)?
#[cfg(unix)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn attr_unsupported(errno: Option<i32>) -> bool {
    matches!(errno, Some(e) if e == libc::ENOTSUP || e == libc::EINVAL || e == libc::ENOTTY || e == libc::ENODEV || e == libc::ENOSYS)
}

/// Extended attributes of `old` (user attributes, POSIX ACLs in `system.posix_acl_*`, capabilities) to the new file.
/// The SELinux label is not copied: the new file is labelled by the policy of its folder. Anything else that cannot be
/// copied is an error: the file is not replaced.
#[cfg(all(unix, not(target_os = "macos")))]
fn copy_xattrs_linux(old: &Path, new_file: &std::fs::File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let src = std::fs::File::open(old)?;
    let (sfd, dfd) = (src.as_raw_fd(), new_file.as_raw_fd());
    // SAFETY: sizes are asked first, buffers are as large as told
    unsafe {
        let n = libc::flistxattr(sfd, std::ptr::null_mut(), 0);
        if n < 0 {
            let e = std::io::Error::last_os_error();
            // a file system without extended attributes has none to keep
            return if e.raw_os_error() == Some(libc::ENOTSUP) { Ok(()) } else { Err(e) };
        }
        if n == 0 {
            return Ok(());
        }
        let mut names = vec![0u8; n as usize];
        let n = libc::flistxattr(sfd, names.as_mut_ptr() as *mut _, names.len());
        if n < 0 {
            return Err(std::io::Error::last_os_error());
        }
        for name in names[..n as usize].split(|b| *b == 0).filter(|s| !s.is_empty()) {
            if name == b"security.selinux" {
                continue;
            }
            let cn = std::ffi::CString::new(name).map_err(|_| std::io::ErrorKind::InvalidInput)?;
            let len = libc::fgetxattr(sfd, cn.as_ptr(), std::ptr::null_mut(), 0);
            if len < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut v = vec![0u8; len as usize];
            if libc::fgetxattr(sfd, cn.as_ptr(), v.as_mut_ptr() as *mut _, v.len()) < 0 || libc::fsetxattr(dfd, cn.as_ptr(), v.as_ptr() as *const _, v.len(), 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

/// Is this the answer of a file system that has no full flush (as opposed to a real write error)?
#[cfg(unix)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn full_flush_unsupported(errno: Option<i32>) -> bool {
    matches!(errno, Some(e) if e == libc::ENOTSUP || e == libc::EINVAL || e == libc::ENOTTY || e == libc::ENODEV)
}

/// Pushes the new file to the drive (Windows: `FlushFileBuffers`, Linux: `fsync`).
pub(crate) fn flush(f: &std::fs::File, how: Flush) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        return match how {
            // SAFETY: plain calls on an open descriptor
            Flush::Drive => (unsafe { libc::fsync(f.as_raw_fd()) } == 0).then_some(()).ok_or_else(std::io::Error::last_os_error),
            Flush::Full => {
                if unsafe { libc::fcntl(f.as_raw_fd(), libc::F_FULLFSYNC) } != -1 {
                    return Ok(());
                }
                // network drives (SMB, NFS, AFP), some exFAT/FAT drivers do not know the full flush: the drive's own cache cannot
                // be reached there anyway, `fsync` is all there is (SQLite does the same)
                let e = std::io::Error::last_os_error();
                if full_flush_unsupported(e.raw_os_error()) {
                    return (unsafe { libc::fsync(f.as_raw_fd()) } == 0).then_some(()).ok_or_else(std::io::Error::last_os_error);
                }
                Err(e)
            }
        };
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = how;
        f.sync_all()
    }
}

/// Does the file hold exactly `data`, read as the drive has it (not from the cache that just wrote it), streaming in
/// 1 MiB pieces that are compared with the memory they came from?
/// - macOS: `F_NOCACHE`; Linux: the pages were dropped by the caller, and are dropped again here;
/// - Windows: `FILE_FLAG_NO_BUFFERING` with a sector-aligned buffer.
pub(crate) fn drive_equals(p: &Path, data: &[u8]) -> std::io::Result<bool> {
    #[cfg(windows)]
    {
        return win::drive_equals(p, data);
    }
    #[cfg(not(windows))]
    {
        use std::io::Read;
        let mut f = std::fs::File::open(p)?;
        #[cfg(target_os = "macos")]
        {
            use std::os::fd::AsRawFd;
            // SAFETY: plain fcntl; reads bypass the file cache
            unsafe { libc::fcntl(f.as_raw_fd(), libc::F_NOCACHE, 1) };
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            // SAFETY: plain call; a hint only
            unsafe { libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
        }
        let mut buf = vec![0u8; 1 << 20];
        let mut at = 0;
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                return Ok(at == data.len());
            }
            if data.get(at..at + n) != Some(&buf[..n]) {
                return Ok(false);
            }
            at += n;
        }
    }
}

/// The folder entry of the replacement is on the drive too (Unix: `fsync` of the folder; NTFS keeps its metadata in a
/// journal; `ReplaceFileW` does not support write-through, so the folder is flushed through its handle).
pub(crate) fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
        #[cfg(test)]
        DIR_SYNCS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(windows)]
    win::sync_dir(dir);
    let _ = dir;
}

/// The replacement. `backup`: a name in the same folder for the old file while it is exchanged (Windows only).
pub(crate) fn replace(tmp: &Path, target: &Path, backup: &Path) -> Result<(), Fail> {
    #[cfg(not(windows))]
    {
        let _ = backup;
        Ok(std::fs::rename(tmp, target)?)
    }
    #[cfg(windows)]
    {
        win::replace(tmp, target, backup)
    }
}

#[cfg(windows)]
pub(crate) mod win {
    use super::Fail;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Storage::FileSystem::*;

    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_UNABLE_TO_REMOVE_REPLACED: i32 = 1175;
    const ERROR_UNABLE_TO_MOVE_REPLACEMENT: i32 = 1176;
    const ERROR_UNABLE_TO_MOVE_REPLACEMENT_2: i32 = 1177;

    /// Long paths: beyond 259 characters the Win32 calls need the `\\?\` form (the standard library does it for its own
    /// calls, `ReplaceFileW` is called directly here).
    pub(crate) fn verbatim(p: &Path) -> PathBuf {
        let s = p.as_os_str().to_string_lossy().replace('/', r"\");
        if s.starts_with(r"\\?\") || s.len() < 240 || !p.is_absolute() {
            return p.to_path_buf();
        }
        if let Some(rest) = s.strip_prefix(r"\\") {
            PathBuf::from(format!(r"\\?\UNC\{rest}"))
        } else {
            PathBuf::from(format!(r"\\?\{s}"))
        }
    }

    fn wide(p: &Path) -> Vec<u16> {
        verbatim(p).as_os_str().encode_wide().chain(std::iter::once(0)).collect()
    }

    /// Reparse points (symbolic links, junctions, cloud placeholders), more than one name for the file, a file that is
    /// not on the drive (cloud), encrypted files: all refused.
    pub(crate) fn check(target: &Path) -> Result<(), Fail> {
        use std::os::windows::fs::OpenOptionsExt;
        let f = std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(target)?;
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: an open handle and a valid out parameter
        if unsafe { GetFileInformationByHandle(f.as_raw_handle() as _, &mut info) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let refused = FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_ENCRYPTED;
        if info.dwFileAttributes & refused != 0 || info.nNumberOfLinks > 1 {
            return Err(Fail::ReadOnly);
        }
        Ok(())
    }

    pub(crate) fn free_bytes(dir: &Path) -> Option<u64> {
        let d = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        let w = wide(&d);
        let mut free: u64 = 0;
        // SAFETY: a NUL-terminated path and one valid out parameter (the other two may be null)
        (unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) } != 0).then_some(free)
    }

    /// Read back with `FILE_FLAG_NO_BUFFERING`: the cache is bypassed; buffer and read size are multiples of 4096.
    pub(crate) fn drive_equals(p: &Path, data: &[u8]) -> std::io::Result<bool> {
        use std::io::Read;
        use std::os::windows::fs::OpenOptionsExt;
        const PIECE: usize = 1 << 20;
        let mut f = std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_NO_BUFFERING).open(p)?;
        // an aligned window inside a larger allocation
        let mut raw = vec![0u8; PIECE + 4096];
        let off = raw.as_ptr().align_offset(4096);
        let buf = &mut raw[off..off + PIECE];
        let mut at = 0;
        loop {
            let n = f.read(buf)?;
            if n == 0 {
                return Ok(at == data.len());
            }
            if data.get(at..at + n) != Some(&buf[..n]) {
                return Ok(false);
            }
            at += n;
        }
    }

    /// The plain attributes of the old file (hidden, system, archive; not read-only: such a file is refused) on the new one.
    pub(crate) fn set_attributes(new_file: &std::fs::File, old: &std::fs::Metadata) -> std::io::Result<()> {
        use std::os::windows::fs::MetadataExt;
        let keep = old.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM | FILE_ATTRIBUTE_ARCHIVE);
        let info = FILE_BASIC_INFO { CreationTime: 0, LastAccessTime: 0, LastWriteTime: 0, ChangeTime: 0, FileAttributes: if keep == 0 { FILE_ATTRIBUTE_NORMAL } else { keep } };
        // SAFETY: an open handle and a valid FILE_BASIC_INFO (times of 0 leave the times as they are)
        let ok = unsafe { SetFileInformationByHandle(new_file.as_raw_handle() as _, FileBasicInfo, &info as *const _ as *const _, std::mem::size_of::<FILE_BASIC_INFO>() as u32) };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    /// `FlushFileBuffers` on the folder: the entry of the replacement is on the drive (best effort, errors are ignored).
    pub(crate) fn sync_dir(dir: &Path) {
        use std::os::windows::fs::OpenOptionsExt;
        if let Ok(d) = std::fs::OpenOptions::new().write(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(dir) {
            let _ = d.sync_all();
        }
    }

    /// `REPLACEFILE_WRITE_THROUGH` is documented as "not supported": no flag is passed. What the documentation says of the
    /// failures (with a backup name given): 1175 and 1176 and any other error: both files keep their names; 1177: the new
    /// file keeps its name, the old one is under the backup name (given back here).
    pub(crate) fn replace(tmp: &Path, target: &Path, backup: &Path) -> Result<(), Fail> {
        let (t, n, b) = (wide(target), wide(tmp), wide(backup));
        // No flag that ignores merge errors: if the attributes, ACL or streams of the old file cannot be taken over, the
        // call fails and the old file stays. With a backup name, no failure can leave the folder without the original.
        // SAFETY: three valid NUL-terminated paths; no reserved arguments
        let ok = unsafe { ReplaceFileW(t.as_ptr(), n.as_ptr(), b.as_ptr(), 0, std::ptr::null(), std::ptr::null()) };
        if ok != 0 {
            // the old content goes (a failure, e.g. a virus scanner, leaves it kept aside; the sweep removes it later because
            // the name is taken, and gives it back only when the replacement stopped in the middle: name missing AND the new
            // file still there)
            let _ = std::fs::remove_file(backup);
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        // the original must be back under its name (1177: it was moved aside and the replacement could not take its place)
        if !target.exists() && backup.exists() {
            // whoever held the name (a virus scanner, an indexer) lets go in a moment
            if crate::files::retry_while_busy(target, || std::fs::rename(backup, target)).is_err() {
                // the original lies under its backup name and the new file under its own: both stay (the caller must not
                // remove the new file: the sweep gives the original back only while the pair is there)
                return Err(Fail::Stranded);
            }
        }
        match e.raw_os_error() {
            // another program has the file open in a way that does not allow replacing it
            Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION | ERROR_UNABLE_TO_REMOVE_REPLACED | ERROR_ACCESS_DENIED) => Err(Fail::Busy),
            Some(ERROR_UNABLE_TO_MOVE_REPLACEMENT | ERROR_UNABLE_TO_MOVE_REPLACEMENT_2) => Err(Fail::Io(format!("ReplaceFile {}", e.raw_os_error().unwrap_or(0)))),
            _ => Err(e.into()),
        }
    }
}
