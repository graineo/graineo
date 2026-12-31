//! Cameras under Windows through Windows Portable Devices, the system's own way to PTP and MTP devices (no driver to
//! install, the Explorer keeps working beside it). Opened for reading only.

use windows::core::{HRESULT, PCWSTR, PWSTR};
use windows::Win32::Devices::PortableDevices::*;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IStream, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, STREAM_SEEK_SET};
use windows::Win32::System::Variant::VT_DATE;

use crate::camera_backend::{Backend, Found, Listed, OnData, OnListed, Problem, Session};
use crate::import_source::{SourceFile, Storage};

const GENERIC_READ: u32 = 0x8000_0000;
const STGM_READ: u32 = 0;
/// Piece of a download when the device names no better size.
const PIECE: usize = 256 * 1024;

/// COM on this thread, given back at the end.
struct Com;

impl Com {
    fn new() -> Result<Com, Problem> {
        // SAFETY: paired with CoUninitialize in drop, on the same thread (Com is not Send through its users)
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok().map_err(problem)?;
        Ok(Com)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: see new
        unsafe { CoUninitialize() };
    }
}

fn problem(e: windows::core::Error) -> Problem {
    /// HRESULT of a Win32 error code
    const fn win32(code: u32) -> u32 {
        0x8007_0000 | code
    }
    match e.code().0 as u32 {
        // sharing violation, lock violation, busy
        c if c == win32(32) || c == win32(33) || c == win32(170) => Problem::Busy,
        // access denied: locked phone, access not confirmed on the device
        c if c == win32(5) => Problem::Restricted,
        // bad unit, not ready, device not connected, no such device, device removed, RPC server gone
        c if [20, 21, 1167, 433, 1617, 1722].iter().any(|&w| c == win32(w)) => Problem::Gone,
        // file not found, path not found, not supported, element not found; E_NOTIMPL
        c if [2, 3, 50, 1168].iter().any(|&w| c == win32(w)) || c == 0x8000_4001 => Problem::Request(e.message()),
        c => Problem::Other(if e.message().is_empty() { format!("0x{c:08x}") } else { e.message() }),
    }
}

/// A text the system allocated, freed here.
fn take(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: a zero-terminated text from CoTaskMemAlloc, used once
    unsafe {
        let s = String::from_utf16_lossy(p.as_wide());
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Identifier of a camera from its device path (`\\?\usb#vid_04a9&pid_32d2#<serial or port>#{…}`): the parts that stay
/// the same after reconnecting, in characters usable everywhere.
fn stable_id(path: &str) -> String {
    let core = path.trim_start_matches(['\\', '?', '.']);
    let core = core.rsplit_once("#{").map_or(core, |(a, _)| a);
    core.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect()
}

/// Windows Portable Devices.
pub struct Wpd;

impl Backend for Wpd {
    fn detect(&self) -> Result<Vec<Found>, Problem> {
        let _com = Com::new()?;
        // SAFETY: plain COM calls, buffers sized as the calls ask for
        unsafe {
            let m: IPortableDeviceManager = CoCreateInstance(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER).map_err(problem)?;
            m.RefreshDeviceList().map_err(problem)?;
            let mut n = 0u32;
            m.GetDevices(std::ptr::null_mut(), &mut n).map_err(problem)?;
            if n == 0 {
                return Ok(Vec::new());
            }
            let mut ids = vec![PWSTR::null(); n as usize];
            m.GetDevices(ids.as_mut_ptr(), &mut n).map_err(problem)?;
            let mut out: Vec<Found> = Vec::new();
            for p in ids {
                let port = take(p);
                // memory cards and drives appear here a second time; they are read as a card
                if port.is_empty() || port.to_ascii_lowercase().contains("wpdbusenum") {
                    continue;
                }
                let w = wide(&port);
                let id = PCWSTR(w.as_ptr());
                let text = |get: &dyn Fn(PWSTR, *mut u32) -> windows::core::Result<()>| -> Option<String> {
                    let mut buf = [0u16; 256];
                    let mut len = buf.len() as u32;
                    get(PWSTR(buf.as_mut_ptr()), &mut len).ok()?;
                    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                    Some(String::from_utf16_lossy(&buf[..end]).trim().to_string()).filter(|s| !s.is_empty())
                };
                let name = text(&|b, l| m.GetDeviceFriendlyName(id, b, l)).or_else(|| text(&|b, l| m.GetDeviceDescription(id, b, l))).unwrap_or_else(|| "Kamera".into());
                out.push(Found { id: stable_id(&port), name, port });
            }
            Ok(out)
        }
    }

    fn open(&self, camera: &Found) -> Result<Box<dyn Session>, Problem> {
        let com = Com::new()?;
        // SAFETY: plain COM calls; all texts outlive the calls
        unsafe {
            let info: IPortableDeviceValues = CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER).map_err(problem)?;
            let name = wide("graineo");
            info.SetStringValue(&WPD_CLIENT_NAME, PCWSTR(name.as_ptr())).map_err(problem)?;
            info.SetUnsignedIntegerValue(&WPD_CLIENT_MAJOR_VERSION, 1).map_err(problem)?;
            info.SetUnsignedIntegerValue(&WPD_CLIENT_MINOR_VERSION, 0).map_err(problem)?;
            info.SetUnsignedIntegerValue(&WPD_CLIENT_DESIRED_ACCESS, GENERIC_READ).map_err(problem)?;
            let device: IPortableDevice = CoCreateInstance(&PortableDeviceFTM, None, CLSCTX_INPROC_SERVER).map_err(problem)?;
            let port = wide(&camera.port);
            device.Open(PCWSTR(port.as_ptr()), &info).map_err(problem)?;
            let content = device.Content().map_err(problem)?;
            let properties = content.Properties().map_err(problem)?;
            let resources = content.Transfer().map_err(problem)?;
            let keys: IPortableDeviceKeyCollection = CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_INPROC_SERVER).map_err(problem)?;
            for k in [&WPD_OBJECT_CONTENT_TYPE, &WPD_OBJECT_NAME, &WPD_OBJECT_ORIGINAL_FILE_NAME, &WPD_OBJECT_SIZE, &WPD_OBJECT_DATE_CREATED, &WPD_OBJECT_DATE_AUTHORED, &WPD_OBJECT_DATE_MODIFIED, &WPD_STORAGE_TYPE, &WPD_STORAGE_DESCRIPTION] {
                keys.Add(k).map_err(problem)?;
            }
            Ok(Box::new(Device { content, properties, resources, keys, device, _com: com }))
        }
    }
}

/// An open camera (the fields are released in this order, COM last).
struct Device {
    content: IPortableDeviceContent,
    properties: IPortableDeviceProperties,
    resources: IPortableDeviceResources,
    keys: IPortableDeviceKeyCollection,
    device: IPortableDevice,
    _com: Com,
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: closes the session; the interfaces are released afterwards
        let _ = unsafe { self.device.Close() };
    }
}

/// What the listing needs to know about an object.
struct Object {
    folder: bool,
    storage: Option<Storage>,
    name: String,
    size: u64,
    created: Option<String>,
}

impl Device {
    /// Identifiers of the objects directly below `parent`.
    fn children(&self, parent: &str) -> Result<Vec<String>, Problem> {
        let p = wide(parent);
        let mut out = Vec::new();
        // SAFETY: the enumerator fills at most the 64 places given
        unsafe {
            let e = self.content.EnumObjects(0, PCWSTR(p.as_ptr()), None).map_err(problem)?;
            loop {
                let mut ids = [PWSTR::null(); 64];
                let mut n = 0u32;
                let r: HRESULT = e.Next(&mut ids, &mut n);
                r.ok().map_err(problem)?;
                out.extend(ids.iter().take(n as usize).map(|&p| take(p)));
                // S_FALSE: the last ones
                if n == 0 || r.0 != 0 {
                    return Ok(out);
                }
            }
        }
    }

    fn object(&self, id: &str) -> Result<Object, Problem> {
        let w = wide(id);
        // SAFETY: plain COM calls; missing values answer with an error
        unsafe {
            let v = self.properties.GetValues(PCWSTR(w.as_ptr()), &self.keys).map_err(problem)?;
            let text = |k: &PROPERTYKEY| v.GetStringValue(k).ok().map(take).filter(|s| !s.is_empty());
            let kind = v.GetGuidValue(&WPD_OBJECT_CONTENT_TYPE).unwrap_or_default();
            let name = text(&WPD_OBJECT_ORIGINAL_FILE_NAME).or_else(|| text(&WPD_OBJECT_NAME)).unwrap_or_else(|| id.to_string());
            let functional = kind == WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT;
            let storage = v.GetUnsignedIntegerValue(&WPD_STORAGE_TYPE).ok().filter(|_| functional).map(|kind| Storage {
                id: 0,
                kind: kind as u16,
                description: text(&WPD_STORAGE_DESCRIPTION).unwrap_or_else(|| name.clone()),
                label: String::new(),
                capacity: 0,
                free: 0,
            });
            let date = |k: &PROPERTYKEY| {
                let mut pv = v.GetValue(k).ok()?;
                let inner = &pv.Anonymous.Anonymous;
                let days = (inner.vt == VT_DATE).then(|| inner.Anonymous.date);
                let _ = PropVariantClear(&mut pv);
                days.and_then(ole_stamp)
            };
            Ok(Object {
                folder: functional || kind == WPD_CONTENT_TYPE_FOLDER,
                storage,
                size: v.GetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE).unwrap_or(0),
                created: date(&WPD_OBJECT_DATE_CREATED).or_else(|| date(&WPD_OBJECT_DATE_AUTHORED)).or_else(|| date(&WPD_OBJECT_DATE_MODIFIED)),
                name: name.replace('/', "_"),
            })
        }
    }

    /// Open the data (`WPD_RESOURCE_DEFAULT`) or the thumbnail of an object; also the best size of a piece.
    fn stream(&self, id: &str, what: &PROPERTYKEY) -> Result<(IStream, usize), Problem> {
        let w = wide(id);
        let (mut best, mut stream) = (0u32, None);
        // SAFETY: plain COM call with places for its two results
        unsafe { self.resources.GetStream(PCWSTR(w.as_ptr()), what, STGM_READ, &mut best, &mut stream) }.map_err(problem)?;
        let size = if best == 0 { PIECE } else { (best as usize).clamp(4096, 4 << 20) };
        Ok((stream.ok_or_else(|| Problem::Other("Kamera hat keine Daten geliefert".into()))?, size))
    }
}

/// Read the next bytes of a stream into `buf` (0: the end).
fn next(s: &IStream, buf: &mut [u8]) -> Result<usize, Problem> {
    let mut n = 0u32;
    // SAFETY: the stream writes at most the length given
    unsafe { s.Read(buf.as_mut_ptr() as *mut _, buf.len() as u32, Some(&mut n)) }.ok().map_err(problem)?;
    Ok(n as usize)
}

impl Session for Device {
    fn list(&mut self, on: OnListed) -> Result<(), Problem> {
        // (object, path, depth); the device itself has no name of its own
        let mut todo: Vec<(String, String, u32)> = vec![("DEVICE".into(), String::new(), 0)];
        while let Some((id, path, depth)) = todo.pop() {
            for child in self.children(&id)? {
                let o = match self.object(&child) {
                    Ok(o) => o,
                    Err(Problem::Request(_)) => continue,
                    Err(p) => return Err(p),
                };
                let rel = if path.is_empty() { o.name } else { format!("{path}/{}", o.name) };
                if o.folder {
                    if depth < 32 {
                        todo.push((child, rel, depth + 1));
                    }
                    continue;
                }
                // everything else can take long: ask after each file whether anybody still waits
                if !on(vec![Listed { file: SourceFile { rel, size: o.size, created: o.created }, handle: child }], 0) {
                    return Err(Problem::Stopped);
                }
            }
        }
        Ok(())
    }

    fn storages(&mut self) -> Option<Vec<Storage>> {
        let top = self.children("DEVICE").ok()?;
        Some(top.iter().filter_map(|id| self.object(id).ok()?.storage).collect())
    }

    fn read(&mut self, handle: &str, offset: u64, len: u64) -> Result<Vec<u8>, Problem> {
        let (s, piece) = self.stream(handle, &WPD_RESOURCE_DEFAULT)?;
        let mut skip = 0u64;
        if offset > 0 {
            // SAFETY: plain COM call. A stream that cannot jump is read from the start instead
            if unsafe { s.Seek(offset as i64, STREAM_SEEK_SET, None) }.is_err() {
                skip = offset;
            }
        }
        let mut out = Vec::with_capacity(len as usize);
        let mut buf = vec![0u8; piece];
        while (out.len() as u64) < len {
            let want = (skip + len - out.len() as u64).min(piece as u64) as usize;
            let n = next(&s, &mut buf[..want])?;
            if n == 0 {
                break;
            }
            let drop = skip.min(n as u64) as usize;
            skip -= drop as u64;
            out.extend_from_slice(&buf[drop..n]);
        }
        Ok(out)
    }

    fn fetch(&mut self, handle: &str, on: OnData) -> Result<(), Problem> {
        let (s, piece) = self.stream(handle, &WPD_RESOURCE_DEFAULT)?;
        let mut buf = vec![0u8; piece];
        loop {
            let n = next(&s, &mut buf)?;
            if n == 0 {
                return Ok(());
            }
            if !on(&buf[..n]) {
                return Err(Problem::Stopped);
            }
        }
    }

    fn thumbnail(&mut self, handle: &str) -> Result<Vec<u8>, Problem> {
        let (s, piece) = self.stream(handle, &WPD_RESOURCE_THUMBNAIL).map_err(|p| match p {
            // no thumbnail is no reason to doubt the session
            Problem::Other(m) => Problem::Request(m),
            p => p,
        })?;
        let mut out = Vec::new();
        let mut buf = vec![0u8; piece];
        loop {
            let n = next(&s, &mut buf)?;
            if n == 0 || out.len() > 32 << 20 {
                return Ok(out);
            }
            out.extend_from_slice(&buf[..n]);
        }
    }
}

/// `YYYY-MM-DDTHH:MM:SS` of an OLE date (days since 30 December 1899, local time as the camera has it).
fn ole_stamp(days: f64) -> Option<String> {
    // 1980 to 2200: anything else is a camera without a clock
    if !(29221.0..109_575.0).contains(&days) {
        return None;
    }
    let secs = (days * 86400.0).round() as i64;
    // 25569: 1 January 1970; "YYYY:MM:DD HH:MM:SS" → "YYYY-MM-DDTHH:MM:SS"
    let t = photo_meta::date::exif_date_from_secs(secs - 25569 * 86400);
    Some(t.replacen(':', "-", 2).replacen(' ', "T", 1))
}
