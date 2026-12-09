//! RCD green estimate at R/B sites with darktable's cardinal eps (72caeec823): no low green bias in flat areas.

use raw::development::{demosaic_mosaic, Demosaic};
use raw::Sensor;

const RGGB: [[u8; 6]; 6] = {
    let mut p = [[0u8; 6]; 6];
    let mut y = 0;
    while y < 6 {
        let mut x = 0;
        while x < 6 {
            p[y][x] = match (y & 1, x & 1) {
                (0, 0) => 0,
                (1, 1) => 2,
                _ => 1,
            };
            x += 1;
        }
        y += 1;
    }
    p
};

/// Deterministic noise (xorshift → roughly normal, sum of 4 uniforms).
fn noise(seed: &mut u64) -> f32 {
    let mut s = 0.0;
    for _ in 0..4 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        s += (*seed >> 40) as f32 / (1u64 << 24) as f32;
    }
    (s - 2.0) * 1.732
}

/// Mosaic `w`×`h`: dark flat gray (left half) with noise `sigma`, a vertical step edge at 3/4 width.
fn mosaic(w: usize, h: usize, level: f32, sigma: f32) -> Vec<f32> {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut m = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let base = if x < 3 * w / 4 { level } else { 4.0 * level };
            m[y * w + x] = base + sigma * noise(&mut seed);
        }
    }
    m
}

/// Spread of r−g and b−(r+g)/2 in the flat area (away from the borders and the edge).
fn chroma_spread(px: &[[f32; 3]], w: usize, h: usize) -> (f64, f64, f64) {
    let (mut n, mut s1, mut q1, mut s2, mut q2, mut sg) = (0f64, 0f64, 0f64, 0f64, 0f64, 0f64);
    for y in 16..h - 16 {
        for x in 16..w / 2 {
            let [r, g, b] = px[y * w + x].map(|v| v as f64);
            let a = r - g;
            let c = b - (r + g) / 2.0;
            n += 1.0;
            s1 += a;
            q1 += a * a;
            s2 += c;
            q2 += c * c;
            sg += g;
        }
    }
    ((q1 / n - (s1 / n).powi(2)).sqrt(), (q2 / n - (s2 / n).powi(2)).sqrt(), sg / n)
}

#[test]
fn cardinal_eps_removes_flat_green_bias() {
    let (w, h) = (256, 200);
    // dark and quiet enough that the gradients stay below the edge threshold (eps + 1e-3)
    let level = 0.002;
    let m = mosaic(w, h, level, 0.00003);
    let px = demosaic_mosaic(&m, w, h, RGGB, Demosaic::Rcd, Sensor::Bayer);
    let (a, c, g) = chroma_spread(&px, w, h);
    eprintln!("flat: r-g {a:.4e}, b-(r+g)/2 {c:.4e}, mean g {g:.9}");
    assert!((g - level as f64).abs() < BIAS_MAX, "green bias in flat area: {:e}", g - level as f64);
}

// measured: 9.9e-7 without the correction (RCD as published), 3.9e-7 with it
const BIAS_MAX: f64 = 5e-7;
