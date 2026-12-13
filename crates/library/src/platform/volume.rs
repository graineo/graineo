//! Identity of a drive, independent of where and under which name it is mounted: a card that comes back as
//! `/Volumes/EOS_DIGITAL 1` is the same card, another card mounted as `/Volumes/EOS_DIGITAL` is not.
//!
//! - macOS: the volume UUID (`getattrlist`, `ATTR_VOL_UUID`); network drives: server and share of the mount.
//! - Windows: the volume serial number of the drive.
//! - Linux: the file system UUID (`/dev/disk/by-uuid`), network mounts: the source of the mount.
//!
//! Drives without such an identity (some card readers, some file systems) give `None`: callers then compare the
//! files themselves (size and modification time).

use std::path::{Path, PathBuf};

/// A drive as found now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    /// stable identity (`None`: the drive has none graineo can read)
    pub id: Option<String>,
    /// where it is mounted now (root of the drive)
    pub mount: PathBuf,
    /// name to show (the drive's label, else the last part of the mount point)
    pub name: String,
}

/// The device number of the drive holding the existing path `p` (changes when another drive is mounted at the same
/// place; cheap, for checking before every file).
#[cfg(unix)]
pub fn device(p: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(p).ok().map(|m| m.dev())
}

#[cfg(windows)]
pub fn device(p: &Path) -> Option<u64> {
    identify(p).and_then(|v| v.id).and_then(|s| u64::from_str_radix(s.trim_start_matches("serial:"), 16).ok())
}

/// Browser (WebAssembly): no drives to tell apart.
#[cfg(target_family = "wasm")]
pub fn device(_p: &Path) -> Option<u64> {
    None
}

/// Browser (WebAssembly): no drives to tell apart.
#[cfg(target_family = "wasm")]
pub fn identify(_p: &Path) -> Option<Volume> {
    None
}

/// The drive holding the existing path `p`.
#[cfg(target_os = "macos")]
pub fn identify(p: &Path) -> Option<Volume> {
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).ok()?;
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: valid, null-terminated path and sufficiently large buffer
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    // SAFETY: both are null-terminated C strings within the buffer
    let mount = unsafe { std::ffi::CStr::from_ptr(s.f_mntonname.as_ptr()) }.to_string_lossy().into_owned();
    let from = unsafe { std::ffi::CStr::from_ptr(s.f_mntfromname.as_ptr()) }.to_string_lossy().into_owned();
    let name = Path::new(&mount).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| mount.clone());
    let id = if s.f_flags & (libc::MNT_LOCAL as u32) == 0 { Some(network_id(&from)) } else { volume_uuid(&mount) };
    Some(Volume { id, mount: PathBuf::from(mount), name })
}

/// macOS: UUID of the volume mounted at `mount` (`None` for file systems without one or an all-zero UUID).
#[cfg(target_os = "macos")]
fn volume_uuid(mount: &str) -> Option<String> {
    #[repr(C, packed(4))]
    struct Buf {
        len: u32,
        uuid: [u8; 16],
    }
    let c = std::ffi::CString::new(mount).ok()?;
    let mut list: libc::attrlist = unsafe { std::mem::zeroed() };
    list.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    list.volattr = libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID;
    let mut buf = Buf { len: 0, uuid: [0; 16] };
    // SAFETY: valid path, attribute list and a buffer of the given size
    let r = unsafe { libc::getattrlist(c.as_ptr(), (&mut list as *mut libc::attrlist).cast(), (&mut buf as *mut Buf).cast(), std::mem::size_of::<Buf>(), 0) };
    let uuid = buf.uuid;
    if r != 0 || uuid.iter().all(|b| *b == 0) {
        return None;
    }
    Some(uuid.iter().map(|b| format!("{b:02x}")).collect())
}

/// Server and share of a network mount without the user name (`//user@nas/Fotos` → `net://nas/Fotos`).
pub fn network_id(from: &str) -> String {
    let rest = from.trim_start_matches('/');
    let rest = rest.split_once("://").map_or(rest, |(_, r)| r);
    let rest = rest.rsplit_once('@').map_or(rest, |(_, r)| r);
    format!("net://{}", rest.to_lowercase())
}

#[cfg(windows)]
pub fn identify(p: &Path) -> Option<Volume> {
    use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};
    let w = super::wide(p);
    let mut root = [0u16; 512];
    // SAFETY: buffer with the given length
    if unsafe { GetVolumePathNameW(w.as_ptr(), root.as_mut_ptr(), root.len() as u32) } == 0 {
        return None;
    }
    let mut label = [0u16; 261];
    let mut serial: u32 = 0;
    // SAFETY: null-terminated root path, buffers with their lengths, optional outputs null
    let ok = unsafe { GetVolumeInformationW(root.as_ptr(), label.as_mut_ptr(), label.len() as u32, &mut serial, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0) } != 0;
    let end = root.iter().position(|c| *c == 0).unwrap_or(root.len());
    let mount = PathBuf::from(String::from_utf16_lossy(&root[..end]));
    let lend = label.iter().position(|c| *c == 0).unwrap_or(0);
    let mut name = String::from_utf16_lossy(&label[..lend]);
    if name.is_empty() {
        name = mount.to_string_lossy().trim_end_matches('\\').to_string();
    }
    let unc = mount.to_string_lossy().starts_with("\\\\");
    let id = if unc { Some(network_id(&mount.to_string_lossy().replace('\\', "/"))) } else { (ok && serial != 0).then(|| format!("serial:{serial:08x}")) };
    Some(Volume { id, mount, name })
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn identify(p: &Path) -> Option<Volume> {
    use std::os::unix::fs::MetadataExt;
    let dev = std::fs::metadata(p).ok()?.dev();
    // mount point: the topmost ancestor on the same device
    let mut mount = p.to_path_buf();
    for a in p.ancestors() {
        match std::fs::metadata(a) {
            Ok(m) if m.dev() == dev => mount = a.to_path_buf(),
            _ => break,
        }
    }
    let name = mount.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| mount.to_string_lossy().into_owned());
    let mut id = None;
    for e in std::fs::read_dir("/dev/disk/by-uuid").into_iter().flatten().flatten() {
        if std::fs::metadata(e.path()).is_ok_and(|m| m.rdev() == dev) {
            id = Some(e.file_name().to_string_lossy().into_owned());
            break;
        }
    }
    if id.is_none() {
        // network mount: the source named in the mount table
        if let Ok(t) = std::fs::read_to_string("/proc/self/mounts") {
            let m = mount.to_string_lossy();
            if let Some(src) = t.lines().filter_map(|l| l.split_whitespace().collect::<Vec<_>>().get(0..2).map(|v| (v[0].to_string(), v[1].to_string()))).find(|(_, at)| *at == m).map(|(s, _)| s) {
                if src.starts_with("//") || src.contains(':') {
                    id = Some(network_id(&src));
                }
            }
        }
    }
    Some(Volume { id, mount, name })
}

/// The existing path `p` relative to the root of its drive `v` (`None`: not on it). macOS: the data volume is
/// mounted at `/System/Volumes/Data` and reached through `/` (`/var` → `/private/var` …).
pub fn relative(v: &Volume, p: &Path) -> Option<PathBuf> {
    if let Ok(r) = p.strip_prefix(&v.mount) {
        return Some(r.to_path_buf());
    }
    let canon = std::fs::canonicalize(p).ok()?;
    if let Ok(r) = canon.strip_prefix(&v.mount) {
        return Some(r.to_path_buf());
    }
    #[cfg(target_os = "macos")]
    if v.mount == Path::new("/System/Volumes/Data") {
        return canon.strip_prefix("/").ok().map(Path::to_path_buf);
    }
    None
}

/// Where a drive with identity `id` is mounted now (`None`: not connected). Looks at the mounted drives only.
pub fn find(id: &str) -> Option<PathBuf> {
    mounts().into_iter().find(|m| identify(m).and_then(|v| v.id).as_deref() == Some(id))
}

/// Mount points to look at for [`find`].
fn mounts() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    #[cfg(target_os = "macos")]
    {
        v.extend(std::fs::read_dir("/Volumes").into_iter().flatten().flatten().map(|e| e.path()));
        v.push(PathBuf::from("/"));
    }
    #[cfg(windows)]
    {
        v.extend((b'A'..=b'Z').map(|c| PathBuf::from(format!("{}:\\", c as char))).filter(|p| p.exists()));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(t) = std::fs::read_to_string("/proc/self/mounts") {
            v.extend(t.lines().filter_map(|l| l.split_whitespace().nth(1)).map(|m| PathBuf::from(m.replace("\\040", " "))));
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_ids_ignore_the_user() {
        assert_eq!(network_id("//user@NAS/Fotos"), "net://nas/fotos");
        assert_eq!(network_id("smb://nas/Fotos"), "net://nas/fotos");
    }

    #[test]
    fn the_data_folder_has_a_drive() {
        let v = identify(&std::env::temp_dir()).expect("temp folder has a drive");
        assert!(v.mount.exists());
        assert!(device(&std::env::temp_dir()).is_some());
        // the startup disk has a UUID on macOS
        #[cfg(target_os = "macos")]
        assert!(v.id.is_some(), "{v:?}");
    }
}
