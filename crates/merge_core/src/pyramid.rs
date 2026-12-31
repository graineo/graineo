//! Laplacian pyramid (Burt & Adelson 1983) of single planes, computed on the CPU: 5-tap kernel downwards, linear
//! interpolation upwards, so that no ringing appears and [`collapse`] is the exact inverse of [`laplacian_pyramid`].

use rayon::prelude::*;

/// One plane of a pyramid.
#[derive(Clone)]
pub struct Plane {
    pub w: usize,
    pub h: usize,
    pub v: Vec<f32>,
}

impl Plane {
    pub fn new(w: usize, h: usize) -> Plane {
        Plane { w, h, v: vec![0.0; w * h] }
    }
}

const K5: [f32; 5] = [1.0 / 16.0, 4.0 / 16.0, 6.0 / 16.0, 4.0 / 16.0, 1.0 / 16.0];

#[inline]
fn mirror(i: isize, n: usize) -> usize {
    let n = n as isize;
    let mut i = i;
    if i < 0 {
        i = -i;
    }
    if i >= n {
        i = 2 * n - 2 - i;
    }
    i.clamp(0, n - 1) as usize
}

/// Blur with the 5-tap kernel and keep every second pixel.
pub fn reduce(p: &Plane) -> Plane {
    let (w2, h2) = (p.w.div_ceil(2), p.h.div_ceil(2));
    // horizontal pass on all rows, subsampled in x
    let mut tmp = vec![0f32; w2 * p.h];
    tmp.par_chunks_mut(w2).enumerate().for_each(|(y, row)| {
        let src = &p.v[y * p.w..(y + 1) * p.w];
        for (x2, o) in row.iter_mut().enumerate() {
            let x = (x2 * 2) as isize;
            let mut s = 0.0;
            for (k, wk) in K5.iter().enumerate() {
                s += wk * src[mirror(x + k as isize - 2, p.w)];
            }
            *o = s;
        }
    });
    let mut out = Plane::new(w2, h2);
    out.v.par_chunks_mut(w2).enumerate().for_each(|(y2, row)| {
        let y = (y2 * 2) as isize;
        for (x, o) in row.iter_mut().enumerate() {
            let mut s = 0.0;
            for (k, wk) in K5.iter().enumerate() {
                s += wk * tmp[mirror(y + k as isize - 2, p.h) * w2 + x];
            }
            *o = s;
        }
    });
    out
}

/// Interpolating upsample to `tw × th` (linear on the doubled grid).
pub fn expand(p: &Plane, tw: usize, th: usize) -> Plane {
    let mut out = Plane::new(tw, th);
    out.v.par_chunks_mut(tw).enumerate().for_each(|(y, row)| {
        let (y0, fy) = (y / 2, if y % 2 == 1 { 0.5 } else { 0.0 });
        let (ya, yb) = (y0.min(p.h - 1), (y0 + 1).min(p.h - 1));
        for (x, o) in row.iter_mut().enumerate() {
            let (x0, fx) = (x / 2, if x % 2 == 1 { 0.5 } else { 0.0 });
            let (xa, xb) = (x0.min(p.w - 1), (x0 + 1).min(p.w - 1));
            let top = p.v[ya * p.w + xa] * (1.0 - fx) + p.v[ya * p.w + xb] * fx;
            let bot = p.v[yb * p.w + xa] * (1.0 - fx) + p.v[yb * p.w + xb] * fx;
            *o = top * (1.0 - fy) + bot * fy;
        }
    });
    out
}

pub fn gaussian_pyramid(base: Plane, levels: usize) -> Vec<Plane> {
    let mut v = vec![base];
    for _ in 1..levels {
        let next = reduce(v.last().unwrap());
        v.push(next);
    }
    v
}

/// Laplacian pyramid from a Gaussian one (the top level stays the Gaussian level).
pub fn laplacian_pyramid(g: Vec<Plane>) -> Vec<Plane> {
    let n = g.len();
    let mut out = Vec::with_capacity(n);
    for l in 0..n - 1 {
        let up = expand(&g[l + 1], g[l].w, g[l].h);
        let mut d = g[l].clone();
        d.v.par_iter_mut().zip(up.v.par_iter()).for_each(|(a, b)| *a -= b);
        out.push(d);
    }
    out.push(g[n - 1].clone());
    out
}

/// The image of a Laplacian pyramid.
pub fn collapse(pyramid: &[Plane]) -> Plane {
    let mut cur = pyramid[pyramid.len() - 1].clone();
    for l in (0..pyramid.len() - 1).rev() {
        let mut up = expand(&cur, pyramid[l].w, pyramid[l].h);
        up.v.par_iter_mut().zip(pyramid[l].v.par_iter()).for_each(|(a, b)| *a += b);
        cur = up;
    }
    cur
}
