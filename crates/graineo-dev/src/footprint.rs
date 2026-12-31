//! What the process takes of the memory while something is computed: the footprint the system counts (on macOS with the
//! buffers of the graphics card and with what was compressed or swapped out; elsewhere the resident pages), looked at
//! every few milliseconds.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

/// Bytes the process takes now; `None` where the system does not tell.
pub fn now() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let mut u: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        // SAFETY: a structure of the version asked for
        let r = unsafe { libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V4, (&mut u as *mut libc::rusage_info_v4).cast()) };
        (r == 0).then_some(u.ri_phys_footprint)
    }
    #[cfg(target_os = "linux")]
    {
        let pages: u64 = std::fs::read_to_string("/proc/self/statm").ok()?.split(' ').nth(1)?.parse().ok()?;
        Some(pages * 4096)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    None
}

/// Bytes of it that are allocated; the rest was freed and not given back yet. 0 where the system does not tell.
pub fn allocated() -> u64 {
    #[cfg(target_os = "macos")]
    {
        #[repr(C)]
        #[derive(Default)]
        struct Statistics {
            blocks_in_use: u32,
            size_in_use: usize,
            max_size_in_use: usize,
            size_allocated: usize,
        }
        unsafe extern "C" {
            fn malloc_zone_statistics(zone: *mut std::ffi::c_void, stats: *mut Statistics);
        }
        let mut s = Statistics::default();
        // SAFETY: the structure of malloc/malloc.h; no zone means all of them
        unsafe { malloc_zone_statistics(std::ptr::null_mut(), &mut s) };
        s.size_in_use as u64
    }
    #[cfg(not(target_os = "macos"))]
    0
}

/// `work`, the most the process took while it ran, and the most that was allocated.
pub fn highest<R>(work: impl FnOnce() -> R) -> (R, u64, u64) {
    let (ended, most, live) = (AtomicBool::new(false), AtomicU64::new(0), AtomicU64::new(0));
    let r = std::thread::scope(|s| {
        s.spawn(|| {
            while !ended.load(Ordering::Relaxed) {
                most.fetch_max(now().unwrap_or(0), Ordering::Relaxed);
                live.fetch_max(allocated(), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(3));
            }
        });
        let r = work();
        ended.store(true, Ordering::Relaxed);
        r
    });
    (r, most.into_inner(), live.into_inner())
}
