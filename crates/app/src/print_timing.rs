//! Where a print job spends its time: the steps summed over all photos and pages. With `GRAINEO_PRINT_TIMING=1` (own
//! data folder) the job writes one line to stderr at its end (`print-timing photos … develop_ms … scale_ms …`).

use std::sync::atomic::{AtomicU64, Ordering};

/// A step of the job.
#[derive(Clone, Copy)]
pub(crate) enum Step {
    /// opening, decoding and developing a photo (or reading its preview in draft mode)
    Develop,
    /// cutting and scaling to the cells
    Scale,
    /// output sharpening
    Sharpen,
    /// conversion into the printer profile
    Colour,
    /// composing the page, encoding and writing it
    Write,
}

/// Microseconds per step and the number of developed photos; shared by the threads of a job.
#[derive(Default)]
pub(crate) struct Timing {
    steps: [AtomicU64; 5],
    photos: AtomicU64,
}

impl Timing {
    /// Run `f` and add its time to `step`.
    pub fn measure<T>(&self, step: Step, f: impl FnOnce() -> T) -> T {
        let t0 = sysdirs::clock::Instant::now();
        let r = f();
        self.steps[step as usize].fetch_add(t0.elapsed().as_micros() as u64, Ordering::Relaxed);
        if matches!(step, Step::Develop) {
            self.photos.fetch_add(1, Ordering::Relaxed);
        }
        r
    }

    fn ms(&self, step: Step) -> u64 {
        self.steps[step as usize].load(Ordering::Relaxed) / 1000
    }

    /// The line for stderr (`wall`: the job's whole time in seconds).
    pub fn line(&self, pages: usize, wall: f64) -> String {
        format!(
            "print-timing photos {} pages {pages} wall_ms {} develop_ms {} scale_ms {} sharpen_ms {} colour_ms {} write_ms {}",
            self.photos.load(Ordering::Relaxed),
            (wall * 1000.0).round() as u64,
            self.ms(Step::Develop),
            self.ms(Step::Scale),
            self.ms(Step::Sharpen),
            self.ms(Step::Colour),
            self.ms(Step::Write)
        )
    }

    /// Asked for by the test switch?
    pub fn wanted() -> bool {
        engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var_os("GRAINEO_PRINT_TIMING").is_some()
    }
}
