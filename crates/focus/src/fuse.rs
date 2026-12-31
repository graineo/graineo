//! The second pass: the aligned frames as Laplacian pyramids, averaged with weights per coefficient. A weight is the
//! prior of the depth map times a power of the local band energy over the noise, so that structure wins over blur and
//! noise is averaged instead of selected. Memory does not grow with the number of frames.

use crate::card::Card;
use crate::measure::smooth;
use crate::memory::{room, Cut, Size};
use crate::plan::Plan;
use crate::stack::{Band, Processor, Stacker, Stop};
use crate::Source;
use merge_core::align::Centre;
use merge_core::img::Lanczos;
use merge_core::pyramid::{collapse, expand, gaussian_pyramid, reduce, Plane};
use merge_core::render::{frame_rgb, DemosaicHook};
use merge_core::frames::Frame;
use merge_core::{profile, Control, Error, Merged};
use rayon::prelude::*;

/// Which frames may contribute where. [`Method::Auto`] is what a stack uses; the others exist for measurements.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Method {
    #[default]
    Auto,
    /// the sharpest coefficient of all frames, no depth map ("pyramid")
    Sharpest,
    /// the frames next to the depth, no look at the coefficients ("depth map")
    Depth,
    /// one frame alone
    Only(usize),
}

/// Exponent of the weight per level: hard choice for the fine bands, softer for the coarse ones.
pub(crate) const POWER: [f32; 8] = [3.2, 3.2, 2.4, 2.0, 1.6, 1.2, 1.2, 1.2];
/// Energy over noise from which structure decides; below it the frames are averaged.
pub(crate) const SOFT: f32 = 3.0;
/// Energy over noise that counts as noise.
pub(crate) const NOISE_ENERGY: f32 = 2.0;
const MOST_LEVELS: usize = 7;
/// How much harder the choice is where it is made on a small area.
pub(crate) const HARDER: f32 = 1.5;
/// Evidence that counts as none when two measures of it are multiplied.
pub(crate) const FAINT: f32 = 0.02;

/// Root with a linear foot: the noise of a photo is about the same everywhere in it, and errors weigh as the eye sees
/// them. Odd below the foot, so that noise around black keeps its mean.
#[derive(Clone, Copy, Debug)]
pub struct Curve {
    foot: f32,
}

impl Curve {
    pub fn of(noise: (f32, f32)) -> Curve {
        Curve { foot: (0.375 * noise.0 + noise.1 / noise.0.max(1e-9)).clamp(1e-5, 0.05) }
    }
    pub(crate) fn foot(self) -> f32 {
        self.foot
    }
    #[inline]
    pub fn to(self, v: f32) -> f32 {
        if v >= 0.0 {
            (v + self.foot).sqrt()
        } else {
            self.foot.sqrt() + v * 0.5 / self.foot.sqrt()
        }
    }
    #[inline]
    pub fn from(self, z: f32) -> f32 {
        let s = self.foot.sqrt();
        if z >= s {
            z * z - self.foot
        } else {
            (z - s) * 2.0 * s
        }
    }
}

fn brightness(p: [f32; 3]) -> f32 {
    0.25 * p[0] + 0.5 * p[1] + 0.25 * p[2]
}

fn grey(p: &[Plane; 3]) -> Plane {
    Plane { w: p[0].w, h: p[0].h, v: (0..p[0].v.len()).into_par_iter().map(|i| brightness([p[0].v[i], p[1].v[i], p[2].v[i]])).collect() }
}

fn squares(p: &Plane) -> Plane {
    Plane { w: p.w, h: p.h, v: p.v.par_iter().map(|v| v * v).collect() }
}

/// Energy of a band around every place (5-tap binomial smoothing of the squares).
fn energy(band: &Plane) -> Plane {
    smooth(&smooth(&squares(band)))
}

/// Energy of what a level has over its own 3 × 3 surroundings, on the smallest area that still says something: next to
/// a strong edge the band itself (and its energy) reaches 5 pixels and more over what lies beside it, this 2.
fn close_energy(level: &Plane) -> Plane {
    let mut low = smooth(level);
    low.v.par_iter_mut().zip(&level.v).for_each(|(l, v)| *l = v - *l);
    smooth(&squares(&low))
}

/// Noise energy of the brightness on a level (in the root domain): of its band, and of what [`close_energy`] sees.
#[derive(Clone, Copy, Debug)]
pub struct Noise {
    pub band: f32,
    pub detail: f32,
}

/// Running weighted sum of Laplacian pyramids.
pub struct Fuser {
    levels: Vec<Level>,
    noise: Vec<Noise>,
    method: Method,
    /// per level where the choice is made on a small area ([`crate::depth::DepthMap::tight`]); empty: nowhere
    tight: Vec<Plane>,
    /// pictures go back to the system as soon as they are done with
    sparing: bool,
}

struct Level {
    w: usize,
    h: usize,
    /// weighted colour and weight
    sum: Vec<[f32; 4]>,
}

pub fn levels_for(w: usize, h: usize) -> usize {
    let mut n = 1;
    let mut m = w.min(h);
    while m >= 24 && n < MOST_LEVELS {
        m /= 2;
        n += 1;
    }
    n
}

impl Fuser {
    /// As many levels as `noise` tells of. `tight`: see [`Fuser`].
    pub fn new(w: usize, h: usize, noise: Vec<Noise>, method: Method, tight: Vec<Plane>) -> Fuser {
        let (mut lw, mut lh) = (w, h);
        let levels = noise
            .iter()
            .map(|_| {
                let l = Level { w: lw, h: lh, sum: vec![[0.0; 4]; lw * lh] };
                (lw, lh) = (lw.div_ceil(2), lh.div_ceil(2));
                l
            })
            .collect();
        Fuser { levels, noise, method, tight, sparing: false }
    }

    pub(crate) fn sparing(self, sparing: bool) -> Fuser {
        Fuser { sparing, ..self }
    }

    pub(crate) fn done_with<T: Copy>(&self, v: Vec<T>) {
        if self.sparing {
            pools::platform::give_back(v);
        }
    }

    /// How much structure `band` and the level it is taken from (`level`: its brightness) show over the noise.
    fn evidence(&self, l: usize, band: &[Plane; 3], level: &Plane) -> Plane {
        let noise = self.noise[l];
        let over = |e: f32, noise: f32| (e / noise.max(1e-20) - NOISE_ENERGY).clamp(0.0, 1e6) / SOFT;
        let mut out = energy(&grey(band));
        out.v.par_iter_mut().for_each(|v| *v = over(*v, noise.band));
        if let Some(t) = self.tight.get(l).filter(|t| t.v.iter().any(|v| *v > 0.0)) {
            let close = close_energy(level);
            out.v.par_iter_mut().zip(&close.v).zip(&t.v).filter(|(_, t)| **t > 0.0).for_each(|((o, c), t)| {
                *o = ((over(*c, noise.detail) + FAINT).powf(*t) * (*o + FAINT).powf(1.0 - t) - FAINT).max(0.0);
            });
        }
        out
    }

    /// Add a frame (three planes in the root domain). `prior(l)`: its weight on level `l`.
    pub fn add(&mut self, colour: [Plane; 3], prior: &(dyn Fn(usize, usize, usize) -> Plane + Sync), ctl: &Control) -> Result<(), Error> {
        let n = self.levels.len();
        let look = matches!(self.method, Method::Auto | Method::Sharpest);
        let mut cur = colour;
        // structure of the finer levels: what is sharp there is not blurred here
        let mut finer: Option<Plane> = None;
        for l in 0..n {
            ctl.check()?;
            let last = l + 1 == n;
            let level = (look && !last).then(|| grey(&cur));
            let (band, next) = if last {
                (cur.clone(), None)
            } else {
                let next: [Plane; 3] = std::array::from_fn(|c| reduce(&cur[c]));
                for c in 0..3 {
                    let up = expand(&next[c], cur[c].w, cur[c].h);
                    cur[c].v.par_iter_mut().zip(up.v.par_iter()).for_each(|(a, b)| *a -= b);
                    self.done_with(up.v);
                }
                (std::mem::replace(&mut cur, [Plane::new(0, 0), Plane::new(0, 0), Plane::new(0, 0)]), Some(next))
            };
            let evidence = level.map(|level| {
                let mut e = self.evidence(l, &band, &level);
                if let Some(f) = finer.take() {
                    e.v.par_iter_mut().zip(&reduce(&f).v).for_each(|(e, f)| *e += f);
                    self.done_with(f.v);
                }
                self.done_with(level.v);
                e
            });
            ctl.check()?;
            let power = POWER[l.min(POWER.len() - 1)];
            let tight = self.tight.get(l);
            let level = &mut self.levels[l];
            let q = prior(l, level.w, level.h);
            level.sum.par_iter_mut().enumerate().for_each(|(i, s)| {
                let mut w = q.v[i];
                if let Some(e) = &evidence {
                    let t = tight.map_or(0.0, |t| t.v[i]);
                    w *= (1.0 + e.v[i]).powf(power * (1.0 + (HARDER - 1.0) * t));
                }
                for c in 0..3 {
                    s[c] += w * band[c].v[i];
                }
                s[3] += w;
            });
            band.into_iter().chain([q]).for_each(|p| self.done_with(p.v));
            finer = evidence;
            if let Some(next) = next {
                cur = next;
            }
        }
        Ok(())
    }

    /// Sum of the weights so far on level `l` (none when there is no such level).
    pub(crate) fn weights(&self, l: usize) -> Plane {
        self.levels.get(l).map_or(Plane::new(0, 0), |l| Plane { w: l.w, h: l.h, v: l.sum.iter().map(|s| s[3]).collect() })
    }

    pub fn finish(self) -> [Plane; 3] {
        self.so_far()
    }

    /// The merge of what was added until now; more may follow.
    pub(crate) fn so_far(&self) -> [Plane; 3] {
        std::array::from_fn(|c| {
            let p: Vec<Plane> = self.levels.iter().map(|l| Plane { w: l.w, h: l.h, v: l.sum.par_iter().map(|s| if s[3] > 0.0 { s[c] / s[3] } else { 0.0 }).collect() }).collect();
            collapse(&p)
        })
    }
}

/// Weight map on the cell grid of the sensor, sampled at the pixels of a pyramid level.
pub struct Prior {
    levels: Vec<Plane>,
    cell: f64,
}

impl Prior {
    pub fn new(map: Plane, cell: usize) -> Prior {
        Prior { levels: gaussian_pyramid(map, Prior::LEVELS), cell: cell as f64 }
    }

    const LEVELS: usize = 6;

    pub(crate) fn levels(&self) -> &[Plane] {
        &self.levels
    }

    /// Values of all levels of a map of `w` × `h` cells.
    pub(crate) fn size(w: usize, h: usize) -> usize {
        (0..Prior::LEVELS).map(|l| w.div_ceil(1 << l) * h.div_ceil(1 << l)).sum()
    }

    /// The level that is read at pixels of `px` sensor pixels a side.
    pub(crate) fn level_for(&self, px: f64) -> usize {
        let mut l = 0;
        while l + 1 < self.levels.len() && self.cell * (1u32 << (l + 1)) as f64 <= px {
            l += 1;
        }
        l
    }

    pub fn highest(&self, y0: f64, y1: f64) -> f32 {
        let p = &self.levels[0];
        let (a, b) = (((y0 / self.cell) as usize).saturating_sub(1).min(p.h), ((y1 / self.cell) as usize + 2).min(p.h));
        p.v[a * p.w..b * p.w].iter().copied().fold(0.0, f32::max)
    }

    /// `w` × `h` pixels of `px` sensor pixels a side, the first one centred on (x0, y0).
    pub fn at(&self, x0: f64, y0: f64, px: f64, w: usize, h: usize) -> Plane {
        let l = self.level_for(px);
        let p = &self.levels[l];
        let scale = 1.0 / (self.cell * (1u32 << l) as f64);
        // cell c of the finest grid is centred on (c + 0.5)·cell − 0.5; coarser grids keep the centre of every 2^l-th
        let origin = 0.5 * self.cell - 0.5;
        let mut out = Plane::new(w, h);
        out.v.par_chunks_mut(w.max(1)).enumerate().for_each(|(y, row)| {
            let v = ((y0 + y as f64 * px - origin) * scale).clamp(0.0, (p.h - 1) as f64);
            let (iy, fy) = (v as usize, v.fract() as f32);
            let (r0, r1) = (iy * p.w, (iy + 1).min(p.h - 1) * p.w);
            for (x, o) in row.iter_mut().enumerate() {
                let u = ((x0 + x as f64 * px - origin) * scale).clamp(0.0, (p.w - 1) as f64);
                let (ix, fx) = (u as usize, u.fract() as f32);
                let i1 = (ix + 1).min(p.w - 1);
                let a = p.v[r0 + ix] + fx * (p.v[r0 + i1] - p.v[r0 + ix]);
                let b = p.v[r1 + ix] + fx * (p.v[r1 + i1] - p.v[r1 + ix]);
                *o = a + fy * (b - a);
            }
        });
        out
    }
}

/// A prior below this in a whole band: the frame is not needed there.
const NEEDED: f32 = 1e-4;

/// Merge the frames of `source` as planned: on the graphics card where it may and can compute, otherwise on the
/// processor (the reference).
pub fn fuse(source: &dyn Source, plan: &Plan, method: Method, hook: Option<&DemosaicHook>, ctl: &Control) -> Result<Merged, Error> {
    let room = room(source, plan);
    fuse_within(source, plan, method, hook, ctl, Size::of(plan).bands(room), room, &mut Card::of_the_session())
}

/// Rows a band needs above and below for the same result as in one piece.
pub(crate) fn margin(area: raw::Region) -> usize {
    8 << (levels_for(area.w, area.h) - 1)
}

/// [`fuse`] with `bands` bands where the processor computes, whatever memory there is.
#[cfg(test)]
pub(crate) fn fuse_with(source: &dyn Source, plan: &Plan, method: Method, hook: Option<&DemosaicHook>, ctl: &Control, bands: impl Into<Cut>, card: &mut Card) -> Result<Merged, Error> {
    fuse_within(source, plan, method, hook, ctl, bands.into(), None, card)
}

/// `bands`: how the processor computes; the card asks itself how it fits `room`. It takes the whole picture or nothing;
/// what it did not finish is computed from the start.
#[allow(clippy::too_many_arguments)]
fn fuse_within(source: &dyn Source, plan: &Plan, method: Method, hook: Option<&DemosaicHook>, ctl: &Control, bands: Cut, room: Option<u64>, card: &mut Card) -> Result<Merged, Error> {
    let area = plan.area;
    let levels = levels_for(area.w, area.h);
    let step = 1usize << (levels - 1);
    let margin = margin(area);
    let curve = Curve::of(plan.noise);
    let noise = noise_gain(plan, curve, levels)?;
    let tight = (method == Method::Auto && plan.depth.tight.iter().any(|v| *v > 0.0)).then(|| Prior::new(Plane { w: plan.depth.w, h: plan.depth.h, v: plan.depth.tight.clone() }, plan.depth.cell));
    let lanczos = Lanczos::new();
    let used = plan.used();
    let mut px = vec![[0f32; 3]; area.w * area.h];
    // a band that is computed again does not move the progress back
    let furthest = std::cell::Cell::new(0f32);
    let mut from = 0;
    while from < area.h {
        let strips = if from == 0 { card.strips(plan, levels, margin, room) } else { None };
        let rows = if strips.is_some() { area.h } else { area.h.div_ceil(bands.parts) };
        let to = (from + rows.next_multiple_of(step)).min(area.h);
        let (top, bottom) = (from.saturating_sub(margin), (to + margin).min(area.h));
        let frames = profile("fuse prior", || -> Result<Vec<usize>, Error> {
            let (y0, y1) = ((area.y + top) as f64, (area.y + bottom) as f64);
            let mut frames = Vec::new();
            for &i in &used {
                ctl.check()?;
                if Prior::new(plan.prior(i, &method), plan.depth.cell).highest(y0, y1) > NEEDED {
                    frames.push(i);
                }
            }
            Ok(frames)
        })?;
        let band = Band { sparing: !strips.map_or(bands, |(cut, _)| cut).ahead, plan, method, curve, noise: &noise, tight: tight.as_ref(), lanczos: &lanczos, centre: Centre::of(plan.w, plan.h), frames: &frames, x0: area.x, y0: area.y + top, w: area.w, h: bottom - top, keep: from - top..to - top };
        let report = |part: f32| {
            furthest.set(furthest.get().max((from as f32 + part * (to - from) as f32) / area.h as f32));
            ctl.report(furthest.get());
        };
        let out = &mut px[from * area.w..to * area.w];
        let stacked = match strips {
            Some((cut, _)) => card.stacker(&band, margin, cut.parts).map_err(Stop::Card).and_then(|s| stack(source, &band, s, Ahead::colour(cut), hook, ctl, &report, out)),
            None => {
                let _step = pools::compute_path::on_processor(pools::Stage::FocusStack, None);
                stack(source, &band, Box::new(Processor::new(&band)), Ahead::file(bands), hook, ctl, &report, out)
            }
        };
        match stacked {
            Ok(()) => {
                from = to;
                card.finished += strips.is_some() as usize;
            }
            Err(Stop::Merge(e)) => return Err(e),
            Err(Stop::Card(e)) => card.failed(&e),
        }
    }
    Ok(Merged { px, w: area.w, h: area.h, noise: plan.noise_of(&method) })
}

/// A frame on its way to the stack.
enum Loaded {
    File(Frame),
    Colour(Vec<[f32; 3]>),
}

/// What is done for the next frame while one is added.
#[derive(Clone, Copy, PartialEq)]
enum Ahead {
    /// nothing: there is no memory for a second one
    Nothing,
    /// its file is read
    File,
    /// it is demosaiced as well (the stacker leaves the processor free)
    Colour,
}

impl Ahead {
    fn file(cut: Cut) -> Ahead {
        if cut.ahead { Ahead::File } else { Ahead::Nothing }
    }
    fn colour(cut: Cut) -> Ahead {
        if cut.ahead { Ahead::Colour } else { Ahead::Nothing }
    }
}

/// Adds the frames of `band` one after the other to `stacker` and writes the result to `out`.
#[allow(clippy::too_many_arguments)]
fn stack(source: &dyn Source, band: &Band, mut stacker: Box<dyn Stacker + '_>, ahead: Ahead, hook: Option<&DemosaicHook>, ctl: &Control, report: &dyn Fn(f32), out: &mut [[f32; 3]]) -> Result<(), Stop> {
    let plan = band.plan;
    let colour = |mut frame: Frame| -> Result<Vec<[f32; 3]>, Error> {
        profile("fuse clean", || {
            crate::masked::cover(&mut frame);
            crate::defects::heal(&mut frame, &plan.defects);
            crate::specks::heal(&mut frame, &plan.defects);
            ctl.check()?;
            merge_core::render::reconstruct_highlights(&mut frame, plan.wb);
            ctl.check()
        })?;
        let rgb = profile("fuse colour", || frame_rgb(&mut frame, plan.wb, false, hook, &|| ctl.check()))?;
        ctl.check()?;
        Ok(rgb)
    };
    let load = |k: usize| -> Result<Option<Loaded>, Error> {
        let Some(&i) = band.frames.get(k) else { return Ok(None) };
        let frame = profile("fuse load", || crate::load(source, i))?;
        ctl.check()?;
        Ok(Some(if ahead == Ahead::Colour { Loaded::Colour(colour(frame)?) } else { Loaded::File(frame) }))
    };
    let mut next = load(0)?;
    for (k, &i) in band.frames.iter().enumerate() {
        ctl.check()?;
        let Some(loaded) = next.take() else { break };
        let add = || -> Result<(), Stop> {
            let rgb = match loaded {
                Loaded::File(frame) => colour(frame)?,
                Loaded::Colour(rgb) => rgb,
            };
            ctl.check()?;
            let prior = profile("fuse prior", || Prior::new(plan.prior(i, &band.method), plan.depth.cell));
            stacker.add(i, rgb, &prior, ctl)
        };
        if ahead == Ahead::Nothing {
            add()?;
            next = load(k + 1)?;
        } else {
            let (added, loaded) = rayon::join(add, || load(k + 1));
            added?;
            next = loaded?;
        }
        report((k + 1) as f32 / band.frames.len() as f32);
    }
    stacker.finish(out, ctl)
}

/// The noise of white-balanced green as one line per colour, as a single RAW has it.
pub(crate) fn noise_model((a, b): (f32, f32), wb: [f32; 3]) -> raw::noise::NoiseModel {
    let per = |c: usize| wb[c] / wb[1].max(1e-6);
    raw::noise::NoiseModel { a: std::array::from_fn(|c| a * per(c)), b: std::array::from_fn(|c| b * per(c) * per(c)) }
}

/// Noise energy of the brightness per band after demosaic and warp, measured on a flat grey patch with the noise of the
/// stack.
pub(crate) fn noise_gain(plan: &Plan, curve: Curve, levels: usize) -> Result<Vec<Noise>, Error> {
    const N: usize = 192;
    let mut state = 0x1234_5678_9ABC_DEF1u64;
    let mut unit = || {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        (state.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut normal = || (0..12).map(|_| unit()).sum::<f64>() - 6.0;
    let grey = 0.2f64;
    let (a, b) = (plan.noise.0 as f64 / plan.wb[1] as f64, plan.noise.1 as f64 / (plan.wb[1] as f64).powi(2));
    let mut info = plan.info.clone();
    (info.width, info.height) = (N, N);
    let mut value = |c: usize| {
        let v = grey / plan.wb[c].max(1e-6) as f64;
        (v + normal() * (a * v + b).max(0.0).sqrt()) as f32
    };
    let mut frame = if plan.planar {
        let rgb = (0..N * N).map(|_| std::array::from_fn(&mut value)).collect();
        merge_core::frames::from_planar(Default::default(), info, rgb, N, N, [1.0; 3])
    } else {
        let mosaic = (0..N * N).map(|i| value(plan.pattern[(i / N) % 6][(i % N) % 6] as usize)).collect();
        merge_core::frames::from_mosaic(Default::default(), info, mosaic, plan.pattern)
    };
    let rgb = frame_rgb(&mut frame, plan.wb, false, None, &|| Ok(()))?;
    let mut p = Plane { w: N, h: N, v: rgb.iter().map(|p| brightness(p.map(|v| curve.to(v)))).collect() };
    let mean = |v: &mut dyn Iterator<Item = f32>, n: usize| (v.map(|v| v * v).sum::<f32>() / n as f32).max(1e-14);
    let mut out: Vec<Noise> = Vec::with_capacity(levels);
    for _ in 0..levels {
        if p.w < 6 {
            let last = out.last().copied().unwrap_or(Noise { band: 1e-8, detail: 1e-8 });
            out.push(Noise { band: last.band / 4.0, detail: last.detail / 4.0 });
            continue;
        }
        let low = reduce(&p);
        let up = expand(&low, p.w, p.h);
        let around = smooth(&p);
        let n = p.v.len();
        out.push(Noise { band: mean(&mut p.v.iter().zip(&up.v).map(|(a, b)| a - b), n), detail: mean(&mut p.v.iter().zip(&around.v).map(|(a, b)| a - b), n) });
        p = low;
    }
    Ok(out)
}
