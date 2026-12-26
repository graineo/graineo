//! A disk that is slow for chosen threads: every read SQLite makes there takes [`slow_reads`] longer, as on a machine
//! that is out of memory, where each page has to come from an overloaded disk. "Fast in the test" says nothing about
//! that case: a statement that takes 40 ms warm held the library for minutes.

use rusqlite::ffi::{self, sqlite3_file, sqlite3_filename, sqlite3_int64, sqlite3_io_methods, sqlite3_vfs};
use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::{Duration, Instant};

thread_local! {
    static DELAY: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    static READS: Cell<u64> = const { Cell::new(0) };
}

/// Reads of this thread take `delay` longer from now on.
pub fn slow_reads(delay: Duration) {
    DELAY.with(|d| d.set(delay));
}

/// Pages this thread has read from disk since the last call.
pub fn take_reads() -> u64 {
    READS.with(|r| r.replace(0))
}

type Open = unsafe extern "C" fn(*mut sqlite3_vfs, sqlite3_filename, *mut sqlite3_file, c_int, *mut c_int) -> c_int;
type Read = unsafe extern "C" fn(*mut sqlite3_file, *mut c_void, c_int, sqlite3_int64) -> c_int;

static OPEN: OnceLock<Open> = OnceLock::new();
static READ: OnceLock<Read> = OnceLock::new();
/// original methods → copy with our read (addresses; never freed, there are a handful)
static METHODS: OnceLock<Mutex<HashMap<usize, usize>>> = OnceLock::new();

/// Put the slow disk in front of SQLite's own file access. Call before the first library is opened.
pub fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: the default file access is a valid static structure; the copy lives as long as the program
        unsafe {
            ffi::sqlite3_initialize();
            let own = ffi::sqlite3_vfs_find(std::ptr::null());
            let mut copy = std::ptr::read(own);
            OPEN.set(copy.xOpen.unwrap()).unwrap();
            copy.zName = c"slow-disk".as_ptr();
            copy.pNext = std::ptr::null_mut();
            copy.xOpen = Some(open);
            assert_eq!(ffi::sqlite3_vfs_register(Box::into_raw(Box::new(copy)), 1), ffi::SQLITE_OK);
        }
    });
}

unsafe extern "C" fn open(vfs: *mut sqlite3_vfs, name: sqlite3_filename, file: *mut sqlite3_file, flags: c_int, out: *mut c_int) -> c_int {
    // SAFETY: SQLite's own arguments, passed on; `pMethods` is set by the original when the file is open
    unsafe {
        let r = OPEN.get().unwrap()(vfs, name, file, flags, out);
        let own = (*file).pMethods;
        if !own.is_null() {
            let mut known = METHODS.get_or_init(Default::default).lock().unwrap();
            let slow = *known.entry(own as usize).or_insert_with(|| {
                let mut m: sqlite3_io_methods = std::ptr::read(own);
                let _ = READ.set(m.xRead.unwrap());
                m.xRead = Some(read);
                // no reading past us through a memory map
                m.iVersion = m.iVersion.min(2);
                Box::into_raw(Box::new(m)) as usize
            });
            (*file).pMethods = slow as *const sqlite3_io_methods;
        }
        r
    }
}

unsafe extern "C" fn read(file: *mut sqlite3_file, to: *mut c_void, n: c_int, at: sqlite3_int64) -> c_int {
    READS.with(|r| r.set(r.get() + 1));
    let d = DELAY.with(Cell::get);
    if !d.is_zero() {
        std::thread::sleep(d);
    }
    // SAFETY: SQLite's own arguments, passed on
    unsafe { READ.get().unwrap()(file, to, n, at) }
}

/// Tries to take the write lock of the library all the time without waiting, until [`LockProbe::longest`].
pub struct LockProbe {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<Duration>,
}

impl LockProbe {
    pub fn start(path: &std::path::Path) -> LockProbe {
        let (stop, path) = (Arc::new(AtomicBool::new(false)), path.to_path_buf());
        let s = stop.clone();
        let thread = std::thread::spawn(move || {
            let c = rusqlite::Connection::open(path).unwrap();
            c.busy_timeout(Duration::ZERO).unwrap();
            let (mut longest, mut since) = (Duration::ZERO, None::<Instant>);
            while !s.load(Ordering::Relaxed) {
                if c.execute_batch("BEGIN IMMEDIATE").is_ok() {
                    c.execute_batch("ROLLBACK").unwrap();
                    since = None;
                } else {
                    longest = longest.max(since.get_or_insert_with(Instant::now).elapsed());
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            longest
        });
        LockProbe { stop, thread }
    }

    /// The longest time the lock was taken by others without a gap.
    pub fn longest(self) -> Duration {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.join().unwrap()
    }
}
