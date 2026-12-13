//! Process facade (web version, phase 1): the process id, the temporary folder and child processes in one place.
//!
//! Natively these are the `std` items (`#[inline]` wrappers, an alias for [`Command`]). In a browser build
//! (`wasm32-unknown-unknown`) `std::process::id` and `std::env::temp_dir` panic: there the id is 0 (one process) and the
//! temporary folder is `/tmp` of the virtual file system; starting a [`Command`] returns `Unsupported`.

use std::path::PathBuf;

/// A child process (`std::process::Command`; in the browser every start fails with `Unsupported`).
#[allow(clippy::disallowed_types)]
pub type Command = std::process::Command;

/// Id of this process.
#[cfg(not(target_family = "wasm"))]
#[inline]
#[allow(clippy::disallowed_methods)]
pub fn id() -> u32 {
    std::process::id()
}

/// WebAssembly (browser interface and the computing core under WASI) has no process ids (`std::process::id` panics
/// there): one program per page, always 0.
#[cfg(target_family = "wasm")]
pub fn id() -> u32 {
    0
}

/// The system's temporary folder.
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
#[inline]
#[allow(clippy::disallowed_methods)]
pub fn temp_dir() -> PathBuf {
    std::env::temp_dir()
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub fn temp_dir() -> PathBuf {
    PathBuf::from("/tmp")
}
