//! Glow ("Leuchten" in the Effects section, 1.8): a soft glow around bright areas, as a diffusion filter in front of
//! the lens or the bloom of an old lens.
//!
//! The light above a threshold is taken out of the image, spread by a wide, long-tailed blur (sum of three scales,
//! close to the falloff of a diffusion filter) and added back by a screen blend: around a lamp a halo forms, a large bright surface (sky, white wall) is only lifted by a small share, so the
//! photo does not wash out. Everything is computed on linear light (the look stage works on encoded sRGB: decoded here,
//! encoded again), because light adds up linearly; on encoded values the halo would be too strong in the shadows
//! and too weak near white.
//!
//! The idea follows darktable's "bloom" and the "glow" preset of "diffuse or sharpen" (src/iop/bloom.c,
//! src/iop/diffuse.c, GPL-3.0-or-later, © the darktable developers): threshold the highlights, blur them, blend them
//! back. Own formulas (soft knee, three scales, screen blend in linear light), not a port.
//!
//! With a film simulation the film has its own diffusion filter and halation (Film & Look); the glow of the Effects
//! section then does not act, so the same effect is never offered twice.

use rayon::prelude::*;

/// Glow settings; stored only when they differ from the default.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Glow {
    /// Strength 0 … 1 (0 = off)
    pub amount: f32,
    /// Size 0 … 1: reach of the glow, from a tight halo (≈ 0.3 % of the long side) to a wide one (≈ 2.8 %)
    pub size: f32,
    /// Threshold 0 … 1 in displayed brightness: only what is brighter glows
    pub threshold: f32,
}

impl Default for Glow {
    fn default() -> Self {
        Glow { amount: 0.0, size: 0.4, threshold: 0.7 }
    }
}

impl Glow {
    pub fn is_default(&self) -> bool {
        *self == Glow::default()
    }
}

/// Grey preview of the glow while a slider is dragged with ⌥ (display only): black = unaffected, white = full.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Preview {
    #[default]
    Off,
    /// "Schwelle": how strongly each pixel counts as bright (the soft knee around the threshold)
    Threshold,
    /// "Größe": how far the glow spreads (the blurred bright light, brightest = white)
    Size,
}

/// Is a grey preview of the glow shown instead of the image? The steps after the glow are skipped then.
pub fn previewing(s: &crate::Settings) -> bool {
    s.glow_preview != Preview::Off && active(s)
}

/// Does the glow change anything for these settings?
pub fn active(s: &crate::Settings) -> bool {
    s.view == crate::View::Developed && s.glow.amount > 0.0 && !s.film.is_active()
}

/// Base radius in full image pixels (the middle of the three scales).
pub(crate) fn radius_full(g: &Glow, full_w: usize, full_h: usize) -> f32 {
    let size = g.size.clamp(0.0, 1.0);
    full_w.max(full_h) as f32 * (0.003 + 0.025 * size * size)
}

/// Margin in full image pixels that a crop needs so that the glow inside it comes out as in the whole image (reach of
/// the widest scale: two base radii, three box passes).
pub fn margin(s: &crate::Settings, full: [usize; 2]) -> usize {
    if !active(s) {
        return 0;
    }
    (radius_full(&s.glow, full[0], full[1]) * 2.0 * 3.0).ceil() as usize + 2
}

fn decode(v: f32) -> f32 {
    graineo_color::srgb_decode(v)
}

fn encode(v: f32) -> f32 {
    graineo_color::srgb_encode(v)
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Strength at amount 1 (tuned on lamps and backlit leaves: a clear halo, the lamp itself keeps its brightness).
pub(crate) const GAIN: f32 = 1.5;

/// Glow on encoded sRGB values (interleaved RGB, `w × h`); `geo` gives the scale, so preview and export match.
/// Pixels without glow keep their exact values.
pub fn apply_encoded(data: &mut [f32], w: usize, h: usize, s: &crate::Settings, geo: &crate::look::Geo) {
    if !active(s) || w < 2 || h < 2 {
        return;
    }
    let g = s.glow;
    let t = g.threshold.clamp(0.0, 1.0);
    // soft knee around the threshold, in displayed brightness
    let (k0, k1) = (decode((t - 0.12).max(0.0)), decode((t + 0.08).min(1.0)).max(decode((t - 0.12).max(0.0)) + 1e-4));
    let lin: Vec<f32> = data.par_iter().map(|&v| decode(v)).collect();
    // knee weight per pixel: how far it is above the threshold
    let knee: Vec<f32> = lin.par_chunks(3).map(|c| smoothstep(k0, k1, 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2])).collect();
    if s.glow_preview == Preview::Threshold {
        grey(data, &knee);
        return;
    }
    if knee.iter().all(|&k| k == 0.0) {
        if s.glow_preview == Preview::Size {
            grey(data, &knee);
        }
        return;
    }
    let bright: Vec<f32> = lin.par_chunks(3).zip(knee.par_iter()).flat_map_iter(|(c, &k)| [c[0].max(0.0) * k, c[1].max(0.0) * k, c[2].max(0.0) * k]).collect();
    let r = radius_full(&g, geo.full_w, geo.full_h) / geo.scale.max(1.0);
    let spread = spread(&bright, w, h, r, geo.origin());
    if s.glow_preview == Preview::Size {
        // the spread light as luminance, the brightest point white (shape and reach, independent of the strength)
        let l: Vec<f32> = spread.par_chunks(3).map(|c| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]).collect();
        let max = l.iter().copied().fold(0.0f32, f32::max).max(1e-6);
        grey(data, &l.par_iter().map(|v| (v / max).sqrt()).collect::<Vec<_>>());
        return;
    }
    let a = g.amount.clamp(0.0, 1.0) * GAIN;
    data.par_iter_mut().enumerate().for_each(|(i, v)| {
        // screen blend in linear light: monotone in the pixel's own value, so no dark rim at the edge of a bright
        // area; white stays white, a large bright surface is lifted only a little
        let d = a * spread[i] * (1.0 - lin[i].clamp(0.0, 1.0));
        // d ≥ 0: a value below 0 (extended, wide-gamut look) is lifted continuously, never clipped
        if d != 0.0 {
            *v = encode(lin[i] + d);
        }
    });
}

/// The preview: one value 0 … 1 per pixel as encoded grey.
fn grey(data: &mut [f32], v: &[f32]) {
    data.par_chunks_mut(3).zip(v.par_iter()).for_each(|(c, &v)| c.fill(v.clamp(0.0, 1.0)));
}

/// Glow on 16-bit encoded sRGB.
pub fn apply_rgb16(img: &mut crate::Rgb16, s: &crate::Settings, geo: &crate::look::Geo) {
    if !active(s) {
        return;
    }
    let mut d: Vec<f32> = img.data.par_iter().map(|&v| v as f32 / 65535.0).collect();
    let before = d.clone();
    apply_encoded(&mut d, img.width, img.height, s, geo);
    img.data.par_iter_mut().zip(d.par_iter().zip(before.par_iter())).for_each(|(o, (&v, &b))| {
        if v != b {
            *o = (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
        }
    });
}

/// Long-tailed blur of the bright light: mean of three box-blurred (three passes ≈ Gaussian) copies with radii
/// r/2, r, 2r, computed on a reduced grid (cell ≈ r/4) and interpolated back. The cells lie on a grid of the whole image
/// (`origin`: position of the first pixel in it, see [`crate::local_contrast::phase`]), so a crop gets the same light as
/// the whole image.
fn spread(bright: &[f32], w: usize, h: usize, r: f32, origin: [usize; 2]) -> Vec<f32> {
    let cell = ((r / 4.0).floor() as usize).max(1);
    let [px, py] = crate::local_contrast::phase(origin, cell);
    let (sw, sh) = ((w + px).div_ceil(cell), (h + py).div_ceil(cell));
    // box average onto the reduced grid, per channel
    let mut small = vec![0f32; sw * sh * 3];
    small.par_chunks_mut(sw * 3).enumerate().for_each(|(sy, row)| {
        let (y0, y1) = ((sy * cell).saturating_sub(py), ((sy + 1) * cell - py).min(h));
        for sx in 0..sw {
            let (x0, x1) = ((sx * cell).saturating_sub(px), ((sx + 1) * cell - px).min(w));
            let mut acc = [0f32; 3];
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = (y * w + x) * 3;
                    acc[0] += bright[i];
                    acc[1] += bright[i + 1];
                    acc[2] += bright[i + 2];
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as f32;
            row[sx * 3..sx * 3 + 3].copy_from_slice(&acc.map(|v| v / n));
        }
    });
    let rs = r / cell as f32;
    let mut sum = vec![0f32; sw * sh * 3];
    for f in [0.5f32, 1.0, 2.0] {
        let rad = ((rs * f) / 1.7).round().max(1.0) as usize;
        for c in 0..3 {
            let ch: Vec<f32> = (0..sw * sh).map(|i| small[i * 3 + c]).collect();
            let b = box3(&ch, sw, sh, rad);
            for (i, v) in b.into_iter().enumerate() {
                sum[i * 3 + c] += v / 3.0;
            }
        }
    }
    if cell == 1 {
        return sum;
    }
    // bilinear back onto the full grid (cell centres)
    let mut out = vec![0f32; w * h * 3];
    out.par_chunks_mut(w * 3).enumerate().for_each(|(y, row)| {
        let fy = (((y + py) as f32 + 0.5) / cell as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
        let (y0, ty) = (fy.floor() as usize, fy.fract());
        let y1 = (y0 + 1).min(sh - 1);
        for x in 0..w {
            let fx = (((x + px) as f32 + 0.5) / cell as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
            let (x0, tx) = (fx.floor() as usize, fx.fract());
            let x1 = (x0 + 1).min(sw - 1);
            for c in 0..3 {
                let at = |xx: usize, yy: usize| sum[(yy * sw + xx) * 3 + c];
                let top = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * tx;
                let bot = at(x0, y1) + (at(x1, y1) - at(x0, y1)) * tx;
                row[x * 3 + c] = top + (bot - top) * ty;
            }
        }
    });
    out
}

/// Box blur three times (edge replication), radius in pixels of the grid.
fn box3(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut a = src.to_vec();
    let mut b = vec![0f32; w * h];
    // running sums in f64: in f32 the add/subtract steps drift over long lines (16k pixels and more)
    let n = (2 * r + 1) as f64;
    if w == 0 || h == 0 {
        return a;
    }
    for _ in 0..3 {
        b.par_chunks_mut(w).zip(a.par_chunks(w)).for_each(|(o, line)| {
            let get = |x: isize| line[x.clamp(0, w as isize - 1) as usize] as f64;
            let mut acc: f64 = (-(r as isize)..=r as isize).map(get).sum();
            for (x, v) in o.iter_mut().enumerate() {
                *v = (acc / n) as f32;
                acc += get(x as isize + r as isize + 1) - get(x as isize - r as isize);
            }
        });
        // vertical: transpose-free column pass in strips
        let cols: Vec<Vec<f32>> = (0..w)
            .into_par_iter()
            .map(|x| {
                let get = |y: isize| b[y.clamp(0, h as isize - 1) as usize * w + x] as f64;
                let mut acc: f64 = (-(r as isize)..=r as isize).map(get).sum();
                (0..h)
                    .map(|y| {
                        let v = (acc / n) as f32;
                        acc += get(y as isize + r as isize + 1) - get(y as isize - r as isize);
                        v
                    })
                    .collect()
            })
            .collect();
        for (x, col) in cols.into_iter().enumerate() {
            for (y, v) in col.into_iter().enumerate() {
                a[y * w + x] = v;
            }
        }
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::Geo;

    /// The box blur of a long line with large and small values ends exactly where a direct sum ends (no drift of
    /// the running sum); empty input stays empty.
    #[test]
    fn box3_has_no_drift_on_long_lines() {
        let w = 40_000;
        let src: Vec<f32> = (0..w).map(|i| if i % 97 < 3 { 60.0 } else { 0.013 * (i % 7) as f32 }).collect();
        let out = box3(&src, w, 1, 2);
        // three passes of a 5-tap box = direct convolution with the 13-tap kernel; compare at the far end
        let mut k = vec![1.0f64];
        for _ in 0..3 {
            let mut n = vec![0.0; k.len() + 4];
            for (i, v) in k.iter().enumerate() {
                for j in 0..5 {
                    n[i + j] += v / 5.0;
                }
            }
            k = n;
        }
        for x in [w - 200, w - 100, w - 7] {
            let want: f64 = k.iter().enumerate().map(|(i, kv)| kv * src[(x + i).saturating_sub(6).min(w - 1)] as f64).sum();
            assert!((out[x] as f64 - want).abs() < 1e-5, "x {x}: {} vs {want}", out[x]);
        }
        assert!(box3(&[], 0, 0, 3).is_empty());
    }

    fn settings(amount: f32) -> crate::Settings {
        crate::Settings { glow: Glow { amount, ..Glow::default() }, ..crate::Settings::default() }
    }

    /// A dark scene with one bright lamp: the lamp's surroundings brighten, dark areas far away and an image without
    /// bright areas stay exactly as they were.
    #[test]
    fn only_bright_areas_glow() {
        let (w, h) = (200, 120);
        let mut img: Vec<f32> = (0..w * h).flat_map(|i| {
            let (x, y) = (i % w, i / w);
            let lamp = (x as isize - 60).pow(2) + (y as isize - 60).pow(2) < 36;
            if lamp { [1.0, 0.95, 0.8] } else { [0.25, 0.25, 0.25] }
        }).collect();
        let flat = img.clone();
        let geo = Geo::full(w, h);
        apply_encoded(&mut img, w, h, &settings(1.0), &geo);
        let at = |v: &[f32], x: usize, y: usize| v[(y * w + x) * 3 + 1];
        // next to the lamp: clearly brighter
        assert!(at(&img, 70, 60) > at(&flat, 70, 60) + 0.01, "{} vs {}", at(&img, 70, 60), at(&flat, 70, 60));
        // far away: unchanged
        assert_eq!(at(&img, 190, 10), at(&flat, 190, 10));
        // the lamp itself stays bright
        assert!(at(&img, 60, 60) > 0.85);
        // no bright area: nothing changes at all
        let mut dark = vec![0.4f32; w * h * 3];
        apply_encoded(&mut dark, w, h, &settings(1.0), &geo);
        assert!(dark.iter().all(|&v| v == 0.4));
    }

    /// With ⌥ held on "Schwelle": the bright lamp white, the dark wall black; on "Größe": the spread light, brightest
    /// at the lamp and fading with distance. Only grey values.
    #[test]
    fn previews_show_threshold_and_reach_in_grey() {
        let (w, h) = (200, 120);
        let scene: Vec<f32> = (0..w * h).flat_map(|i| {
            let (x, y) = (i % w, i / w);
            if (x as isize - 60).pow(2) + (y as isize - 60).pow(2) < 36 { [1.0, 0.95, 0.8] } else { [0.25, 0.25, 0.25] }
        }).collect();
        let geo = Geo::full(w, h);
        let at = |v: &[f32], x: usize, y: usize| v[(y * w + x) * 3];
        let mut t = scene.clone();
        let mut s = settings(0.5);
        s.glow_preview = Preview::Threshold;
        assert!(previewing(&s));
        apply_encoded(&mut t, w, h, &s, &geo);
        assert_eq!((at(&t, 60, 60), at(&t, 150, 60)), (1.0, 0.0));
        let mut z = scene.clone();
        s.glow_preview = Preview::Size;
        s.glow.size = 1.0;
        apply_encoded(&mut z, w, h, &s, &geo);
        assert!(at(&z, 60, 60) > 0.9 && at(&z, 68, 60) > at(&z, 76, 60) && at(&z, 76, 60) > 0.0 && at(&z, 190, 110) < 0.01);
        assert!(z.chunks(3).all(|c| c[0] == c[1] && c[1] == c[2]));
        // a scene without bright areas: black
        let mut dark = vec![0.3f32; w * h * 3];
        apply_encoded(&mut dark, w, h, &s, &geo);
        assert!(dark.iter().all(|&v| v == 0.0));
        s.glow_preview = Preview::Off;
        assert!(!previewing(&s));
    }

    #[test]
    fn off_with_film_and_by_default() {
        assert!(!active(&crate::Settings::default()));
        let mut s = settings(0.5);
        assert!(active(&s));
        s.film.active = true;
        assert_eq!(active(&s), !s.film.is_active());
        assert_eq!(margin(&crate::Settings::default(), [6000, 4000]), 0);
    }

    /// Preview (reduced) and export (full) give the same glow at the same place.
    #[test]
    fn preview_matches_full() {
        let (w, h) = (400, 240);
        let full: Vec<f32> = (0..w * h).flat_map(|i| {
            let (x, y) = (i % w, i / w);
            if (x as isize - 200).pow(2) + (y as isize - 120).pow(2) < 100 { [1.0; 3] } else { [0.2; 3] }
        }).collect();
        let mut a = full.clone();
        apply_encoded(&mut a, w, h, &settings(1.0), &Geo::full(w, h));
        let (sw, sh) = (w / 2, h / 2);
        let mut b: Vec<f32> = (0..sw * sh).flat_map(|i| {
            let (x, y) = (i % sw * 2, i / sw * 2);
            let j = (y * w + x) * 3;
            [full[j], full[j + 1], full[j + 2]]
        }).collect();
        apply_encoded(&mut b, sw, sh, &settings(1.0), &Geo { scale: 2.0, ..Geo::full(w, h) });
        let pa = a[(120 * w + 230) * 3];
        let pb = b[(60 * sw + 115) * 3];
        assert!((pa - pb).abs() < 0.03, "{pa} vs {pb}");
    }
}
