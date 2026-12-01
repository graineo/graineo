//! Clarity and texture of process 2: a multi-scale, edge-aware decomposition of the log luminance (a pyramid of
//! guided-filter surface blurs), whose detail bands are amplified or damped. No halos at hard edges, independent of
//! the exposure (log space), and a noise bias that spares the deep shadows.
//!
//! Origin: "contrast & texture" of **darktable** (`src/iop/contrastntexture.c`: `compute_luminance`, `extract_details`,
//! `band_weight`, `max_pyramid_level_for`, the pyramid loop of `process`, `commit_params`; and
//! `src/common/fast_gaussian_guided_filter.h`), master, commit 974510a7 (2026-11-29), license **GPL-3.0-or-later**,
//! Copyright (C) darktable developers (module by Jandren, after WileCoyote and Christian Bouhon).
//! Changes: Rust; the base layer is never remapped (the module's shadows/highlights on the low pass are left out, tone
//! is handled by the tone sliders and the tone equalizer); the Gaussian of the guided filter is a three-pass box blur
//! computed on a grid coarser by up to σ/3 and interpolated back; clarity drives the coarse and medium bands, texture
//! the fine band; the two band sums are cached per image so a slider change is one multiplication per pixel; works on
//! display-referred linear sRGB in graineo's look stage.

use rayon::prelude::*;

const MIDDLE_GREY: f32 = 0.1845;
const SIZE_TO_SIGMA: f32 = 0.375;
const MINIMUM_SIZE: f32 = 2.0;
/// Base detail level: the coarsest band has a size of 1/32 of the long image edge (less context than darktable's
/// default 1/32 … 1/16 keeps a 100 % crop close to the whole image).
const BASE_LEVEL: f32 = 5.0;
const NOISE_BIAS: f32 = 0.001;
/// darktable default feathering (halo control 0).
const FEATHERING: f32 = 0.2;
/// Clarity ±1 → gain of the coarse and medium bands; texture ±1 → gain of the fine band (fitted against the legacy
/// sliders, see the CHANGELOG of 1.7.0 and `graineo-dev look-kernels`).
const CLARITY_GAIN: f32 = 0.8;
const TEXTURE_GAIN: f32 = 2.0;

/// Squared cosine/sine crossfade of the three bands (0 coarse, 1 medium, 2 fine) over the pyramid levels.
fn band_weight(band: usize, level: f32, max_level: f32) -> f32 {
    let t = if max_level > 0.0 { (level / max_level - 0.5).clamp(-0.5, 0.5) } else { 0.5 };
    let pi = std::f32::consts::PI;
    let w = match band {
        0 if t < 0.0 => (pi * t).sin(),
        1 => (pi * t).cos(),
        2 if t >= 0.0 => (pi * t).sin(),
        _ => 0.0,
    };
    w * w
}

/// Rows per parallel task of the vertical passes (each task restarts its running sums).
const ROWS_PER_TASK: usize = 64;

/// Box blur of radius `r` (horizontal then vertical), edges clamped, from `src` into `dst` (`src` is used as the
/// horizontal pass's output). Both passes are running sums; the vertical one runs over whole rows (vectorised over x)
/// in bands of [`ROWS_PER_TASK`] rows.
fn box_blur(src: &mut [f32], dst: &mut [f32], w: usize, h: usize, r: usize) {
    let n = (2 * r + 1) as f32;
    src.par_chunks_mut(w).for_each_init(
        || vec![0f32; w],
        |row, line| {
            row.copy_from_slice(line);
            let get = |x: isize| row[x.clamp(0, w as isize - 1) as usize];
            let mut acc: f32 = (-(r as isize)..=r as isize).map(get).sum();
            for x in 0..w {
                line[x] = acc / n;
                acc += get(x as isize + r as isize + 1) - get(x as isize - r as isize);
            }
        },
    );
    let src = &*src;
    let row = |y: isize| &src[y.clamp(0, h as isize - 1) as usize * w..][..w];
    dst.par_chunks_mut(w * ROWS_PER_TASK).enumerate().for_each(|(t, band)| {
        let y0 = (t * ROWS_PER_TASK) as isize;
        let mut acc = vec![0f32; w];
        for dy in -(r as isize)..=r as isize {
            for (a, v) in acc.iter_mut().zip(row(y0 + dy)) {
                *a += v;
            }
        }
        for (i, out) in band.chunks_exact_mut(w).enumerate() {
            let y = y0 + i as isize;
            let (add, sub) = (row(y + r as isize + 1), row(y - r as isize));
            let (out, acc) = (&mut out[..w], &mut acc[..w]);
            for x in 0..w {
                out[x] = acc[x] / n;
                acc[x] += add[x] - sub[x];
            }
        }
    });
}

/// Exact separable Gaussian (truncated at 3σ, edges clamped), for small `sigma` where boxes are too coarse.
fn gauss_small(buf: &mut [f32], w: usize, h: usize, sigma: f32) {
    let k = small_kernel(sigma);
    let r = k.len() / 2;
    // horizontal: padded row, then whole-row multiply-adds per tap
    buf.par_chunks_mut(w).for_each_init(
        || vec![0f32; w + 2 * r],
        |row, line| {
            for (x, v) in row.iter_mut().enumerate() {
                *v = line[x.saturating_sub(r).min(w - 1)];
            }
            line.fill(0.0);
            for (j, kv) in k.iter().enumerate() {
                for (o, s) in line.iter_mut().zip(&row[j..j + w]) {
                    *o += kv * s;
                }
            }
        },
    );
    let src = buf.to_vec();
    buf.par_chunks_mut(w).enumerate().for_each(|(y, line)| {
        line.fill(0.0);
        for (j, kv) in k.iter().enumerate() {
            let sy = (y + j).saturating_sub(r).min(h - 1);
            for (o, s) in line.iter_mut().zip(&src[sy * w..(sy + 1) * w]) {
                *o += kv * s;
            }
        }
    });
}

/// Normalised taps (2r+1, r = ⌈3σ⌉) of the exact Gaussian of [`gauss_small`].
pub(crate) fn small_kernel(sigma: f32) -> Vec<f32> {
    let r = (3.0 * sigma).ceil().max(1.0) as usize;
    let k: Vec<f32> = (0..=2 * r).map(|i| (-((i as f32 - r as f32).powi(2)) / (2.0 * sigma * sigma)).exp()).collect();
    let sum: f32 = k.iter().sum();
    k.iter().map(|v| v / sum).collect()
}

/// Radius of the three box blurs of [`gauss3`] for `sigma` ≥ 2 (0: nothing to blur).
pub(crate) fn box_radius(sigma: f32) -> usize {
    // three boxes of radius r have the variance 3·((2r+1)²−1)/12 = r(r+1)
    ((0.25 + sigma * sigma).sqrt() - 0.5).round().max(0.0) as usize
}

/// Gaussian of standard deviation `sigma` (pixels): exact below 2 px, otherwise three box blurs.
fn gauss3(buf: &mut [f32], w: usize, h: usize, sigma: f32) {
    if sigma < 2.0 {
        gauss_small(buf, w, h, sigma);
        return;
    }
    let r = box_radius(sigma);
    if r == 0 {
        return;
    }
    // ping-pong between the buffer and one scratch copy (no copy of the image per pass)
    let mut tmp = vec![0f32; buf.len()];
    box_blur(buf, &mut tmp, w, h, r);
    box_blur(&mut tmp, buf, w, h, r);
    box_blur(buf, &mut tmp, w, h, r);
    buf.copy_from_slice(&tmp);
}

/// What one pyramid level adds to the band sums (see [`decompose`]).
pub(crate) struct Level {
    /// weights of the detail in the coarse (clarity) and fine (texture) sums
    pub wc: f32,
    pub wf: f32,
    pub noise: f32,
    /// noise bias step to the next level; `None` at the last level (no next low pass needed)
    pub diff: Option<f32>,
    /// standard deviation of the level's surface blur (pixels)
    pub sigma: f32,
}

/// Block size of the moment grid of a level (moments on a grid `d` times coarser, interpolated back).
pub(crate) fn moment_step(sigma: f32) -> usize {
    ((sigma / 3.0).floor() as usize).clamp(1, 32)
}

/// The pyramid of [`decompose`]: the centre of the moments, the noise bias added to the luminance before the log, and
/// the levels from the finest to the coarsest one computed; `complete` = all levels (see `fine_only`).
pub(crate) struct Plan {
    pub center: f32,
    pub first_bias: f32,
    pub levels: Vec<Level>,
    pub complete: bool,
}

pub(crate) fn plan(full_max: f32, scale: f32, fine_only: bool) -> Plan {
    let roi = (1.0 / scale.max(1e-3)).min(1.0);
    let max_level = full_max.log2() - MINIMUM_SIZE.log2() - BASE_LEVEL;
    let base = full_max * roi;
    let size = |l: usize| base * (-BASE_LEVEL - l as f32).exp2();
    let mut max_used = 0;
    for l in 1..20 {
        if size(l) < 1.0 {
            break;
        }
        max_used = l;
    }
    let bias = |l: usize| NOISE_BIAS * (l as f32 - max_level).min(0.0).exp2();
    let center = (bias(0) + MIDDLE_GREY).log2();
    let mut levels = Vec::new();
    let mut complete = true;
    for l in (0..=max_used).rev() {
        if fine_only && (0..=l).all(|k| band_weight(2, k as f32, max_level) == 0.0) {
            complete = false;
            break;
        }
        levels.push(Level {
            wc: band_weight(0, l as f32, max_level) + band_weight(1, l as f32, max_level),
            wf: band_weight(2, l as f32, max_level),
            noise: bias(l) * bias(l),
            diff: (l > 0).then(|| bias(l) - bias(l - 1)),
            sigma: SIZE_TO_SIGMA * size(l),
        });
    }
    Plan { center, first_bias: bias(max_used), levels, complete }
}

/// Clarity ±1 → gain of the coarse bands, texture ±1 → gain of the fine band.
pub(crate) fn gains(clarity: f32, texture: f32) -> (f32, f32) {
    (clarity.clamp(-1.0, 1.0) * CLARITY_GAIN, texture.clamp(-1.0, 1.0) * TEXTURE_GAIN)
}

/// Images from this many pixels on compute clarity and texture on the GPU when one is there (exports and large
/// crops; the preview stays on the processor with its cached band sums).
pub const GPU_MIN_PIXELS: usize = 4_000_000;

/// One pyramid level: edge-aware surface blur of the log luminance `src` (local mean and variance at `sigma`, then
/// `a·x + (1−a)·mean` with `a = var / (var + feathering)`; moments on a grid `d` times coarser, interpolated back),
/// the detail `src − blur` added to the band sums and the next level's input written to `dst`, in one pass.
fn level(src: &[f32], dst: &mut [f32], coarse: &mut [f32], fine: &mut [f32], w: usize, h: usize, sigma: f32, center: f32, lv: &Level) {
    let d = moment_step(sigma);
    let (sw, sh) = (w.div_ceil(d), h.div_ceil(d));
    let mut m1 = vec![0f32; sw * sh];
    let mut m2 = vec![0f32; sw * sh];
    if d == 1 {
        m1.par_chunks_mut(w).zip(m2.par_chunks_mut(w)).zip(src.par_chunks(w)).for_each(|((a, b), v)| {
            let (a, b) = (&mut a[..v.len()], &mut b[..v.len()]);
            for x in 0..v.len() {
                let c = v[x] - center;
                a[x] = c;
                b[x] = c * c;
            }
        });
    } else {
        m1.par_chunks_mut(sw).zip(m2.par_chunks_mut(sw)).enumerate().for_each(|(sy, (a, b))| {
            let rows = sy * d..((sy + 1) * d).min(h);
            let nrows = rows.len();
            for y in rows {
                for (sx, chunk) in src[y * w..(y + 1) * w].chunks(d).enumerate() {
                    let (mut s1, mut s2) = (0f32, 0f32);
                    for &v in chunk {
                        let v = v - center;
                        s1 += v;
                        s2 += v * v;
                    }
                    a[sx] += s1;
                    b[sx] += s2;
                }
            }
            for (sx, (a, b)) in a.iter_mut().zip(b.iter_mut()).enumerate() {
                let n = (nrows * ((sx + 1) * d).min(w).saturating_sub(sx * d)) as f32;
                *a /= n;
                *b /= n;
            }
        });
    }
    let s = sigma / d as f32;
    gauss3(&mut m1, sw, sh, s);
    gauss3(&mut m2, sw, sh, s);
    let post = |hi: f32, mean: f32, sq: f32, lo: &mut f32, c: &mut f32, f: &mut f32| {
        let var = (sq - mean * mean).max(0.0);
        let a = var / (var + FEATHERING);
        let blur = a * hi + (1.0 - a) * (mean + center);
        let smooth = crate::ucs::fexp2(blur);
        let p = smooth * smooth;
        let wiener = (p - lv.noise).max(0.0) / p.max(1e-12);
        let dd = wiener * (hi - blur).clamp(-5.0, 5.0);
        *c += lv.wc * dd;
        *f += lv.wf * dd;
        *lo = match lv.diff {
            Some(diff) => crate::ucs::flog2((smooth - diff).max(1e-9)),
            None => blur,
        };
    };
    let rows = dst.par_chunks_mut(w).zip(coarse.par_chunks_mut(w).zip(fine.par_chunks_mut(w))).enumerate();
    if d == 1 {
        // moments at full resolution: no interpolation
        rows.for_each(|(y, (lo, (c, f)))| {
            let (hi, a, b) = (&src[y * w..(y + 1) * w], &m1[y * w..(y + 1) * w], &m2[y * w..(y + 1) * w]);
            let (lo, c, f) = (&mut lo[..w], &mut c[..w], &mut f[..w]);
            for x in 0..w {
                post(hi[x], a[x], b[x], &mut lo[x], &mut c[x], &mut f[x]);
            }
        });
        return;
    }
    // horizontal interpolation positions, the same for every row
    let xs: Vec<(usize, usize, f32)> = (0..w)
        .map(|x| {
            let fx = ((x as f32 + 0.5) / d as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = fx as usize;
            (x0, (x0 + 1).min(sw - 1), fx - x0 as f32)
        })
        .collect();
    rows.for_each_init(
        || (vec![0f32; sw], vec![0f32; sw]),
        |(r1, r2), (y, (lo, (c, f)))| {
            let hi = &src[y * w..(y + 1) * w];
            let fy = ((y as f32 + 0.5) / d as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
            let y0 = fy as usize;
            let y1 = (y0 + 1).min(sh - 1);
            let ty = fy - y0 as f32;
            // vertical interpolation of the two moment rows first, then horizontal per pixel
            for (r, m) in [(&mut *r1, &m1), (&mut *r2, &m2)] {
                let (a, b) = (&m[y0 * sw..(y0 + 1) * sw], &m[y1 * sw..(y1 + 1) * sw]);
                for i in 0..sw {
                    r[i] = a[i] + ty * (b[i] - a[i]);
                }
            }
            let (lo, c, f) = (&mut lo[..w], &mut c[..w], &mut f[..w]);
            for x in 0..w {
                let (x0, x1, tx) = xs[x];
                let mean = r1[x0] + tx * (r1[x1] - r1[x0]);
                let sq = r2[x0] + tx * (r2[x1] - r2[x0]);
                post(hi[x], mean, sq, &mut lo[x], &mut c[x], &mut f[x]);
            }
        },
    );
}

/// The two band sums of an image: `coarse` = coarse + medium bands (clarity), `fine` = fine band (texture), in EV.
pub struct Bands {
    key: (usize, usize, u32, u32),
    coarse: Vec<f32>,
    fine: Vec<f32>,
    /// all levels computed (`false`: only the fine levels texture needs, `coarse` is incomplete)
    complete: bool,
}

/// Decomposes the linear luminance norm `lin` (w × h) of an image whose long full-resolution edge is `full_max` and
/// that is shown at `scale` full pixels per output pixel.
/// With `fine_only` the pyramid stops after the last level that feeds the fine band (texture without clarity): the
/// fine band is the same, the coarse one is left incomplete.
fn decompose(lin: &[f32], w: usize, h: usize, full_max: f32, scale: f32, key: (usize, usize, u32, u32), fine_only: bool) -> Bands {
    let p = plan(full_max, scale, fine_only);
    let mut low: Vec<f32> = lin.par_iter().map(|&v| crate::ucs::flog2((v + p.first_bias).max(1e-9))).collect();
    let mut next = vec![0f32; w * h];
    let mut coarse = vec![0f32; w * h];
    let mut fine = vec![0f32; w * h];
    for lv in &p.levels {
        level(&low, &mut next, &mut coarse, &mut fine, w, h, lv.sigma, p.center, lv);
        std::mem::swap(&mut low, &mut next);
    }
    Bands { key, coarse, fine, complete: p.complete }
}

static CACHE: std::sync::Mutex<Option<std::sync::Arc<Bands>>> = std::sync::Mutex::new(None);

/// Is clarity or texture set (process 2)?
pub fn active(clarity: f32, texture: f32) -> bool {
    clarity != 0.0 || texture != 0.0
}

/// Applies clarity and texture to encoded sRGB pixels (`data`, 3 per pixel, w × h) of an image whose full resolution has
/// the long edge `full_max`, shown at `scale`. The band sums of the last image are kept (a slider change only rescales).
pub fn apply(data: &mut [f32], w: usize, h: usize, clarity: f32, texture: f32, full_max: f32, scale: f32) {
    if !active(clarity, texture) || w < 4 || h < 4 {
        return;
    }
    let key = key_of(bytemuck::cast_slice(data), w, h, full_max, scale);
    if gpu_first(crate::look_gpu::Pixels::F32(data), key, w, h, clarity, texture, full_max, scale) {
        return;
    }
    let bands = bands_for(key, w, h, clarity, full_max, scale, || {
        data.par_chunks(3)
            .map(|p| {
                let c = [p[0], p[1], p[2]].map(|v| crate::ucs::decode(v).max(0.0));
                ((c[0] * c[0] + c[1] * c[1] + c[2] * c[2]) / 3.0).sqrt()
            })
            .collect()
    });
    let (gc, gf) = gains(clarity, texture);
    data.par_chunks_mut(3).enumerate().for_each(|(i, p)| {
        let ev = gc * bands.coarse[i] + gf * bands.fine[i];
        if ev == 0.0 {
            return;
        }
        let m = crate::ucs::fexp2(ev);
        for v in p.iter_mut() {
            *v = crate::ucs::encode(crate::ucs::decode(*v).max(0.0) * m);
        }
    });
}

/// [`apply`] on 16-bit encoded pixels, without converting the image to floats and back (the preview path).
pub fn apply_u16(data: &mut [u16], w: usize, h: usize, clarity: f32, texture: f32, full_max: f32, scale: f32) {
    if !active(clarity, texture) || w < 4 || h < 4 {
        return;
    }
    // the cache key comes from the 16-bit pixels; the luminance is only needed when the image is new
    let key = key_of(bytemuck::cast_slice(data), w, h, full_max, scale);
    if gpu_first(crate::look_gpu::Pixels::U16(data), key, w, h, clarity, texture, full_max, scale) {
        return;
    }
    let dec = decode16();
    let bands = bands_for(key, w, h, clarity, full_max, scale, || {
        data.par_chunks(3)
            .map(|p| {
                let c = [dec[p[0] as usize], dec[p[1] as usize], dec[p[2] as usize]];
                ((c[0] * c[0] + c[1] * c[1] + c[2] * c[2]) / 3.0).sqrt()
            })
            .collect()
    });
    let (gc, gf) = gains(clarity, texture);
    // `ucs::encode` written out with its table (values at or above 1 end as 65535 after clamping)
    let enc = crate::ucs::encode_table();
    data.par_chunks_mut(w * 3).enumerate().for_each(|(y, row)| {
        let (co, fi) = (&bands.coarse[y * w..(y + 1) * w], &bands.fine[y * w..(y + 1) * w]);
        for (x, p) in row.chunks_exact_mut(3).enumerate() {
            let ev = gc * co[x] + gf * fi[x];
            if ev == 0.0 {
                continue;
            }
            let m = crate::ucs::fexp2(ev);
            for v in p.iter_mut() {
                let lin = dec[*v as usize] * m;
                *v = if lin >= 1.0 {
                    65535
                } else {
                    let t = lin.max(0.0) * 65536.0;
                    let i = (t as usize).min(65535);
                    let e = enc[i] + (t - i as f32) * (enc[i + 1] - enc[i]);
                    (e.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16
                };
            }
        }
    });
}

/// sRGB decoding of every 16-bit value.
pub(crate) fn decode16() -> &'static [f32] {
    static T: std::sync::OnceLock<Vec<f32>> = std::sync::OnceLock::new();
    T.get_or_init(|| (0..=65535u32).map(|i| crate::ucs::decode(i as f32 / 65535.0).max(0.0)).collect())
}

/// Cache key of an image identified by its pixel bytes (CRC-32 of 256-KB blocks in parallel, combined).
type Key = (usize, usize, u32, u32);

fn key_of(bytes: &[u8], w: usize, h: usize, full_max: f32, scale: f32) -> Key {
    let parts: Vec<u32> = bytes.par_chunks(1 << 18).map(crc32fast::hash).collect();
    (w, h, scale.to_bits() ^ full_max.to_bits(), crc32fast::hash(bytemuck::cast_slice(&parts)))
}

/// The cached band sums of the image `key`, when they hold what `clarity` needs.
fn cached(key: Key, clarity: f32) -> Option<std::sync::Arc<Bands>> {
    let fine_only = clarity == 0.0;
    CACHE.lock().ok().and_then(|c| c.as_ref().filter(|b| b.key == key && (b.complete || fine_only)).cloned())
}

/// Largest image whose band sums are kept (two f32 planes, 32 MB at this size): larger ones (export, large crops)
/// are computed once and not kept, so a full-resolution image never holds hundreds of megabytes in the cache.
const CACHE_MAX_PIXELS: usize = 2048 * 2048;

fn store(b: std::sync::Arc<Bands>) {
    if b.coarse.len() > CACHE_MAX_PIXELS {
        return;
    }
    if let Ok(mut c) = CACHE.lock() {
        *c = Some(b);
    }
}

/// The image of the last GPU job (see [`gpu_first`]).
static LAST_GPU: std::sync::Mutex<Option<Key>> = std::sync::Mutex::new(None);

/// Large images (export, large crops) on the GPU when the band sums are not cached: `true` = done (the pixels are
/// changed). The GPU applies the sums itself and keeps nothing, which is fastest for an image computed once (export).
/// When the same image comes again (a slider is dragged on a large view), the GPU computes the two band sums into the
/// cache instead and the processor applies them, so every further slider step only rescales, as on the processor path.
#[allow(clippy::too_many_arguments)]
fn gpu_first(px: crate::look_gpu::Pixels, key: Key, w: usize, h: usize, clarity: f32, texture: f32, full_max: f32, scale: f32) -> bool {
    if w * h < GPU_MIN_PIXELS || cached(key, clarity).is_some() {
        return false;
    }
    // too large for the cache: the GPU computes the image once, a repeated image is not turned into cached sums
    if w * h > CACHE_MAX_PIXELS {
        return crate::look_gpu::local_contrast(px, w, h, clarity, texture, full_max, scale);
    }
    let again = {
        let mut last = LAST_GPU.lock().unwrap_or_else(|e| e.into_inner());
        last.replace(key) == Some(key)
    };
    if !again {
        return crate::look_gpu::local_contrast(px, w, h, clarity, texture, full_max, scale);
    }
    let (mut coarse, mut fine) = (vec![0f32; w * h], vec![0f32; w * h]);
    if crate::look_gpu::local_contrast_bands(px, w, h, clarity, full_max, scale, &mut coarse, &mut fine) {
        let complete = plan(full_max, scale, clarity == 0.0).complete;
        store(std::sync::Arc::new(Bands { key, coarse, fine, complete }));
    }
    false
}

/// The band sums of the image `key`, from the cache or decomposed from the luminance `lin()`.
fn bands_for(key: Key, w: usize, h: usize, clarity: f32, full_max: f32, scale: f32, lin: impl FnOnce() -> Vec<f32>) -> std::sync::Arc<Bands> {
    cached(key, clarity).unwrap_or_else(|| {
        let b = std::sync::Arc::new(decompose(&lin(), w, h, full_max, scale, key, clarity == 0.0));
        store(b.clone());
        b
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_image_stays_flat_and_edges_get_no_halo() {
        let (w, h) = (64, 48);
        let mut d = vec![0.5f32; w * h * 3];
        apply(&mut d, w, h, 1.0, 1.0, 64.0, 1.0);
        assert!(d.iter().all(|v| (v - 0.5).abs() < 1e-4));
        // hard step: dark | bright
        let mut d: Vec<f32> = (0..w * h).flat_map(|i| if i % w < w / 2 { [0.2f32; 3] } else { [0.8; 3] }).collect();
        apply(&mut d, w, h, 1.0, 0.0, 64.0, 1.0);
        // far from the edge nothing changes much, and no overshoot beyond 10 % of the step next to it
        let row = |x: usize| d[(h / 2 * w + x) * 3];
        assert!((row(2) - 0.2).abs() < 0.02 && (row(w - 3) - 0.8).abs() < 0.02, "{} {}", row(2), row(w - 3));
        let (lo, hi) = ((0..w).map(row).fold(1.0f32, f32::min), (0..w).map(row).fold(0.0f32, f32::max));
        assert!(lo > 0.2 - 0.06 && hi < 0.8 + 0.06, "overshoot {lo} {hi}");
    }

    #[test]
    fn texture_raises_fine_detail() {
        let (w, h) = (128, 128);
        let tex = |x: usize, y: usize| 0.4 + 0.05 * (((x / 2 + y / 2) % 2) as f32 - 0.5);
        let src: Vec<f32> = (0..w * h).flat_map(|i| [tex(i % w, i / w); 3]).collect();
        let mut d = src.clone();
        apply(&mut d, w, h, 0.0, 1.0, 128.0, 1.0);
        let amp = |v: &[f32]| (0..w * h).map(|i| (v[i * 3] - 0.4).abs()).sum::<f32>() / (w * h) as f32;
        assert!(amp(&d) > amp(&src) * 1.2, "{} {}", amp(&d), amp(&src));
    }
}
