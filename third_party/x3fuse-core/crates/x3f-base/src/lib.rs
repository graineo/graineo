//! graineo addition: shared foundation of the x3f crates, split out of `x3f-sys` (Apache-2.0, see
//! `MODIFICATIONS.md`) so that the SPP tile pipeline can live in its own crate.
//!
//! It holds what both the low-level layer and the SPP pipeline need: the per-conversion [`Control`]
//! with its [`Error`]/[`Result`] and the denoise option types it carries, the host program's hooks for the
//! graphics card (adapter choice, GPU error count, lost device), the environment switches of the Merrill path and
//! the test fixtures. `x3f-sys` re-exports all of it under the old paths.

mod control;
mod options;

/// graineo addition: multiply-add of the Foveon processing path, unfused on WebAssembly builds that ask for it.
pub mod wasm_fma;
pub mod adapter_pick;
pub mod device_lost;
#[cfg(feature = "gpu")]
pub mod error_scope;
#[doc(hidden)]
pub mod fixtures;
pub mod gpu_error_count;
pub mod gpu_host;
pub mod merrill_new;
pub mod shared_device;
pub mod spp_switches;

pub use control::{Control, Error, Result};
pub use device_lost::{gpu_device_lost, GPU_DEVICE_LOST};
pub use options::{DenoiseAlgorithm, DenoiseBackend, DenoiseOptions, NlmOptions};
