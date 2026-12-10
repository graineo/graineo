//! graineo addition: the host program's graphics device, shared with the SPP tile noise reduction.
//!
//! Without a host device the GPU noise reduction opens its own (the x3fuse-core tools). With one, it compiles its
//! pipelines on the host's device, so its results can stay on the card and feed the host's next stages without a
//! read back and a second upload. The host keeps the device's error and loss callbacks; GPU work discarded during a
//! job is seen through the host's error count ([`crate::gpu_error_count`]).

/// The host's device: device, queue, a display name, and whether its buffers are mappable in place (integrated
/// cards with `MAPPABLE_PRIMARY_BUFFERS`).
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
#[derive(Clone)]
pub struct SharedDevice {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub name: String,
    pub mappable: bool,
    /// changes when the host replaces a lost device: a context built on an older one is built again
    pub generation: u64,
}

/// Returns the host's device, or `None` when it has none (no card, setting off): then the caller opens its own.
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub type DeviceSource = fn() -> Option<SharedDevice>;

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
static SOURCE: std::sync::OnceLock<DeviceSource> = std::sync::OnceLock::new();

/// Install the host's device once, before the first GPU context is created (later calls are ignored).
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub fn set_shared_device(source: DeviceSource) {
    let _ = SOURCE.set(source);
}

/// The host's device, if one is installed and available.
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub fn shared_device() -> Option<SharedDevice> {
    SOURCE.get().and_then(|source| source())
}

/// The generation of the host's device now (0 without one): a context cached on another generation was built on a
/// device the host has replaced after a loss and must be built again.
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub fn generation() -> u64 {
    shared_device().map_or(0, |d| d.generation)
}

/// Has the host installed its device? Then the GPU paths use only that device: when it has none right now (no card,
/// the card switched off in the host), they compute on the processor instead of opening a device of their own.
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub fn installed() -> bool {
    SOURCE.get().is_some()
}

/// Error text of a GPU context that was not made because the installed host has no device right now (not cached:
/// the next job asks the host again).
pub const NO_HOST_DEVICE: &str = "the host has no graphics device";
