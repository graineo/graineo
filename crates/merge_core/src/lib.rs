//! What every merge of several RAW files into one linear image needs: loading the frames ([`frames`]), alignment
//! ([`align`]), the way from a mosaic to colour in the geometry of the reference ([`render`]), the Laplacian pyramid
//! ([`pyramid`]), storing the result ([`store`]), painted corrections of it ([`corrections`]), and the control of a running merge ([`Control`], [`Error`]).
//!
//! The merges themselves are crates of their own: `hdr` (exposure brackets) and `focus` (focus stacks).

pub mod align;
pub mod corrections;
pub mod frames;
pub mod img;
pub mod pyramid;
pub mod render;
pub mod store;

use rayon::prelude::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// fewer frames than a merge needs: how many there are, how many it needs
    TooFewFrames { n: usize, min: usize },
    /// more frames than this merge takes: how many there are, how many it takes
    TooManyFrames { n: usize, max: usize },
    /// format not supported (not a Bayer/X-Trans mosaic, Nikon HE, …)
    Unsupported { path: PathBuf, why: String },
    Read { path: PathBuf, why: String },
    /// frames from different cameras or sensor sizes
    Mismatch { path: PathBuf },
    /// the camera was turned between the frames (portrait and landscape in one bracket): the sensor sizes agree, the
    /// pictures do not lie on each other
    Turned { path: PathBuf },
    Cancelled,
    Internal(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        match self {
            Error::TooFewFrames { n, min } => write!(f, "{n} frames: at least {min} needed"),
            Error::TooManyFrames { n, max } => write!(f, "{n} frames: at most {max} supported"),
            Error::Unsupported { path, why } => write!(f, "{}: {why}", name(path)),
            Error::Read { path, why } => write!(f, "{}: {why}", name(path)),
            Error::Mismatch { path } => write!(f, "{}: other camera or sensor size", name(path)),
            Error::Turned { path } => write!(f, "{}: other orientation (portrait and landscape mixed)", name(path)),
            Error::Cancelled => write!(f, "cancelled"),
            Error::Internal(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for Error {}

/// Timing of the steps (set `GRAINEO_HDR_PROFILE=1`; one line per step on stderr, summed per label at the end by the
/// caller). Used by `graineo-dev hdr` for the step table of the performance work.
pub fn profile<T>(label: &str, f: impl FnOnce() -> T) -> T {
    if !profiling() {
        return f();
    }
    let t = sysdirs::clock::Instant::now();
    let r = f();
    eprintln!("hdr-profile {label} {:.3}", t.elapsed().as_secs_f64());
    r
}

/// Is the time of the steps asked for ([`profile`])? Work on the card is then waited for step by step.
pub fn profiling() -> bool {
    std::env::var_os("GRAINEO_HDR_PROFILE").is_some()
}

/// Cancellation and progress of a running merge.
pub struct Control<'a> {
    pub cancel: &'a AtomicBool,
    /// progress 0 … 1 of the current phase
    pub progress: &'a (dyn Fn(f32) + Sync),
}

impl Control<'_> {
    pub fn check(&self) -> Result<(), Error> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }

    /// For long loops: the rest of the work is skipped once the merge is cancelled (its result does not count; the
    /// loop is followed by [`Control::check`]).
    pub fn goes_on(&self) -> bool {
        !self.cancel.load(Ordering::Relaxed)
    }

    pub fn report(&self, f: f32) {
        (self.progress)(f.clamp(0.0, 1.0))
    }
}

/// Linear result of a merge.
pub struct Merged {
    /// white-balanced camera RGB of the reference, reference units (1.0 ≈ white of the reference), values > 1 allowed
    pub px: Vec<[f32; 3]>,
    pub w: usize,
    pub h: usize,
    /// noise model of the result per channel (`var = a·v + b`)
    pub noise: raw::noise::NoiseModel,
}

impl Merged {
    /// Brightest value of the result (green) – the highlight headroom over the reference white.
    pub fn peak(&self) -> f32 {
        self.px.par_iter().map(|p| p[1]).reduce(|| 0.0, f32::max)
    }
}

/// Memory a merge may use (bytes); 0 = unlimited. The app sets it from the computer's memory.
static MEMORY_BUDGET: AtomicU64 = AtomicU64::new(0);

pub fn set_memory_budget(bytes: u64) {
    MEMORY_BUDGET.store(bytes, Ordering::Relaxed);
}

pub fn memory_budget() -> u64 {
    MEMORY_BUDGET.load(Ordering::Relaxed)
}
