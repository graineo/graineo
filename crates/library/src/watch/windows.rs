//! Windows: `ReadDirectoryChangesW` on every root folder (recursive), all of them on one completion port that a
//! single background thread waits on. Dropping the watcher posts a stop packet; the thread cancels the open
//! requests, waits for their completions (the buffers stay alive until then) and closes the folders.
//!
//! When the system could not keep the changes of a folder (its buffer overflowed) the root folder itself is
//! reported: "anything below may have changed".

use super::{report, report_lost, Buffer, Reported};
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_NOTIFY_ENUM_DIR, ERROR_OPERATION_ABORTED, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::{CancelIoEx, CreateIoCompletionPort, GetQueuedCompletionStatus, PostQueuedCompletionStatus, OVERLAPPED};

/// Names created, removed and renamed (files and folders) and files written.
const CHANGES: u32 = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE;
/// Bytes of change records per root folder (64 KiB: the most a network redirector accepts, and plenty locally).
const RECORD_BYTES: usize = 64 * 1024;
/// Completion key of the stop packet (the others are indices into the roots).
const STOP: usize = usize::MAX;
const INFINITE: u32 = u32::MAX;

/// One watched root folder; only the watch thread touches it.
struct Root {
    path: PathBuf,
    dir: HANDLE,
    /// boxed: the system keeps its address while a request is open
    io: Box<OVERLAPPED>,
    /// change records, `u32` for the alignment the system asks for
    records: Vec<u32>,
    /// a request is open (its completion will arrive at the port)
    pending: bool,
}

// SAFETY: the folder handle and the request state are moved to the watch thread once and only used there.
unsafe impl Send for Root {}

impl Root {
    fn open(path: &Path) -> Option<Root> {
        let name: Vec<u16> = crate::safe_replace_sys::win::verbatim(path).as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        // SAFETY: NUL-terminated UTF-16 path; a folder opens only with FILE_FLAG_BACKUP_SEMANTICS. Sharing everything
        // lets other programs rename, write and delete below the folder (and delete or rename the folder itself).
        let dir = unsafe {
            CreateFileW(name.as_ptr(), FILE_LIST_DIRECTORY, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED, std::ptr::null_mut())
        };
        if dir == INVALID_HANDLE_VALUE || dir.is_null() {
            return None;
        }
        // SAFETY: an all-zero OVERLAPPED is its valid initial state
        Some(Root { path: path.to_path_buf(), dir, io: Box::new(unsafe { std::mem::zeroed() }), records: vec![0u32; RECORD_BYTES / 4], pending: false })
    }

    /// Ask for the next changes; `false`: the folder cannot be watched (any more).
    fn arm(&mut self) -> bool {
        // SAFETY: the handle is open; `io` and `records` live on the heap at a fixed address and are neither freed
        // nor reused before the completion of this request has been taken from the port (`pending`).
        let ok = unsafe {
            *self.io = std::mem::zeroed();
            ReadDirectoryChangesW(self.dir, self.records.as_mut_ptr().cast(), (self.records.len() * 4) as u32, 1, CHANGES, std::ptr::null_mut(), &mut *self.io, None)
        };
        self.pending = ok != 0;
        self.pending
    }

    /// Report the paths of `bytes` of change records (FILE_NOTIFY_INFORMATION: offset of the next record, action,
    /// name length in bytes, UTF-16 name relative to the root).
    fn report_records(&self, bytes: usize, buffer: &Buffer) {
        let bytes = bytes.min(self.records.len() * 4);
        // SAFETY: `records` holds at least `bytes` initialised bytes
        let data = unsafe { std::slice::from_raw_parts(self.records.as_ptr().cast::<u8>(), bytes) };
        let word = |at: usize| data.get(at..at + 4).map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]) as usize);
        let mut at = 0;
        while let (Some(next), Some(len)) = (word(at), word(at + 8)) {
            let Some(name) = data.get(at + 12..at + 12 + len) else { break };
            let name: Vec<u16> = name.chunks_exact(2).map(|c| u16::from_ne_bytes([c[0], c[1]])).collect();
            report(buffer, self.path.join(OsString::from_wide(&name)));
            if next == 0 {
                break;
            }
            at += next;
        }
    }
}

/// The completion port, shared by the watcher (stop packet) and its thread.
#[derive(Clone, Copy)]
struct Port(HANDLE);

// SAFETY: a completion port may be used from any thread.
unsafe impl Send for Port {}

/// Running watch over root folders.
pub struct Watcher {
    port: Port,
    thread: Option<sysdirs::thread::JoinHandle<()>>,
    buffer: Buffer,
}

impl Watcher {
    /// Watch `local_items` (existing local folders, not empty). The system offers no batching: `_latency` is unused,
    /// the caller collects the changes itself.
    pub fn start(local_items: &[PathBuf], _latency: f64) -> Option<Watcher> {
        // SAFETY: creates a new port (no file handle, no existing port)
        let port = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1) };
        if port.is_null() {
            return None;
        }
        let close = |roots: Vec<Root>| {
            // SAFETY: handles opened above with no request open yet
            unsafe {
                for r in &roots {
                    CloseHandle(r.dir);
                }
                CloseHandle(port);
            }
        };
        let mut roots: Vec<Root> = Vec::new();
        for p in local_items {
            let Some(root) = Root::open(p) else { continue };
            // SAFETY: both handles are open; the key is the index of the root
            if unsafe { CreateIoCompletionPort(root.dir, port, roots.len(), 0) }.is_null() {
                unsafe { CloseHandle(root.dir) };
                continue;
            }
            roots.push(root);
        }
        if roots.is_empty() {
            close(roots);
            return None;
        }
        let buffer: Buffer = Arc::new(Mutex::new(Reported::default()));
        let port = Port(port);
        // the thread asks for the changes itself (a request belongs to the thread that made it) and says when all
        // folders are watched: nothing that happens after `start` returns is missed
        let (armed, wait_armed) = std::sync::mpsc::channel::<()>();
        let roots = Arc::new(Mutex::new(Some(roots)));
        let thread = sysdirs::thread::spawn_named("watch", {
            let (buffer, roots) = (buffer.clone(), roots.clone());
            move || {
                let roots = roots.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
                run(port, roots, &buffer, armed)
            }
        });
        match thread {
            Ok(thread) => {
                let _ = wait_armed.recv();
                Some(Watcher { port, thread: Some(thread), buffer })
            }
            Err(_) => {
                close(roots.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default());
                None
            }
        }
    }

    /// What was reported since the last fetch.
    pub fn fetch(&self) -> Reported {
        std::mem::take(&mut *self.buffer.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Tests: `start` returns with all folders watched.
    #[cfg(test)]
    pub fn wait_ready(&self) {}
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // SAFETY: the port is open until the thread has ended
        unsafe { PostQueuedCompletionStatus(self.port.0, 0, STOP, std::ptr::null()) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        // SAFETY: the thread, the only other user, has ended
        unsafe { CloseHandle(self.port.0) };
    }
}

/// One packet from the port: `(completed without error, error code, bytes, key, belongs to a request)`.
fn next_packet(port: Port) -> (bool, u32, usize, usize, bool) {
    let (mut bytes, mut key, mut io) = (0u32, 0usize, std::ptr::null_mut::<OVERLAPPED>());
    // SAFETY: valid output variables; blocks until a packet arrives
    let ok = unsafe { GetQueuedCompletionStatus(port.0, &mut bytes, &mut key, &mut io, INFINITE) } != 0;
    let error = if ok { 0 } else { unsafe { GetLastError() } };
    (ok, error, bytes as usize, key, !io.is_null())
}

fn run(port: Port, mut roots: Vec<Root>, buffer: &Buffer, armed: std::sync::mpsc::Sender<()>) {
    pools::platform::background_priority();
    for r in &mut roots {
        if !r.arm() {
            eprintln!("watch: {} cannot be watched", r.path.display());
        }
    }
    let _ = armed.send(());
    loop {
        let (ok, error, bytes, key, request) = next_packet(port);
        if !request {
            // the stop packet, or the port failed
            if !ok || key == STOP {
                break;
            }
            continue;
        }
        let Some(root) = roots.get_mut(key) else { continue };
        root.pending = false;
        if ok && bytes > 0 {
            root.report_records(bytes, buffer);
        } else if error == ERROR_OPERATION_ABORTED {
            continue;
        } else {
            // more changes than the buffer holds (no bytes, or ERROR_NOTIFY_ENUM_DIR), or the folder is gone:
            // everything below the root may have changed
            report_lost(buffer, root.path.clone());
            if !ok && error != ERROR_NOTIFY_ENUM_DIR {
                eprintln!("watch: {} is no longer watched (error {error})", root.path.display());
                continue;
            }
        }
        if !root.arm() {
            report_lost(buffer, root.path.clone());
            eprintln!("watch: {} is no longer watched", root.path.display());
        }
    }
    // end: cancel the open requests and take their completions, only then the buffers may go
    for r in roots.iter().filter(|r| r.pending) {
        // SAFETY: open handle; cancels the one request of this folder
        unsafe { CancelIoEx(r.dir, std::ptr::null()) };
    }
    while roots.iter().any(|r| r.pending) {
        let (ok, _, _, key, request) = next_packet(port);
        if request {
            if let Some(r) = roots.get_mut(key) {
                r.pending = false;
            }
        } else if !ok {
            // the port failed: the requests end when the folders close; their buffers must outlive them
            std::mem::forget(std::mem::take(&mut roots));
            return;
        }
    }
    for r in &roots {
        // SAFETY: opened in `Root::open`, no request open
        unsafe { CloseHandle(r.dir) };
    }
}
