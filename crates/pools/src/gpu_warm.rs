//! Warming the GPU paths up ahead of the first photo: the one list of every path on the card.
//!
//! A path builds its shaders and pipelines once, on first use ([`crate::GpuPath`]). Without a warm-up the first photo
//! of a session pays for every path it touches (≈ 0.45 s on Metal, more under DX12/Vulkan, where pipelines are
//! compiled from scratch). Each crate with GPU paths hands its entries to [`register`] (one [`Warm`] per path, next
//! to the path's static); the app starts [`run`] once on a background thread right at the start, while the splash
//! stands. The format of the photo opened first is asked again before every path, so its paths move to the front as
//! soon as one is opened.
//!
//! Precedence: before every path [`run`] calls the caller's `pause`, which waits while the user's own work computes
//! (a photo being opened); building a path is a one-time initialisation that a job of the photo on screen waits for
//! anyway, and a warm-up job that submits work to the card does so with the thread's intent at the card's gate
//! ([`crate::card`]), which the caller sets to [`crate::Intent::Idle`]. After the list it stores the driver's pipeline
//! cache ([`crate::gpu_device::save_pipeline_cache`], Vulkan only).
//!
//! Progress: [`progress`] (paths warmed / paths in the list) while [`run`] works, for the splash.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use sysdirs::clock::Instant;

/// The kind of photo a path serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// every photo (look chain, analyses, masks, export scaling)
    Any,
    /// every Sigma X3F (output stage, geometry, the noise reduction's device)
    Sigma,
    Merrill,
    Quattro,
    Classic,
    /// Bayer and X-Trans RAWs, JPEG/HEIC/TIFF (`rawdev`)
    Mosaic,
}

impl Format {
    /// The family a format belongs to (the Sigma generations to [`Format::Sigma`]).
    fn family(self) -> Format {
        match self {
            Format::Merrill | Format::Quattro | Format::Classic => Format::Sigma,
            f => f,
        }
    }
}

/// One GPU path in the warm-up list.
pub struct Warm {
    /// name in the log (`GRAINEO_GPU_TIMING=1`) – the label of the path's [`crate::GpuPath`]
    pub label: &'static str,
    /// the photos that need the path
    pub formats: &'static [Format],
    /// builds the path's shaders and pipelines on the shared device (a no-op when it is built, the card is not to
    /// be used, or the path is switched off)
    pub run: fn(),
}

static LIST: Mutex<Vec<&'static Warm>> = Mutex::new(Vec::new());

/// Adds a crate's paths to the list (a path already in it by label is not added twice).
pub fn register(paths: &[&'static Warm]) {
    let mut list = LIST.lock().unwrap_or_else(|e| e.into_inner());
    for p in paths {
        if !list.iter().any(|q| q.label == p.label) {
            list.push(p);
        }
    }
}

/// How soon a path is warmed for a session that opens `first` first: its own format, then its family (any Sigma
/// generation for a Sigma photo and the other way round), then the
/// paths every photo needs, then the rest.
fn rank(w: &Warm, first: Option<Format>) -> u8 {
    let Some(f) = first else { return if w.formats.contains(&Format::Any) { 0 } else { 1 } };
    if w.formats.contains(&f) {
        0
    } else if w.formats.iter().any(|g| g.family() == f.family()) {
        1
    } else if w.formats.contains(&Format::Any) {
        2
    } else {
        3
    }
}

/// The list in warm-up order (stable: equal ranks keep the order of registration).
pub fn order(first: Option<Format>) -> Vec<&'static Warm> {
    let mut list = LIST.lock().unwrap_or_else(|e| e.into_inner()).clone();
    list.sort_by_key(|w| rank(w, first));
    list
}

/// State of the one running [`run`] (its only writer): running, paths warmed, paths in the list.
static RUNNING: AtomicBool = AtomicBool::new(false);
static DONE: AtomicUsize = AtomicUsize::new(0);
static TOTAL: AtomicUsize = AtomicUsize::new(0);

/// Share of the paths warmed (0 … 1) while [`run`] works; `None` before and after.
pub fn progress() -> Option<f32> {
    if !RUNNING.load(Ordering::Acquire) {
        return None;
    }
    let total = TOTAL.load(Ordering::Relaxed);
    Some(if total == 0 { 0.0 } else { DONE.load(Ordering::Relaxed) as f32 / total as f32 })
}

/// Warms every registered path. Before each path it calls `pause` (the caller waits there while the user's own work
/// computes) and asks `first` for the format of the photo opened first, whose paths go next. Stops when the card may
/// no longer compute or was lost. Call on a thread of its own; returns the number of paths warmed.
pub fn run(first: &dyn Fn() -> Option<Format>, pause: &dyn Fn()) -> usize {
    let before = crate::gpu_device::wait_for_setups_here(true);
    let mut left = order(None);
    TOTAL.store(left.len(), Ordering::Relaxed);
    DONE.store(0, Ordering::Relaxed);
    RUNNING.store(true, Ordering::Release);
    let mut done = 0;
    while !left.is_empty() {
        pause();
        if !crate::gpu_allowed() {
            break;
        }
        let f = first();
        // stable: the first path of the lowest rank, in registration order
        let i = (0..left.len()).min_by_key(|&i| rank(left[i], f)).unwrap_or(0);
        let w = left.remove(i);
        let t = Instant::now();
        (w.run)();
        done += 1;
        DONE.store(done, Ordering::Relaxed);
        if crate::gpu_timing::enabled() {
            eprintln!("[{}] gpu timing: warm-up {} {:.1} ms", crate::gpu_timing::stamp(), w.label, t.elapsed().as_secs_f64() * 1e3);
        }
    }
    crate::gpu_device::wait_for_setups_here(before);
    RUNNING.store(false, Ordering::Release);
    crate::gpu_device::save_pipeline_cache();
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    static ANY: Warm = Warm { label: "test any", formats: &[Format::Any], run: || {} };
    static SIGMA: Warm = Warm { label: "test sigma", formats: &[Format::Sigma], run: || {} };
    static QUATTRO: Warm = Warm { label: "test quattro", formats: &[Format::Quattro], run: || {} };
    static MOSAIC: Warm = Warm { label: "test mosaic", formats: &[Format::Mosaic], run: || {} };

    fn labels(first: Option<Format>) -> Vec<&'static str> {
        order(first).into_iter().map(|w| w.label).filter(|l| l.starts_with("test ")).collect()
    }

    #[test]
    fn the_opened_format_goes_first_then_its_family_then_every_photo() {
        register(&[&MOSAIC, &ANY, &SIGMA, &QUATTRO]);
        register(&[&ANY]);
        assert_eq!(labels(Some(Format::Quattro)), ["test quattro", "test sigma", "test any", "test mosaic"]);
        assert_eq!(labels(Some(Format::Mosaic)), ["test mosaic", "test any", "test sigma", "test quattro"]);
        assert_eq!(labels(Some(Format::Merrill)), ["test sigma", "test quattro", "test any", "test mosaic"]);
        assert_eq!(labels(Some(Format::Sigma)), ["test sigma", "test quattro", "test any", "test mosaic"]);
        assert_eq!(labels(None), ["test any", "test mosaic", "test sigma", "test quattro"]);
    }
}
