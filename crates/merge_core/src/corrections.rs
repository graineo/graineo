//! Corrections of a merged picture: places the user painted that come from other frames than the merge chose. What is
//! stored are the strokes and the frames, never pixels; the merge (`focus`, later `hdr`) computes a place from its
//! frames, this module says where it lies and blends it in.
//!
//! The strokes are those of the local masks ([`masks::Mask`]): the same brush, the same soft edge. Their coordinates
//! count over the whole picture of the reference as it lies on the sensor, so they stay in place when the border of the
//! result changes.

use crate::{Error, Merged};
use masks::{Image, Mask, Operation, View};
use raw::Region;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// A place and the frames it is taken from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Correction {
    /// first and last frame of the range (counted over all frames of the stack); the same twice: painted from this one
    pub from: usize,
    pub to: usize,
    pub mask: Mask,
    /// switched off: kept, but without effect
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
    /// only on one side of the edge of the subject (`None`: wherever the strokes are)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<Within>,
}

/// A side of the edge of the subject.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Subject,
    Background,
}

/// What a correction is limited to. The strokes stay as they were painted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Within {
    pub side: Side,
    /// name of the subject's weights ([`masks::raster`])
    pub raster: String,
    /// the part of the whole picture they cover (x, y, width, height as fractions)
    pub area: [f32; 4],
}

impl Within {
    /// Weight for a place with the subject's weight `s`: nothing beyond the edge (0.5), so that the other side keeps
    /// its pixels, and all of it well before the subject's weight says so.
    pub fn weight(side: Side, s: f32) -> f32 {
        let own = if side == Side::Subject { s } else { 1.0 - s };
        ((own - 0.5) * 4.0).clamp(0.0, 1.0)
    }
}

impl Correction {
    /// The one frame it is painted from.
    pub fn single(&self) -> Option<usize> {
        (self.from == self.to).then_some(self.from)
    }

    /// The frames of the range among `n`: those that take part in the stack, or all when none of them does.
    pub fn frames(&self, n: usize, left_out: &[usize]) -> Vec<usize> {
        let all = || self.from..(self.to + 1).min(n);
        let used: Vec<usize> = all().filter(|i| !left_out.contains(i)).collect();
        if used.is_empty() { all().collect() } else { used }
    }

    /// The pixels of a picture of `w` × `h` the strokes reach (`None`: nothing is painted in it).
    pub fn reach(&self, w: usize, h: usize) -> Option<Region> {
        let mut b: Option<[f32; 4]> = None;
        bounds(&self.mask, w as f32, h as f32, &mut b);
        let [x0, y0, x1, y1] = b?;
        let (x0, y0) = (x0.floor().clamp(0.0, w as f32) as usize, y0.floor().clamp(0.0, h as f32) as usize);
        let (x1, y1) = (x1.ceil().clamp(0.0, w as f32) as usize, y1.ceil().clamp(0.0, h as f32) as usize);
        (x1 > x0 && y1 > y0).then(|| Region { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
    }

    /// Weight (0 … 1) of the pixels `r` of a picture of `w` × `h`.
    pub fn weights(&self, w: usize, h: usize, r: Region) -> Result<Vec<f32>, Error> {
        // (the strokes look at no colour; strips, so that the picture they ask for stays small)
        const ROWS: usize = 256;
        let none = vec![0f32; r.w * ROWS.min(r.h) * 3];
        let mut out = Vec::with_capacity(r.w * r.h);
        for y in (0..r.h).step_by(ROWS) {
            let rows = ROWS.min(r.h - y);
            let view = View { full: [w, h], offset: [r.x, r.y + y] };
            let part = Image::new(r.w, rows, &none[..r.w * rows * 3]).and_then(|i| masks::rasterize_view(i, &self.mask, view));
            out.extend(part.map_err(|e| Error::Internal(e.to_string()))?);
        }
        if let Some(l) = &self.within {
            l.limit(&mut out, w, h, r);
        }
        Ok(out)
    }
}

impl Within {
    /// Take from `weights` (of the pixels `r` of a picture of `w` × `h`) what lies on the other side. Without the
    /// subject nothing is left: never a pixel changed that the user kept out.
    pub fn limit(&self, weights: &mut [f32], w: usize, h: usize, r: Region) {
        let Some(m) = masks::raster::resolve(&self.raster) else {
            weights.fill(0.0);
            return;
        };
        let (mw, mh) = (m.width as usize, m.height as usize);
        // place in the raster and its neighbour, clamped to the edge
        let place = |v: f32, from: f32, size: f32, n: usize| {
            let p = ((v - from) / size.max(1e-6) * n as f32 - 0.5).clamp(0.0, (n - 1) as f32);
            (p as usize, (p as usize + 1).min(n - 1), p.fract())
        };
        weights.par_chunks_mut(r.w).enumerate().for_each(|(y, row)| {
            let (y0, y1, fy) = place(((r.y + y) as f32 + 0.5) / h as f32, self.area[1], self.area[3], mh);
            for (x, k) in row.iter_mut().enumerate().filter(|(_, k)| **k > 0.0) {
                let (x0, x1, fx) = place(((r.x + x) as f32 + 0.5) / w as f32, self.area[0], self.area[2], mw);
                let at = |x: usize, y: usize| m.data[y * mw + x] as f32 / 255.0;
                let (a, b) = (at(x0, y0) + fx * (at(x1, y0) - at(x0, y0)), at(x0, y1) + fx * (at(x1, y1) - at(x0, y1)));
                *k *= Within::weight(self.side, a + fy * (b - a));
            }
        });
    }
}

/// Extends `b` (x0, y0, x1, y1 in pixels) by what the strokes of `m` can reach.
fn bounds(m: &Mask, w: f32, h: f32, b: &mut Option<[f32; 4]>) {
    match m {
        Mask::Brush { points, radius, .. } => {
            let r = radius * w.min(h);
            // (a brush not drawn yet lies outside the picture)
            for p in points.iter().filter(|p| p[0] >= -1.0 && p[1] >= -1.0) {
                let (x, y) = (p[0] * w, p[1] * h);
                let o = b.unwrap_or([x, y, x, y]);
                *b = Some([o[0].min(x - r), o[1].min(y - r), o[2].max(x + r), o[3].max(y + r)]);
            }
        }
        Mask::Combine { operation: Operation::Subtract | Operation::Intersect, left, .. } => bounds(left, w, h, b),
        Mask::Combine { left, right, .. } => {
            bounds(left, w, h, b);
            bounds(right, w, h, b);
        }
        // anything else may act everywhere
        _ => *b = Some([0.0, 0.0, w, h]),
    }
}

/// A picture that shows the part `area` of the sensor, at any size.
pub struct Lies<'a> {
    pub picture: &'a mut Merged,
    pub area: Region,
    /// the whole picture on the sensor, over which the strokes count
    pub whole: Region,
}

impl Lies<'_> {
    /// Blend `c` in: `colour` tells the value at a place of the sensor (pixel centres are whole numbers), `None` where it
    /// has none. `hard`: all or nothing instead of the soft edge. What the strokes do not reach stays bit for bit.
    pub fn blend(&mut self, c: &Correction, hard: bool, colour: &(dyn Fn(f64, f64) -> Option<[f32; 3]> + Sync)) -> Result<(), Error> {
        let (w, h) = (self.picture.w, self.picture.h);
        let (fx, fy) = (w as f64 / self.area.w as f64, h as f64 / self.area.h as f64);
        // the whole picture at the size of this one, and where this one begins in it
        let full = |v: usize, f: f64| ((v as f64 * f).round() as usize).max(1);
        let (ww, wh) = (full(self.whole.w, fx), full(self.whole.h, fy));
        let begin = |a: usize, o: usize, f: f64| ((a.saturating_sub(o)) as f64 * f).round() as usize;
        let (ox, oy) = (begin(self.area.x, self.whole.x, fx), begin(self.area.y, self.whole.y, fy));
        let Some(r) = c.reach(ww.max(ox + w), wh.max(oy + h)) else { return Ok(()) };
        let (x0, x1) = (r.x.max(ox), (r.x + r.w).min(ox + w));
        let (y0, y1) = (r.y.max(oy), (r.y + r.h).min(oy + h));
        if x1 <= x0 || y1 <= y0 {
            return Ok(());
        }
        let r = Region { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
        let weights = c.weights(ww, wh, r)?;
        let (left, top) = (x0 - ox, y0 - oy);
        self.picture.px[top * w..(top + r.h) * w].par_chunks_mut(w).zip(weights.par_chunks(r.w)).enumerate().for_each(|(y, (row, weights))| {
            let sy = self.area.y as f64 + ((top + y) as f64 + 0.5) / fy - 0.5;
            for (x, (p, k)) in row[left..left + r.w].iter_mut().zip(weights).enumerate() {
                let k = if hard { (*k >= 0.5) as u8 as f32 } else { *k };
                if k <= 0.0 {
                    continue;
                }
                let sx = self.area.x as f64 + ((left + x) as f64 + 0.5) / fx - 0.5;
                if let Some(v) = colour(sx, sy) {
                    *p = if k >= 1.0 { v } else { std::array::from_fn(|c| p[c] + k * (v[c] - p[c])) };
                }
            }
        });
        Ok(())
    }
}

/// The value of the picture `m`, which shows the part `at` of the sensor, at a place of the sensor (bilinear).
pub fn sample(m: &Merged, at: Region, x: f64, y: f64) -> Option<[f32; 3]> {
    let u = (x - at.x as f64 + 0.5) * m.w as f64 / at.w as f64 - 0.5;
    let v = (y - at.y as f64 + 0.5) * m.h as f64 / at.h as f64 - 0.5;
    if u < -1.0 || v < -1.0 || u > m.w as f64 || v > m.h as f64 {
        return None;
    }
    let (u, v) = (u.clamp(0.0, (m.w - 1) as f64), v.clamp(0.0, (m.h - 1) as f64));
    let (x0, y0) = (u as usize, v as usize);
    let (a, b) = ((u - x0 as f64) as f32, (v - y0 as f64) as f32);
    let (x1, y1) = ((x0 + 1).min(m.w - 1), (y0 + 1).min(m.h - 1));
    let p = |x: usize, y: usize| m.px[y * m.w + x];
    if a == 0.0 && b == 0.0 {
        return Some(p(x0, y0));
    }
    let (p00, p10, p01, p11) = (p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1));
    Some(std::array::from_fn(|c| {
        let (t, u) = (p00[c] + a * (p10[c] - p00[c]), p01[c] + a * (p11[c] - p01[c]));
        t + b * (u - t)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(points: Vec<[f32; 2]>, radius: f32) -> Mask {
        Mask::Brush { points, radius, hardness: 0.5, flow: 1.0, density: 1.0, auto: None }
    }

    fn flat(w: usize, h: usize, v: f32) -> Merged {
        Merged { px: vec![[v; 3]; w * h], w, h, noise: raw::noise::NoiseModel { a: [0.0; 3], b: [0.0; 3] } }
    }

    #[test]
    fn the_strokes_reach_no_further_than_told() {
        let c = Correction { from: 1, to: 3, mask: stroke(vec![[0.3, 0.4], [0.5, 0.45]], 0.08), off: false, within: None };
        let (w, h) = (300, 200);
        let r = c.reach(w, h).unwrap();
        let all = c.weights(w, h, Region { x: 0, y: 0, w, h }).unwrap();
        let part = c.weights(w, h, r).unwrap();
        for y in 0..h {
            for x in 0..w {
                let inside = x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h;
                let k = all[y * w + x];
                assert!(inside || k == 0.0, "{x} {y}: {k}");
                assert!(!inside || (part[(y - r.y) * r.w + x - r.x] - k).abs() < 1e-5);
            }
        }
        assert!(all.iter().any(|k| *k == 1.0));
        assert_eq!(Correction { mask: stroke(vec![[-2.0, -2.0]], 0.1), ..c }.reach(w, h).is_none(), true);
    }

    /// The same place of the scene whatever part and size the picture has, and nothing beside it.
    #[test]
    fn a_place_stays_where_it_was_painted() {
        let c = Correction { from: 0, to: 0, mask: stroke(vec![[0.5, 0.5]], 0.1), off: false, within: None };
        let whole = Region { x: 10, y: 6, w: 400, h: 300 };
        for (area, w, h) in [(whole, 400, 300), (Region { x: 40, y: 26, w: 340, h: 260 }, 340, 260), (Region { x: 40, y: 26, w: 340, h: 260 }, 170, 130)] {
            let mut m = flat(w, h, 0.0);
            Lies { picture: &mut m, area, whole }.blend(&c, false, &|_, _| Some([1.0; 3])).unwrap();
            let f = w as f64 / area.w as f64;
            let mut mean = [0f64; 3];
            for (i, p) in m.px.iter().enumerate() {
                let (x, y) = ((area.x as f64 + ((i % w) as f64 + 0.5) / f), (area.y as f64 + ((i / w) as f64 + 0.5) / f));
                let d = (x - 210.0).hypot(y - 156.0);
                assert!(p[0] == 0.0 || d < 33.0, "{x} {y}");
                mean = [mean[0] + p[0] as f64 * x, mean[1] + p[0] as f64 * y, mean[2] + p[0] as f64];
            }
            assert!((mean[0] / mean[2] - 210.0).abs() < 1.5 && (mean[1] / mean[2] - 156.0).abs() < 1.5, "{mean:?}");
        }
    }

    /// Left half of the part 0.1 … 0.9 is the subject: each side keeps to itself, and without the raster nothing acts.
    #[test]
    fn a_side_keeps_to_its_side_of_the_edge() {
        let (mw, mh) = (64, 48);
        let raster = masks::raster::remember(std::sync::Arc::new(masks::RasterData { width: mw, height: mh, data: (0..mw * mh).map(|i| if i % mw < mw / 2 { 255 } else { 0 }).collect() }));
        let (w, h) = (400, 300);
        let all = Region { x: 0, y: 0, w, h };
        let free = Correction { from: 0, to: 0, mask: stroke(vec![[0.4, 0.5], [0.6, 0.5]], 0.1), off: false, within: None };
        let on = |side, raster: &str| Correction { within: Some(Within { side, raster: raster.into(), area: [0.1, 0.1, 0.8, 0.8] }), ..free.clone() }.weights(w, h, all).unwrap();
        let (k, s, b) = (free.weights(w, h, all).unwrap(), on(Side::Subject, &raster), on(Side::Background, &raster));
        for i in 0..w * h {
            let x = (i % w) as f32 + 0.5;
            assert!(s[i] <= k[i] && b[i] <= k[i] && (s[i] == 0.0 || b[i] == 0.0), "one side at a time");
            // (the raster's step is spread over a pixel of its own, 5 here)
            assert!(x < 195.0 || s[i] == 0.0 || x < 203.0, "{x}: {}", s[i]);
            if x < 194.0 { assert_eq!((s[i], b[i]), (k[i], 0.0)) }
            if x > 206.0 { assert_eq!((s[i], b[i]), (0.0, k[i])) }
        }
        assert!(on(Side::Background, &format!("sha256:{}", "0".repeat(64))).iter().all(|k| *k == 0.0));
        let part = Region { x: 150, y: 120, w: 100, h: 60 };
        let c = Correction { within: Some(Within { side: Side::Subject, raster, area: [0.1, 0.1, 0.8, 0.8] }), ..free };
        let cut: Vec<f32> = (0..part.h).flat_map(|y| (0..part.w).map(move |x| (y + part.y) * w + x + part.x)).map(|i| s[i]).collect();
        assert!(c.weights(w, h, part).unwrap().iter().zip(&cut).all(|(a, b)| (a - b).abs() < 1e-4));
        assert_eq!(serde_json::from_str::<Correction>(&serde_json::to_string(&c).unwrap()).unwrap(), c);
    }

    #[test]
    fn a_picture_is_read_at_its_place() {
        let mut m = flat(4, 4, 0.0);
        m.px.iter_mut().enumerate().for_each(|(i, p)| *p = [(i % 4) as f32, (i / 4) as f32, 0.0]);
        let at = Region { x: 100, y: 50, w: 4, h: 4 };
        assert_eq!(sample(&m, at, 102.0, 51.0), Some([2.0, 1.0, 0.0]));
        assert_eq!(sample(&m, at, 102.5, 51.0), Some([2.5, 1.0, 0.0]));
        assert_eq!(sample(&m, at, 90.0, 51.0), None);
        let half = Region { x: 100, y: 50, w: 8, h: 8 };
        assert_eq!(sample(&m, half, 102.5, 50.5), Some([1.0, 0.0, 0.0]));
    }

    #[test]
    fn a_range_keeps_to_the_frames_that_take_part() {
        let c = |from, to| Correction { from, to, mask: stroke(vec![[0.5, 0.5]], 0.1), off: false, within: None };
        assert_eq!(c(2, 5).frames(10, &[3]), [2, 4, 5]);
        assert_eq!(c(3, 3).frames(10, &[3]), [3], "asked for by hand");
        assert_eq!(c(8, 12).frames(10, &[]), [8, 9]);
    }

    /// Switched on and not: a recipe written before knows nothing of the switch.
    #[test]
    fn the_switch_is_written_only_when_off() {
        let mut c = Correction { from: 1, to: 2, mask: stroke(vec![[0.5, 0.5]], 0.1), off: false, within: None };
        let on = serde_json::to_string(&c).unwrap();
        assert!(!on.contains("off"));
        assert_eq!(serde_json::from_str::<Correction>(&on).unwrap(), c);
        c.off = true;
        assert_eq!(serde_json::from_str::<Correction>(&serde_json::to_string(&c).unwrap()).unwrap(), c);
    }
}
