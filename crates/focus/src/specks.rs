//! Defects of the sensor in finished pictures (JPEG, TIFF). The converter has smeared them over their neighbours, so they
//! look like the points of light a lens draws ([`crate::defects`] tells those apart in the mosaic). What gives them away
//! is that they stay on the sensor while the picture moves under them: a point of light goes with the picture. Where
//! nothing moves nothing can be told, and nothing is lost either: without movement a defect leaves no trail.

use crate::geometry::Breathing;
use merge_core::align::Centre;
use merge_core::frames::Frame;
use rayon::prelude::*;
use std::collections::HashMap;

/// A speck is a pixel and those around it; from its middle to the first pixels that have nothing of it.
const REACH: isize = 2;
/// How much further than any of the pixels around it the middle lies from their usual value.
const STANDS_OUT: f32 = 3.0;
/// The same in units of the noise, and at least (linear light).
const OVER_NOISE: f32 = 3.0;
const LEAST: f32 = 5e-5;
/// Share of the frames a defect shows in.
const PERSISTS: f32 = 0.5;
/// Farther than this (pixels) no point of light lies from where it was and still has its middle on the same pixel, with
/// some room for how exactly the frames are laid.
const SAME_PLACE: f64 = 1.25;
/// Share of the frames that show it in which the picture has to lie elsewhere.
const ELSEWHERE: f32 = 0.25;
/// Pixels at the edge that are not looked at.
const MARGIN: usize = 4;

/// Can `f` have them? Foveon frames come without: they are repaired before they are developed.
fn may_have(f: &Frame) -> bool {
    f.planar.is_some() && f.info.format != "X3F" && f.w > 3 * MARGIN && f.h > 3 * MARGIN
}

/// The pixels at the distance [`REACH`].
fn ring(w: usize) -> [isize; 16] {
    let w = w as isize;
    let mut out = [0; 16];
    let around = (-REACH..=REACH).flat_map(|y| (-REACH..=REACH).map(move |x| (x, y))).filter(|(x, y)| x.abs().max(y.abs()) == REACH);
    out.iter_mut().zip(around).for_each(|(o, (x, y))| *o = y * w + x);
    out
}

/// Middles of the specks of a frame, ascending. `noise`: `var = a·v + b`. Rows are left out once `goes_on` says no.
pub fn specks(f: &Frame, noise: (f32, f32), goes_on: &(dyn Fn() -> bool + Sync)) -> Vec<u32> {
    let Some(px) = f.planar.as_ref().filter(|_| may_have(f)) else { return Vec::new() };
    let (w, ring) = (f.w, ring(f.w));
    let next = [-(w as isize) - 1, -(w as isize), 1 - w as isize, -1, 1, w as isize - 1, w as isize, w as isize + 1];
    (MARGIN..f.h - MARGIN)
        .into_par_iter()
        .flat_map_iter(|y| {
            let columns = if goes_on() { MARGIN..w - MARGIN } else { 0..0 };
            columns.map(move |x| y * w + x).filter(move |&i| {
                (0..3).any(|c| {
                    let at = |d: isize| px[(i as isize + d) as usize][c];
                    let v = at(0);
                    // nearly every pixel ends here
                    let (up, down) = (next.iter().all(|d| at(*d) <= v), next.iter().all(|d| at(*d) >= v));
                    if up == down {
                        return false;
                    }
                    let mut around = ring.map(at);
                    around.sort_unstable_by(f32::total_cmp);
                    let usual = 0.5 * (around[7] + around[8]);
                    let (over, most) = if up { (v - usual, around[15] - usual) } else { (usual - v, usual - around[0]) };
                    let sigma = (noise.0 * usual.max(0.0) + noise.1).max(0.0).sqrt();
                    over > (STANDS_OUT * most).max(OVER_NOISE * sigma).max(LEAST)
                })
            })
        })
        .map(|i| i as u32)
        .collect()
}

/// The specks that are defects, ascending. `found`: [`specks`] per frame, `motion`: how the frames lie on the reference,
/// `lost`: those of which nobody knows.
pub fn defects(found: &[Vec<u32>], motion: &[Breathing], lost: &[usize], (w, h): (usize, usize)) -> Vec<u32> {
    let known: Vec<usize> = (0..found.len()).filter(|i| !lost.contains(i)).collect();
    let least = ((known.len() as f32 * PERSISTS).ceil() as usize).max(2);
    let mut frames: HashMap<u32, Vec<u16>> = HashMap::new();
    for &i in &known {
        found[i].iter().for_each(|s| frames.entry(*s).or_default().push(i as u16));
    }
    let centre = Centre::of(w, h);
    let mut out: Vec<u32> = frames
        .into_iter()
        .filter(|(site, seen)| {
            let (x, y) = ((*site as usize % w) as f64, (*site as usize / w) as f64);
            let places: Vec<(f64, f64)> = if seen.len() < least { return false } else { seen.iter().map(|i| motion[*i as usize].at(x, y, &centre)).collect() };
            // as many of them as one point of light could be seen in here
            let together = places.iter().map(|p| places.iter().filter(|q| (p.0 - q.0).hypot(p.1 - q.1) <= SAME_PLACE).count()).max().unwrap_or(0);
            (places.len() - together) as f32 >= (ELSEWHERE * places.len() as f32).max(2.0)
        })
        .map(|(site, _)| site)
        .collect();
    out.sort_unstable();
    out
}

/// Replace the specks around `sites` by what surrounds them, in the pixels; the proxies are not needed any more when the
/// defects are known.
pub fn heal(f: &mut Frame, sites: &[u32]) {
    if sites.is_empty() || !may_have(f) {
        return;
    }
    let (w, h) = (f.w as isize, f.h as isize);
    let Some(px) = f.planar.as_mut() else { return };
    let ill: std::collections::HashSet<isize> = sites.iter().flat_map(|s| (-1..=1).flat_map(move |y| (-1..=1).map(move |x| *s as isize + y * w + x))).collect();
    let healed: Vec<(usize, [f32; 3])> = ill
        .iter()
        .filter(|i| (0..w * h).contains(*i))
        .filter_map(|&i| {
            let (x, y) = (i % w, i / w);
            let (mut sum, mut all) = ([0f32; 3], 0f32);
            for (dx, dy) in (-3..=3).flat_map(|dy| (-3..=3).map(move |dx| (dx, dy))) {
                let (u, v) = (x + dx, y + dy);
                if u < 0 || v < 0 || u >= w || v >= h || ill.contains(&(v * w + u)) {
                    continue;
                }
                let near = 1.0 / ((dx * dx + dy * dy) as f32).powi(2);
                let p = px[(v * w + u) as usize];
                (0..3).for_each(|c| sum[c] += near * p[c]);
                all += near;
            }
            (all > 0.0).then(|| (i as usize, sum.map(|s| s / all)))
        })
        .collect();
    healed.into_iter().for_each(|(i, p)| px[i] = p);
}
