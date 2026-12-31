//! The picture of a stack while its first pass runs: a merge of the small frames ([`crate::pictures`]) that grows by one
//! frame at a time, in the order they are measured. For watching only: the places of the frames are those found so far,
//! and nothing of it goes into the result, which does not know whether somebody watched.

use crate::fuse::{Curve, Fuser, Method, Noise};
use crate::geometry::{centre_of, Breathing};
use crate::pictures::Size;
use crate::{Control, Error, Merged};
use half::f16;
use merge_core::align::Centre;
use merge_core::img::Lanczos;
use merge_core::pyramid::Plane;
use merge_core::render::sample_rgb;
use rayon::prelude::*;
use std::sync::Arc;

/// What is the same for all frames of a stack.
#[derive(Clone, Copy)]
pub struct Ground {
    /// sensor size
    pub(crate) w: usize,
    pub(crate) h: usize,
    pub(crate) wb: [f32; 3],
    /// noise of white-balanced green per photosite (a, b)
    pub(crate) noise: (f32, f32),
    pub(crate) size: Size,
    pub pattern: [[u8; 6]; 6],
}

/// A frame that was measured: small, and how it lies on the reference as far as is known now.
#[derive(Clone)]
pub struct Arrival {
    pub i: usize,
    pub(crate) picture: Arc<Vec<[f16; 3]>>,
    pub(crate) motion: Breathing,
    pub(crate) gain: [f32; 3],
}

/// The merge of small frames: the sharpest coefficients of those added so far.
pub(crate) struct Layers {
    size: Size,
    curve: Curve,
    centre: Centre,
    lanczos: Lanczos,
    fuser: Fuser,
}

impl Layers {
    /// Of a sensor of `w` × `h` with this noise of white-balanced green.
    pub fn new(size: Size, (w, h): (usize, usize), noise: (f32, f32)) -> Layers {
        // the noise of white-balanced green over the photosites of a pixel; in the root domain its variance is a/4
        let base = 0.25 * noise.0 / (size.px * size.px / 2).max(1) as f32;
        let levels = (0..crate::fuse::levels_for(size.w, size.h)).map(|l| (base * 0.8 / 4f32.powi(l as i32)).max(1e-14)).map(|band| Noise { band, detail: band }).collect();
        Layers { size, curve: Curve::of(noise), centre: centre_of(w, h, size.px as f64), lanczos: Lanczos::new(), fuser: Fuser::new(size.w, size.h, levels, Method::Sharpest, Vec::new()) }
    }

    pub fn add(&mut self, picture: &[[f16; 3]], m: &Breathing, g: [f32; 3], ctl: &Control) -> Result<(), Error> {
        let Size { w, h, .. } = self.size;
        let (curve, centre, lanczos) = (self.curve, &self.centre, &self.lanczos);
        let small: Vec<[f32; 3]> = picture.par_iter().map(|p| p.map(f16::to_f32)).collect();
        let at: Vec<[f32; 3]> = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let (x, y) = m.at((i % w) as f64, (i / w) as f64, centre);
                let p = sample_rgb(&small, w, h, lanczos, x.clamp(0.0, (w - 1) as f64), y.clamp(0.0, (h - 1) as f64));
                std::array::from_fn(|c| curve.to(p[c] * g[c]))
            })
            .collect();
        let colour = std::array::from_fn(|c| Plane { w, h, v: at.par_iter().map(|p| p[c]).collect() });
        self.fuser.add(colour, &|_, lw, lh| Plane { w: lw, h: lh, v: vec![1.0; lw * lh] }, ctl)
    }

    /// The merge so far in linear light, `cw` × `ch` pixels of it from (x0, y0) on.
    pub fn picture(&self, (x0, y0): (usize, usize), (cw, ch): (usize, usize)) -> Vec<[f32; 3]> {
        let (out, w, curve) = (self.fuser.so_far(), self.size.w, self.curve);
        (0..cw * ch).into_par_iter().map(|i| std::array::from_fn(|c| curve.from(out[c].v[(y0 + i / cw) * w + x0 + i % cw]))).collect()
    }
}

/// Level of the pyramid on which the frames compete for their share.
const LEVEL: usize = 2;
/// Weight from which a place shows something in a frame (without structure it is 1).
const SHOWS: f32 = 2.0;

/// Longest edge from which the small frames are halved: merging 1500 pixels slowed the pass down measurably.
const EDGE: usize = 1000;

pub struct Growing {
    /// (its size is that of the merge)
    ground: Ground,
    /// size of the small frames
    frames: Size,
    layers: Layers,
    /// sum of the weights before, and per place the highest weight with its frame
    before: Vec<f32>,
    best: Vec<(f32, usize)>,
}

impl Growing {
    pub fn new(ground: &Ground) -> Growing {
        Growing::of(ground, ground.size.w.max(ground.size.h) > EDGE)
    }

    fn of(ground: &Ground, halved: bool) -> Growing {
        let (mut ground, frames) = (*ground, ground.size);
        if halved {
            let Size { w, h, by, px } = frames;
            ground.size = Size { w: w / 2, h: h / 2, by: 2 * by, px: 2 * px };
        }
        Growing { ground, frames, layers: Layers::new(ground.size, (ground.w, ground.h), ground.noise), before: Vec::new(), best: Vec::new() }
    }

    pub fn add(&mut self, a: &Arrival, ctl: &Control) -> Result<(), Error> {
        if self.frames.px != self.ground.size.px {
            self.layers.add(&self.half(&a.picture), &a.motion, a.gain, ctl)?;
        } else {
            self.layers.add(&a.picture, &a.motion, a.gain, ctl)?;
        }
        let now = self.layers.fuser.weights(LEVEL).v;
        self.before.resize(now.len(), 0.0);
        self.best.resize(now.len(), (SHOWS, usize::MAX));
        for ((best, before), now) in self.best.iter_mut().zip(&self.before).zip(&now) {
            if now - before > best.0 {
                *best = (now - before, a.i);
            }
        }
        self.before = now;
        Ok(())
    }

    /// The mean of two by two pixels.
    fn half(&self, p: &[[f16; 3]]) -> Vec<[f16; 3]> {
        let (Size { w, h, .. }, across) = (self.ground.size, self.frames.w);
        (0..w * h)
            .into_par_iter()
            .map(|i| {
                let at = 2 * (i / w) * across + 2 * (i % w);
                std::array::from_fn(|c| f16::from_f32(0.25 * [at, at + 1, at + across, at + across + 1].iter().map(|j| p[*j][c].to_f32()).sum::<f32>()))
            })
            .collect()
    }

    /// The whole picture of the reference as sharp as the frames so far make it.
    pub fn picture(&self) -> Merged {
        let Size { w, h, .. } = self.ground.size;
        Merged { px: self.layers.picture((0, 0), (w, h)), w, h, noise: crate::fuse::noise_model(self.ground.noise, self.ground.wb) }
    }

    /// Share of what shows structure that is sharpest in each of `n` frames, so far.
    pub fn share(&self, n: usize) -> Vec<f32> {
        let mut out = vec![0f32; n];
        let mut all = 0f32;
        for (_, i) in self.best.iter().filter(|b| b.1 < n) {
            out[*i] += 1.0;
            all += 1.0;
        }
        out.iter_mut().for_each(|v| *v /= all.max(1.0));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::{scene, Shot, Stack};
    use crate::Settings;
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;

    fn quiet<T>(f: impl FnOnce(&Control) -> T) -> T {
        f(&Control { cancel: &AtomicBool::new(false), progress: &|_| {} })
    }

    /// How far two pictures are apart, as a share of their brightness.
    fn apart(a: &Merged, b: &Merged) -> f32 {
        a.px.iter().zip(&b.px).map(|(a, b)| (a[1] - b[1]).abs()).sum::<f32>() / a.px.iter().map(|p| p[1]).sum::<f32>()
    }

    /// Every frame arrives once, the picture gets sharper with them and ends as the early picture of the plan; the
    /// survey is the same whether somebody watched or not.
    #[test]
    fn the_picture_grows_to_the_early_one_and_the_survey_does_not_change() {
        // (a test that holds the card for long would leave one of the two surveys to the processor)
        let _shared = crate::card_tests::CARD.read().unwrap_or_else(|e| e.into_inner());
        // (blurred enough to be seen in pixels of twice the size as well)
        let shot = Shot { w: 720, h: 480, n: 9, blur: 3.0, breathing: 0.0025, radial: 0.0, shake: 0.5, drift: 0.0, gain: 0.0004, read: 1e-6 };
        let stack = Stack::new(scene("slope", &shot), shot, 3);
        let seen: Mutex<Vec<(Ground, Arrival)>> = Default::default();
        let watched = quiet(|ctl| crate::survey_watched(&stack, &|g, a| seen.lock().unwrap().push((*g, a)), ctl)).unwrap();
        let alone = quiet(|ctl| crate::survey(&stack, true, ctl)).unwrap();
        let file = |s: &crate::Survey, name: &str| {
            let path = std::env::temp_dir().join(format!("graineo-growing-{}-{name}", std::process::id()));
            s.write(&path, b"").unwrap();
            let bytes = std::fs::read(&path).unwrap();
            std::fs::remove_file(&path).unwrap();
            bytes
        };
        assert!(file(&watched, "a") == file(&alone, "b"), "watching changed the survey");
        let seen = seen.into_inner().unwrap();
        assert_eq!(seen.iter().map(|s| s.1.i).collect::<Vec<_>>(), [4, 5, 6, 7, 8, 3, 2, 1, 0], "from the reference outwards");
        let plan = quiet(|ctl| watched.plan(&Settings { left_out: Some(Vec::new()), ..Default::default() }, ctl)).unwrap();
        let early = quiet(|ctl| watched.preview(&plan, ctl)).unwrap().unwrap();
        for halved in [false, true] {
            let mut growing = Growing::of(&seen[0].0, halved);
            let (px, k) = (growing.ground.size.px, 1 << halved as usize);
            // the early picture in the pixels of the merge, from the first of them that lies whole in it
            let (x, y) = (plan.area.x / (px / k), plan.area.y / (px / k));
            let (x0, y0) = (x.div_ceil(k), y.div_ceil(k));
            let (dx, dy) = (k * x0 - x, k * y0 - y);
            let (cw, ch) = ((early.w - dx) / k, (early.h - dy) / k);
            let mean = |i: usize, c: usize| (0..k * k).map(|j| early.px[(dy + k * (i / cw) + j / k) * early.w + dx + k * (i % cw) + j % k][c]).sum::<f32>() / (k * k) as f32;
            let goal = Merged { px: (0..cw * ch).map(|i| std::array::from_fn(|c| mean(i, c))).collect(), w: cw, h: ch, noise: early.noise };
            let mut left = Vec::new();
            for (_, a) in &seen {
                quiet(|ctl| growing.add(a, ctl)).unwrap();
                assert_eq!((growing.picture().w, growing.picture().h), (shot.w / px, shot.h / px), "the whole sensor");
                let now = Merged { px: growing.layers.picture((x0, y0), (cw, ch)), w: cw, h: ch, noise: early.noise };
                left.push(apart(&goal, &now));
            }
            println!("halved {halved}: left to the early picture: {left:?}");
            assert!(left.windows(2).all(|p| p[1] < p[0]), "{left:?}");
            // (halved before the merge instead of after it: 1.8 % stay, in the choice of the finest coefficients)
            assert!(left[8] < if halved { 0.5 } else { 0.2 } * left[0], "{left:?}");
            // and it lies where the early picture does: a pixel off is far worse, on every side alike
            let part = |x: usize, y: usize| Merged { px: growing.layers.picture((x, y), (cw - 1, ch - 1)), w: cw - 1, h: ch - 1, noise: early.noise };
            let inner = Merged { px: (0..(cw - 1) * (ch - 1)).map(|i| goal.px[i / (cw - 1) * cw + i % (cw - 1)]).collect(), w: cw - 1, h: ch - 1, noise: early.noise };
            let off = [(x0 + 1, y0), (x0 - 1, y0), (x0, y0 + 1), (x0, y0 - 1)].map(|(x, y)| apart(&inner, &part(x, y)));
            println!("a pixel off: {off:?}");
            assert!(off.iter().all(|o| *o > 4.0 * left[8] && (o / off[0] - 1.0).abs() < 0.05), "{off:?}");
            let share = growing.share(shot.n);
            assert!((share.iter().sum::<f32>() - 1.0).abs() < 1e-3 && share.iter().filter(|s| **s > 0.01).count() >= 7, "{share:?}");
        }
    }

    /// What watching costs per frame on one thread, for a picture of 1500 × 1000 (`--ignored --nocapture`).
    #[test]
    #[ignore]
    fn cost_per_frame() {
        let (w, h) = (6000, 4000);
        for by in [2, 3, 4] {
            let px = 2 * by;
            let size = Size { w: w / px, h: h / px, by, px };
            let ground = Ground { w, h, wb: [1.0; 3], noise: (1e-4, 1e-7), size, pattern: [[1; 6]; 6] };
            let picture: Arc<Vec<[f16; 3]>> = Arc::new((0..size.w * size.h).map(|i| [f16::from_f32(0.2 + 0.1 * ((i * 7919 % 101) as f32 / 101.0)); 3]).collect());
            let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
            pool.install(|| {
                let mut g = Growing::new(&ground);
                for i in 0..4 {
                    let a = Arrival { i, picture: picture.clone(), motion: Breathing { a: [2e-4, 1e-5, 0.3, -1e-5, 2e-4, 0.2], k: 0.0 }, gain: [1.0; 3] };
                    let t = std::time::Instant::now();
                    quiet(|ctl| g.add(&a, ctl)).unwrap();
                    let add = t.elapsed();
                    let _ = (g.picture(), g.share(4));
                    println!("{} x {}: add {add:.0?}, picture {:.0?}", size.w, size.h, t.elapsed() - add);
                }
            });
        }
    }
}
