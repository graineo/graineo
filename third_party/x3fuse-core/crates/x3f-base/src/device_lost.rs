//! graineo addition: a GPU device of a noise reduction was lost (driver reset, watchdog timeout).
//! Set by the GPU contexts of `x3f-sys` and of the SPP pipeline; the failed device is kept and every later call
//! computes on the CPU.

/// Set when a GPU device of the noise reduction was lost.
pub static GPU_DEVICE_LOST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Was a GPU device of the noise reduction lost (see [`GPU_DEVICE_LOST`])?
pub fn gpu_device_lost() -> bool {
    GPU_DEVICE_LOST.load(std::sync::atomic::Ordering::Relaxed)
}
