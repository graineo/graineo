//! Differences between macOS (Unix) and Windows in one place: free space, local drive,
//! same volume, local time, links.

use std::path::Path;

pub mod awake;
pub mod explorer_menu;
pub mod info;
pub mod volume;

pub use awake::KeepAwake;

/// Free space (bytes available to the user) on the volume of the existing path `p`.
#[cfg(unix)]
pub fn free_bytes(p: &Path) -> Option<u64> {
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).ok()?;
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: valid, null-terminated path and sufficiently large buffer
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    Some(s.f_bavail as u64 * s.f_bsize as u64)
}

/// Browser (WebAssembly): the storage quota is not a volume; unknown.
#[cfg(target_family = "wasm")]
pub fn free_bytes(_p: &Path) -> Option<u64> {
    None
}

#[cfg(windows)]
pub fn free_bytes(p: &Path) -> Option<u64> {
    let w = wide(p);
    let mut free: u64 = 0;
    // SAFETY: null-terminated UTF-16 path, output into a valid variable
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(w.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

/// Size of the volume (bytes) of the existing path `p`.
#[cfg(unix)]
pub fn total_bytes(p: &Path) -> Option<u64> {
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).ok()?;
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: valid, null-terminated path and sufficiently large buffer
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    Some(s.f_blocks as u64 * s.f_bsize as u64)
}

/// Browser (WebAssembly): no volume; unknown.
#[cfg(target_family = "wasm")]
pub fn total_bytes(_p: &Path) -> Option<u64> {
    None
}

#[cfg(windows)]
pub fn total_bytes(p: &Path) -> Option<u64> {
    let w = wide(p);
    let mut total: u64 = 0;
    // SAFETY: null-terminated UTF-16 path, output into a valid variable
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(w.as_ptr(), std::ptr::null_mut(), &mut total, std::ptr::null_mut()) };
    (ok != 0).then_some(total)
}

/// Is the path on a local drive (not on the network)?
#[cfg(target_os = "macos")]
pub fn local(p: &Path) -> bool {
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()) else { return false };
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: as above
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
        return false;
    }
    s.f_flags & (libc::MNT_LOCAL as u32) != 0
}

#[cfg(windows)]
pub fn local(p: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW};
    let w = wide(p);
    let mut root_dir = [0u16; 512];
    // SAFETY: buffer with the given length
    if unsafe { GetVolumePathNameW(w.as_ptr(), root_dir.as_mut_ptr(), root_dir.len() as u32) } == 0 {
        return false;
    }
    // DRIVE_REMOTE = 4, DRIVE_NO_ROOT_DIR = 1, DRIVE_UNKNOWN = 0
    let kind = unsafe { GetDriveTypeW(root_dir.as_ptr()) };
    !matches!(kind, 0 | 1 | 4)
}

#[cfg(any(all(unix, not(target_os = "macos")), target_family = "wasm"))]
pub fn local(_p: &Path) -> bool {
    true
}

/// Volume identifier (equal = same volume, rename instead of copy possible).
#[cfg(unix)]
pub fn device(p: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(p).ok().map(|m| m.dev())
}

/// Browser (WebAssembly): no volumes; every path counts as its own (copy instead of rename across folders).
#[cfg(target_family = "wasm")]
pub fn device(_p: &Path) -> Option<u64> {
    None
}

#[cfg(windows)]
pub fn device(p: &Path) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    use windows_sys::Win32::Storage::FileSystem::GetVolumePathNameW;
    std::fs::metadata(p).ok()?;
    let w = wide(p);
    let mut root_dir = [0u16; 512];
    // SAFETY: buffer with the given length
    if unsafe { GetVolumePathNameW(w.as_ptr(), root_dir.as_mut_ptr(), root_dir.len() as u32) } == 0 {
        return None;
    }
    let n = root_dir.iter().position(|&c| c == 0).unwrap_or(root_dir.len());
    let mut h = std::collections::hash_map::DefaultHasher::new();
    String::from_utf16_lossy(&root_dir[..n]).to_lowercase().hash(&mut h);
    Some(h.finish())
}

/// Does the file or folder `p` lie on the startup volume (the internal drive of this computer), not on an
/// external drive or a network share? Works for paths that are not reachable right now as well. Never touches a
/// mounted external volume itself, so a hanging network share cannot block the call.
///
/// - macOS: paths under `/Volumes/<name>` are on another volume, unless `<name>` is the link to `/` that macOS
///   puts there for the startup volume. Other paths: the mount point of the nearest existing folder is `/` or the
///   data volume of the system (`/System/Volumes/Data`).
/// - Windows: the drive letter equals the system drive (`SystemDrive`, usually `C:`); network paths (`\\server\…`)
///   are never on it.
/// - other Unix systems: same device as `/`.
pub fn on_startup_volume(p: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        let mut c = p.components();
        if c.next() == Some(std::path::Component::RootDir) {
            if let Some(std::path::Component::Normal(first)) = c.next() {
                if first == "Volumes" {
                    return match c.next() {
                        Some(std::path::Component::Normal(name)) => volumes_entry_is_startup(name),
                        _ => true,
                    };
                }
            }
        }
        match p.ancestors().find_map(mount_point) {
            Some(m) => startup_mount_point(&m),
            None => true,
        }
    }
    #[cfg(windows)]
    {
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        on_system_drive(p, &system)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let root = device(Path::new("/"));
        p.ancestors().find_map(device).map_or(true, |d| Some(d) == root)
    }
    // Browser: only the folders the user chose, all local to the browser
    #[cfg(target_family = "wasm")]
    {
        let _ = p;
        true
    }
}

/// Does the file or folder `p` lie on the same drive as the cache? Photos there need no offline copy: the copy would
/// sit on the same drive as the original. At the standard place of the cache this is [`on_startup_volume`] (the
/// cache lies on the startup volume), so nothing changes without a chosen place. Like [`on_startup_volume`] it never
/// touches a mounted external volume, and it works for paths that are not reachable right now.
pub fn on_cache_volume(p: &Path) -> bool {
    if !sysdirs::cache_root::is_custom() {
        return on_startup_volume(p);
    }
    volume_key(p) == volume_key(&sysdirs::cache_root::root())
}

/// Does a photo at `p` need no offline copy of its preview, because the original is as quickly there as the cache
/// is? Yes on the drive of the cache and on the startup volume: with the cache on an external drive the photos of the
/// startup volume are local as well, a copy of them would help nothing. Without a chosen place of the cache both are
/// the startup volume ([`on_cache_volume`]). Pure over the two drive answers: [`needs_no_offline_copy_with`].
pub fn needs_no_offline_copy(p: &Path) -> bool {
    needs_no_offline_copy_with(on_cache_volume(p), on_startup_volume(p))
}

/// [`needs_no_offline_copy`] from its two answers (`on_cache`, `on_startup`).
pub fn needs_no_offline_copy_with(on_cache: bool, on_startup: bool) -> bool {
    on_cache || on_startup
}

/// Which drive a path is on, as text (not reachable paths work too): `win:c:`, `unc:server/share`, `startup`,
/// `vol:NAME` (macOS `/Volumes/NAME`, Linux mount points below `/media`, `/mnt`, `/run/media`), else the device.
pub fn volume_key(p: &Path) -> String {
    let text = sysdirs::strip_verbatim(&p.to_string_lossy()).to_string();
    let b = text.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        return format!("win:{}", text[..2].to_ascii_lowercase());
    }
    if let Some(rest) = text.strip_prefix("\\\\").or_else(|| text.strip_prefix("//")) {
        let parts: Vec<&str> = rest.split(['\\', '/']).filter(|c| !c.is_empty()).take(2).collect();
        return format!("unc:{}", parts.join("/").to_lowercase());
    }
    if on_startup_volume(p) {
        return "startup".into();
    }
    if let Some(k) = mount_dir_key(&text) {
        return k;
    }
    match p.ancestors().find_map(device) {
        Some(d) => format!("dev:{d}"),
        None => format!("path:{text}"),
    }
}

/// `vol:NAME` for a path below a mount directory (text only): `/Volumes/NAME`, `/mnt/NAME`, `/media/NAME`,
/// `/media/<user>/NAME`, `/run/media/<user>/NAME`.
fn mount_dir_key(text: &str) -> Option<String> {
    let comps: Vec<&str> = text.split('/').filter(|c| !c.is_empty()).collect();
    match comps.as_slice() {
        // the longer Linux forms first: `/media/<user>/<label>` is the drive `<label>`, not `<user>`
        ["run", "media", _user, name, ..] | ["media", _user, name, ..] => Some(format!("vol:{name}")),
        ["Volumes", name, ..] | ["mnt", name, ..] | ["media", name] => Some(format!("vol:{name}")),
        _ => None,
    }
}

/// macOS: is this mount point the startup volume (the system `/` or its data volume)?
pub fn startup_mount_point(m: &str) -> bool {
    m == "/" || m == "/System/Volumes/Data"
}

/// Windows rule (testable everywhere): the path starts with the drive letter `system` (e.g. `C:`). Network paths
/// and other drives are not on it; a path without a drive letter counts as on it.
pub fn on_system_drive(p: &Path, system: &str) -> bool {
    let s = p.to_string_lossy().replace('/', "\\");
    if s.starts_with("\\\\") {
        // \\?\C:\… is a local path in long form, \\server\share and \\?\UNC\… are network paths
        return match s.strip_prefix("\\\\?\\") {
            Some(rest) if !rest.to_ascii_uppercase().starts_with("UNC\\") => on_system_drive(Path::new(rest), system),
            _ => false,
        };
    }
    let b = s.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        return system.len() >= 2 && s[..2].eq_ignore_ascii_case(&system[..2]);
    }
    true
}

/// macOS: mount point of the volume holding the existing path `p`.
#[cfg(target_os = "macos")]
fn mount_point(p: &Path) -> Option<String> {
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).ok()?;
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: valid, null-terminated path and sufficiently large buffer
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    // SAFETY: f_mntonname is a null-terminated C string within the buffer
    let name = unsafe { std::ffi::CStr::from_ptr(s.f_mntonname.as_ptr()) };
    Some(name.to_string_lossy().into_owned())
}

/// macOS: is `/Volumes/<name>` the link to the startup volume? Only the folder `/Volumes` is listed (the kind of an
/// entry comes from the listing itself); a mounted volume is not looked into.
#[cfg(target_os = "macos")]
fn volumes_entry_is_startup(name: &std::ffi::OsStr) -> bool {
    let Ok(rd) = std::fs::read_dir("/Volumes") else { return false };
    for e in rd.flatten() {
        if e.file_name() != name {
            continue;
        }
        return e.file_type().is_ok_and(|t| t.is_symlink()) && std::fs::read_link(e.path()).is_ok_and(|z| z == Path::new("/"));
    }
    false
}

/// Local time for Unix seconds: (year, month 1–12, day).
pub fn local_date(s: i64) -> (i32, u32, u32) {
    let z = local_time(s);
    (z.year, z.month, z.tag)
}

/// Local time including offset to UTC.
#[derive(Clone, Copy, Debug)]
pub struct LocalTime {
    pub year: i32,
    pub month: u32,
    pub tag: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// seconds east of UTC (CET: 3600)
    pub offset_val: i64,
}

#[cfg(not(target_family = "wasm"))]
pub fn local_time(s: i64) -> LocalTime {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    #[cfg(unix)]
    let offset_val = {
        // SAFETY: valid input and output
        unsafe { libc::localtime_r(&s, &mut tm) };
        tm.tm_gmtoff as i64
    };
    #[cfg(windows)]
    let offset_val = {
        let mut utc: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: valid input and output
        unsafe {
            libc::localtime_s(&mut tm, &s);
            libc::gmtime_s(&mut utc, &s);
        }
        let secs = |t: &libc::tm| days(t.tm_year + 1900, t.tm_mon + 1, t.tm_mday) * 86400 + (t.tm_hour * 3600 + t.tm_min * 60 + t.tm_sec) as i64;
        secs(&tm) - secs(&utc)
    };
    LocalTime { year: tm.tm_year + 1900, month: (tm.tm_mon + 1) as u32, tag: tm.tm_mday as u32, hour: tm.tm_hour as u32, minute: tm.tm_min as u32, second: tm.tm_sec as u32, offset_val }
}

/// Browser (WebAssembly): no time zone data in the program; UTC for now (the browser's offset comes with the
/// runner of the web version, phase 2).
#[cfg(target_family = "wasm")]
pub fn local_time(s: i64) -> LocalTime {
    let days = s.div_euclid(86400);
    let secs = s.rem_euclid(86400);
    // civil date from days since 1970-01-01 (proleptic Gregorian calendar)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
    LocalTime { year, month, tag: day, hour: (secs / 3600) as u32, minute: (secs / 60 % 60) as u32, second: (secs % 60) as u32, offset_val: 0 }
}

/// Days since 1970-01-01 (proleptic Gregorian calendar).
#[cfg(windows)]
fn days(j: i32, m: i32, t: i32) -> i64 {
    let (j, m) = if m <= 2 { (j as i64 - 1, m as i64 + 9) } else { (j as i64, m as i64 - 3) };
    let era = j.div_euclid(400);
    let yoe = j - era * 400;
    let doy = (153 * m + 2) / 5 + t as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Create link `link` → `target`. Windows allows symbolic links only with special privileges:
/// there a hard link (same volume), else a copy.
pub fn pointer(target: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    // Browser: no links in the chosen folders; a copy
    #[cfg(target_family = "wasm")]
    {
        std::fs::copy(target, link).map(|_| ())
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link).or_else(|_| std::fs::hard_link(target, link)).or_else(|_| std::fs::copy(target, link).map(|_| ()))
    }
}


pub use pools::platform::cpu_seconds;

/// Bytes this process has written to disk so far (macOS: as the system counts them for its "disk writes" reports);
/// for measurements. `None` elsewhere.
pub fn disk_bytes_written() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
        let r = unsafe { libc::proc_pid_rusage(std::process::id() as libc::c_int, libc::RUSAGE_INFO_V2, &mut info as *mut _ as *mut libc::rusage_info_t) };
        (r == 0).then_some(info.ri_diskio_byteswritten)
    }
    #[cfg(not(target_os = "macos"))]
    None
}

/// When the operating system last started, in seconds since 1970 (`None` if unknown). Tells a restart of the whole
/// computer (blue screen, power cut, hard reset) apart from a program that merely ended.
pub fn boot_time() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let mut tv: libc::timeval = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::timeval>();
        let mut mib = [libc::CTL_KERN, libc::KERN_BOOTTIME];
        // SAFETY: sysctl writes at most `len` bytes into `tv`
        let r = unsafe { libc::sysctl(mib.as_mut_ptr(), 2, (&mut tv as *mut libc::timeval).cast(), &mut len, std::ptr::null_mut(), 0) };
        (r == 0 && tv.tv_sec > 0).then_some(tv.tv_sec as u64)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::GetTickCount64;
        // milliseconds since the start, sleep and hibernation included (a "shut down" with fast startup keeps counting,
        // a restart after a blue screen starts at zero)
        let up = unsafe { GetTickCount64() } / 1000;
        let now = sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
        now.checked_sub(up)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let s = std::fs::read_to_string("/proc/stat").ok()?;
        s.lines().find_map(|l| l.strip_prefix("btime ")).and_then(|v| v.trim().parse().ok())
    }
    #[cfg(not(any(unix, windows)))]
    None
}

/// Windows: when the system was last shut down or restarted in order (registry value `ShutdownTime`, written by the
/// orderly shutdown, not after a blue screen or power cut), in seconds since 1970. `None` elsewhere or if unknown.
pub fn last_clean_shutdown() -> Option<u64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY};
        let key: Vec<u16> = "SYSTEM\\CurrentControlSet\\Control\\Windows\0".encode_utf16().collect();
        let value: Vec<u16> = "ShutdownTime\0".encode_utf16().collect();
        let mut data = [0u8; 8];
        let mut len = data.len() as u32;
        // SAFETY: reads at most `len` bytes into `data`; key and value names are NUL-terminated
        let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_BINARY, std::ptr::null_mut(), data.as_mut_ptr().cast(), &mut len) };
        if r != 0 || len != 8 {
            return None;
        }
        filetime_to_unix(u64::from_le_bytes(data))
    }
    #[cfg(not(windows))]
    None
}

/// Windows FILETIME (100 ns since 1601) to seconds since 1970.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn filetime_to_unix(ft: u64) -> Option<u64> {
    (ft / 10_000_000).checked_sub(11_644_473_600)
}

#[cfg(windows)]
fn wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The start of the system lies in the past (and after 2000); the shutdown time of Windows converts from FILETIME.
    #[test]
    fn boot_time_and_filetime() {
        let now = sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        if cfg!(any(unix, windows)) {
            let b = boot_time().expect("boot time");
            assert!(b > 946_684_800 && b <= now, "{b}");
        }
        assert_eq!(filetime_to_unix(116_444_736_000_000_000), Some(0));
        // 2026-11-25 00:00:00 UTC
        assert_eq!(filetime_to_unix(116_444_736_000_000_000 + 1_795_564_800 * 10_000_000), Some(1_795_564_800));
        assert_eq!(filetime_to_unix(5), None);
    }

    #[test]
    fn linux_mount_dirs_name_the_drive_not_the_user() {
        assert_eq!(mount_dir_key("/media/u/A/x").as_deref(), Some("vol:A"));
        assert_ne!(mount_dir_key("/media/u/A/x"), mount_dir_key("/media/u/B/x"));
        assert_eq!(mount_dir_key("/run/media/u/T7/x").as_deref(), Some("vol:T7"));
        assert_eq!(mount_dir_key("/mnt/nas/x").as_deref(), Some("vol:nas"));
        assert_eq!(mount_dir_key("/media/cdrom").as_deref(), Some("vol:cdrom"));
        assert_eq!(mount_dir_key("/home/u/x"), None);
    }

    #[test]
    fn drives_as_text() {
        assert_eq!(volume_key(Path::new("D:\\Fotos\\a.cr3")), "win:d:");
        assert_eq!(volume_key(Path::new("d:/x")), "win:d:");
        assert_eq!(volume_key(Path::new("\\\\?\\E:\\x")), "win:e:");
        assert_eq!(volume_key(Path::new("\\\\NAS\\Fotos\\a")), "unc:nas/fotos");
        assert_eq!(volume_key(Path::new("\\\\?\\UNC\\NAS\\Fotos\\a")), "unc:nas/fotos");
        #[cfg(target_os = "macos")]
        {
            assert_eq!(volume_key(Path::new("/Volumes/CACHETEST/a/b")), "vol:CACHETEST");
            assert_ne!(volume_key(Path::new("/Volumes/CACHETEST/a")), volume_key(Path::new("/Volumes/OTHER/a")));
            assert_eq!(volume_key(Path::new("/Users/x/Pictures/a.jpg")), "startup");
        }
        // without a chosen place the cache lies on the startup volume: the same answer as before
        let t = std::env::temp_dir();
        assert_eq!(on_cache_volume(&t), on_startup_volume(&t));
        assert_eq!(on_cache_volume(Path::new("/Volumes/NOT-THERE/a")), on_startup_volume(Path::new("/Volumes/NOT-THERE/a")));
    }

    #[test]
    fn startup_photos_need_no_offline_copy_with_an_external_cache() {
        // cache on an external drive: a photo of the startup volume is not on the cache drive, but needs no copy
        assert!(needs_no_offline_copy_with(false, true));
        assert!(needs_no_offline_copy_with(true, false));
        assert!(needs_no_offline_copy_with(true, true));
        assert!(!needs_no_offline_copy_with(false, false), "a network share or other drive keeps its offline copy");
        assert!(needs_no_offline_copy(&std::env::temp_dir()));
    }

    #[test]
    fn startup_volume() {
        // the own temporary folder and the home folder lie on the startup volume
        assert!(on_startup_volume(&std::env::temp_dir()));
        assert!(on_startup_volume(Path::new("/")));
        // a file that does not exist (yet) on the startup volume still counts as on it
        assert!(on_startup_volume(&std::env::temp_dir().join("graineo-not-there/photo.cr3")));
        #[cfg(target_os = "macos")]
        {
            // external drives and network shares, whether connected or not
            assert!(!on_startup_volume(Path::new("/Volumes/graineo-test-not-mounted/Photos/a.cr3")));
            // the link macOS puts into /Volumes for the startup volume
            if let Some(link) = std::fs::read_dir("/Volumes").ok().and_then(|rd| rd.flatten().find(|e| std::fs::read_link(e.path()).is_ok_and(|z| z == Path::new("/")))) {
                assert!(on_startup_volume(&link.path().join("Users")));
            }
            assert!(startup_mount_point("/") && startup_mount_point("/System/Volumes/Data"));
            assert!(!startup_mount_point("/Volumes/media") && !startup_mount_point("/Volumes/Externe SSD"));
        }
    }

    #[test]
    fn system_drive_rule() {
        assert!(on_system_drive(Path::new(r"C:\Users\a\Pictures\x.cr3"), "C:"));
        assert!(on_system_drive(Path::new(r"c:\Fotos"), "C:"));
        assert!(!on_system_drive(Path::new(r"D:\Fotos\x.cr3"), "C:"));
        assert!(!on_system_drive(Path::new(r"\\nas\media\x.cr3"), "C:"));
        assert!(!on_system_drive(Path::new(r"\\?\UNC\nas\media\x.cr3"), "C:"));
        assert!(on_system_drive(Path::new(r"\\?\C:\Fotos\x.cr3"), "C:"));
        assert!(!on_system_drive(Path::new(r"\\?\E:\Fotos\x.cr3"), "C:"));
        assert!(on_system_drive(Path::new(r"D:\Fotos"), "D:"));
    }
}

