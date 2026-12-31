//! The first pass over a stack: every frame is loaded once, laid onto the reference and measured. Loading starts in the
//! middle and goes outwards, because only neighbours look alike: each frame is fitted onto its neighbour, which already
//! lies in the geometry of the reference, and compared with a few further away. When all are in, [`settle`] finds the
//! motions that fit all comparisons, and what was measured on the frames goes to its place on the reference.
//!
//! All frames of the stack go into it, also those the result leaves out: the reference is the middle one of all, and
//! the motions are settled over all. So a [`Survey`] holds for every choice of frames and every border.

use crate::compare::Comparer;
use crate::defects::{self, Outlier};
use crate::specks;
use crate::depth::{depth_map, DepthMap, Volume};
use crate::geometry::{agreement, centre_of, fit, rival, warp, Breathing, Levels};
use crate::glare::{self, Light};
use crate::growing::{Arrival, Ground};
use crate::masked;
use crate::measure::{blown, sharpness};
use crate::movement::{level, Coarse};
use crate::pictures::Pictures;
use crate::settle::{settle, APART, FAR};
use crate::tie::{bonds, looked_at, Tie};
use crate::{Error, Source, MAX_FRAMES, MIN_FRAMES};
use merge_core::align::Centre;
use merge_core::frames::Frame;
use merge_core::img::Img;
use merge_core::pyramid::Plane;
use merge_core::render::{binned_rgb, frame_noise};
use merge_core::{profile, Control};
use rayon::prelude::*;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// Cells per block of the coarse brightness.
pub(crate) const BLOCK: usize = 8;
/// Longest edge of the images that are aligned.
const ALIGN_EDGE: usize = 1600;
/// Most cells of the depth map.
const MOST_CELLS: usize = 2_000_000;
/// Cells around a blown highlight whose sharpness is the highlight's.
const RIM: usize = 3;
/// Blocks around it that its spill reaches.
const GLARE: usize = 2;
/// Agreement with the neighbour below which an alignment is not believed.
const AGREES: f64 = 0.5;

/// What the first pass found out about the frames, whichever of them the result uses.
pub struct Survey {
    /// sensor size
    pub(crate) w: usize,
    pub(crate) h: usize,
    pub(crate) info: raw::Info,
    pub(crate) pattern: [[u8; 6]; 6],
    pub(crate) planar: bool,
    pub(crate) wb: [f32; 3],
    /// noise of white-balanced green per photosite (a, b)
    pub(crate) noise: (f32, f32),
    pub(crate) reference: usize,
    /// photosites with a wrong value in all frames
    pub(crate) defects: Vec<u32>,
    pub(crate) motion: Vec<Breathing>,
    pub(crate) gain: Vec<[f32; 3]>,
    /// frames that could not be aligned, ascending
    pub(crate) lost: Vec<usize>,
    /// sensor pixels per cell of the depth map
    pub(crate) cell: usize,
    pub(crate) volume: Volume,
    /// cells near blown photosites (> 0)
    pub(crate) hot: Vec<f32>,
    /// blocks near them
    pub(crate) glare: Vec<f32>,
    pub(crate) light: Light,
    pub(crate) coarse: Coarse,
    /// share of the depth map over all frames that is sharpest in each
    pub(crate) share: Vec<f32>,
    /// brightness of each frame as taken (log2 of the mean green)
    pub(crate) level: Vec<f32>,
    /// loss of detail of each frame against its neighbours ([`crate::unfit::losses`])
    pub(crate) loss: Vec<f32>,
    /// the frames small, if they were asked for
    pub(crate) pictures: Option<Pictures>,
    /// the depth map over all frames, until the first plan
    pub(crate) whole: Mutex<Option<DepthMap>>,
}

/// Size of the grids of a survey for a sensor of `w` × `h` pixels with cells of `cell`: cells, light, blocks.
pub(crate) fn grids(w: usize, h: usize, cell: usize) -> [(usize, usize); 3] {
    let (cw, ch) = ((w / cell).max(1), (h / cell).max(1));
    [(cw, ch), (cw.div_ceil(glare::PER), ch.div_ceil(glare::PER)), (cw.div_ceil(BLOCK), ch.div_ceil(BLOCK))]
}

/// Do the frames run from far to near? What the files do not tell counts as from near to far, the way cameras take a
/// focus bracket.
pub(crate) fn near_last(source: &dyn Source) -> bool {
    crate::near_first(source.distance(0), source.distance(source.len() - 1)) == Some(false)
}

impl Survey {
    pub fn frames(&self) -> usize {
        self.motion.len()
    }

    /// Size of the sensor.
    pub fn size(&self) -> (usize, usize) {
        (self.w, self.h)
    }

    /// White balance of the reference.
    pub fn wb(&self) -> [f32; 3] {
        self.wb
    }

    /// Noise of a single frame.
    pub fn noise(&self) -> raw::noise::NoiseModel {
        crate::fuse::noise_model(self.noise, self.wb)
    }

    /// Per frame where it lies on the reference, and the factor per colour to its brightness.
    pub fn laid(&self) -> (&[Breathing], &[[f32; 3]]) {
        (&self.motion, &self.gain)
    }

    pub(crate) fn take_whole(&self) -> Option<DepthMap> {
        self.whole.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Memory it holds between two plans.
    pub fn bytes(&self) -> u64 {
        let grids = self.volume.bytes() + self.light.bytes() + self.coarse.slices.iter().flatten().map(|s| s.len() * 4).sum::<usize>();
        (grids + (self.hot.len() + self.glare.len() + self.defects.len()) * 4) as u64 + self.pictures.as_ref().map_or(0, Pictures::bytes)
    }
}

/// What stays of a frame after loading.
struct Look {
    align: Levels,
    /// coarse colour, white-balanced
    blocks: Vec<[f32; 3]>,
}

/// What stands out in a frame and may be a defect of the sensor: in the mosaic, or in a finished picture.
#[derive(Clone, Default)]
struct Alone {
    outliers: Vec<Outlier>,
    specks: Vec<u32>,
}

/// What is measured on a frame alone, before it is known where it lies.
struct Seen {
    f: Frame,
    alone: Alone,
    look: Look,
    sharp: Plane,
    /// blown cells ([`pack`])
    white: Vec<u8>,
    picture: Vec<[half::f16; 3]>,
}

/// A frame the next ones are laid onto, in the geometry and brightness of the reference.
struct Near {
    i: usize,
    /// all of it, as long as it is the nearest
    whole: Levels,
    /// what the comparisons look at
    ties: Levels,
}

/// First pass. `pictures`: keep the frames small as well, for [`Survey::preview`].
pub fn survey(source: &dyn Source, pictures: bool, ctl: &Control) -> Result<Survey, Error> {
    survey_with(source, pictures, ctl, &mut Comparer::of_the_session())
}

/// Somebody who is told every frame once it is measured, on the thread of the pass: it only takes it.
pub type Audience<'a> = &'a (dyn Fn(&Ground, Arrival) + Sync);

/// [`survey`] with pictures, watched while it runs. What comes out is the same.
pub fn survey_watched(source: &dyn Source, audience: Audience, ctl: &Control) -> Result<Survey, Error> {
    survey_before(source, true, Some(audience), ctl, &mut Comparer::of_the_session())
}

pub(crate) fn survey_with(source: &dyn Source, pictures: bool, ctl: &Control, by: &mut Comparer) -> Result<Survey, Error> {
    survey_before(source, pictures, None, ctl, by)
}

fn survey_before(source: &dyn Source, pictures: bool, audience: Option<Audience>, ctl: &Control, by: &mut Comparer) -> Result<Survey, Error> {
    let n = source.len();
    if n < MIN_FRAMES {
        return Err(Error::TooFewFrames { n, min: MIN_FRAMES });
    }
    if n > MAX_FRAMES {
        return Err(Error::TooManyFrames { n, max: MAX_FRAMES });
    }
    let reference = n / 2;
    let mut first = crate::load(source, reference)?;
    let (w, h, pf) = (first.w, first.h, first.pf);
    let wb = first.info.wb.unwrap_or([1.0; 3]);
    let noise = frame_noise(&first, wb);
    let raw_noise = (noise.0 / wb[1].max(1e-6), noise.1 / wb[1].max(1e-6).powi(2));
    // the picture without what surrounds it and what stands out alone; which of that is a defect of the sensor only all
    // frames tell
    let clean = |f: &mut Frame| -> Result<Alone, Error> {
        profile("plan clean", || {
            masked::cover(f);
            let outliers = defects::outliers(f, raw_noise, &|| ctl.goes_on());
            let specks = specks::specks(f, raw_noise, &|| ctl.goes_on());
            ctl.check()?;
            defects::heal(f, &outliers.iter().filter(|o| o.alone()).map(|o| o.site).collect::<Vec<_>>());
            Ok(Alone { outliers, specks })
        })
    };
    let (mut outliers, mut specks) = (vec![Vec::new(); n], vec![Vec::new(); n]);
    let first_alone = clean(&mut first)?;
    let (info, pattern, planar) = (first.info.clone(), first.pattern, first.planar.is_some());

    let mut cell = 2 * pf;
    while (w / cell) * (h / cell) > MOST_CELLS {
        cell += pf;
    }
    let [(cw, ch), (lw, lh), (bw, bh)] = grids(w, h, cell);
    let cells = centre_of(w, h, cell as f64);
    let block_centre = centre_of(w, h, (cell * BLOCK) as f64);
    let floor = (4.0 * noise.1.max(0.0).sqrt()).max(8.0 * noise.0).max(1e-3);
    // the images that are aligned are linear (blur moves no edge there, as it would in a logarithm), in units in which
    // the typical brightness has the slope of a log2
    let unit = 1.44 / typical(&first.g).max(1e-6);
    let (lo, hi) = (-0.5, 0.9 * first.clip[1] * unit);
    let look = |f: &Frame| -> Look {
        profile("plan proxies", || {
            let (small, by) = halve_to(f.g.clone(), ALIGN_EDGE);
            let base = Img { p: small.p.par_iter().map(|v| v * unit).collect(), ..small };
            Look { align: Levels::new(base, (pf * by) as f64, w, h), blocks: blocks(f, wb, cell / pf * BLOCK, bw, bh) }
        })
    };

    // measured on the frames as they are; everything goes to its place on the reference once that is known
    let mut volume = Volume::new(cw, ch, n);
    volume.near_last = near_last(source);
    let mut white = vec![Vec::new(); n];
    let mut light = Light::new(lw, lh, n);
    let mut colours = vec![Vec::new(); n];
    // how the frames lie one after the other, and the comparisons that settle it
    let mut chain = vec![Breathing::default(); n];
    let mut ties: Vec<Tie> = Vec::new();
    let mut gain = vec![[1f32; 3]; n];
    let mut levels = vec![0f32; n];
    let mut lost: Vec<usize> = Vec::new();
    // shift from where a frame was expected, and the shortest other one that fits as well (pixels of the sensor)
    let mut steps = vec![0f64; n];
    let mut rivals: Vec<Option<f64>> = vec![None; n];
    let mut pictures = pictures.then(|| Pictures::of(&first, n));
    let small = pictures.as_ref().map(Pictures::size);

    let measured = |f: Frame, alone| -> Result<Seen, Error> {
        let look = look(&f);
        ctl.check()?;
        let sharp = profile("plan sharpness", || sharpness(&f, wb[1], noise, cell, cw, ch));
        ctl.check()?;
        let white = profile("plan blown", || pack(&blown(&f, cell, cw, ch)));
        let picture = small.map_or(Vec::new(), |size| profile("plan picture", || size.take(&f, wb)));
        Ok(Seen { f, alone, look, sharp, white, picture })
    };
    let seen = |i: usize| -> Result<Seen, Error> {
        ctl.check()?;
        let mut f = profile("plan load", || crate::load(source, i))?;
        if f.info.sensor != info.sensor || (f.w, f.h) != (w, h) || f.pattern != pattern || f.info.model != info.model {
            return Err(Error::Mismatch { path: f.path });
        }
        let alone = clean(&mut f)?;
        measured(f, alone)
    };
    let mut keep = |i: usize, s: Seen, m: Breathing, g: [f32; 3]| {
        volume.set(i, &s.sharp);
        levels[i] = (mean(&s.f.g)).max(floor).log2();
        profile("plan light", || light.set(i, &brightness(&s.f, wb[1] * g[1], cell / pf * glare::PER, lw, lh)));
        (outliers[i], specks[i]) = (s.alone.outliers, s.alone.specks);
        (white[i], colours[i]) = (s.white, s.look.blocks);
        if let Some(p) = pictures.as_mut() {
            p.frames[i] = Arc::new(s.picture);
            if let Some(audience) = audience {
                audience(&Ground { w, h, wb, noise, size: p.size, pattern }, Arrival { i, picture: p.frames[i].clone(), motion: m, gain: g });
            }
        }
    };

    // upwards from the reference, then downwards; the frame that comes next is always in work already
    let order: Vec<usize> = (reference + 1..n).chain((0..reference).rev()).collect();
    let (middle, next) = rayon::join(|| measured(first, first_alone), || order.first().map(|&i| seen(i)).transpose());
    let (middle, mut ahead) = (middle?, next?);
    let start_blocks = middle.look.blocks.clone();
    let onto_reference = || {
        let own = &middle.look.align;
        let whole = Levels::new(own.img[0].clone(), own.px, w, h);
        Near { i: reference, ties: looked_at(&whole, hi), whole }
    };
    // for both directions, before the frame itself is given away
    let mut starts = [onto_reference(), onto_reference()].into_iter();
    let mut done = 0;
    let tick = |done: &mut usize| {
        *done += 1;
        // (laying all frames out together and the depth map come after the last one)
        ctl.report(*done as f32 / (n as f32 * 1.06 + 1.0));
    };
    keep(reference, middle, Breathing::default(), [1.0; 3]);
    tick(&mut done);
    // the frames before, last one first, how the last two lay, the brightness of the last
    let mut near: VecDeque<Near> = VecDeque::new();
    let mut before: [Breathing; 2] = Default::default();
    let mut near_gain = [1f32; 3];
    for (k, &i) in order.iter().enumerate() {
        ctl.check()?;
        let Some(mut s) = ahead.take() else { break };
        if i == reference + 1 || i + 1 == reference {
            (near, before, near_gain) = (starts.by_ref().take(1).collect(), Default::default(), [1.0; 3]);
        }
        // a trend needs two frames; upwards the reference is the first of them
        let trend = if i > reference { i > reference + 1 } else { i + 2 < reference };
        let (laid, next) = profile("plan frame (wall)", || {
            rayon::join(
                || -> Result<(), Error> {
                    let l = &mut s.look;
                    let start = if trend { before[0].onwards(&before[1]) } else { before[0] };
                    // brightness first as next door, then measured on the aligned frame, then aligned once more
                    let (mut g, mut applied) = (near_gain, 1.0);
                    let mut m = start;
                    for _ in 0..2 {
                        let guess = factor(&start_blocks, &warp_blocks(&l.blocks, bw, bh, &m, &block_centre), 2.0 * floor).unwrap_or(g);
                        l.align.brighten(guess[1] / applied);
                        (g, applied) = (guess, guess[1]);
                        m = profile("plan align", || fit(by, &near[0].whole, &l.align, &m, lo, hi, ctl))?;
                    }
                    let next = &near[0].whole;
                    let lv = next.img.len().saturating_sub(2);
                    let fits = |m: &Breathing| agreement(&next.img[lv], &l.align.img[lv], m, &next.centre[lv], lo, hi).unwrap_or(1.0);
                    let found = m.plausible() && !(fits(&m) < AGREES && fits(&m) < fits(&start) + 0.05);
                    if found {
                        rivals[i] = profile("plan rivals", || rival(&near[0].whole, &l.align, &m, lo, hi));
                        if let Some(exact) = factor(&start_blocks, &warp_blocks(&l.blocks, bw, bh, &m, &block_centre), 2.0 * floor) {
                            l.align.brighten(exact[1] / g[1]);
                            g = exact;
                        }
                        profile("plan ties", || -> Result<(), Error> {
                            let at: Vec<&Near> = APART.iter().filter_map(|a| near.get(a - 1)).collect();
                            let onto: Vec<&Levels> = at.iter().map(|o| &o.ties).collect();
                            let bonds = bonds(by, &onto, &looked_at(&l.align, hi), &m, lo, hi, ctl)?;
                            ties.extend(at.iter().zip(bonds).map(|(o, bond)| Tie { i: o.i, j: i, bond }));
                            Ok(())
                        })?;
                    } else {
                        m = start;
                        lost.push(i);
                    }
                    let whole = profile("plan warp", || Levels::new(warp(&l.align.img[0], &m, &l.align.centre[0]), l.align.px, w, h));
                    // only the neighbour is fitted onto in full size
                    near[0].whole.clear();
                    near.truncate(FAR - 1);
                    near.push_front(Near { i, ties: looked_at(&whole, hi), whole });
                    before = [m, before[0]];
                    near_gain = g;
                    (chain[i], gain[i]) = (m, g);
                    steps[i] = (m.a[2] - start.a[2]).hypot(m.a[5] - start.a[5]) * Centre::of(w, h).s;
                    keep(i, s, m, g);
                    Ok(())
                },
                // all that needs no place of the frame, while the one before is laid onto its neighbour
                || order.get(k + 1).map(|&j| seen(j)).transpose(),
            )
        });
        laid?;
        ahead = next?;
        tick(&mut done);
    }

    let motion = profile("plan settle", || settle(&chain, reference, &ties));
    #[cfg(test)]
    let motion = by.known.take().unwrap_or(motion);
    let mut hot = vec![0f32; cw * ch];
    let light_centre = centre_of(w, h, (cell * glare::PER) as f64);
    let mut coarse = Coarse { w: bw, h: bh, slices: vec![Default::default(); n] };
    for (i, m) in motion.iter().enumerate() {
        ctl.check()?;
        volume.place(i, &|p| warp_cells(p, m, &cells));
        let white = warp_cells(&unpack(&std::mem::take(&mut white[i]), cw, ch), m, &cells);
        hot.par_iter_mut().zip(&white.v).for_each(|(o, v)| *o = o.max(*v));
        light.place(i, &|p| warp_cells(p, m, &light_centre), &white.v, cw);
        let b = warp_blocks(&std::mem::take(&mut colours[i]), bw, bh, m, &block_centre);
        if i != reference {
            gain[i] = factor(&start_blocks, &b, 2.0 * floor).unwrap_or(gain[i]);
        }
        let g = gain[i];
        coarse.slices[i] = std::array::from_fn(|c| level(&Plane { w: bw, h: bh, v: b.iter().map(|p| p[c] * g[c]).collect() }, 2.0 * floor));
    }

    let everyone: Vec<usize> = (0..n).collect();
    let hot = merge_core::img::max_filter(&hot, cw, ch, RIM);
    let all = profile("plan depth map", || depth_map(&volume, &everyone, volume.near_last, cell, &hot, &light, ctl))?;
    let mut near = vec![0f32; bw * bh];
    for (i, v) in hot.iter().enumerate() {
        let o = &mut near[(i / cw / BLOCK).min(bh - 1) * bw + (i % cw / BLOCK).min(bw - 1)];
        *o = o.max(*v);
    }
    let glare = merge_core::img::max_filter(&near, bw, bh, GLARE);
    lost.extend(doubtful(reference, &steps, &rivals));
    lost.sort_unstable();
    lost.dedup();
    let loss = profile("plan losses", || crate::unfit::losses(&volume, &levels));
    Ok(Survey {
        w,
        h,
        info,
        pattern,
        planar,
        wb,
        noise,
        reference,
        defects: if planar { specks::defects(&specks, &motion, &lost, (w, h)) } else { defects::persistent(&outliers) },
        motion,
        gain,
        lost,
        cell,
        volume,
        hot,
        glare,
        light,
        coarse,
        share: shares(&all, n),
        level: levels,
        loss,
        pictures,
        whole: Mutex::new(Some(all)),
    })
}

/// Frames of a picture that repeats which may lie on the wrong repetition: the frames of this stack move by more than
/// half of the way to the next one.
fn doubtful(reference: usize, steps: &[f64], rivals: &[Option<f64>]) -> Vec<usize> {
    // steps this many times the median one still happen
    const USUAL: f64 = 3.0;
    let mut sorted = steps.to_vec();
    sorted.sort_by(f64::total_cmp);
    let usual = USUAL * sorted[sorted.len() / 2];
    let doubt = |i: &usize| rivals[*i].is_some_and(|r| 2.0 * usual.max(steps[*i]) > r);
    // what is laid onto such a frame is as doubtful
    let up = (reference + 1..steps.len()).find(doubt).unwrap_or(steps.len());
    let down = (0..reference).rev().find(doubt).map_or(0, |i| i + 1);
    (0..down).chain(up..steps.len()).collect()
}

/// The same whatever the threads do (row by row).
fn mean(p: &Img) -> f32 {
    let rows: Vec<f32> = p.p.par_chunks(p.w.max(1)).map(|r| r.iter().sum::<f32>() / p.w as f32).collect();
    rows.iter().sum::<f32>() / p.h.max(1) as f32
}

fn halve_to(mut i: Img, edge: usize) -> (Img, usize) {
    let mut f = 1;
    while i.w.max(i.h) > edge {
        i = crate::geometry::half(&i);
        f *= 2;
    }
    (i, f)
}

/// Mean colour per block of `block` proxy pixels; blown photosites make a block unusable (NaN).
fn blocks(f: &Frame, wb: [f32; 3], block: usize, bw: usize, bh: usize) -> Vec<[f32; 3]> {
    let rgb = binned_rgb(f, wb);
    let (pw, ph) = (f.g.w, f.g.h);
    (0..bw * bh)
        .into_par_iter()
        .map(|i| {
            let (x0, y0) = (((i % bw) * block).min(pw - 1), ((i / bw) * block).min(ph - 1));
            let (mut s, mut n) = ([0f32; 3], 0f32);
            for y in y0..(y0 + block).min(ph) {
                for x in x0..(x0 + block).min(pw) {
                    if f.mx.at(x, y) >= 0.98 {
                        return [f32::NAN; 3];
                    }
                    let p = rgb[y * pw + x];
                    for c in 0..3 {
                        s[c] += p[c];
                    }
                    n += 1.0;
                }
            }
            s.map(|v| v / n)
        })
        .collect()
}

/// Mean green per block of `block` proxy pixels, `k` times brighter, as far as the sensor tells it (≤ 1).
fn brightness(f: &Frame, k: f32, block: usize, bw: usize, bh: usize) -> Plane {
    let (pw, ph) = (f.g.w, f.g.h);
    let v = (0..bw * bh)
        .into_par_iter()
        .map(|i| {
            let (x0, y0) = (((i % bw) * block).min(pw - 1), ((i / bw) * block).min(ph - 1));
            let (x1, y1) = ((x0 + block).min(pw), (y0 + block).min(ph));
            let s: f32 = (y0..y1).map(|y| f.g.p[y * pw + x0..y * pw + x1].iter().map(|v| (v * k).min(1.0)).sum::<f32>()).sum();
            (s / ((x1 - x0) * (y1 - y0)) as f32).max(1e-6)
        })
        .collect();
    Plane { w: bw, h: bh, v }
}

/// A coarse colour grid in the geometry of the reference (NaN outside).
fn warp_blocks(p: &[[f32; 3]], bw: usize, bh: usize, m: &Breathing, c: &Centre) -> Vec<[f32; 3]> {
    (0..bw * bh)
        .into_par_iter()
        .map(|i| {
            let (x, y) = m.at((i % bw) as f64, (i / bw) as f64, c);
            if x < 0.0 || y < 0.0 || x > (bw - 1) as f64 || y > (bh - 1) as f64 {
                return [f32::NAN; 3];
            }
            let (x0, y0) = (x as usize, y as usize);
            let (x1, y1) = ((x0 + 1).min(bw - 1), (y0 + 1).min(bh - 1));
            let (fx, fy) = (x.fract() as f32, y.fract() as f32);
            std::array::from_fn(|c| (p[y0 * bw + x0][c] * (1.0 - fx) + p[y0 * bw + x1][c] * fx) * (1.0 - fy) + (p[y1 * bw + x0][c] * (1.0 - fx) + p[y1 * bw + x1][c] * fx) * fy)
        })
        .collect()
}

/// Factor per colour from `m` to `r` (median of the ratios of blocks well above the noise); `None`: too little to tell.
fn factor(r: &[[f32; 3]], m: &[[f32; 3]], floor: f32) -> Option<[f32; 3]> {
    let mut out = [1f32; 3];
    for (c, o) in out.iter_mut().enumerate() {
        let mut q: Vec<f32> = r.iter().zip(m).filter(|(a, b)| a[c] > floor && b[c] > floor).map(|(a, b)| a[c] / b[c]).collect();
        if q.len() < 24 {
            return None;
        }
        let k = q.len() / 2;
        q.select_nth_unstable_by(k, f32::total_cmp);
        *o = q[k];
    }
    Some(out)
}

/// Eight cells of a mask (0 or 1) per byte: every frame has one until the stack is settled.
fn pack(p: &Plane) -> Vec<u8> {
    p.v.par_chunks(8).map(|c| c.iter().enumerate().fold(0, |o, (k, v)| o | ((*v > 0.0) as u8) << k)).collect()
}

fn unpack(b: &[u8], w: usize, h: usize) -> Plane {
    Plane { w, h, v: (0..w * h).into_par_iter().map(|i| (b[i / 8] >> (i % 8) & 1) as f32).collect() }
}

/// Median of an image.
fn typical(i: &Img) -> f32 {
    let mut v: Vec<f32> = i.p.iter().step_by(7).copied().collect();
    let k = v.len() / 2;
    if v.is_empty() {
        return 0.0;
    }
    *v.select_nth_unstable_by(k, f32::total_cmp).1
}

fn warp_cells(p: &Plane, m: &Breathing, c: &Centre) -> Plane {
    let mut out = Plane::new(p.w, p.h);
    let (mx, my) = ((p.w - 1) as f64, (p.h - 1) as f64);
    out.v.par_chunks_mut(p.w).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            let (xs, ys) = m.at(x as f64, y as f64, c);
            if xs < -0.5 || ys < -0.5 || xs > mx + 0.5 || ys > my + 0.5 {
                continue;
            }
            let (xs, ys) = (xs.clamp(0.0, mx), ys.clamp(0.0, my));
            let (x0, y0) = (xs as usize, ys as usize);
            let (x1, y1) = ((x0 + 1).min(p.w - 1), (y0 + 1).min(p.h - 1));
            let (fx, fy) = (xs.fract() as f32, ys.fract() as f32);
            *o = (p.v[y0 * p.w + x0] * (1.0 - fx) + p.v[y0 * p.w + x1] * fx) * (1.0 - fy) + (p.v[y1 * p.w + x0] * (1.0 - fx) + p.v[y1 * p.w + x1] * fx) * fy;
        }
    });
    out
}

/// Share of the certain cells per frame.
fn shares(d: &DepthMap, n: usize) -> Vec<f32> {
    let mut s = vec![0f64; n];
    for c in &d.cells {
        s[(c.at.round().max(0.0) as usize).min(n - 1)] += (c.certain > 0.5) as u8 as f64;
    }
    let all: f64 = s.iter().sum::<f64>().max(1.0);
    s.iter().map(|v| (v / all) as f32).collect()
}
