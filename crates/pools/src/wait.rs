//! Things a computation waits for that are not a job of its own: a GPU device and its shaders being set up (the
//! first use of every GPU path initialises a `OnceLock`; other threads block on it meanwhile). A path marks such a
//! wait while it lasts; the app reads the marks (`active`) to tell the user what the photo on screen waits for.
//! Registering is one short lock of a list of at most a handful of entries.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use sysdirs::clock::Instant;

/// What is being waited for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// a GPU device with its shaders is being set up (label of the path, e.g. "rawdev")
    GpuSetup(&'static str),
}

/// A wait in progress.
#[derive(Clone, Debug)]
pub struct Active {
    pub wait: Wait,
    pub since: Instant,
    /// name of the thread that waits (the app names its workers by lane)
    pub thread: Option<String>,
}

struct Entry {
    id: u64,
    active: Active,
}

static LIST: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

fn list() -> std::sync::MutexGuard<'static, Vec<Entry>> {
    LIST.lock().unwrap_or_else(|e| e.into_inner())
}

/// A registered wait; it ends when dropped (also on a panic).
pub struct Mark(u64);

impl Drop for Mark {
    fn drop(&mut self) {
        list().retain(|e| e.id != self.0);
    }
}

/// Marks a wait from now until the returned [`Mark`] is dropped.
pub fn enter(wait: Wait) -> Mark {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let thread = std::thread::current().name().map(str::to_owned);
    list().push(Entry { id, active: Active { wait, since: Instant::now(), thread } });
    Mark(id)
}

/// The waits in progress, oldest first.
pub fn active() -> Vec<Active> {
    list().iter().map(|e| e.active.clone()).collect()
}

/// Test hook (only with `GRAINEO_DATA_DIR`): `GRAINEO_TEST_GPU_SETUP_DELAY_MS` makes every GPU setup take that much
/// longer, to show the wait line of the photo (screenshots).
fn test_delay() -> Option<Duration> {
    static D: OnceLock<Option<Duration>> = OnceLock::new();
    *D.get_or_init(|| {
        std::env::var_os("GRAINEO_DATA_DIR")?;
        std::env::var("GRAINEO_TEST_GPU_SETUP_DELAY_MS").ok()?.parse::<u64>().ok().map(Duration::from_millis)
    })
}

/// Marks a GPU setup (`label`) until the returned [`Mark`] is dropped, with the test delay
/// `GRAINEO_TEST_GPU_SETUP_DELAY_MS` (a device opened again after a loss is marked the same way).
pub fn enter_setup(label: &'static str) -> Mark {
    let mark = enter(Wait::GpuSetup(label));
    if let Some(d) = test_delay() {
        sysdirs::thread::sleep(d);
    }
    mark
}

/// `cell.get_or_init(init)` for a GPU path: while `init` sets up the device and its shaders, the wait is marked
/// ([`Wait::GpuSetup`]) – the first use of a GPU path can take tens of seconds when the shaders are compiled.
pub fn gpu_setup<'a, T>(cell: &'a OnceLock<T>, label: &'static str, init: impl FnOnce() -> T) -> &'a T {
    cell.get_or_init(|| {
        let _mark = enter(Wait::GpuSetup(label));
        if let Some(d) = test_delay() {
            sysdirs::thread::sleep(d);
        }
        init()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_come_and_go() {
        static CELL: OnceLock<u32> = OnceLock::new();
        let v = gpu_setup(&CELL, "test-path", || {
            assert!(active().iter().any(|a| a.wait == Wait::GpuSetup("test-path")));
            7
        });
        assert_eq!(*v, 7);
        assert!(!active().iter().any(|a| a.wait == Wait::GpuSetup("test-path")));
    }
}
