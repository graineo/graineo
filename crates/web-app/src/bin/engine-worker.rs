//! The computing core of the browser version: the engine's side of [`engine::wire`].
//!
//! Runs as a `wasm32-wasip1-threads` module in the engine workers of the page (`demo/engine-worker.js`): the main loop
//! blocks until the interface worker hands over a frame ([`host::next`]), serves it like the desktop serves a job
//! ([`engine::wire::serve`]: worker thread of its lane, wasi-threads) and sends the results back ([`host::post`]).
//! Files are read with the engine's own calls – the worker's WASI layer turns them into requests to the I/O worker
//! (the folder the user chose, File System Access API).
//!
//! Natively the same loop reads length-prefixed frames from stdin and writes the answers to stdout (tests without a
//! browser).

use std::sync::Arc;

use engine::frame::{Frame, Transport};

#[cfg(target_arch = "wasm32")]
mod host {
    #[link(wasm_import_module = "graineo")]
    extern "C" {
        /// block until the interface wrote a frame; its length in bytes
        fn wait_frame() -> usize;
        /// copy the waiting frame (length of [`wait_frame`]) to `ptr` and free the buffer for the next one
        fn take_frame(ptr: *mut u8);
        /// send a frame to the interface (the host copies the bytes)
        fn post_frame(ptr: *const u8, len: usize);
        /// the live values the interface allocates (a `BigInt64Array` on a buffer both workers map, `Atomics`)
        fn cell_load(slot: u32) -> i64;
        fn cell_store(slot: u32, v: i64);
        fn cell_add(slot: u32, v: i64) -> i64;
        /// number of slots of that buffer
        fn cell_count() -> u32;
    }

    /// The core's side of [`engine::cell::Table`]: it reads and writes slots the interface allocated (cells the core
    /// makes itself stay local) and allocates only for values it mirrors to the interface (the installed Sigma base),
    /// from its own half of the slots ([`engine::cell::core_slots`]).
    pub struct Cells {
        free: std::sync::Mutex<Option<Vec<u32>>>,
    }

    impl Cells {
        pub const fn new() -> Self {
            Cells { free: std::sync::Mutex::new(None) }
        }
    }

    impl engine::cell::Table for Cells {
        fn load(&self, slot: u32) -> u64 {
            // SAFETY: host functions on numbers only
            unsafe { cell_load(slot) as u64 }
        }
        fn store(&self, slot: u32, v: u64) {
            unsafe { cell_store(slot, v as i64) }
        }
        fn fetch_add(&self, slot: u32, v: u64) -> u64 {
            unsafe { cell_add(slot, v as i64) as u64 }
        }
        fn alloc(&self) -> Option<u32> {
            None
        }
        fn alloc_mirror(&self) -> Option<u32> {
            let mut free = self.free.lock().unwrap_or_else(|e| e.into_inner());
            // SAFETY: host function on numbers only
            free.get_or_insert_with(|| engine::cell::core_slots(unsafe { cell_count() }).rev().collect()).pop()
        }
        fn free(&self, slot: u32) {
            unsafe { cell_store(slot, 0) };
            if let Some(free) = self.free.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                free.push(slot);
            }
        }
    }

    /// Slots of the shared table.
    pub fn count() -> u32 {
        // SAFETY: host function on numbers only
        unsafe { cell_count() }
    }

    /// Write a slot of the shared table.
    pub fn store(slot: u32, v: u64) {
        unsafe { cell_store(slot, v as i64) }
    }

    pub fn next() -> Option<Vec<u8>> {
        // SAFETY: the host writes exactly the announced length into the buffer
        unsafe {
            let n = wait_frame();
            let mut b = vec![0u8; n];
            take_frame(b.as_mut_ptr());
            Some(b)
        }
    }

    pub fn post(bytes: &[u8]) {
        // SAFETY: pointer and length of a live slice
        unsafe { post_frame(bytes.as_ptr(), bytes.len()) }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod host {
    use std::io::{Read, Write};

    pub fn next() -> Option<Vec<u8>> {
        let mut n = [0u8; 4];
        std::io::stdin().read_exact(&mut n).ok()?;
        let mut b = vec![0u8; u32::from_le_bytes(n) as usize];
        std::io::stdin().read_exact(&mut b).ok()?;
        Some(b)
    }

    pub fn post(bytes: &[u8]) {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(&(bytes.len() as u32).to_le_bytes());
        let _ = out.write_all(bytes);
        let _ = out.flush();
    }
}

/// Memory of the core: WebAssembly gives it one address space of at most 4 GB (`--max-memory` in `build.sh`), whatever
/// the computer has. Its allocations are counted, so the bytes left can be told to the planning on both sides
/// (`pools::platform::install_memory_probe`: work ahead, the cache of preloaded photos). Without that the interface took
/// the computer's memory as the limit, and a zoomed Sigma photo (whole image at full resolution) next to two preloaded
/// neighbours and a base ahead ran the core out of memory.
mod memory {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicU64, Ordering};

    /// The core's address space (`--max-memory=4294967296`)
    pub const SPACE: u64 = 4 << 30;
    /// taken off for what the counting cannot see: code, stacks of the threads, fragmentation of the heap
    const SLACK: u64 = 768 << 20;

    static LIVE: AtomicU64 = AtomicU64::new(0);

    pub struct Counting;

    // SAFETY: forwards to the system allocator, only counts
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            let p = unsafe { System.alloc(l) };
            if !p.is_null() {
                LIVE.fetch_add(l.size() as u64, Ordering::Relaxed);
            }
            p
        }
        unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
            let p = unsafe { System.alloc_zeroed(l) };
            if !p.is_null() {
                LIVE.fetch_add(l.size() as u64, Ordering::Relaxed);
            }
            p
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            unsafe { System.dealloc(p, l) };
            LIVE.fetch_sub(l.size() as u64, Ordering::Relaxed);
        }
        unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
            let q = unsafe { System.realloc(p, l, n) };
            if !q.is_null() {
                LIVE.fetch_add(n as u64, Ordering::Relaxed);
                LIVE.fetch_sub(l.size() as u64, Ordering::Relaxed);
            }
            q
        }
    }

    /// Bytes the core has left (never 0: 0 on the shared table means "not known yet").
    pub fn free() -> Option<u64> {
        Some(SPACE.saturating_sub(SLACK).saturating_sub(LIVE.load(Ordering::Relaxed)).max(1))
    }
}

#[global_allocator]
static ALLOC: memory::Counting = memory::Counting;

/// Answers of the core: one block per frame to the host.
struct Post;

impl Transport for Post {
    fn send(&self, frame: Frame) {
        host::post(&frame.to_bytes());
    }
}

fn main() {
    pools::platform::install_memory_probe(memory::free, memory::SPACE);
    #[cfg(target_arch = "wasm32")]
    {
        static CELLS: host::Cells = host::Cells::new();
        engine::cell::install(&CELLS);
        // the bytes left, for the interface's planning (`engine::cell::memory_slot`), a few times a second
        std::thread::spawn(|| {
            let slot = engine::cell::memory_slot(host::count());
            loop {
                host::store(slot, memory::free().unwrap_or(1));
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        });
    }
    // a panic aborts its thread here (no unwinding on wasm): say what and where on stderr (the page's console and log),
    // then end the thread's job for the interface (terminal result + end) instead of leaving it waiting for ever
    if cfg!(panic = "abort") {
        std::panic::set_hook(Box::new(|info| {
            let thread = std::thread::current();
            eprintln!("graineo engine panic (thread {}): {info}", thread.name().unwrap_or("-"));
            engine::wire::end_job_of_panicking_thread();
        }));
    }
    // the switches the app sets in its own process (binning, graphics card, Sigma way, HDR default, highlights) arrive
    // as a message before the first job (`engine::switches`, `ToEngine::Switches`)
    // no library here, but a preview reader: the interface's grid asks for previews (`Job::PreviewLoad`)
    rawdev::host::set(Arc::new(rawdev::host::NoLibrary { previews: Some(engine::preview_maker::read_file) }));
    engine::threads::init();
    engine::log("engine worker: ready");
    let out: Arc<dyn Transport> = Arc::new(Post);
    while let Some(bytes) = host::next() {
        match Frame::from_bytes(&bytes) {
            Some(f) => engine::wire::serve(f, out.clone()),
            None => engine::log("engine worker: cut-off frame from the interface"),
        }
    }
}
