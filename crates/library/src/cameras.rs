//! Cameras connected by USB without a drive, for every system behind the same functions: the import window and
//! `graineo-dev camera` use only [`Browser`] (`start`, `rows`, `tick`, `open`, `reload`, `missing`) and the
//! [`crate::import_source::Source`] it hands out.
//!
//! - macOS: ImageCaptureCore (`camera_mac`), driven by events of the main thread
//! - Windows: Windows Portable Devices (`camera_wpd`), Linux: libgphoto2 (`camera_gphoto`), both below
//!   `camera_browser`

#[cfg(not(target_os = "macos"))]
pub use crate::camera_browser::Browser;
#[cfg(target_os = "macos")]
pub use crate::camera_mac::Browser;

/// Let the browser work for `secs` in a program without a window (only macOS needs its main thread for that).
pub fn pump(secs: f64) {
    #[cfg(target_os = "macos")]
    crate::camera_mac::pump(secs);
    #[cfg(not(target_os = "macos"))]
    sysdirs::thread::sleep(std::time::Duration::from_secs_f64(secs));
}
