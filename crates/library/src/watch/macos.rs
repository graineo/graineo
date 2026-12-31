//! macOS: FSEvents stream over all watched folders (per-file events, batched by the system with the given latency).

use super::{Buffer, Reported};
use std::ffi::{c_void, CString};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

mod ffi {
    use std::ffi::c_void;
    pub type Callback = extern "C" fn(*const c_void, *mut c_void, usize, *mut c_void, *const u32, *const u64);
    #[repr(C)]
    pub struct Context {
        pub version: isize,
        pub info: *mut c_void,
        pub retain: *const c_void,
        pub release: *const c_void,
        pub copy_description: *const c_void,
    }
    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        pub fn FSEventStreamCreate(alloc: *const c_void, cb: Callback, ctx: *const Context, paths: *const c_void, since: u64, latency: f64, flags: u32) -> *mut c_void;
        pub fn FSEventStreamSetDispatchQueue(s: *mut c_void, q: *mut c_void);
        pub fn FSEventStreamStart(s: *mut c_void) -> u8;
        pub fn FSEventStreamStop(s: *mut c_void);
        pub fn FSEventStreamInvalidate(s: *mut c_void);
        pub fn FSEventStreamRelease(s: *mut c_void);
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        pub fn CFStringCreateWithCString(alloc: *const c_void, s: *const i8, enc: u32) -> *const c_void;
        pub fn CFArrayCreate(alloc: *const c_void, values: *const *const c_void, n: isize, cb: *const c_void) -> *const c_void;
        pub fn CFRelease(p: *const c_void);
        pub static kCFTypeArrayCallBacks: c_void;
    }
    extern "C" {
        pub fn dispatch_queue_create(label: *const i8, attr: *const c_void) -> *mut c_void;
        pub fn dispatch_release(obj: *mut c_void);
    }
}

/// Running FSEvents stream.
pub struct Watcher {
    stream: *mut c_void,
    buffer: Buffer,
}

// SAFETY: the stream handle is only used from `Drop` (stop, invalidate, release); the buffer is an `Arc<Mutex>`.
unsafe impl Send for Watcher {}

/// The stream's `info` pointer is a strong `Arc` reference to the buffer (`Arc::into_raw`): FSEvents retains it
/// through [`retain`] and releases it through [`release`], so the buffer lives as long as any callback may run –
/// also after the `Watcher` was dropped while a callback is on the dispatch queue.
extern "C" fn callback(_s: *const c_void, info: *mut c_void, n: usize, paths: *mut c_void, flags: *const u32, _ids: *const u64) {
    if info.is_null() || paths.is_null() {
        return;
    }
    // SAFETY: `info` came from `Arc::into_raw` of the buffer and is kept alive by the stream (see above).
    let buffer = unsafe { &*(info as *const Mutex<Reported>) };
    let paths = paths as *const *const i8;
    // never panic in a C callback (a poisoned lock only means an earlier panic elsewhere)
    let mut v = buffer.lock().unwrap_or_else(|e| e.into_inner());
    for i in 0..n {
        // SAFETY: FSEvents passes `n` valid NUL-terminated C strings.
        let p = unsafe { *paths.add(i) };
        if p.is_null() {
            continue;
        }
        let c = unsafe { std::ffi::CStr::from_ptr(p) };
        v.paths.push(PathBuf::from(c.to_string_lossy().into_owned()));
        // kFSEventStreamEventFlagMustScanSubDirs. SAFETY: `flags` holds one entry per path.
        v.incomplete |= !flags.is_null() && unsafe { *flags.add(i) } & 0x1 != 0;
    }
}

extern "C" fn retain(info: *const c_void) -> *const c_void {
    if !info.is_null() {
        // SAFETY: `info` is a pointer from `Arc::into_raw` with at least one strong count (the stream's own)
        unsafe { Arc::increment_strong_count(info as *const Mutex<Reported>) };
    }
    info
}

extern "C" fn release(info: *const c_void) {
    if !info.is_null() {
        // SAFETY: balances one `into_raw`/`retain`
        unsafe { Arc::decrement_strong_count(info as *const Mutex<Reported>) };
    }
}

impl Watcher {
    /// Watch `local_items` (existing local folders, not empty). `latency` in seconds (batching by macOS).
    pub fn start(local_items: &[PathBuf], latency: f64) -> Option<Watcher> {
        use ffi::*;
        let buffer: Buffer = Arc::new(Mutex::new(Reported::default()));
        // SAFETY: plain CoreFoundation/FSEvents calls with valid arguments; every created object is released here
        // or owned by the stream. `info` is a strong `Arc` reference that the stream retains and releases itself.
        unsafe {
            // a path that is no valid UTF-8 for CoreFoundation yields NULL – it is left out instead of retained
            let strs: Vec<*const c_void> = local_items
                .iter()
                .filter_map(|p| CString::new(p.as_os_str().as_encoded_bytes()).ok())
                .map(|c| CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), 0x0800_0100))
                .filter(|s| !s.is_null())
                .collect();
            if strs.is_empty() {
                return None;
            }
            let arr = CFArrayCreate(std::ptr::null(), strs.as_ptr(), strs.len() as isize, &kCFTypeArrayCallBacks as *const c_void);
            for s in &strs {
                CFRelease(*s);
            }
            if arr.is_null() {
                return None;
            }
            let info = Arc::into_raw(buffer.clone()) as *mut c_void;
            let ctx = Context { version: 0, info, retain: retain as *const c_void, release: release as *const c_void, copy_description: std::ptr::null() };
            // kFSEventStreamCreateFlagNoDefer (0x2) | FileEvents (0x10); since "now"
            let stream = FSEventStreamCreate(std::ptr::null(), callback, &ctx, arr, u64::MAX, latency, 0x2 | 0x10);
            CFRelease(arr);
            // the stream holds its own retained reference now (or none, if it was not created)
            release(info);
            if stream.is_null() {
                return None;
            }
            let q = dispatch_queue_create(c"graineo.fsevents".as_ptr(), std::ptr::null());
            FSEventStreamSetDispatchQueue(stream, q);
            // the stream retains the queue; our reference goes
            dispatch_release(q);
            if FSEventStreamStart(stream) == 0 {
                FSEventStreamInvalidate(stream);
                FSEventStreamRelease(stream);
                return None;
            }
            Some(Watcher { stream, buffer })
        }
    }

    /// What was reported since the last fetch.
    pub fn fetch(&self) -> Reported {
        std::mem::take(&mut *self.buffer.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // SAFETY: the stream was created and started in `start` and is released exactly once, here
        unsafe {
            ffi::FSEventStreamStop(self.stream);
            ffi::FSEventStreamInvalidate(self.stream);
            ffi::FSEventStreamRelease(self.stream);
        }
    }
}

impl Watcher {
    /// Tests: the stream runs as soon as it was started.
    #[cfg(test)]
    pub fn wait_ready(&self) {
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
}
