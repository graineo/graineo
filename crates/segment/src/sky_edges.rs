//! Edges of the sky selection on a large picture: [`crate::sky`] decides on a small one (1024 px) what is sky; here the
//! zone around the border of its weights is drawn again with the pixels of the large picture.
//!
//! **What the weight means**: the share of the sky in the *light* of a pixel. A pixel on the edge of a branch mixes both,
//! `c = a·S + (1 − a)·B` in linear light. A mask is applied as `c + w·(v − c)`, `v` being the changed pixel; with a sky
//! darkened to the factor `k` the right result `a·k·S + (1 − a)·B` comes out exactly for `w = a·S / c`. The share of the
//! *area* `a` would leave a bright line along every dark branch: half a pixel of bright sky is nearly all of its light.
//!
//! **Method**, per pixel of the zone, in linear light:
//! 1. `S` and `B`, the colours of the sky and of the land near it, come from the small picture where its weights are
//!    sure ([`local_colour`], as in the first pass).
//! 2. The distance of the pixel from `S` in units of the distance `S`–`B` is the share of the land, 1 − a. A sky has
//!    clouds: the calmest sky right there counts as 0. A broad piece of land lighter than the land on average (a sunlit
//!    branch) would pass for a mixture; if its colour lies clearly beside the way from `B` to `S`, it counts as land
//!    itself ([`broad_land`]). A thin twig does not: blurred by the lens, it holds light of the sky even in its middle,
//!    and left bright it would shine before a darkened sky.
//! 3. The less `S` and `B` differ against the spread of the sky, the more the enlarged first weight counts. The zone
//!    ends [`NEAR`] pixels of the small picture beyond its weights: nothing becomes sky away from the sky found.
//!
//! No matting system, no solver and no guided filter (see `masks::refine`).
use image::RgbImage;
use rayon::prelude::*;

use crate::sky::{extreme, local_colour, ramp, Coarse, Sums, BLOCK};

/// Side of a tile in cells (a cell: one pixel of the small picture).
const TILE: usize = 32;
/// Cells around a pixel in which unmixed sky is looked for.
const REACH: usize = 2;
/// How far from the first weights a pixel may become sky, in pixels of the small picture: small gaps between twigs
/// beside larger ones, which the small picture shows as a mixture.
const NEAR: usize = 3;
/// Land is broad where all pixels up to this far are land, in pixels of the photo; it speaks for one pixel more.
const BROAD: usize = 6;
/// Pixels around one that [`broad_land`] reads: `BROAD` twice, and its smoothing.
const AROUND: usize = 2 * BROAD + 4;

/// The sky weights `weights` of the picture `small`, drawn again on `big`, the same picture with more pixels: 8 bit
/// (255: sky), in the size of `big`. `open`: where the colours may decide besides (empty: only near the weights).
pub fn draw(big: &RgbImage, small: &RgbImage, weights: &[f32], open: &[f32]) -> Vec<u8> {
    let (w, h) = (big.width() as usize, big.height() as usize);
    let (sw, sh) = (small.width() as usize, small.height() as usize);
    assert_eq!(weights.len(), sw * sh);
    let Some(field) = Field::new(small, weights, open) else {
        let cells: Vec<[f32; 1]> = weights.iter().map(|&v| [v]).collect();
        let cells = Coarse { w: sw, h: sh, step: (sw as f32 / w as f32, sh as f32 / h as f32), data: &cells };
        return (0..w * h).into_par_iter().map(|i| (cells.at(i % w, i / w)[0] * 255.0).round() as u8).collect();
    };
    let cell = w.max(h).div_ceil(sw.max(sh)).max(1);
    let side = TILE * cell;
    let mut out = vec![0u8; w * h];
    // a band of tiles per task
    out.par_chunks_mut(w * side).enumerate().for_each(|(row, band)| {
        for x0 in (0..w).step_by(side) {
            let area = [x0, row * side, (x0 + side).min(w), (row * side + side).min(h)];
            field.tile(big, cell, area, |x, y, v| band[(y - row * side) * w + x] = (v * 255.0).round() as u8);
        }
    });
    out
}

/// sRGB value to linear light.
fn linear(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn luminance(c: [f32; 3]) -> f32 {
    dot(c, [0.2126, 0.7152, 0.0722])
}

/// What the small picture says: per pixel the weight, its smallest and largest value around; per block the colours.
struct Field {
    w: usize,
    h: usize,
    /// weight, smallest of the 3 × 3 around, how far the colours may decide
    weight: Vec<[f32; 3]>,
    bw: usize,
    bh: usize,
    /// linear r, g, b of the sky and of the land, how far their difference is to be trusted
    colour: Vec<[f32; 7]>,
    table: Vec<f32>,
}

impl Field {
    /// `None`: no sure sky or no sure land, nothing to draw between.
    fn new(small: &RgbImage, weights: &[f32], open: &[f32]) -> Option<Field> {
        let (w, h) = (small.width() as usize, small.height() as usize);
        let (bw, bh) = (w.div_ceil(BLOCK), h.div_ceil(BLOCK));
        let (lo, hi) = (extreme(weights, w, h, 1, f32::min), extreme(weights, w, h, 1, f32::max));
        let colours = |keep: &dyn Fn(usize) -> bool| {
            let mut sums: Vec<Sums> = vec![[0.0; 5]; bw * bh];
            let mut any = false;
            for (i, p) in small.pixels().enumerate().filter(|(i, _)| keep(*i)) {
                any = true;
                let c = p.0.map(|v| v as f32 / 255.0);
                let s = &mut sums[i / w / BLOCK * bw + i % w / BLOCK];
                [1.0, c[0], c[1], c[2], dot(c, c)].iter().zip(s).for_each(|(v, s)| *s += v);
            }
            any.then(|| local_colour(&sums, bw, bh))
        };
        // pixels without a mixed neighbour first; a crown full of gaps has none
        let sky = colours(&|i| lo[i] > 0.9).or_else(|| colours(&|i| weights[i] > 0.9))?;
        let land = colours(&|i| hi[i] < 0.1).or_else(|| colours(&|i| weights[i] < 0.1))?;
        let colour = sky
            .iter()
            .zip(&land)
            .map(|(s, l)| {
                let apart = dot(sub([s[0], s[1], s[2]], [l[0], l[1], l[2]]), sub([s[0], s[1], s[2]], [l[0], l[1], l[2]])).sqrt();
                let trust = ramp(apart / (s[3] + 0.02), 2.0, 5.0);
                [linear(s[0]), linear(s[1]), linear(s[2]), linear(l[0]), linear(l[1]), linear(l[2]), trust]
            })
            .collect();
        let near = extreme(weights, w, h, NEAR, f32::max);
        let weight = (0..w * h).map(|i| [weights[i], lo[i], ramp(near[i], 0.05, 0.3).max(open.get(i).copied().unwrap_or(0.0))]).collect();
        let table = (0..256).map(|v| linear(v as f32 / 255.0)).collect();
        Some(Field { w, h, weight, bw, bh, colour, table })
    }

    /// Weights of the pixels `[x0, y0, x1, y1]` of `big`.
    fn tile(&self, big: &RgbImage, cell: usize, area: [usize; 4], mut put: impl FnMut(usize, usize, f32)) {
        let (w, h) = (big.width() as usize, big.height() as usize);
        let step = (self.w as f32 / w as f32, self.h as f32 / h as f32);
        let weights = Coarse { w: self.w, h: self.h, step, data: &self.weight };
        let [x0, y0, x1, y1] = area;
        // flat inside the sky or away from it: no pixel of the picture is read
        let small = |v: usize, s: f32, n: usize| ((v as f32 * s) as usize).min(n - 1);
        let (mut least, mut most) = (1.0f32, 0.0f32);
        for y in small(y0, step.1, self.h)..=small(y1, step.1, self.h) {
            for x in small(x0, step.0, self.w)..=small(x1, step.0, self.w) {
                let v = self.weight[y * self.w + x];
                (least, most) = (least.min(v[1]), most.max(v[2]));
            }
        }
        if most <= 0.004 || least >= 0.996 {
            for y in y0..y1 {
                (x0..x1).for_each(|x| put(x, y, most.round()));
            }
            return;
        }
        // the tile with the cells around it
        let m = (REACH * cell).max(AROUND);
        let (ax, ay, bx, by) = (x0.saturating_sub(m), y0.saturating_sub(m), (x1 + m).min(w), (y1 + m).min(h));
        let n = bx - ax;
        let block = (step.0 / BLOCK as f32, step.1 / BLOCK as f32);
        let colours = Coarse { w: self.bw, h: self.bh, step: block, data: &self.colour };
        let mut pixels = Vec::with_capacity(n * (by - ay));
        for y in ay..by {
            for x in ax..bx {
                let c = big.get_pixel(x as u32, y as u32).0.map(|v| self.table[v as usize]);
                let q = colours.at(x, y);
                let (sky, land) = ([q[0], q[1], q[2]], [q[3], q[4], q[5]]);
                let (to_land, to_pixel) = (sub(land, sky), sub(c, sky));
                let (whole, far) = (dot(to_land, to_land).max(1e-9).sqrt(), dot(to_pixel, to_pixel).sqrt());
                pixels.push(Pixel {
                    away: far / whole,
                    towards: dot(to_pixel, to_land) / (far * whole).max(1e-9),
                    ys: luminance(sky),
                    yl: luminance(land),
                    trust: q[6],
                    weight: weights.at(x, y),
                });
            }
        }
        let calm = Calm::new(&pixels, n, by - ay, cell);
        let land = broad_land(&pixels, n, by - ay);
        for y in y0..y1 {
            for x in x0..x1 {
                let i = (y - ay) * n + x - ax;
                put(x, y, pixels[i].weigh(calm.at(x - ax, y - ay), land[i]));
            }
        }
    }
}

struct Pixel {
    /// distance from the sky, 1: as far as the land
    away: f32,
    /// cosine between the ways to the pixel and to the land
    towards: f32,
    ys: f32,
    yl: f32,
    trust: f32,
    /// see [`Field::weight`]
    weight: [f32; 3],
}

impl Pixel {
    /// `calm`: distance that counts as sky here; `full`: distance that counts as land.
    fn weigh(&self, calm: f32, full: f32) -> f32 {
        let [first, least, most] = self.weight;
        let land = ((self.away - calm) / (full - calm).max(0.1)).clamp(0.0, 1.0);
        let area = 1.0 - land;
        let dark = (self.ys + (self.yl - self.ys) * full).max(0.0);
        let light = area * self.ys / (area * self.ys + land * dark).max(1e-6);
        let mut trust = self.trust * most * (1.0 - ramp(least, 0.97, 1.0));
        if light < first {
            // a cloud differs from the blue around it too, but not towards the land
            trust *= ramp(self.towards, 0.0, 0.2);
        }
        first + (light - first) * trust
    }
}

/// Distance from the sky that counts as land, per pixel: 1, less on broad land nearer to the colour of the sky.
fn broad_land(p: &[Pixel], w: usize, h: usize) -> Vec<f32> {
    let land: Vec<f32> = p.iter().map(|p| if p.weight[0] < 0.5 { p.away.min(1.0) } else { 0.0 }).collect();
    let least = extreme(&land, w, h, BROAD, f32::min);
    if least.iter().all(|&v| v <= 0.25 || v >= 1.0) {
        return vec![1.0; p.len()];
    }
    let broad = extreme(&least, w, h, BROAD + 1, f32::max);
    // distance from the line between the two colours: a mixture has none
    let beside: Vec<f32> = p.iter().map(|p| p.away.min(1.5) * (1.0 - p.towards * p.towards).max(0.0).sqrt()).collect();
    let beside: Vec<f32> = mean(&beside, w, h, BROAD).iter().map(|&v| ramp(v, 0.08, 0.2)).collect();
    let beside = extreme(&beside, w, h, 2, f32::max);
    let full: Vec<f32> = broad.iter().zip(&beside).map(|(&b, &s)| 1.0 + (b.min(1.0) - 1.0) * ramp(b, 0.25, 0.45) * s).collect();
    mean(&full, w, h, BROAD / 2)
}

/// Mean of the square of `2·r + 1` pixels around each, of those inside.
fn mean(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let line = |out: &mut [f32], from: &dyn Fn(usize) -> f32, step: usize, n: usize| {
        let (mut sum, mut count) = (0.0f32, 0.0f32);
        (0..r.min(n)).for_each(|i| (sum, count) = (sum + from(i), count + 1.0));
        for i in 0..n {
            if i + r < n {
                (sum, count) = (sum + from(i + r), count + 1.0);
            }
            if i > r {
                (sum, count) = (sum - from(i - r - 1), count - 1.0);
            }
            out[i * step] = sum / count;
        }
    };
    let (mut rows, mut out) = (vec![0.0; v.len()], vec![0.0; v.len()]);
    (0..h).for_each(|y| line(&mut rows[y * w..], &|x| v[y * w + x], 1, w));
    (0..w).for_each(|x| line(&mut out[x..], &|y| rows[y * w + x], w, h));
    out
}

/// Distance of the calmest sky near a pixel (0 where there is none), per cell.
struct Calm {
    w: usize,
    h: usize,
    step: f32,
    cells: Vec<[f32; 1]>,
}

impl Calm {
    fn new(p: &[Pixel], w: usize, h: usize, cell: usize) -> Calm {
        let (cw, ch) = (w.div_ceil(cell), h.div_ceil(cell));
        let mut sky = vec![1.0f32; cw * ch];
        for y in 1..h.saturating_sub(1) {
            for x in 1..w.saturating_sub(1) {
                let i = y * w + x;
                if p[i].weight[0] >= 0.5 {
                    // unmixed: as near to the sky as its neighbours
                    let v = [i - 1, i + 1, i - w, i + w].iter().fold(p[i].away, |v, &j| v.max(p[j].away));
                    let k = y / cell * cw + x / cell;
                    sky[k] = sky[k].min(v);
                }
            }
        }
        let cells = extreme(&sky, cw, ch, REACH, f32::min).iter().map(|&s| [if s < 0.3 { s } else { 0.0 }]).collect();
        Calm { w: cw, h: ch, step: 1.0 / cell as f32, cells }
    }

    fn at(&self, x: usize, y: usize) -> f32 {
        Coarse { w: self.w, h: self.h, step: (self.step, self.step), data: &self.cells }.at(x, y)[0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SKY: f32 = 0.5;
    const LAND: f32 = 0.03;

    fn encoded(v: f32) -> image::Rgb<u8> {
        image::Rgb([((1.055 * v.powf(1.0 / 2.4) - 0.055) * 255.0).round() as u8; 3])
    }

    /// Sky over land from row 480 of 640 on, twigs hanging into the sky; `area`: share of the sky per pixel of a
    /// picture of 1280 × 640. The small picture has a quarter of the pixels per side.
    fn scene(area: impl Fn(u32, u32) -> f32) -> (RgbImage, RgbImage, Vec<f32>) {
        let light = |a: f32| a * SKY + (1.0 - a) * LAND;
        let big = RgbImage::from_fn(1280, 640, |x, y| encoded(light(area(x, y))));
        let mean = |x: u32, y: u32| (0..16).map(|i| area(x * 4 + i % 4, y * 4 + i / 4)).sum::<f32>() / 16.0;
        let small = RgbImage::from_fn(320, 160, |x, y| encoded(light(mean(x, y))));
        let weights = (0..320 * 160).map(|i| mean(i % 320, i / 320)).collect();
        (big, small, weights)
    }

    /// Twigs of 3 pixels with half covered pixels beside them, every 40 pixels.
    fn twigs(x: u32, y: u32) -> f32 {
        match (y >= 480, x % 40) {
            (true, _) | (_, 20..23) => 0.0,
            (_, 19 | 23) => 0.5,
            _ => 1.0,
        }
    }

    #[test]
    fn a_darker_sky_leaves_no_line_along_a_twig() {
        let (big, small, weights) = scene(twigs);
        let out = draw(&big, &small, &weights, &[]);
        for x in 400..440u32 {
            let (w, a) = (out[(200 * 1280 + x) as usize] as f32 / 255.0, twigs(x, 200));
            // two stops darker, as a mask does it, against the sky darkened behind the twig
            let c = a * SKY + (1.0 - a) * LAND;
            let (got, right) = (c * (1.0 - 0.75 * w), a * SKY / 4.0 + (1.0 - a) * LAND);
            assert!((got - right).abs() < 0.01, "{x}: {got} instead of {right}");
        }
    }

    #[test]
    fn a_mean_counts_only_pixels_inside() {
        assert_eq!(mean(&[1.0, 2.0, 3.0, 6.0], 4, 1, 1), [1.5, 2.0, 11.0 / 3.0, 4.5]);
        assert_eq!(mean(&[1.0, 2.0, 3.0, 6.0], 2, 2, 5), [3.0; 4]);
    }

    #[test]
    fn a_broad_branch_of_another_colour_keeps_its_light() {
        // sunlit wood, half as far from the sky as the dark land, 40 pixels wide in a blue sky
        let wood = |x: u32, y: u32| (600..640).contains(&x) && y < 480;
        let colour = |x: u32, y: u32| match (wood(x, y), y >= 480) {
            (true, _) => image::Rgb([190, 170, 120]),
            (_, true) => image::Rgb([30, 35, 30]),
            _ => image::Rgb([120, 170, 230]),
        };
        let big = RgbImage::from_fn(1280, 640, colour);
        let small = RgbImage::from_fn(320, 160, |x, y| colour(x * 4, y * 4));
        let weights: Vec<f32> = (0..320 * 160u32).map(|i| if wood(i % 320 * 4, i / 320 * 4) || i / 320 >= 120 { 0.0 } else { 1.0 }).collect();
        let out = draw(&big, &small, &weights, &[]);
        assert!((600..640).all(|x| out[200 * 1280 + x] < 13), "{:?}", &out[200 * 1280 + 595..200 * 1280 + 645]);
        assert!(out[200 * 1280 + 590] > 250 && out[200 * 1280 + 650] > 250);
    }

    #[test]
    fn land_away_from_the_sky_stays_whatever_its_colour() {
        // a patch in the colour of the sky, far below it
        let (big, small, mut weights) = scene(|x, y| if (600..680).contains(&x) && (560..600).contains(&y) { 1.0 } else { twigs(x, y) });
        weights[125 * 320..].fill(0.0);
        let out = draw(&big, &small, &weights, &[]);
        assert!(out[520 * 1280..].iter().all(|&v| v == 0));
        assert!(out[1280 * 100 + 1000 - 1000 % 40 + 5] > 250);
    }

    #[test]
    fn a_picture_all_sky_keeps_its_weights() {
        let (big, small) = (RgbImage::from_pixel(90, 60, encoded(SKY)), RgbImage::from_pixel(30, 20, encoded(SKY)));
        assert!(draw(&big, &small, &[1.0; 600], &[]).iter().all(|&v| v == 255));
        // the same size, and one that is no multiple
        assert_eq!(draw(&small, &small, &[1.0; 600], &[]).len(), 600);
        assert_eq!(draw(&RgbImage::from_pixel(47, 31, encoded(SKY)), &small, &[0.5; 600], &[]).len(), 47 * 31);
    }
}
