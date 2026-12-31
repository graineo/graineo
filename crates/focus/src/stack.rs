//! Stacking one band of rows: the interface the second pass ([`crate::fuse`]) works with, and the reference on the
//! processor. The graphics card has its own implementation of the same steps ([`crate::card`]); which of the two
//! computes is decided once, by the pass: the card takes the whole picture, the processor band by band.

use crate::fuse::{Curve, Fuser, Method, Noise, Prior};
use crate::plan::Plan;
use merge_core::align::Centre;
use merge_core::img::Lanczos;
use merge_core::pyramid::Plane;
use merge_core::render::sample_rgb;
use merge_core::{profile, Control, Error};
use rayon::prelude::*;
use std::ops::Range;

/// A band of rows of the result with the margin the pyramid needs, and what its computation depends on.
pub(crate) struct Band<'a> {
    /// there is little memory: what is done with goes back to the system at once
    pub sparing: bool,
    pub plan: &'a Plan,
    pub method: Method,
    pub curve: Curve,
    /// per level of the pyramid
    pub noise: &'a [Noise],
    /// where the choice is made on a small area ([`crate::depth::DepthMap::tight`])
    pub tight: Option<&'a Prior>,
    pub lanczos: &'a Lanczos,
    pub centre: Centre,
    /// the frames that contribute
    pub frames: &'a [usize],
    /// first pixel on the sensor, size
    pub x0: usize,
    pub y0: usize,
    pub w: usize,
    pub h: usize,
    /// the rows that are wanted, the others are margin
    pub keep: Range<usize>,
}

/// Why a band was not finished.
#[derive(Debug)]
pub(crate) enum Stop {
    /// the merge ends (cancelled, a file that cannot be read)
    Merge(Error),
    /// the card failed: nothing of the stack counts, it is computed again
    Card(pools::GpuError),
}

impl From<Error> for Stop {
    fn from(e: Error) -> Stop {
        Stop::Merge(e)
    }
}

impl From<pools::GpuError> for Stop {
    fn from(e: pools::GpuError) -> Stop {
        Stop::Card(e)
    }
}

/// The running weighted sum of the frames of a band.
pub(crate) trait Stacker: Send {
    /// Adds frame `i`: its colour on the sensor (white-balanced, linear) and its weight on the cell grid.
    fn add(&mut self, i: usize, rgb: Vec<[f32; 3]>, prior: &Prior, ctl: &Control) -> Result<(), Stop>;
    /// The rows [`Band::keep`] of the stack in linear light.
    fn finish(self: Box<Self>, out: &mut [[f32; 3]], ctl: &Control) -> Result<(), Stop>;
}

/// The reference.
pub(crate) struct Processor<'a> {
    band: &'a Band<'a>,
    pub(crate) fuser: Fuser,
}

impl<'a> Processor<'a> {
    pub fn new(band: &'a Band<'a>) -> Processor<'a> {
        let (x0, y0) = (band.x0 as f64, band.y0 as f64);
        let mut size = (band.w, band.h);
        let tight = band.tight.iter().flat_map(|t| (0..band.noise.len() - 1).map(move |l| (t, l))).map(|(t, l)| {
            let p = t.at(x0, y0, (1usize << l) as f64, size.0, size.1);
            size = (size.0.div_ceil(2), size.1.div_ceil(2));
            p
        });
        let tight = tight.collect();
        Processor { band, fuser: Fuser::new(band.w, band.h, band.noise.to_vec(), band.method, tight).sparing(band.sparing) }
    }
}

impl Stacker for Processor<'_> {
    fn add(&mut self, i: usize, rgb: Vec<[f32; 3]>, prior: &Prior, ctl: &Control) -> Result<(), Stop> {
        let Band { plan, curve, lanczos, centre, w, h, .. } = self.band;
        let (w, h) = (*w, *h);
        let (x0, y0) = (self.band.x0 as f64, self.band.y0 as f64);
        let (m, g) = (plan.motion[i], plan.gain[i]);
        let mut colour = [Plane::new(w, h), Plane::new(w, h), Plane::new(w, h)];
        let [r, gr, b] = &mut colour;
        let warp = |(y, ((r, gr), b)): (usize, ((&mut [f32], &mut [f32]), &mut [f32]))| {
            for x in if ctl.goes_on() { 0..w } else { 0..0 } {
                let (xs, ys) = m.at(x0 + x as f64, y0 + y as f64, centre);
                let p = sample_rgb(&rgb, plan.w, plan.h, lanczos, xs.clamp(0.0, (plan.w - 1) as f64), ys.clamp(0.0, (plan.h - 1) as f64));
                r[x] = curve.to(p[0] * g[0]);
                gr[x] = curve.to(p[1] * g[1]);
                b[x] = curve.to(p[2] * g[2]);
            }
        };
        profile("fuse warp", || r.v.par_chunks_mut(w).zip(gr.v.par_chunks_mut(w)).zip(b.v.par_chunks_mut(w)).enumerate().for_each(warp));
        self.fuser.done_with(rgb);
        ctl.check()?;
        profile("fuse pyramid", || self.fuser.add(colour, &|l, lw, lh| prior.at(x0, y0, (1usize << l) as f64, lw, lh), ctl))?;
        Ok(())
    }

    fn finish(self: Box<Self>, out: &mut [[f32; 3]], ctl: &Control) -> Result<(), Stop> {
        let (w, from, curve) = (self.band.w, self.band.keep.start, self.band.curve);
        let done = profile("fuse collapse", || self.fuser.finish());
        ctl.check()?;
        out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let o = (from + y) * w;
            for (x, p) in row.iter_mut().enumerate() {
                *p = std::array::from_fn(|c| curve.from(done[c].v[o + x]));
            }
        });
        Ok(())
    }
}
