//! Mosaic RAW files as the frames of a stack. Both passes need every frame; decoding the file is what takes the time, and
//! what the sensor counted is a third of the size of a loaded [`Frame`]. So the first pass leaves the counts here, as
//! many as there is room for, and the second takes them: a short stack is decoded once, and a long one needs no more
//! memory than a short one – the frames without room are read again.

use crate::{Error, Source};
use merge_core::frames::{of_file, open, Frame};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// Room for the counts without a budget (bytes).
const ROOM: u64 = 512 << 20;

pub struct RawFiles {
    paths: Vec<PathBuf>,
    room: u64,
    kept: Mutex<HashMap<usize, raw::RawFile>>,
    decoded: AtomicUsize,
}

impl RawFiles {
    pub fn new(paths: Vec<PathBuf>) -> RawFiles {
        RawFiles::with_room(paths, crate::memory::room_for_files().unwrap_or(ROOM))
    }

    /// Keeps at most `room` bytes.
    pub fn with_room(paths: Vec<PathBuf>, room: u64) -> RawFiles {
        RawFiles { paths, room, kept: Mutex::default(), decoded: AtomicUsize::new(0) }
    }

    /// How many files were decoded so far.
    pub fn decoded(&self) -> usize {
        self.decoded.load(Ordering::Relaxed)
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, HashMap<usize, raw::RawFile>> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Source for RawFiles {
    fn len(&self) -> usize {
        self.paths.len()
    }

    /// The first time from the file, the second time from memory if it was kept (and is then forgotten).
    fn load(&self, i: usize) -> Result<Frame, Error> {
        let path = &self.paths[i];
        let there = self.kept().remove(&i);
        if let Some(file) = there {
            return of_file(path, &file);
        }
        let file = open(path)?;
        self.decoded.fetch_add(1, Ordering::Relaxed);
        let frame = of_file(path, &file)?;
        let mut kept = self.kept();
        if kept.values().map(raw::RawFile::image_bytes).sum::<u64>() + file.image_bytes() <= self.room {
            kept.insert(i, file);
        }
        Ok(frame)
    }

    fn holds(&self) -> u64 {
        self.kept().values().map(raw::RawFile::image_bytes).sum()
    }

    fn distance(&self, i: usize) -> Option<f32> {
        raw::lens::focus_distance(&self.paths[i])
    }
}
