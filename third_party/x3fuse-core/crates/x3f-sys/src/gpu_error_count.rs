//! graineo addition: the host program's count of GPU errors, including GPU work the driver discarded without a wgpu
//! error (an aborted Metal command buffer). A GPU job compares it before and after its work and fails when it moved,
//! so the processor path computes instead and no stale buffer contents become the result.

/// Returns the host program's GPU error count (it only ever grows).
pub type GpuErrorCount = fn() -> u64;

static COUNT: std::sync::OnceLock<GpuErrorCount> = std::sync::OnceLock::new();

/// Install the count once (later calls are ignored).
pub fn set_gpu_error_count(count: GpuErrorCount) {
    let _ = COUNT.set(count);
}

/// The current count (0 without a host count: then only wgpu's own error callbacks are seen).
#[cfg_attr(not(all(feature = "gpu", not(target_arch = "wasm32"))), allow(dead_code))]
pub(crate) fn count() -> u64 {
    COUNT.get().map_or(0, |count| count())
}
