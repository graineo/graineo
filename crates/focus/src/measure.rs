//! How sharp a frame is, place by place: the energy of three Laplacian bands of the brightness, in units of the noise.
//! The brightness is taken from the proxy of the frame (mean of the green photosites per block, no demosaic), after a
//! variance-stabilising root (Anscombe), so that the noise is the same everywhere and known.

use merge_core::frames::Frame;
use merge_core::pyramid::{expand, reduce, Plane};
use rayon::prelude::*;
use std::sync::OnceLock;

/// Weight of each band. The finest tells the depth best, the coarser ones help where it drowns in noise.
const BANDS: [f32; 3] = [1.0, 0.25, 0.06];

/// Noise model of white-balanced green per photosite, `var = a·v + b`.
pub type Noise = (f32, f32);

/// Photosites the proxy averages per block.
fn samples(f: &Frame) -> f32 {
    if f.planar.is_some() {
        return (f.pf * f.pf) as f32;
    }
    let mut n = 0;
    for y in 0..f.pf {
        for x in 0..f.pf {
            n += (f.color_at(x, y) == 1) as usize;
        }
    }
    n.max(1) as f32
}

/// Energy of the bands of white noise with variance 1 (measured once on a fixed noise pattern).
fn band_noise() -> &'static [f32; 3] {
    static GAIN: OnceLock<[f32; 3]> = OnceLock::new();
    // measured outside the lock: this computes in the rayon pool, where a waiting thread takes up other work – another
    // frame's sharpness would then wait for the lock its own thread holds, for ever. Twice at once gives the same values.
    match GAIN.get() {
        Some(gain) => gain,
        None => {
            let gain = measure_band_noise();
            GAIN.get_or_init(|| gain)
        }
    }
}

fn measure_band_noise() -> [f32; 3] {
    let mut p = Plane::new(256, 256);
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut unit = || {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        (state.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    };
    for v in p.v.iter_mut() {
        *v = ((0..12).map(|_| unit()).sum::<f64>() - 6.0) as f32;
    }
    let mut out = [0f32; 3];
    for o in out.iter_mut() {
        let (band, next) = split(&p);
        *o = band.v.iter().map(|v| v * v).sum::<f32>() / band.v.len() as f32;
        p = next;
    }
    out
}

fn split(p: &Plane) -> (Plane, Plane) {
    let low = reduce(p);
    let mut band = expand(&low, p.w, p.h);
    band.v.par_iter_mut().zip(p.v.par_iter()).for_each(|(b, v)| *b = v - *b);
    (band, low)
}

/// Sharpness on a grid of `cw` × `ch` cells of `cell` sensor pixels a side: band energy over noise, 0 where there is
/// only noise (scattering around it, negative values allowed).
pub fn sharpness(f: &Frame, wb: f32, noise: Noise, cell: usize, cw: usize, ch: usize) -> Plane {
    let n = samples(f);
    let (a, b) = ((noise.0 / n).max(1e-9), (noise.1 / n).max(0.0));
    let mut level = Plane { w: f.g.w, h: f.g.h, v: f.g.p.par_iter().map(|&v| 2.0 / a * (a * v * wb + 0.375 * a * a + b).max(0.0).sqrt()).collect() };
    let gain = band_noise();
    let mut out = Plane::new(cw, ch);
    for (s, &weight) in BANDS.iter().enumerate() {
        let (band, low) = split(&level);
        // pixels of this band per cell
        let per = cell as f64 / (f.pf << s) as f64;
        out.v.par_chunks_mut(cw).enumerate().for_each(|(cy, row)| {
            let span = |c: usize, n: usize| {
                let from = ((c as f64 * per) as usize).min(n - 1);
                (from, (((c + 1) as f64 * per).ceil() as usize).clamp(from + 1, n))
            };
            let (y0, y1) = span(cy, band.h);
            for (cx, o) in row.iter_mut().enumerate() {
                let (x0, x1) = span(cx, band.w);
                let mut e = 0f32;
                for y in y0..y1 {
                    for v in &band.v[y * band.w + x0..y * band.w + x1] {
                        e += v * v;
                    }
                }
                *o += weight * (e / ((y1 - y0) * (x1 - x0)) as f32 / gain[s] - 1.0);
            }
        });
        level = low;
    }
    smooth(&out)
}

/// Cells of a frame with blown photosites (1, else 0). The rim of a blown highlight looks sharp in every frame, however
/// far out of focus it is: it tells nothing about the depth.
pub fn blown(f: &Frame, cell: usize, cw: usize, ch: usize) -> Plane {
    let per = (cell / f.pf).max(1);
    let v = (0..cw * ch)
        .into_par_iter()
        .map(|i| {
            let (x0, y0) = ((i % cw) * per, (i / cw) * per);
            (y0..(y0 + per).min(f.mx.h)).any(|y| (x0..(x0 + per).min(f.mx.w)).any(|x| f.mx.at(x, y) >= 0.98)) as u8 as f32
        })
        .collect();
    Plane { w: cw, h: ch, v }
}

/// 3×3 binomial smoothing (edges repeated).
pub fn smooth(p: &Plane) -> Plane {
    let (w, h) = (p.w, p.h);
    let mut tmp = Plane::new(w, h);
    tmp.v.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let s = &p.v[y * w..(y + 1) * w];
        for (x, o) in row.iter_mut().enumerate() {
            *o = 0.25 * (s[x.saturating_sub(1)] + s[(x + 1).min(w - 1)]) + 0.5 * s[x];
        }
    });
    let mut out = Plane::new(w, h);
    out.v.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let (a, b, c) = (y.saturating_sub(1) * w, y * w, (y + 1).min(h - 1) * w);
        for (x, o) in row.iter_mut().enumerate() {
            *o = 0.25 * (tmp.v[a + x] + tmp.v[c + x]) + 0.5 * tmp.v[b + x];
        }
    });
    out
}
