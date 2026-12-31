//! What a stack takes of the memory: every allocation is counted.

use merge_core::frames::{from_mosaic, from_planar, Frame};
use rayon::prelude::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

struct Counting;

static NOW: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

fn taken(n: usize) {
    MOST.fetch_max(NOW.fetch_add(n, Ordering::Relaxed) + n, Ordering::Relaxed);
}

// SAFETY: the system's allocator, with a count beside it
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        taken(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        taken(l.size());
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        NOW.fetch_sub(l.size(), Ordering::Relaxed);
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// `work`, and the most it took over what was taken before.
fn highest<R>(work: impl FnOnce() -> R) -> (R, usize) {
    let before = NOW.load(Ordering::Relaxed);
    MOST.store(before, Ordering::Relaxed);
    let r = work();
    (r, MOST.load(Ordering::Relaxed) - before)
}

/// A pattern whose sharp part wanders from left to right, made anew at every reading.
struct Frames {
    w: usize,
    h: usize,
    n: usize,
    sensor: raw::Sensor,
}

impl focus::Source for Frames {
    fn len(&self) -> usize {
        self.n
    }

    fn load(&self, i: usize) -> Result<Frame, focus::Error> {
        let (w, h) = (self.w, self.h);
        let info = raw::Info { sensor: self.sensor, ..focus::synth::info(w, h) };
        let at = |p: usize| {
            let (x, y) = (p % w, p / w);
            let off = (x as f32 / w as f32 - (i as f32 + 0.5) / self.n as f32).abs() * self.n as f32;
            let noise = ((p as u64 ^ (i as u64) << 40).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 48) as f32 / 65536.0 - 0.5;
            let ink = ((x / 5 * 7919 + y / 5 * 104729) % 97) as f32 / 97.0 - 0.5;
            0.2 + 0.2 * ink / (1.0 + off * off) + 0.01 * noise
        };
        if self.sensor == raw::Sensor::Linear {
            return Ok(from_planar(Default::default(), info, (0..w * h).into_par_iter().map(|p| [at(p); 3]).collect(), w, h, [0.97; 3]));
        }
        let pattern = if self.sensor == raw::Sensor::XTrans { focus::synth::XTRANS } else { focus::synth::RGGB };
        Ok(from_mosaic(Default::default(), info, (0..w * h).into_par_iter().map(at).collect(), pattern))
    }
}

#[test]
fn what_a_stack_takes() {
    let cancel = AtomicBool::new(false);
    let ctl = focus::Control { cancel: &cancel, progress: &|_| {} };
    let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
    use raw::Sensor::*;
    for (w, h, n, sensor) in [(3000, 2000, 6, Bayer), (3000, 2000, 24, Bayer), (4500, 3000, 6, Bayer), (3000, 2000, 6, XTrans), (2400, 1600, 6, Linear)] {
        let source = Frames { w, h, n, sensor };
        let px = (w * h) as f64;
        let settings = focus::Settings { left_out: Some(Vec::new()), border: focus::Border::Fill, ..Default::default() };
        pool.install(|| {
            let before = NOW.load(Ordering::Relaxed);
            let (survey, first) = highest(|| focus::survey(&source, true, &ctl).unwrap());
            let held = NOW.load(Ordering::Relaxed) - before;
            let (plan, planned) = highest(|| survey.plan(&settings, &ctl).unwrap());
            let (_, early) = highest(|| survey.preview(&plan, &ctl).unwrap());
            let kept = NOW.load(Ordering::Relaxed) - before - held;
            println!("{w} x {h}, {n} frames, {sensor:?}: bytes per pixel: first pass {:.1}, held {:.1} ({:.1} told), plan {:.1}, early {:.1}, plan held {:.1}", first as f64 / px, held as f64 / px, survey.bytes() as f64 / px, planned as f64 / px, early as f64 / px, kept as f64 / px);
            // as much as it likes, a little less than that, as little as it can
            for budget in [0, w * h * 60, 1] {
                merge_core::set_memory_budget(budget as u64);
                let told = focus::memory::Forecast::of(&source, &plan);
                let (_, second) = highest(|| focus::fuse(&source, &plan, focus::Method::Auto, None, &ctl).unwrap());
                let beside = (told.bytes - told.buffers) as f64;
                println!("  second pass ({} x {}) {:.1}, forecast {:.1}: card {}, {:?}", plan.area.w, plan.area.h, second as f64 / px, beside / px, told.card, told.cut);
                assert!(second as f64 <= 1.05 * beside && second as f64 >= 0.7 * beside, "{second} bytes instead of {beside}");
            }
            merge_core::set_memory_budget(0);
        });
    }
}
