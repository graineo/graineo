//! Cameras under Linux through libgphoto2 (LGPL-2.1-or-later, http://www.gphoto.org), which knows the peculiarities of
//! thousands of camera models. The library is not shipped and not linked: the one of the distribution is loaded when
//! the import window looks for cameras. Without it the app works as before and names what is missing.
//!
//! The declarations below follow the public headers of libgphoto2 2.5 (`libgphoto2.so.6`). Only functions that read are
//! loaded; the library's functions to delete or upload are not even known here. One thing happens inside the library:
//! after reading a photo from a Canon it clears the camera's "new" mark of that photo (an attribute, not the file).
//!
//! The desktop (GVfs) may hold a camera; libgphoto2 then cannot claim it. This is reported as
//! [`Problem::Busy`], no other program is ended.

use std::ffi::{c_char, c_int, c_ulong, c_void, CStr, CString};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use libloading::Library;

use crate::camera_backend::{Backend, Found, Listed, OnData, OnListed, Problem, Session};
use crate::import_source::{SourceFile, Storage};

/// Package name for the message, the same in all large distributions' search.
const NAME: &str = "libgphoto2";

const TYPE_PREVIEW: c_int = 0;
const TYPE_NORMAL: c_int = 1;
const FIELD_SIZE: c_int = 1 << 2;
const FIELD_MTIME: c_int = 1 << 7;
/// Piece of a download (some cameras do not answer larger requests).
const PIECE: u64 = 1 << 20;
/// Start and end kept of a file that came as a whole.
const EDGE: usize = 65536;

/// Handles of the library (never looked into).
type Ptr = *mut c_void;

/// `CameraAbilities`, passed by value.
#[repr(C)]
struct Abilities {
    model: [c_char; 128],
    status: c_int,
    port: c_int,
    speed: [c_int; 64],
    operations: c_int,
    file_operations: c_int,
    folder_operations: c_int,
    usb: [c_int; 5],
    library: [c_char; 1024],
    id: [c_char; 1024],
    device_type: c_int,
    reserved: [c_int; 7],
}

#[repr(C)]
struct PreviewInfo {
    fields: c_int,
    status: c_int,
    size: u64,
    mime: [c_char; 64],
    width: u32,
    height: u32,
}

#[repr(C)]
struct FileInfo {
    fields: c_int,
    status: c_int,
    size: u64,
    mime: [c_char; 64],
    width: u32,
    height: u32,
    permissions: c_int,
    mtime: libc::time_t,
}

#[repr(C)]
struct AudioInfo {
    fields: c_int,
    status: c_int,
    size: u64,
    mime: [c_char; 64],
}

/// `CameraFileInfo`.
#[repr(C)]
struct Info {
    preview: PreviewInfo,
    file: FileInfo,
    audio: AudioInfo,
}

/// `CameraStorageInformation`.
#[repr(C)]
struct StorageInfo {
    fields: c_int,
    basedir: [c_char; 256],
    label: [c_char; 256],
    description: [c_char; 256],
    kind: c_int,
    fstype: c_int,
    access: c_int,
    capacity_kb: u64,
    free_kb: u64,
    free_images: u64,
}

/// `CameraFileHandler`: receives a file piece by piece.
#[repr(C)]
struct Handler {
    size: Option<unsafe extern "C" fn(Ptr, *mut u64) -> c_int>,
    read: Option<unsafe extern "C" fn(Ptr, *mut u8, *mut u64) -> c_int>,
    write: Option<unsafe extern "C" fn(Ptr, *mut u8, *mut u64) -> c_int>,
}

type ErrorFn = unsafe extern "C" fn(Ptr, *const c_char, Ptr);

macro_rules! api {
    ($($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        /// The functions used, loaded once.
        #[allow(non_snake_case)]
        struct Api {
            $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
        }

        impl Api {
            fn of(lib: &'static Library) -> Result<Api, libloading::Error> {
                // SAFETY: the types follow the public headers (see the top); the library stays loaded for good
                unsafe {
                    Ok(Api { $($name: *lib.get(concat!(stringify!($name), "\0").as_bytes())?,)* })
                }
            }
        }
    };
}

api! {
    gp_result_as_string: fn(c_int) -> *const c_char;
    gp_context_new: fn() -> Ptr;
    gp_context_unref: fn(Ptr);
    gp_context_set_error_func: fn(Ptr, Option<ErrorFn>, Ptr);
    gp_list_new: fn(*mut Ptr) -> c_int;
    gp_list_free: fn(Ptr) -> c_int;
    gp_list_count: fn(Ptr) -> c_int;
    gp_list_get_name: fn(Ptr, c_int, *mut *const c_char) -> c_int;
    gp_list_get_value: fn(Ptr, c_int, *mut *const c_char) -> c_int;
    gp_abilities_list_new: fn(*mut Ptr) -> c_int;
    gp_abilities_list_load: fn(Ptr, Ptr) -> c_int;
    gp_abilities_list_detect: fn(Ptr, Ptr, Ptr, Ptr) -> c_int;
    gp_abilities_list_lookup_model: fn(Ptr, *const c_char) -> c_int;
    gp_abilities_list_get_abilities: fn(Ptr, c_int, *mut Abilities) -> c_int;
    gp_port_info_list_new: fn(*mut Ptr) -> c_int;
    gp_port_info_list_load: fn(Ptr) -> c_int;
    gp_port_info_list_free: fn(Ptr) -> c_int;
    gp_port_info_list_lookup_path: fn(Ptr, *const c_char) -> c_int;
    gp_port_info_list_get_info: fn(Ptr, c_int, *mut Ptr) -> c_int;
    gp_camera_new: fn(*mut Ptr) -> c_int;
    gp_camera_set_abilities: fn(Ptr, Abilities) -> c_int;
    gp_camera_set_port_info: fn(Ptr, Ptr) -> c_int;
    gp_camera_init: fn(Ptr, Ptr) -> c_int;
    gp_camera_exit: fn(Ptr, Ptr) -> c_int;
    gp_camera_unref: fn(Ptr) -> c_int;
    gp_camera_get_storageinfo: fn(Ptr, *mut *mut StorageInfo, *mut c_int, Ptr) -> c_int;
    gp_camera_folder_list_folders: fn(Ptr, *const c_char, Ptr, Ptr) -> c_int;
    gp_camera_folder_list_files: fn(Ptr, *const c_char, Ptr, Ptr) -> c_int;
    gp_camera_file_get_info: fn(Ptr, *const c_char, *const c_char, *mut Info, Ptr) -> c_int;
    gp_camera_file_read: fn(Ptr, *const c_char, *const c_char, c_int, u64, *mut c_char, *mut u64, Ptr) -> c_int;
    gp_camera_file_get: fn(Ptr, *const c_char, *const c_char, c_int, Ptr, Ptr) -> c_int;
    gp_file_new: fn(*mut Ptr) -> c_int;
    gp_file_new_from_handler: fn(*mut Ptr, *mut Handler, Ptr) -> c_int;
    gp_file_unref: fn(Ptr) -> c_int;
    gp_file_get_data_and_size: fn(Ptr, *mut *const c_char, *mut c_ulong) -> c_int;
}

/// The library, loaded on first use; missing: looked for again each time (it may be installed meanwhile).
fn api() -> Result<&'static Api, Problem> {
    static API: OnceLock<Api> = OnceLock::new();
    static LOADING: Mutex<()> = Mutex::new(());
    if let Some(a) = API.get() {
        return Ok(a);
    }
    let _g = LOADING.lock().unwrap_or_else(|e| e.into_inner());
    if API.get().is_none() {
        // SAFETY: loads the library of the system under its fixed ABI name; its initialisers are plain C
        let lib = unsafe { Library::new("libgphoto2.so.6") }.map_err(|_| Problem::Missing(NAME.into()))?;
        // never unloaded: its camera drivers are loaded into the process as well
        let a = Api::of(Box::leak(Box::new(lib))).map_err(|_| Problem::Missing(NAME.into()))?;
        let _ = API.set(a);
    }
    API.get().ok_or_else(|| Problem::Missing(NAME.into()))
}

fn text(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: the library hands zero-terminated texts that live at least until its next call
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

fn chars(c: &[c_char]) -> String {
    let b: Vec<u8> = c.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8_lossy(&b).into_owned()
}

fn cstring(s: &str) -> Result<CString, Problem> {
    CString::new(s).map_err(|_| Problem::Request(format!("{s:?}: ungültiger Pfad")))
}

/// Judge a result code of the library.
fn check(api: &Api, r: c_int) -> Result<c_int, Problem> {
    match r {
        0.. => Ok(r),
        // could not claim the interface, could not lock the device, camera busy
        -53 | -60 | -110 => Err(Problem::Busy),
        // no device at the port, no camera there any more
        -52 | -105 => Err(Problem::Gone),
        -112 => Err(Problem::Stopped),
        // not supported, no such folder, no such file, corrupted data
        -6 | -107 | -108 | -102 => Err(Problem::Request(text(unsafe { (api.gp_result_as_string)(r) }))),
        // SAFETY: returns a constant text for every code
        _ => Err(Problem::Other(text(unsafe { (api.gp_result_as_string)(r) }))),
    }
}

/// A list of the library.
struct List(&'static Api, Ptr);

impl List {
    fn new(api: &'static Api) -> Result<List, Problem> {
        let mut p = std::ptr::null_mut();
        // SAFETY: gives a new list, freed in drop
        check(api, unsafe { (api.gp_list_new)(&mut p) })?;
        Ok(List(api, p))
    }

    /// Names and values.
    fn items(&self) -> Vec<(String, String)> {
        // SAFETY: indices below the count; the texts are copied at once
        unsafe {
            (0..(self.0.gp_list_count)(self.1).max(0))
                .map(|i| {
                    let (mut n, mut v) = (std::ptr::null(), std::ptr::null());
                    (self.0.gp_list_get_name)(self.1, i, &mut n);
                    (self.0.gp_list_get_value)(self.1, i, &mut v);
                    (text(n), text(v))
                })
                .collect()
        }
    }
}

impl Drop for List {
    fn drop(&mut self) {
        // SAFETY: made in new
        unsafe { (self.0.gp_list_free)(self.1) };
    }
}

/// The ports of the system at this moment.
struct Ports(&'static Api, Ptr);

impl Ports {
    fn new(api: &'static Api) -> Result<Ports, Problem> {
        let mut p = std::ptr::null_mut();
        // SAFETY: gives a new list, freed in drop
        check(api, unsafe { (api.gp_port_info_list_new)(&mut p) })?;
        let ports = Ports(api, p);
        // SAFETY: the list was made above
        check(api, unsafe { (api.gp_port_info_list_load)(p) })?;
        Ok(ports)
    }
}

impl Drop for Ports {
    fn drop(&mut self) {
        // SAFETY: made in new
        unsafe { (self.0.gp_port_info_list_free)(self.1) };
    }
}

/// The library's context: carries the words of an error out of it.
struct Context {
    api: &'static Api,
    ptr: Ptr,
    talk: Box<Talk>,
}

#[derive(Default)]
struct Talk {
    error: std::cell::RefCell<String>,
}

unsafe extern "C" fn on_error(_: Ptr, m: *const c_char, talk: Ptr) {
    // SAFETY: the Talk of the context, alive as long as the context
    *unsafe { &*(talk as *const Talk) }.error.borrow_mut() = text(m);
}

impl Context {
    fn new(api: &'static Api) -> Context {
        let talk = Box::<Talk>::default();
        let data = &*talk as *const Talk as Ptr;
        // SAFETY: the callback gets the boxed Talk, which outlives the context
        let ptr = unsafe {
            let ptr = (api.gp_context_new)();
            (api.gp_context_set_error_func)(ptr, Some(on_error), data);
            ptr
        };
        Context { api, ptr, talk }
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: made in new
        unsafe { (self.api.gp_context_unref)(self.ptr) };
    }
}

/// The camera models the library knows, read once (it opens a hundred driver files for that).
struct Models(Ptr);
// SAFETY: only used under the lock in `Gphoto`
unsafe impl Send for Models {}

#[derive(Default)]
struct Search {
    models: Option<Models>,
    /// the USB devices at the last look, and how often it was the same since
    seen: Vec<String>,
    same: u32,
    found: Vec<Found>,
}

/// libgphoto2. One lock for everything that touches the library's global parts (finding and opening).
#[derive(Default)]
pub struct Gphoto {
    search: Mutex<Search>,
}

/// USB port of a test: other kinds of ports (a folder, a serial line) are taken in only there.
fn accepted(port: &str) -> bool {
    port.starts_with("usb:") || (port.starts_with("disk:") && std::env::var_os("GRAINEO_GPHOTO_DISK").is_some())
}

/// What the kernel knows about the USB device at `usb:BBB,DDD`.
#[derive(Default)]
struct UsbFacts {
    vendor: String,
    product: String,
    serial: String,
    label: String,
}

/// Every USB device with its place, and the facts of the one at `port`. Reads only files of the kernel.
fn usb_devices() -> Vec<(String, std::path::PathBuf)> {
    let mut v: Vec<(String, std::path::PathBuf)> = std::fs::read_dir("/sys/bus/usb/devices")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let n = |f: &str| std::fs::read_to_string(p.join(f)).ok()?.trim().parse::<u32>().ok();
            Some((format!("usb:{:03},{:03}", n("busnum")?, n("devnum")?), p))
        })
        .collect();
    v.sort();
    v
}

fn facts(dir: &Path) -> UsbFacts {
    let t = |f: &str| std::fs::read_to_string(dir.join(f)).map(|s| s.trim().to_string()).unwrap_or_default();
    UsbFacts { vendor: t("idVendor"), product: t("idProduct"), serial: t("serial"), label: t("product") }
}

/// May this user open the device behind the port?
fn may_open(port: &str) -> bool {
    let Some((bus, dev)) = port.strip_prefix("usb:").and_then(|p| p.split_once(',')) else { return true };
    let Ok(node) = CString::new(format!("/dev/bus/usb/{bus}/{dev}")) else { return true };
    // SAFETY: plain system call with a zero-terminated path; a node that is not there counts as "gone", not "denied"
    unsafe { libc::access(node.as_ptr(), libc::F_OK) != 0 || libc::access(node.as_ptr(), libc::R_OK | libc::W_OK) == 0 }
}

impl Search {
    /// The library's list of models, read on first use.
    fn models(&mut self, api: &'static Api, ctx: &Context) -> Result<Ptr, Problem> {
        if let Some(m) = &self.models {
            return Ok(m.0);
        }
        let mut p = std::ptr::null_mut();
        // SAFETY: gives a new list, kept until the program ends
        unsafe {
            check(api, (api.gp_abilities_list_new)(&mut p))?;
            check(api, (api.gp_abilities_list_load)(p, ctx.ptr))?;
        }
        self.models = Some(Models(p));
        Ok(p)
    }
}

impl Backend for Gphoto {
    fn detect(&self) -> Result<Vec<Found>, Problem> {
        let api = api()?;
        let mut s = self.search.lock().unwrap_or_else(|e| e.into_inner());
        let usb = usb_devices();
        let seen: Vec<String> = usb.iter().map(|(p, _)| p.clone()).collect();
        // nothing plugged in or out: the last answer holds (looked at a second time, some cameras need a moment)
        if s.models.is_some() && s.seen == seen {
            s.same += 1;
            if s.same > 2 && !s.found.iter().any(|f| f.port.starts_with("disk:")) {
                return Ok(s.found.clone());
            }
        } else {
            s.same = 0;
        }
        let ctx = Context::new(api);
        let models = s.models(api, &ctx)?;
        let ports = Ports::new(api)?;
        let list = List::new(api)?;
        // SAFETY: all handles were made above
        check(api, unsafe { (api.gp_abilities_list_detect)(models, ports.1, list.1, ctx.ptr) })?;
        let mut found: Vec<Found> = Vec::new();
        for (model, port) in list.items() {
            // the general entry "usb:" stands beside the one with bus and device
            if !accepted(&port) || port == "usb:" {
                continue;
            }
            let f = usb.iter().find(|(p, _)| *p == port).map(|(_, d)| facts(d)).unwrap_or_default();
            // the library names a camera it knows only by its class "USB PTP Class Camera"
            let name = if (model.contains(" Class ") || model.is_empty()) && !f.label.is_empty() { f.label.clone() } else { model.clone() };
            let base = if f.vendor.is_empty() { format!("{model}-{port}") } else { format!("{}{}-{}", f.vendor, f.product, f.serial) };
            let base: String = base.trim_end_matches('-').chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
            // two cameras of a model without serial numbers
            let mut id = base.clone();
            let mut n = 2;
            while found.iter().any(|x| x.id == id) {
                id = format!("{base}-{n}");
                n += 1;
            }
            found.push(Found { id, name, port: format!("{port}\n{model}") });
        }
        s.seen = seen;
        s.found = found.clone();
        Ok(found)
    }

    fn open(&self, camera: &Found) -> Result<Box<dyn Session>, Problem> {
        let api = api()?;
        let (port, model) = camera.port.split_once('\n').unwrap_or((&camera.port, ""));
        let mut s = self.search.lock().unwrap_or_else(|e| e.into_inner());
        let ctx = Context::new(api);
        let models = s.models(api, &ctx)?;
        let ports = Ports::new(api)?;
        let (c_port, c_model) = (cstring(port)?, cstring(model)?);
        let mut cam = std::ptr::null_mut();
        // SAFETY: indices come from the lists they are used with; the camera copies abilities and port
        unsafe {
            let at = (api.gp_port_info_list_lookup_path)(ports.1, c_port.as_ptr());
            if at < 0 {
                return Err(Problem::Gone);
            }
            let mut info = std::ptr::null_mut();
            check(api, (api.gp_port_info_list_get_info)(ports.1, at, &mut info))?;
            let m = check(api, (api.gp_abilities_list_lookup_model)(models, c_model.as_ptr()))?;
            let mut abilities: Abilities = std::mem::zeroed();
            check(api, (api.gp_abilities_list_get_abilities)(models, m, &mut abilities))?;
            check(api, (api.gp_camera_new)(&mut cam))?;
            // Fujifilm cameras list the partial read among their abilities but do not take it well
            let parts = !model.starts_with("Fuji") && !tests_whole();
            let device = Device { api, cam, ctx, parts, sizes: Default::default(), edges: None };
            check(api, (api.gp_camera_set_abilities)(cam, abilities))?;
            check(api, (api.gp_camera_set_port_info)(cam, info))?;
            match check(api, (api.gp_camera_init)(cam, device.ctx.ptr)) {
                Ok(_) => Ok(Box::new(device)),
                Err(Problem::Other(_) | Problem::Request(_)) if !may_open(port) => Err(Problem::Denied),
                Err(p) => Err(device.explain(p)),
            }
        }
    }
}

/// An open camera.
struct Device {
    api: &'static Api,
    cam: Ptr,
    ctx: Context,
    /// the camera reads parts of a file (until it says otherwise)
    parts: bool,
    /// sizes from the list, by handle
    sizes: std::collections::HashMap<String, u64>,
    /// start and end of the last file that came as a whole
    edges: Option<Edges>,
}

/// Start and end of a file: what the checks ask for, without getting a whole file again and again.
#[derive(Default)]
struct Edges {
    handle: String,
    first: Vec<u8>,
    last: Vec<u8>,
    size: u64,
}

impl Edges {
    fn add(&mut self, b: &[u8]) {
        self.first.extend_from_slice(&b[..b.len().min(EDGE - self.first.len())]);
        self.last.extend_from_slice(&b[b.len().saturating_sub(EDGE)..]);
        self.last.drain(..self.last.len().saturating_sub(EDGE));
        self.size += b.len() as u64;
    }

    fn part(&self, offset: u64, len: u64) -> Option<Vec<u8>> {
        let len = len.min(self.size.saturating_sub(offset));
        let cut = |v: &[u8], at: u64| v.get(at as usize..(at + len) as usize).map(<[u8]>::to_vec);
        cut(&self.first, offset).or_else(|| cut(&self.last, offset.checked_sub(self.size - self.last.len() as u64)?))
    }
}

/// Tests: behave as if the camera could not read parts.
fn tests_whole() -> bool {
    cfg!(test) && std::env::var_os("GRAINEO_GPHOTO_WHOLE").is_some()
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: made in open; ending the session gives the device back to other programs
        unsafe {
            (self.api.gp_camera_exit)(self.cam, self.ctx.ptr);
            (self.api.gp_camera_unref)(self.cam);
        }
    }
}

/// Where the pieces of a file go.
struct Sink<'a>(&'a mut dyn FnMut(&[u8]));

unsafe extern "C" fn on_write(sink: Ptr, data: *mut u8, len: *mut u64) -> c_int {
    // SAFETY: the Sink of the running gp_camera_file_get; the library hands `len` readable bytes
    let (s, b) = unsafe { (&mut *(sink as *mut Sink), std::slice::from_raw_parts(data, *len as usize)) };
    // a panic must not pass through the library
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (s.0)(b))) {
        Ok(()) => 0,
        Err(_) => -1,
    }
}

impl Device {
    /// The words the library found for an error instead of its general text.
    fn explain(&self, p: Problem) -> Problem {
        let m = std::mem::take(&mut *self.ctx.talk.error.borrow_mut());
        match p {
            Problem::Other(_) if !m.trim().is_empty() => Problem::Other(m.trim().lines().next().unwrap_or_default().to_string()),
            p => p,
        }
    }

    fn check(&self, r: c_int) -> Result<c_int, Problem> {
        check(self.api, r).map_err(|p| self.explain(p))
    }

    fn names(&self, folder: &CStr, f: unsafe extern "C" fn(Ptr, *const c_char, Ptr, Ptr) -> c_int) -> Result<Vec<String>, Problem> {
        let l = List::new(self.api)?;
        // SAFETY: camera and context of this session, a list made above
        self.check(unsafe { f(self.cam, folder.as_ptr(), l.1, self.ctx.ptr) })?;
        Ok(l.items().into_iter().map(|(n, _)| n).collect())
    }

    /// Read at most `len` bytes from `offset`; fewer or none at the end.
    fn part(&self, folder: &CStr, name: &CStr, offset: u64, len: u64) -> Result<Vec<u8>, Problem> {
        let mut buf = vec![0u8; len as usize];
        let mut n = len;
        // SAFETY: the library writes at most the `n` bytes named
        let r = unsafe { (self.api.gp_camera_file_read)(self.cam, folder.as_ptr(), name.as_ptr(), TYPE_NORMAL, offset, buf.as_mut_ptr() as *mut c_char, &mut n, self.ctx.ptr) };
        self.check(r)?;
        buf.truncate(n.min(len) as usize);
        Ok(buf)
    }

    /// Can this file be read in parts? (Offsets beyond 4 GB are more than most cameras take.)
    fn in_parts(&self, handle: &str) -> bool {
        self.parts && self.sizes.get(handle).is_some_and(|&s| s > 0 && s <= u32::MAX as u64)
    }

    /// Get a file in one go. It always runs to its end, also when nobody wants the rest any more: a transfer broken off
    /// leaves many cameras in a state only the switch gets them out of.
    fn whole(&mut self, handle: &str, on: OnData) -> Result<(), Problem> {
        let (folder, name) = split(handle)?;
        let mut edges = Edges { handle: handle.to_string(), ..Default::default() };
        let mut wanted = true;
        let mut take = |b: &[u8]| {
            edges.add(b);
            wanted = wanted && on(b);
        };
        let mut sink = Sink(&mut take);
        let mut handler = Handler { size: None, read: None, write: Some(on_write) };
        let mut file = std::ptr::null_mut();
        // SAFETY: handler and sink live until the file object is given back below
        let r = unsafe {
            check(self.api, (self.api.gp_file_new_from_handler)(&mut file, &mut handler, &mut sink as *mut Sink as Ptr))?;
            let r = (self.api.gp_camera_file_get)(self.cam, folder.as_ptr(), name.as_ptr(), TYPE_NORMAL, file, self.ctx.ptr);
            (self.api.gp_file_unref)(file);
            r
        };
        self.check(r)?;
        self.edges = Some(edges);
        if wanted {
            Ok(())
        } else {
            Err(Problem::Stopped)
        }
    }
}

/// Folder and name of a file from its path.
fn split(handle: &str) -> Result<(CString, CString), Problem> {
    let (folder, name) = handle.rsplit_once('/').ok_or_else(|| Problem::Request(format!("{handle}: ungültiger Pfad")))?;
    Ok((cstring(if folder.is_empty() { "/" } else { folder })?, cstring(name)?))
}

impl Session for Device {
    fn list(&mut self, on: OnListed) -> Result<(), Problem> {
        // first the names (quick), then size and date of each file (one question to the camera per file)
        let mut files: Vec<String> = Vec::new();
        let mut todo = vec![(String::new(), 0)];
        while let Some((folder, depth)) = todo.pop() {
            let c = cstring(if folder.is_empty() { "/" } else { &folder })?;
            files.extend(self.names(&c, self.api.gp_camera_folder_list_files)?.into_iter().map(|n| format!("{folder}/{n}")));
            if depth < 32 {
                todo.extend(self.names(&c, self.api.gp_camera_folder_list_folders)?.into_iter().map(|n| (format!("{folder}/{n}"), depth + 1)));
            }
            if !on(Vec::new(), 0) {
                return Err(Problem::Stopped);
            }
        }
        files.retain(|f| crate::format_from_extension(f).is_some());
        let total = files.len().max(1);
        for (i, path) in files.into_iter().enumerate() {
            let (folder, name) = split(&path)?;
            // SAFETY: plain numbers and texts, all zero is valid; filled by the call
            let mut info: Info = unsafe { std::mem::zeroed() };
            let r = unsafe { (self.api.gp_camera_file_get_info)(self.cam, folder.as_ptr(), name.as_ptr(), &mut info, self.ctx.ptr) };
            match self.check(r) {
                Ok(_) => {}
                Err(Problem::Request(_)) => continue,
                Err(p) => return Err(p),
            }
            let size = if info.file.fields & FIELD_SIZE != 0 { info.file.size } else { 0 };
            let created = (info.file.fields & FIELD_MTIME != 0 && info.file.mtime > 0).then(|| {
                let z = crate::platform::local_time(info.file.mtime as i64);
                format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", z.year, z.month, z.tag, z.hour, z.minute, z.second)
            });
            self.sizes.insert(path.clone(), size);
            let file = SourceFile { rel: path.trim_start_matches('/').to_string(), size, created };
            if !on(vec![Listed { file, handle: path }], ((i + 1) * 100 / total) as u32) {
                return Err(Problem::Stopped);
            }
        }
        Ok(())
    }

    fn storages(&mut self) -> Option<Vec<Storage>> {
        let (mut p, mut n): (*mut StorageInfo, c_int) = (std::ptr::null_mut(), 0);
        // SAFETY: the call gives an array of `n` entries made with malloc, freed here
        unsafe {
            check(self.api, (self.api.gp_camera_get_storageinfo)(self.cam, &mut p, &mut n, self.ctx.ptr)).ok()?;
            let list = if p.is_null() { &[][..] } else { std::slice::from_raw_parts(p, n.max(0) as usize) };
            let out = list.iter().map(|s| Storage { id: 0, kind: s.kind as u16, description: chars(&s.description), label: chars(&s.label), capacity: s.capacity_kb.saturating_mul(1024), free: s.free_kb.saturating_mul(1024) }).collect();
            libc::free(p as Ptr);
            Some(out)
        }
    }

    fn read(&mut self, handle: &str, offset: u64, len: u64) -> Result<Vec<u8>, Problem> {
        if self.in_parts(handle) {
            let (folder, name) = split(handle)?;
            let mut out = Vec::with_capacity(len as usize);
            loop {
                let want = (len - out.len() as u64).min(PIECE);
                match self.part(&folder, &name, offset + out.len() as u64, want) {
                    Err(Problem::Request(_)) if out.is_empty() => {
                        self.parts = false;
                        break;
                    }
                    Err(p) => return Err(p),
                    Ok(b) => {
                        out.extend_from_slice(&b);
                        if b.is_empty() || out.len() as u64 >= len {
                            return Ok(out);
                        }
                    }
                }
            }
        }
        let kept = |e: &Option<Edges>| e.as_ref().filter(|e| e.handle == handle).and_then(|e| e.part(offset, len));
        if let Some(b) = kept(&self.edges) {
            return Ok(b);
        }
        let (mut out, mut at, end) = (Vec::new(), 0u64, offset + len);
        self.whole(handle, &mut |b| {
            let from = offset.saturating_sub(at).min(b.len() as u64) as usize;
            let to = end.saturating_sub(at).min(b.len() as u64) as usize;
            if from < to {
                out.extend_from_slice(&b[from..to]);
            }
            at += b.len() as u64;
            true
        })?;
        Ok(out)
    }

    fn quick_parts(&self) -> bool {
        self.parts
    }

    fn fetch(&mut self, handle: &str, on: OnData) -> Result<(), Problem> {
        if self.in_parts(handle) {
            let (folder, name) = split(handle)?;
            let size = self.sizes.get(handle).copied().unwrap_or(0);
            let mut at = 0u64;
            while at < size {
                match self.part(&folder, &name, at, (size - at).min(PIECE)) {
                    Err(Problem::Request(_)) if at == 0 => {
                        self.parts = false;
                        return self.whole(handle, on);
                    }
                    Err(p) => return Err(p),
                    // shorter than announced: the caller compares the size
                    Ok(b) if b.is_empty() => return Ok(()),
                    Ok(b) => {
                        at += b.len() as u64;
                        if !on(&b) {
                            return Err(Problem::Stopped);
                        }
                    }
                }
            }
            return Ok(());
        }
        self.whole(handle, on)
    }

    fn thumbnail(&mut self, handle: &str) -> Result<Vec<u8>, Problem> {
        let (folder, name) = split(handle)?;
        let mut file = std::ptr::null_mut();
        // SAFETY: the data belong to the file object and are copied before it is given back
        unsafe {
            check(self.api, (self.api.gp_file_new)(&mut file))?;
            let r = (self.api.gp_camera_file_get)(self.cam, folder.as_ptr(), name.as_ptr(), TYPE_PREVIEW, file, self.ctx.ptr);
            let (mut p, mut n) = (std::ptr::null(), 0);
            let data = self.check(r).and_then(|_| check(self.api, (self.api.gp_file_get_data_and_size)(file, &mut p, &mut n)));
            let out = data.map(|_| if p.is_null() { Vec::new() } else { std::slice::from_raw_parts(p as *const u8, n as usize).to_vec() });
            (self.api.gp_file_unref)(file);
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cameras::Browser;
    use crate::import_source as isrc;
    use std::mem::{offset_of, size_of};
    use std::time::{Duration, Instant};

    /// Sizes and places as the C compiler gives them for the headers of libgphoto2 2.5.27 and 2.5.34 (64-bit Linux).
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn structures_match_the_headers() {
        assert_eq!((size_of::<Abilities>(), offset_of!(Abilities, usb), offset_of!(Abilities, device_type)), (2504, 404, 2472));
        assert_eq!((size_of::<Info>(), offset_of!(Info, file), offset_of!(Info, audio)), (272, 88, 192));
        assert_eq!((size_of::<FileInfo>(), offset_of!(FileInfo, size), offset_of!(FileInfo, mtime)), (104, 8, 96));
        assert_eq!((size_of::<StorageInfo>(), offset_of!(StorageInfo, kind), offset_of!(StorageInfo, capacity_kb)), (808, 772, 784));
        assert_eq!(size_of::<Handler>(), 24);
    }

    #[test]
    fn edges_answer_what_the_checks_ask() {
        let data: Vec<u8> = (0..200_000u32).map(|i| (i ^ (i >> 7)) as u8).collect();
        let mut e = Edges::default();
        data.chunks(7001).for_each(|c| e.add(c));
        assert_eq!(e.part(0, 65536).unwrap(), data[..65536]);
        assert_eq!(e.part(200_000 - 65536, 65536).unwrap(), data[200_000 - 65536..]);
        assert_eq!(e.part(100_000, 10), None, "the middle is not kept");
        let mut small = Edges::default();
        small.add(&data[..100]);
        assert_eq!(small.part(0, 65536).unwrap(), data[..100]);
    }

    /// The whole way with a camera libgphoto2 simulates over the folder `GRAINEO_GPHOTO_TEST_DIR`: found, listed, read
    /// in parts, downloaded, thumbnail (with `GRAINEO_GPHOTO_DISK=1` its "Directory Browse" driver, otherwise a library built with
    /// `--enable-vusb`, whose virtual camera speaks PTP; `GRAINEO_GPHOTO_WHOLE=1`: without partial reads).
    #[test]
    #[ignore = "needs libgphoto2 and a simulated camera"]
    fn simulated_camera_end_to_end() {
        let root = std::path::PathBuf::from(std::env::var_os("GRAINEO_GPHOTO_TEST_DIR").expect("GRAINEO_GPHOTO_TEST_DIR"));
        let b = Browser::start(Box::new(|| {})).unwrap();
        let wait = |what: &str, f: &dyn Fn() -> bool| {
            let t = Instant::now();
            while !f() {
                assert!(t.elapsed() < Duration::from_secs(30), "{what}: {:?} {:?}", b.missing(), b.rows().iter().map(|r| (r.id.clone(), r.state.clone())).collect::<Vec<_>>());
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        wait("found", &|| !b.rows().is_empty());
        let row = b.rows().remove(0);
        println!("camera {} ({})", row.name, row.id);
        let src = b.open(&row.id);
        wait("ready", &|| src.connected());
        let list = isrc::list(&*src).unwrap();
        println!("{} photos: {:?}", list.len(), list.iter().take(3).collect::<Vec<_>>());
        assert!(!list.is_empty());
        let out = std::env::temp_dir().join(format!("graineo-gphoto-{}", std::process::id()));
        std::fs::create_dir_all(&out).unwrap();
        let (mut thumbs, mut upright) = (0, 0);
        for (i, k) in list.iter().enumerate() {
            let rel = isrc::parts(&k.path).unwrap().1;
            // the path below the storage is the one below the folder
            let on_disk = (0..rel.matches('/').count() + 1).map(|n| root.join(rel.splitn(n + 1, '/').last().unwrap())).find(|p| p.is_file()).unwrap_or_else(|| panic!("{rel} not below {root:?}"));
            let want = std::fs::read(&on_disk).unwrap();
            assert_eq!(k.size, want.len() as u64, "{rel}");
            assert!(k.capture.is_some(), "{rel}: date");
            let (a, n) = (want.len() / 3, (want.len() / 2).min(100_000));
            assert!(src.read_range(&rel, a as u64, n as u64).unwrap() == want[a..a + n], "{rel}: part");
            let (p, _) = isrc::fetch_verified(&*src, k, &out, &format!("{i}.{}", k.format), &mut |_| {}).unwrap();
            assert!(std::fs::read(p).unwrap() == want, "{rel}: whole file");
            if let Some(t) = src.thumbnail(&rel, 512) {
                thumbs += 1;
                upright += usize::from(t.height() > t.width());
            }
        }
        println!("{thumbs} thumbnails, {upright} upright");
        // the camera is free again as soon as the window is closed
        drop(b);
        std::fs::remove_dir_all(&out).unwrap();
    }
}
