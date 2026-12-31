//! Photosites that are too bright or too dark in every frame. In a single photo they are specks; in a stack they stay on
//! the sensor while the picture grows or shrinks under them, look sharp in every frame, and so leave a dotted trail.
//! Finished pictures: [`crate::specks`].

use merge_core::frames::Frame;
use rayon::prelude::*;
use std::collections::HashMap;

/// Distance from the brightest (darkest) neighbour of the same colour, in units of the noise.
const STANDS_OUT: f32 = 3.0;
/// Light falls on more than one photosite. Of the four next door the brightest may be a defect as well; the other three
/// get this share of what the photosite got, all together, and more. The sharpest spot a lens draws (a Gaussian of 0.35
/// pixels, caught by square pixels) gives them 0.18 wherever its middle lies, one of 0.5 pixels 0.46, a defect nothing.
const SPREADS: f32 = 0.1;
/// Share of the frames a defect shows in; a sharp speck of the subject does so only near its own focus.
const PERSISTS: f32 = 0.6;

/// The four photosites next door.
const DOORS: [(isize, isize); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

/// A photosite of a frame that stands out alone.
#[derive(Clone, Copy, Debug)]
pub struct Outlier {
    pub site: u32,
    /// how far it lies over (under) the usual of its colour, and those next door over theirs, all in white-balanced light
    excess: f32,
    doors: [f32; 4],
}

impl Outlier {
    /// No light next door.
    pub fn alone(&self) -> bool {
        let next = self.doors.map(|d| d * self.excess.signum());
        next.iter().sum::<f32>() - next.iter().fold(f32::MIN, |a, b| a.max(*b)) < SPREADS * self.excess.abs()
    }
}

/// For one place of the colour pattern: its colour and the neighbours of the same colour.
struct Around {
    colour: usize,
    same: Vec<isize>,
}

/// Photosites at the edge that are not looked at.
const MARGIN: usize = 8;

fn around(f: &Frame) -> Vec<Around> {
    let w = f.w as isize;
    let colour = |x: isize, y: isize| f.pattern[y.rem_euclid(6) as usize][x.rem_euclid(6) as usize];
    (0..36isize)
        .map(|i| {
            let (x, y) = (i % 6, i / 6);
            let same = (-2..=2).flat_map(|dy| (-2..=2).map(move |dx| (dx, dy))).filter(|&(dx, dy)| (dx, dy) != (0, 0) && colour(x + dx, y + dy) == colour(x, y)).map(|(dx, dy)| dy * w + dx).collect();
            Around { colour: colour(x, y) as usize, same }
        })
        .collect()
}

fn median(v: &mut [f32]) -> f32 {
    let k = v.len() / 2;
    *v.select_nth_unstable_by(k, f32::total_cmp).1
}

/// Photosites of a frame that stand out alone. `noise`: `var = a·v + b` of the mosaic. Rows are left out
/// once `goes_on` says no.
pub fn outliers(f: &Frame, noise: (f32, f32), goes_on: &(dyn Fn() -> bool + Sync)) -> Vec<Outlier> {
    if f.planar.is_some() || f.w < 3 * MARGIN || f.h < 3 * MARGIN {
        return Vec::new();
    }
    let around = around(f);
    let wb = f.info.wb.unwrap_or([1.0; 3]);
    let m = &f.mosaic;
    let at = |i: usize, d: isize| m[(i as isize + d) as usize];
    (MARGIN..f.h - MARGIN)
        .into_par_iter()
        .flat_map_iter(|y| {
            let around = &around;
            let columns = if goes_on() { MARGIN..f.w - MARGIN } else { 0..0 };
            columns.filter_map(move |x| {
                let i = y * f.w + x;
                let a = &around[(y % 6) * 6 + x % 6];
                let v = m[i];
                let (mut lo, mut hi) = (f32::MAX, f32::MIN);
                for &d in &a.same {
                    let n = at(i, d);
                    (lo, hi) = (lo.min(n), hi.max(n));
                }
                if v >= lo && v <= hi {
                    return None;
                }
                let mut same: Vec<f32> = a.same.iter().map(|&d| at(i, d)).collect();
                let usual = median(&mut same);
                let sigma = (noise.0 * usual.max(0.0) + noise.1).sqrt();
                if v < hi + STANDS_OUT * sigma && v > lo - STANDS_OUT * sigma {
                    return None;
                }
                let doors = DOORS.map(|(dx, dy)| {
                    let (x, y) = ((x as isize + dx) as usize, (y as isize + dy) as usize);
                    let (i, a) = (y * f.w + x, &around[(y % 6) * 6 + x % 6]);
                    let mut same: Vec<f32> = a.same.iter().map(|&d| at(i, d)).collect();
                    (m[i] - median(&mut same)) * wb[a.colour]
                });
                Some(Outlier { site: i as u32, excess: (v - usual) * wb[a.colour], doors })
            })
        })
        .collect()
}

/// The photosites that stand out in most of the frames (`found`: [`outliers`] per frame) and have no light next door,
/// ascending. All frames together tell that of a faint one as well, where the noise of a single frame hides it.
pub fn persistent(found: &[Vec<Outlier>]) -> Vec<u32> {
    let least = ((found.len() as f32 * PERSISTS).ceil() as usize).max(2);
    let mut all: HashMap<u32, (usize, Outlier)> = HashMap::new();
    for o in found.iter().flatten() {
        let (n, sum) = all.entry(o.site).or_insert((0, Outlier { site: o.site, excess: 0.0, doors: [0.0; 4] }));
        *n += 1;
        sum.excess += o.excess;
        sum.doors.iter_mut().zip(o.doors).for_each(|(sum, d)| *sum += d);
    }
    let mut out: Vec<u32> = all.into_values().filter(|(n, sum)| *n >= least && sum.alone()).map(|(_, sum)| sum.site).collect();
    out.sort_unstable();
    out
}

/// Replace `sites` by the median of their neighbours of the same colour, in the mosaic and in the proxies made of it.
pub fn heal(f: &mut Frame, sites: &[u32]) {
    if sites.is_empty() || f.planar.is_some() {
        return;
    }
    let around = around(f);
    let healed: Vec<f32> = sites
        .iter()
        .map(|&i| {
            let i = i as usize;
            let mut v: Vec<f32> = around[(i / f.w % 6) * 6 + i % f.w % 6].same.iter().map(|d| f.mosaic[(i as isize + d) as usize]).collect();
            median(&mut v)
        })
        .collect();
    for (&i, v) in sites.iter().zip(healed) {
        f.mosaic[i as usize] = v;
    }
    for &i in sites {
        let (bx, by) = (i as usize % f.w / f.pf, i as usize / f.w / f.pf);
        if bx >= f.g.w || by >= f.g.h {
            continue;
        }
        let (mut s, mut n, mut m) = (0f32, 0f32, 0f32);
        for (x, y) in (0..f.pf * f.pf).map(|k| (bx * f.pf + k % f.pf, by * f.pf + k / f.pf)) {
            let (v, c) = (f.mosaic[y * f.w + x], f.color_at(x, y));
            m = m.max(v / f.clip[c]);
            if c == 1 {
                (s, n) = (s + v, n + 1.0);
            }
        }
        f.g.p[by * f.g.w + bx] = s / n.max(1.0);
        f.mx.p[by * f.g.w + bx] = m;
    }
}
