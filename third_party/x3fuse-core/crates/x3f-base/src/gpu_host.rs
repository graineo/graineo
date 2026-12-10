//! graineo addition: the host program's turn for the graphics card and its memory book.
//!
//! On the host's shared device (`crate::shared_device`) the GPU jobs of the x3f crates run next to the host's own
//! GPU work. The host hands in three hooks ([`set_gpu_host`]):
//! - [`turn`]: the host's turn for the card, taken by the caller of a GPU job **before** the job locks the context of
//!   its crate (the noise reduction's `GPU` mutex, the NLM/BM3D context). Fixed lock order: first the host's turn, then
//!   the crate's own mutex; nothing that holds such a mutex takes the turn. A job does not give the card away midway
//!   (it holds its context's mutex for the whole job; yielding the turn there could let another job of the same crate
//!   wait for that mutex while holding the turn).
//! - [`book`]: the host's memory book. Buffers kept on the card between jobs book their bytes there for as long as
//!   they live; the host makes room for them first (it gives back resting buffers of its own) and counts them.
//! - [`keep_result`]: whether the host reads a result of the noise reduction on the card (its next stage runs there).
//!   Only then does the noise reduction leave the result on the card for it; otherwise it only reads it back.
//!
//! Without a host (the x3fuse-core tools) they do nothing.

use std::any::Any;

/// A booking in the host's memory book; dropping it gives the bytes back.
pub type Booking = Box<dyn Any + Send + Sync>;

/// The host's hooks.
#[derive(Clone, Copy)]
pub struct GpuHost {
    /// Waits for the card for a job named `what`; `None` when the job did not get it (the caller computes on the
    /// processor). The returned guard holds the card until dropped, on the same thread.
    pub turn: fn(what: &'static str) -> Option<Box<dyn Any>>,
    /// Books `bytes` of a buffer that stays on the card: `resident` for an input kept for later jobs of a photo,
    /// otherwise a cached work buffer. Makes room first and does not refuse.
    pub book: fn(bytes: u64, resident: bool) -> Option<Booking>,
    /// Does the host read the noise reduction's result on the card (`Cropped::card`)? `false`: it is only read back.
    pub keep_result: fn() -> bool,
}

static HOST: std::sync::OnceLock<GpuHost> = std::sync::OnceLock::new();

/// Install the hooks once (later calls are ignored).
pub fn set_gpu_host(host: GpuHost) {
    let _ = HOST.set(host);
}

/// The card for one GPU job of this thread: `Ok(None)` without a host, `Ok(Some(guard))` with the turn held until the
/// guard is dropped, `Err(())` when the host did not give the card (compute on the processor).
pub fn turn(what: &'static str) -> Result<Option<Box<dyn Any>>, ()> {
    match HOST.get() {
        None => Ok(None),
        Some(host) => (host.turn)(what).map(Some).ok_or(()),
    }
}

/// Does the host read the noise reduction's result on the card? `false` without a host.
pub fn keep_result() -> bool {
    HOST.get().is_some_and(|host| (host.keep_result)())
}

/// Books `bytes` of a buffer kept on the card (`None` without a host).
pub fn book(bytes: u64, resident: bool) -> Option<Booking> {
    HOST.get().and_then(|host| (host.book)(bytes, resident))
}
