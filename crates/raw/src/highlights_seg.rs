//! Highlight reconstruction "segmentation based" on mosaic data (Bayer and X-Trans), for large blown areas (sky,
//! sun, lamps).
//!
//! Origin: Rust port of `_process_segmentation()` and its helpers from **darktable**
//! `src/iop/hlreconstruct/segbased.c`, the segmentation (`dt_segmentize_plane`, `dt_segments_combine`, flood fill) from
//! `src/iop/hlreconstruct/segmentation.c` and the Euclidean distance transform from `src/common/distance_transform.c`
//! (Felzenszwalb/Huttenlocher), darktable master commit 974510a7 (2026-11-29), license **GPL-3.0-or-later**,
//! Copyright (C) 2022-2026 darktable developers (method by Hanno Schwalm with Iain and garagecoder).
//!
//! Idea: every colour plane is reduced to 3×3 superpixels (cube-root means). In each plane the clipped superpixels are
//! grouped into segments (flood fill after a small morphological closing). Per segment the best unclipped location at
//! its border (smooth, close to the clip level) is the candidate: every clipped photosite of the segment gets the
//! candidate's value plus the difference of its own opposite-channel mean to the candidate's ("pseudo chromaticity").
//! Where all three planes are clipped the luminance is rebuilt from the border gradients over a distance transform
//! (darktable "rebuild: generic").
//!
//! Changes: Rust/rayon instead of C/OpenMP, fixed parameters (candidating 0.4, combine 2, rebuild "generic" with a
//! fixed strength, no noise), no mask display; the morphological dilation uses generated disc offsets instead of the
//! hand-unrolled tables (same shapes for the radii used here); the flood fill is a plain 4-neighbour fill with the same
//! segment, border and bounding-box bookkeeping; the input is graineo's own "inpaint opposed" result
//! ([`crate::highlights`]), white-balanced, without late white-balance correction.

use rayon::prelude::*;

/// darktable `highlights_clip_magics[SEGMENTS]`
const CLIP_MAGIC: f32 = 0.987;
const BORDER: usize = 8;
const SEG_ID_MASK: u32 = 0x40000;
const SEG_ID_CANDIDATE: u32 = 0x80000;
const DISTANCE_MAX: f32 = 1e20;
/// darktable defaults of the method
const CANDIDATING: f32 = 0.4;
const COMBINE: usize = 2;
/// Rebuild strength in all-clipped areas (darktable "strength", 0 … 1); with "generic" rebuilding.
const REBUILD_STRENGTH: f32 = 0.5;

struct Segmentation {
    data: Vec<u32>,
    xmin: Vec<i32>,
    xmax: Vec<i32>,
    ymin: Vec<i32>,
    ymax: Vec<i32>,
    val1: Vec<f32>,
    val2: Vec<f32>,
    nr: u32,
    border: usize,
    slots: u32,
    width: usize,
    height: usize,
}

impl Segmentation {
    fn new(width: usize, height: usize, border: usize, slots: usize) -> Self {
        let slots = slots.clamp(256, SEG_ID_MASK as usize - 2);
        Segmentation {
            data: vec![0; width * height],
            xmin: vec![0; slots],
            xmax: vec![0; slots],
            ymin: vec![0; slots],
            ymax: vec![0; slots],
            val1: vec![0.0; slots],
            val2: vec![0.0; slots],
            nr: 2,
            border,
            slots: slots as u32,
            width,
            height,
        }
    }

    fn clear_slot(&mut self, id: u32) {
        if id >= self.slots {
            return;
        }
        let i = id as usize;
        self.xmin[i] = 0;
        self.xmax[i] = 0;
        self.ymin[i] = 0;
        self.ymax[i] = 0;
        self.val1[i] = 0.0;
        self.val2[i] = 0.0;
    }

    /// Segment id at `loc` (border locations included), 0 = none.
    #[inline]
    fn id_at(&self, loc: usize) -> u32 {
        if loc >= self.width * (self.height - self.border) {
            return 0;
        }
        let id = self.data[loc] & (SEG_ID_MASK - 1);
        if id < self.nr && id > 1 {
            id
        } else {
            0
        }
    }

    /// Morphological closing with radius `radius` (darktable `dt_segments_combine`; only the dilation part for
    /// radius ≤ 3, as there).
    fn combine(&mut self, radius: usize) {
        let (w, h, b) = (self.width, self.height, self.border);
        borderfill(&mut self.data, w, h, 0, b);
        let offs = disc(radius.max(1));
        let src = std::mem::take(&mut self.data);
        let mut out = vec![0u32; w * h];
        out.par_chunks_mut(w).enumerate().for_each(|(row, o)| {
            if row < b || row >= h - b {
                return;
            }
            for col in b..w - b {
                let i = (row * w + col) as isize;
                o[col] = offs.iter().any(|&(dy, dx)| src[(i + dy * w as isize + dx) as usize] != 0) as u32;
            }
        });
        if radius > 3 {
            borderfill(&mut out, w, h, 1, b);
            let er = disc(radius - 3);
            let tmp = out.clone();
            out.par_chunks_mut(w).enumerate().for_each(|(row, o)| {
                if row < b || row >= h - b {
                    return;
                }
                for col in b..w - b {
                    let i = (row * w + col) as isize;
                    o[col] = er.iter().all(|&(dy, dx)| tmp[(i + dy * w as isize + dx) as usize] != 0) as u32;
                }
            });
        }
        self.data = out;
        borderfill(&mut self.data, w, h, 0, b);
    }

    /// Flood fill all marked (== 1) locations into segments with ids from 2 on (darktable `dt_segmentize_plane`).
    fn segmentize(&mut self) {
        let (w, h, b) = (self.width, self.height, self.border);
        let mut stack: Vec<(usize, usize)> = Vec::new();
        let mut id = 2u32;
        'outer: for row in b..h - b {
            for col in b..w - b {
                if id >= self.slots - 2 {
                    break 'outer;
                }
                if self.data[row * w + col] == 1 && self.floodfill(row, col, id, &mut stack) {
                    id += 1;
                }
            }
        }
    }

    fn floodfill(&mut self, yin: usize, xin: usize, id: u32, stack: &mut Vec<(usize, usize)>) -> bool {
        if id >= self.slots - 2 {
            return false;
        }
        let (w, h, b) = (self.width, self.height, self.border);
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (xin as i32, xin as i32, yin as i32, yin as i32);
        let mut filled: Vec<usize> = Vec::new();
        let mut marked: Vec<usize> = Vec::new();
        self.clear_slot(id);
        stack.clear();
        stack.push((xin, yin));
        self.data[yin * w + xin] = id;
        while let Some((x, y)) = stack.pop() {
            filled.push(y * w + x);
            let neighbours = [(x as isize, y as isize - 1), (x as isize, y as isize + 1), (x as isize - 1, y as isize), (x as isize + 1, y as isize)];
            for (nx, ny) in neighbours {
                if nx < b as isize || ny < b as isize || nx >= (w - b) as isize || ny >= (h - b) as isize {
                    continue;
                }
                let (nx, ny) = (nx as usize, ny as usize);
                let r = ny * w + nx;
                if self.data[r] == 1 {
                    self.data[r] = id;
                    stack.push((nx, ny));
                } else if self.data[r] == 0 && nx > b + 1 && ny > b + 1 && nx < w - b - 2 && ny < h - b - 2 {
                    // unclipped neighbour: border location of this segment
                    min_x = min_x.min(nx as i32);
                    max_x = max_x.max(nx as i32);
                    min_y = min_y.min(ny as i32);
                    max_y = max_y.max(ny as i32);
                    self.data[r] = SEG_ID_MASK | id;
                    marked.push(r);
                }
            }
        }
        if filled.len() <= 3 {
            // too small: revert (segments need at least 4 locations)
            for l in filled {
                self.data[l] = 1;
            }
            for l in marked {
                self.data[l] = 0;
            }
            false
        } else {
            let i = id as usize;
            self.xmin[i] = min_x;
            self.xmax[i] = max_x;
            self.ymin[i] = min_y;
            self.ymax[i] = max_y;
            self.nr += 1;
            self.clear_slot(id + 1);
            true
        }
    }
}

/// Offsets (dy, dx) of a disc of radius `r` (r = 1: 3×3, r = 2: 5×5 without corners, as darktable's tables).
fn disc(r: usize) -> Vec<(isize, isize)> {
    let r = r as isize;
    let mut v = Vec::new();
    for dy in -r..=r {
        for dx in -r..=r {
            if dy * dy + dx * dx <= r * r + 1 {
                v.push((dy, dx));
            }
        }
    }
    v
}

fn borderfill(d: &mut [u32], w: usize, h: usize, val: u32, b: usize) {
    for row in 0..h {
        if row < b || row >= h - b {
            d[row * w..(row + 1) * w].fill(val);
        } else {
            d[row * w..row * w + b].fill(val);
            d[(row + 1) * w - b..(row + 1) * w].fill(val);
        }
    }
}

#[inline]
fn sq(x: f32) -> f32 {
    x * x
}

fn local_std_deviation(s: &[f32], i: usize, w: usize) -> f32 {
    let i = i as isize;
    let w = w as isize;
    let offs = [
        -2 * w - 1, -2 * w, -2 * w + 1,
        -w - 2, -w - 1, -w, -w + 1, -w + 2,
        -2, -1, 0, 1, 2,
        w - 2, w - 1, w, w + 1, w + 2,
        2 * w - 1, 2 * w, 2 * w + 1,
    ];
    let av = offs.iter().map(|&o| s[(i + o) as usize]).sum::<f32>() / 21.0;
    (offs.iter().map(|&o| sq(s[(i + o) as usize] - av)).sum::<f32>() / 21.0).sqrt()
}

fn calc_weight(s: &[f32], loc: usize, w: usize, clipval: f32) -> f32 {
    let smoothness = (1.0 - 10.0 * local_std_deviation(s, loc, w).sqrt()).max(0.0);
    let mut val = 0.0;
    for y in -1isize..2 {
        for x in -1isize..2 {
            val += s[(loc as isize + y * w as isize + x) as usize];
        }
    }
    let val = val / (9.0 * clipval);
    let sval = if val < 1.0 { sq(val) } else { 0.0 };
    sval * smoothness
}

/// Best candidate per segment of one plane (darktable `_calc_plane_candidates`).
fn plane_candidates(plane: &[f32], refavg: &[f32], seg: &mut Segmentation, clipval: f32, badlevel: f32) {
    let (w, h, b) = (seg.width as i32, seg.height as i32, seg.border as i32);
    let found: Vec<(u32, f32, f32, usize)> = (2..seg.nr)
        .into_par_iter()
        .filter_map(|id| {
            let i = id as usize;
            if !(seg.ymax[i] - seg.ymin[i] > 2 && seg.xmax[i] - seg.xmin[i] > 2) {
                return None;
            }
            let (mut testref, mut testweight) = (0usize, 0f32);
            for row in (b + 2).max(seg.ymin[i] - 2)..(h - b - 2).min(seg.ymax[i] + 3) {
                for col in (b + 2).max(seg.xmin[i] - 2)..(w - b - 2).min(seg.xmax[i] + 3) {
                    let pos = row as usize * seg.width + col as usize;
                    if seg.id_at(pos) == id && plane[pos] < clipval {
                        let wht = calc_weight(plane, pos, seg.width, clipval) * if seg.data[pos] & SEG_ID_MASK != 0 { 1.0 } else { 0.75 };
                        if wht > testweight {
                            testweight = wht;
                            testref = pos;
                        }
                    }
                }
            }
            if testref == 0 || testweight <= 1.0 - badlevel {
                return None;
            }
            const K: [f32; 5] = [1.0, 4.0, 6.0, 4.0, 1.0];
            let (mut sum, mut pix) = (0f32, 0f32);
            for y in -2isize..3 {
                for x in -2isize..3 {
                    let pos = (testref as isize + y * seg.width as isize + x) as usize;
                    let wgt = K[(y + 2) as usize] * K[(x + 2) as usize];
                    if plane[pos] < clipval {
                        sum += plane[pos] * wgt;
                        pix += wgt;
                    }
                }
            }
            let av = sum / pix.max(1.0);
            (av > 0.125 * clipval).then(|| (id, av.min(clipval), refavg[testref], testref))
        })
        .collect();
    for id in 2..seg.nr {
        seg.val1[id as usize] = 0.0;
        seg.val2[id as usize] = 0.0;
    }
    for (id, v1, v2, pos) in found {
        seg.val1[id as usize] = v1;
        seg.val2[id as usize] = v2;
        seg.data[pos] |= SEG_ID_CANDIDATE;
    }
}

/// Mean of the two opposite colours around `(row, col)` in cube-root space (darktable `_calc_refavg`, not linear).
fn refavg_croot(cfa: &[f32], w: usize, h: usize, row: usize, col: usize, color_at: &impl Fn(usize, usize) -> usize) -> f32 {
    let color = color_at(col, row);
    let mut mean = [0f32; 3];
    let mut cnt = [0f32; 3];
    for y in row.saturating_sub(1)..(row + 2).min(h - 1) {
        for x in col.saturating_sub(1)..(col + 2).min(w - 1) {
            let c = color_at(x, y);
            mean[c] += cfa[y * w + x].max(0.0);
            cnt[c] += 1.0;
        }
    }
    for c in 0..3 {
        mean[c] = if cnt[c] > 0.0 { (mean[c] / cnt[c]).cbrt() } else { 0.0 };
    }
    [0.5 * (mean[1] + mean[2]), 0.5 * (mean[0] + mean[2]), 0.5 * (mean[0] + mean[1])][color]
}

fn masks_extend_border(m: &mut [f32], w: usize, h: usize, b: usize) {
    if b == 0 || w <= 2 * b || h <= 2 * b {
        return;
    }
    for row in b..h - b {
        let i = row * w;
        let (l, r) = (m[i + b], m[i + w - b - 1]);
        for k in 0..b {
            m[i + k] = l;
            m[i + w - k - 1] = r;
        }
    }
    for col in 0..w {
        let cc = col.clamp(b, w - b - 1);
        let top = m[b * w + cc];
        let bot = m[(h - b - 1) * w + cc];
        for k in 0..b {
            m[col + k * w] = top;
            m[col + (h - k - 1) * w] = bot;
        }
    }
}

/// 9×9 Gaussian (darktable `dt_gaussian_fast_blur`), separable, results clamped to [min, max].
fn gauss9(src: &[f32], w: usize, h: usize, sigma: f32, min: f32, max: f32) -> Vec<f32> {
    let mut k = [0f32; 9];
    for (i, v) in k.iter_mut().enumerate() {
        let d = i as f32 - 4.0;
        *v = (-d * d / (2.0 * sigma * sigma)).exp();
    }
    let s: f32 = k.iter().sum();
    k.iter_mut().for_each(|v| *v /= s);
    let mut tmp = vec![0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, o)| {
        let r = &src[y * w..(y + 1) * w];
        for x in 0..w {
            let mut a = 0.0;
            for (j, kv) in k.iter().enumerate() {
                a += kv * r[(x as isize + j as isize - 4).clamp(0, w as isize - 1) as usize];
            }
            o[x] = a;
        }
    });
    let mut out = vec![0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, o)| {
        for x in 0..w {
            let mut a = 0.0;
            for (j, kv) in k.iter().enumerate() {
                a += kv * tmp[(y as isize + j as isize - 4).clamp(0, h as isize - 1) as usize * w + x];
            }
            o[x] = a.clamp(min, max);
        }
    });
    out
}

/// Box mean with radius `r`, `iterations` times (darktable `dt_box_mean`, one channel).
fn box_mean(m: &mut [f32], h: usize, w: usize, r: usize, iterations: usize) {
    if w == 0 || h == 0 {
        return;
    }
    let mut tmp = vec![0f32; w.max(h)];
    for _ in 0..iterations {
        for y in 0..h {
            let row = &mut m[y * w..(y + 1) * w];
            for x in 0..w {
                let (a, b) = (x.saturating_sub(r), (x + r).min(w - 1));
                tmp[x] = row[a..=b].iter().sum::<f32>() / (b - a + 1) as f32;
            }
            row.copy_from_slice(&tmp[..w]);
        }
        for x in 0..w {
            for y in 0..h {
                let (a, b) = (y.saturating_sub(r), (y + r).min(h - 1));
                let mut s = 0.0;
                for k in a..=b {
                    s += m[k * w + x];
                }
                tmp[y] = s / (b - a + 1) as f32;
            }
            for y in 0..h {
                m[y * w + x] = tmp[y];
            }
        }
    }
}

fn dt_1d(f: &[f32], z: &mut [f32], d: &mut [f32], v: &mut [usize], n: usize) {
    let mut k = 0usize;
    v[0] = 0;
    z[0] = -DISTANCE_MAX;
    z[1] = DISTANCE_MAX;
    for q in 1..n {
        let mut s = (f[q] + sq(q as f32)) - (f[v[k]] + sq(v[k] as f32));
        while s <= z[k] * (2 * q - 2 * v[k]) as f32 {
            if k == 0 {
                break;
            }
            k -= 1;
            s = (f[q] + sq(q as f32)) - (f[v[k]] + sq(v[k] as f32));
        }
        s /= (2 * q - 2 * v[k]) as f32;
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = DISTANCE_MAX;
    }
    k = 0;
    for q in 0..n {
        while z[k + 1] < q as f32 {
            k += 1;
        }
        d[q] = sq(q as f32 - v[k] as f32) + f[v[k]];
    }
}

/// Euclidean distance transform in place (0 = source, [`DISTANCE_MAX`] = to compute); returns the largest distance.
fn distance_transform(out: &mut [f32], w: usize, h: usize) -> f32 {
    let n = w.max(h);
    let cols: Vec<Vec<f32>> = (0..w)
        .into_par_iter()
        .map(|x| {
            let f: Vec<f32> = (0..h).map(|y| out[y * w + x]).collect();
            let (mut z, mut d, mut v) = (vec![0f32; n + 1], vec![0f32; n], vec![0usize; n]);
            dt_1d(&f, &mut z, &mut d, &mut v, h);
            d.truncate(h);
            d
        })
        .collect();
    for (x, c) in cols.iter().enumerate() {
        for y in 0..h {
            out[y * w + x] = c[y];
        }
    }
    out.par_chunks_mut(w)
        .map(|row| {
            let f = row.to_vec();
            let (mut z, mut d, mut v) = (vec![0f32; n + 1], vec![0f32; n], vec![0usize; n]);
            dt_1d(&f, &mut z, &mut d, &mut v, w);
            let mut mx = 0f32;
            for x in 0..w {
                let val = d[x].sqrt();
                row[x] = val;
                mx = mx.max(val);
            }
            mx
        })
        .reduce(|| 0.0, f32::max)
}

fn scharr(p: &[f32], i: usize, w: usize) -> f32 {
    let (c47, c162) = (47.0f32 / 255.0, 162.0f32 / 255.0);
    let at = |o: isize| p[(i as isize + o) as usize];
    let w = w as isize;
    let gx = c47 * (at(-w - 1) - at(-w + 1) + at(w - 1) - at(w + 1)) + c162 * (at(-1) - at(1));
    let gy = c47 * (at(-w - 1) - at(w - 1) + at(-w + 1) - at(w + 1)) + c162 * (at(-w) - at(w));
    gx.hypot(gy)
}

/// darktable recovery mode "generic": attenuation from the segment's largest distance.
fn attenuation(maxdist: f32) -> f32 {
    (0.9 + 3.0 / maxdist.max(1.0)).min(1.7)
}

fn segment_gradients(distance: &[f32], gradient: &mut [f32], seg: &Segmentation, id: u32) {
    let i = id as usize;
    let (w, h, b) = (seg.width as i32, seg.height as i32, seg.border as i32);
    let xmin = (seg.xmin[i] - 1).max(b) as usize;
    let xmax = (seg.xmax[i] + 2).min(w - b) as usize;
    let ymin = (seg.ymin[i] - 1).max(b) as usize;
    let ymax = (seg.ymax[i] + 2).min(h - b) as usize;
    if xmax <= xmin || ymax <= ymin {
        return;
    }
    let att = attenuation(seg.val1[i]);
    let strength = att; // recovery_close = 0 for "generic"
    let sw = seg.width;
    let mut maxdist = 1.5f32;
    while maxdist < seg.val1[i] {
        // one ring of locations at this distance takes the mean gradient of the ring inside it
        let mut upd: Vec<(usize, f32)> = Vec::new();
        for row in ymin..ymax {
            for col in xmin..xmax {
                let v = row * sw + col;
                let dv = distance[v];
                if dv >= maxdist && dv < maxdist + 1.5 && seg.data[v] == id {
                    let (mut grd, mut cnt) = (0f32, 0f32);
                    for y in -2isize..3 {
                        for x in -2isize..3 {
                            let p = (v as isize + x + sw as isize * y) as usize;
                            let dd = distance[p];
                            if dd >= maxdist - 1.5 && dd < maxdist {
                                cnt += 1.0;
                                grd += gradient[p];
                            }
                        }
                    }
                    if cnt > 0.0 {
                        upd.push((v, ((grd / cnt) * (1.0 + 1.0 / dv.powf(att))).min(1.5)));
                    }
                }
            }
        }
        for (v, g) in upd {
            gradient[v] = g;
        }
        maxdist += 1.5;
    }
    let (tw, th) = (xmax - xmin, ymax - ymin);
    if maxdist > 4.0 {
        let mut tmp: Vec<f32> = (ymin..ymax).flat_map(|row| gradient[row * sw + xmin..row * sw + xmax].to_vec()).collect();
        box_mean(&mut tmp, th, tw, (maxdist as usize).min(15), 2);
        for row in ymin..ymax {
            for col in xmin..xmax {
                let v = row * sw + col;
                if seg.data[v] == id {
                    gradient[v] = tmp[(row - ymin) * tw + col - xmin];
                }
            }
        }
    }
    for row in ymin..ymax {
        for col in xmin..xmax {
            let v = row * sw + col;
            if seg.data[v] == id {
                gradient[v] *= strength;
            }
        }
    }
}

/// Segmentation-based reconstruction. `input`: the white-balanced mosaic before any reconstruction (white point per
/// colour = `wb[c]`); `out`: the same mosaic after "inpaint opposed" ([`crate::highlights::opposed_with`]), refined in
/// place. `bayer`: align the 3×3 boxes so every box holds 5 green, 2 red, 2 blue photosites.
pub(crate) fn segments(input: &[f32], out: &mut [f32], w: usize, h: usize, wb: [f32; 3], bayer: bool, color_at: &(impl Fn(usize, usize) -> usize + Sync)) {
    if w < 3 * (2 * BORDER + 8) || h < 3 * (2 * BORDER + 8) {
        return;
    }
    let clips = [CLIP_MAGIC * wb[0], CLIP_MAGIC * wb[1], CLIP_MAGIC * wb[2]];
    let cube_coeffs = clips.map(f32::cbrt);
    let seg_limit = w * h / 4000;
    let pw = (w / 3).div_ceil(2) * 2 + 2 * BORDER;
    let ph = (h / 3).div_ceil(2) * 2 + 2 * BORDER;
    let to_plane = |row: usize, col: usize| (BORDER + row / 3) * pw + col / 3 + BORDER;
    let mut plane: [Vec<f32>; 3] = std::array::from_fn(|_| vec![0f32; pw * ph]);
    let mut refavg: [Vec<f32>; 3] = std::array::from_fn(|_| vec![0f32; pw * ph]);
    let mut segs: Vec<Segmentation> = (0..4).map(|_| Segmentation::new(pw, ph, BORDER + 1, seg_limit)).collect();

    // superpixel means (cube root), opposite means and clip marks
    struct Cell {
        o: usize,
        mean: [f32; 3],
        refavg: [f32; 3],
    }
    let cells: Vec<Vec<Cell>> = (0..h)
        .into_par_iter()
        .step_by(3)
        .map(|row| {
            let mut v = Vec::with_capacity(w / 3 + 1);
            let mut col = if bayer && color_at(0, row) != 1 { 1 } else { 0 };
            while col < w {
                let mut mean = [0f32; 3];
                let mut cnt = [0f32; 3];
                for dy in row..(row + 3).min(h) {
                    for dx in col..(col + 3).min(w) {
                        let c = color_at(dx, dy);
                        mean[c] += out[dy * w + dx];
                        cnt[c] += 1.0;
                    }
                }
                for c in 0..3 {
                    mean[c] = if cnt[c] > 0.0 { (mean[c] / cnt[c]).cbrt() } else { 0.0 };
                }
                let r = [0.5 * (mean[1] + mean[2]), 0.5 * (mean[0] + mean[2]), 0.5 * (mean[0] + mean[1])];
                v.push(Cell { o: to_plane(row, col), mean, refavg: r });
                col += 3;
            }
            v
        })
        .collect();
    let mut cntclipped = 0usize;
    let mut has_allclipped = false;
    for cell in cells.iter().flatten() {
        if cell.o >= pw * ph {
            continue;
        }
        let mut all = 0;
        for c in 0..3 {
            plane[c][cell.o] = cell.mean[c];
            refavg[c][cell.o] = cell.refavg[c];
            if cell.mean[c] > cube_coeffs[c] {
                all += 1;
                segs[c].data[cell.o] = 1;
            }
        }
        segs[3].data[cell.o] = (all == 3) as u32;
        has_allclipped |= all == 3;
        cntclipped += all;
    }
    drop(cells);
    if cntclipped < 20 {
        return;
    }
    for p in plane.iter_mut() {
        masks_extend_border(p, pw, ph, BORDER);
    }
    // segmentation of the three colour planes (in parallel) and their candidates
    {
        let (rgb, _) = segs.split_at_mut(3);
        rgb.par_iter_mut().enumerate().for_each(|(c, s)| {
            s.combine(COMBINE);
            s.segmentize();
            plane_candidates(&plane[c], &refavg[c], s, cube_coeffs[c], CANDIDATING);
        });
    }
    // clipped photosites of a segment with a candidate: candidate + own pseudo chromaticity
    let replaced: Vec<Vec<(usize, usize, usize, f32)>> = (1..h - 1)
        .into_par_iter()
        .map(|row| {
            let mut v = Vec::new();
            for col in 1..w - 1 {
                let idx = row * w + col;
                let inval = input[idx].max(0.0);
                let color = color_at(col, row);
                if inval > clips[color] {
                    let o = to_plane(row, col);
                    let s = &segs[color];
                    let pid = s.id_at(o);
                    if pid > 1 && pid < s.nr {
                        let cand = s.val1[pid as usize];
                        if cand != 0.0 {
                            let here = refavg_croot(input, w, h, row, col, color_at);
                            let oval = (here + cand - s.val2[pid as usize]).powi(3);
                            v.push((idx, color, o, inval.max(oval)));
                        }
                    }
                }
            }
            v
        })
        .collect();
    for (idx, color, o, val) in replaced.into_iter().flatten() {
        out[idx] = val;
        plane[color][o] = val;
    }
    if !has_allclipped || REBUILD_STRENGTH <= 0.0 {
        return;
    }
    // rebuild in areas where all three planes are clipped
    let segall = &mut segs[3];
    segall.combine(0);
    let b = segall.border;
    let mut distance = vec![0f32; pw * ph];
    let mut tmp = vec![0f32; pw * ph];
    for row in b..ph - b {
        for col in b..pw - b {
            let i = row * pw + col;
            tmp[i] = (plane[0][i] * wb[0] + plane[1][i] * wb[1] + plane[2][i] * wb[2]) / 3.0;
            distance[i] = if segall.data[i] == 1 { DISTANCE_MAX } else { 0.0 };
        }
    }
    masks_extend_border(&mut tmp, pw, ph, b);
    let luminance = gauss9(&tmp, pw, ph, 1.2, 0.0, 20.0);
    let max_distance = distance_transform(&mut distance, pw, ph);
    if max_distance <= 3.0 {
        return;
    }
    segall.segmentize();
    let mut recout = vec![0f32; pw * ph];
    for row in BORDER + 2..ph - BORDER - 2 {
        for col in BORDER + 2..pw - BORDER - 2 {
            let v = row * pw + col;
            recout[v] = if distance[v] > 0.0 && distance[v] < 2.0 { 4.0 * scharr(&luminance, v, pw) } else { 0.0 };
        }
    }
    masks_extend_border(&mut recout, pw, ph, b);
    for id in 2..segall.nr {
        let (xmin, xmax, ymin, ymax) = {
            let i = id as usize;
            let bb = segall.border as i32;
            ((segall.xmin[i] - 2).max(bb), (segall.xmax[i] + 3).min(pw as i32 - bb), (segall.ymin[i] - 2).max(bb), (segall.ymax[i] + 3).min(ph as i32 - bb))
        };
        let mut md = 0f32;
        for row in ymin.max(0) as usize..ymax.max(0) as usize {
            for col in xmin.max(0) as usize..xmax.max(0) as usize {
                let v = row * pw + col;
                if segall.data[v] == id {
                    md = md.max(distance[v]);
                }
            }
        }
        segall.val1[id as usize] = md;
        if md > 2.0 {
            segment_gradients(&distance, &mut recout, segall, id);
        }
    }
    let gradient = gauss9(&recout, pw, ph, 1.2, 0.0, 20.0);
    let dshift = 2.0f32;
    out.par_chunks_mut(w).enumerate().for_each(|(row, line)| {
        if row == 0 || row >= h - 1 {
            return;
        }
        for col in 1..w - 1 {
            let color = color_at(col, row);
            let ival = input[row * w + col].max(0.0);
            if ival > clips[color] {
                let o = to_plane(row, col);
                let effect = REBUILD_STRENGTH / (1.0 + (-(distance[o] - dshift)).exp());
                line[col] += (gradient[o] * effect).max(0.0);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bayer RGGB mosaic 300×240, white-balanced (clip per colour = wb): a smooth bluish sky over a darker ground,
    /// a large sun disc where all colours clip and a ring where only blue clips.
    fn sky(wb: [f32; 3]) -> (Vec<f32>, usize, usize) {
        let (w, h) = (300usize, 240usize);
        let mut m = vec![0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let c = rggb(x, y);
                let (dx, dy) = (x as f32 - 150.0, y as f32 - 110.0);
                let r = (dx * dx + dy * dy).sqrt();
                let base = [0.35, 0.55, 0.8][c] * (1.0 - y as f32 / h as f32 * 0.5);
                // sun: rises steeply towards the centre (scene values far above white)
                let sun = 6.0 * (-r / 40.0).exp();
                let v = (base + sun * [1.0, 0.95, 0.85][c]) * wb[c];
                m[y * w + x] = v.min(wb[c]);
            }
        }
        (m, w, h)
    }

    fn rggb(x: usize, y: usize) -> usize {
        match (y % 2, x % 2) {
            (0, 0) => 0,
            (1, 1) => 2,
            _ => 1,
        }
    }

    #[test]
    fn standard_mode_is_opposed_bit_for_bit() {
        let wb = [2.0, 1.0, 1.6];
        let (m, w, h) = sky(wb);
        let mut a = m.clone();
        let mut b = m.clone();
        let na = crate::highlights::opposed(&mut a, w, h, wb, &rggb);
        let nb = crate::highlights::reconstruct(&mut b, w, h, wb, crate::highlights::Mode::Opposed, true, &rggb);
        assert_eq!(na, nb);
        assert!(a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()));
    }

    #[test]
    fn large_blown_area_is_filled_without_magenta() {
        let wb = [2.0, 1.0, 1.6];
        let (m, w, h) = sky(wb);
        let mut o = m.clone();
        let n = crate::highlights::reconstruct(&mut o, w, h, wb, crate::highlights::Mode::Segments, true, &rggb);
        assert!(n > 1000, "{n}");
        assert!(o.iter().all(|v| v.is_finite()));
        // never lower than measured
        assert!(o.iter().zip(&m).all(|(a, b)| a >= b));
        // inside the sun (all clipped): every 2×2 cell at least white and green not below both red and blue
        let (mut cells, mut magenta) = (0, 0);
        for y in (100..120).step_by(2) {
            for x in (140..160).step_by(2) {
                let (r, g, b) = (o[y * w + x] / wb[0], 0.5 * (o[y * w + x + 1] + o[(y + 1) * w + x]) / wb[1], o[(y + 1) * w + x + 1] / wb[2]);
                cells += 1;
                assert!(r >= 0.98 && g >= 0.98 && b >= 0.98, "{r} {g} {b}");
                if g < r.min(b) * 0.97 {
                    magenta += 1;
                }
            }
        }
        assert_eq!(magenta, 0, "magenta cells {magenta}/{cells}");
    }

    #[test]
    fn distance_transform_measures() {
        let (w, h) = (9, 9);
        let mut d = vec![DISTANCE_MAX; w * h];
        d[4 * w + 4] = 0.0;
        let mx = distance_transform(&mut d, w, h);
        assert!((d[4 * w + 7] - 3.0).abs() < 1e-4);
        assert!((d[0] - (32f32).sqrt()).abs() < 1e-3);
        assert!((mx - (32f32).sqrt()).abs() < 1e-3);
    }

    #[test]
    fn flood_fill_finds_two_segments() {
        let (w, h) = (40, 30);
        let mut s = Segmentation::new(w, h, 9, 1000);
        for y in 11..16 {
            for x in 11..16 {
                s.data[y * w + x] = 1;
            }
            for x in 22..28 {
                s.data[y * w + x] = 1;
            }
        }
        s.segmentize();
        assert_eq!(s.nr, 4);
        assert_eq!(s.id_at(13 * w + 13), 2);
        assert_eq!(s.id_at(13 * w + 24), 3);
        // the unclipped neighbour is a border location of the first segment
        assert_eq!(s.id_at(13 * w + 16), 2);
    }
}
