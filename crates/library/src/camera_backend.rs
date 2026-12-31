//! What a system has to offer so that cameras connected by USB can be read without a drive: [`Backend`] finds and opens
//! them, a [`Session`] lists and reads one camera. Only reading: the interface has no way to delete or write.
//!
//! The calls block and may take long; `camera_browser` makes them on its own threads only. Implementations:
//! `camera_wpd` (Windows Portable Devices), `camera_gphoto` (libgphoto2, Linux) and a simulated camera in the tests.
//! macOS has its own event-driven way (`camera_mac`).

use crate::import_source::{SourceFile, Storage};

/// A camera the system sees.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// the same after reconnecting (serial number where there is one)
    pub id: String,
    pub name: String,
    /// where it is connected now, only for the backend that found it (device path, port)
    pub port: String,
}

/// Why a camera (or the search for cameras) did not answer as wanted.
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    /// the system library needed for cameras is not installed (its name)
    Missing(String),
    /// another program holds the camera
    Busy,
    /// the user account may not open the device
    Denied,
    /// the camera or phone refuses until it is unlocked
    Restricted,
    /// pulled or switched off
    Gone,
    /// the receiver of the data stopped the transfer
    Stopped,
    /// a file that is not on the camera any more, a request it does not know: the session itself still works
    Request(String),
    /// anything else, in the words of the system; the session may be unusable afterwards
    Other(String),
}

/// One file found while listing.
pub struct Listed {
    pub file: SourceFile,
    /// what the session needs to read it
    pub handle: String,
}

/// Takes files found while listing and how far the listing is (percent, 0: unknown); `false` stops the listing.
pub type OnListed<'a> = &'a mut dyn FnMut(Vec<Listed>, u32) -> bool;

/// Takes the next piece of a file; `false` stops the transfer.
pub type OnData<'a> = &'a mut dyn FnMut(&[u8]) -> bool;

pub trait Backend: Send + Sync {
    /// Cameras connected now, without those that appear as a drive. Called every few seconds: must stay cheap while
    /// nothing changes.
    fn detect(&self) -> Result<Vec<Found>, Problem>;
    /// Open a camera. The session stays on the calling thread.
    fn open(&self, camera: &Found) -> Result<Box<dyn Session>, Problem>;
}

pub trait Session {
    /// All files, reported bit by bit.
    fn list(&mut self, on: OnListed) -> Result<(), Problem>;
    /// The storages the camera offers; `None` when it cannot be asked.
    fn storages(&mut self) -> Option<Vec<Storage>>;
    /// `len` bytes from `offset` (fewer only at the end of the file).
    fn read(&mut self, handle: &str, offset: u64, len: u64) -> Result<Vec<u8>, Problem>;
    /// Are parts read directly, without getting the whole file for them?
    fn quick_parts(&self) -> bool {
        true
    }
    /// The whole file from its beginning.
    fn fetch(&mut self, handle: &str, on: OnData) -> Result<(), Problem>;
    /// The thumbnail as the camera stores it (JPEG), not turned upright.
    fn thumbnail(&mut self, handle: &str) -> Result<Vec<u8>, Problem>;
}
