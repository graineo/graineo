//! The picture of one watermark before it is placed: text rasterised with its outlines, or the image scaled; with the
//! soft shadow if wanted. Straight RGBA, 8 bit.

use ab_glyph::{Font, FontRef, PxScale, ScaleFont};

use crate::{Logo, Prepared};

pub(crate) struct Layer {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<[u8; 4]>,
}

impl Layer {
    /// Colour (straight, 0 … 255) and alpha (0 … 1) at layer position (`u`, `v`), bilinear; outside: transparent.
    pub fn sample(&self, u: f32, v: f32) -> ([f32; 3], f32) {
        let (x, y) = (u - 0.5, v - 0.5);
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let (mut c, mut a) = ([0.0f32; 3], 0.0f32);
        for (dx, dy, wgt) in [(0, 0, (1.0 - fx) * (1.0 - fy)), (1, 0, fx * (1.0 - fy)), (0, 1, (1.0 - fx) * fy), (1, 1, fx * fy)] {
            let (px, py) = (x0 + dx, y0 + dy);
            if wgt <= 0.0 || px < 0 || py < 0 || px >= self.w as i64 || py >= self.h as i64 {
                continue;
            }
            let p = self.rgba[py as usize * self.w + px as usize];
            let pa = p[3] as f32 / 255.0 * wgt;
            c[0] += p[0] as f32 * pa;
            c[1] += p[1] as f32 * pa;
            c[2] += p[2] as f32 * pa;
            a += pa;
        }
        if a > 0.0 {
            for k in &mut c {
                *k /= a;
            }
        }
        (c, a)
    }
}

/// Build the layer of `p` for an image whose short edge is `short` pixels; `scale` (≤ 1) shrinks it to fit.
pub(crate) fn build(p: &Prepared, short: f32, scale: f32) -> Option<Layer> {
    let s = &p.spec;
    match s.kind {
        crate::Kind::Text => {
            let font = FontRef::try_from_slice(&p.assets.font).ok()?;
            let px = (s.text_size / 100.0 * short * scale).max(4.0);
            text_layer(&font, &p.text, px, s.color.rgb(), s.shadow)
        }
        crate::Kind::Image => {
            let logo = p.assets.logo.as_deref()?;
            let long = (s.image_size / 100.0 * short * scale).max(4.0);
            image_layer(logo, long, s.shadow)
        }
    }
}

/// The size the layer of [`build`] would have, without rasterising anything (same arguments). The caller fits and
/// bounds the layer with it before any memory is taken.
pub(crate) fn size(p: &Prepared, short: f32, scale: f32) -> Option<(usize, usize)> {
    let s = &p.spec;
    match s.kind {
        crate::Kind::Text => {
            let font = FontRef::try_from_slice(&p.assets.font).ok()?;
            let px = (s.text_size / 100.0 * short * scale).max(4.0);
            let d = text_dims(&font, &p.text.replace(['\n', '\r'], " "), px, s.shadow);
            Some((d.w, d.h))
        }
        crate::Kind::Image => {
            let logo = p.assets.logo.as_deref()?;
            let long = (s.image_size / 100.0 * short * scale).max(4.0);
            let d = image_dims(logo, long, s.shadow);
            Some((d.w, d.h))
        }
    }
}

/// Size of a layer: the whole (`w` × `h`), its margin for the shadow, and the content inside.
struct Dims {
    w: usize,
    h: usize,
    pad: usize,
    blur: usize,
    offset: usize,
    inner: (usize, usize),
}

fn dims(inner: (usize, usize), size: f32, shadow: bool) -> Dims {
    let (blur, offset) = shadow_params(size, shadow);
    let pad = if shadow { blur * 2 + offset + 1 } else { 1 };
    Dims { w: inner.0.saturating_add(pad * 2), h: inner.1.saturating_add(pad * 2), pad, blur, offset, inner }
}

/// The layer of `text` (one line) at `px`: its width from the advance widths, its height from the font.
fn text_dims(font: &FontRef, text: &str, px: f32, shadow: bool) -> Dims {
    let scale = PxScale::from(px);
    let sf = font.as_scaled(scale);
    let width = advance_width(font, scale, text).ceil() as usize + 2;
    let height = (sf.ascent() - sf.descent()).ceil() as usize + 2;
    dims((width, height), px, shadow)
}

/// The layer of `logo` with its long side `long` pixels.
fn image_dims(logo: &Logo, long: f32, shadow: bool) -> Dims {
    let k = long / logo.width.max(logo.height).max(1) as f32;
    let (w, h) = (((logo.width as f32 * k).round() as usize).max(1), ((logo.height as f32 * k).round() as usize).max(1));
    dims((w, h), w.max(h) as f32, shadow)
}

fn advance_width(font: &FontRef, scale: PxScale, text: &str) -> f32 {
    let sf = font.as_scaled(scale);
    let mut x = 0.0;
    let mut prev = None;
    for c in text.chars() {
        let id = font.glyph_id(c);
        if let Some(p) = prev {
            x += sf.kern(p, id);
        }
        x += sf.h_advance(id);
        prev = Some(id);
    }
    x
}

/// Text as a layer of colour `rgb`, `px` pixels tall (the font size).
fn text_layer(font: &FontRef, text: &str, px: f32, rgb: [u8; 3], shadow: bool) -> Option<Layer> {
    let scale = PxScale::from(px);
    let sf = font.as_scaled(scale);
    let text = text.replace(['\n', '\r'], " ");
    let Dims { w, h, pad, blur, offset, .. } = text_dims(font, &text, px, shadow);
    let mut cov = vec![0u8; w * h];
    let mut x = (pad + 1) as f32;
    let mut prev = None;
    for c in text.chars() {
        let id = font.glyph_id(c);
        if let Some(p) = prev {
            x += sf.kern(p, id);
        }
        let g = id.with_scale_and_position(scale, ab_glyph::point(x, (pad + 1) as f32 + sf.ascent()));
        x += sf.h_advance(id);
        prev = Some(id);
        if let Some(o) = font.outline_glyph(g) {
            let b = o.px_bounds();
            o.draw(|gx, gy, v| {
                let (cx, cy) = (b.min.x as i64 + gx as i64, b.min.y as i64 + gy as i64);
                if cx >= 0 && cy >= 0 && (cx as usize) < w && (cy as usize) < h {
                    let i = cy as usize * w + cx as usize;
                    cov[i] = cov[i].max((v.clamp(0.0, 1.0) * 255.0).round() as u8);
                }
            });
        }
    }
    let mut rgba = vec![[rgb[0], rgb[1], rgb[2], 0u8]; w * h];
    for (p, c) in rgba.iter_mut().zip(&cov) {
        p[3] = *c;
    }
    let mut layer = Layer { w, h, rgba };
    if shadow {
        add_shadow(&mut layer, blur, offset);
    }
    Some(layer)
}

/// (blur radius, offset) of the shadow for content of `size` pixels.
fn shadow_params(size: f32, on: bool) -> (usize, usize) {
    if !on {
        return (0, 0);
    }
    (((size * 0.06).round() as usize).max(1), ((size * 0.05).round() as usize).max(1))
}

/// The image scaled so its long side is `long` pixels.
fn image_layer(logo: &Logo, long: f32, shadow: bool) -> Option<Layer> {
    let Dims { w: lw, h: lh, pad, blur, offset, inner: (w, h) } = image_dims(logo, long, shadow);
    // scaled with premultiplied colour (no dark fringes at transparent edges)
    let mut pre = image::ImageBuffer::<image::Rgba<u8>, Vec<u8>>::new(logo.width as u32, logo.height as u32);
    for (d, s) in pre.pixels_mut().zip(logo.rgba.chunks_exact(4)) {
        let a = s[3] as u32;
        *d = image::Rgba([((s[0] as u32 * a + 127) / 255) as u8, ((s[1] as u32 * a + 127) / 255) as u8, ((s[2] as u32 * a + 127) / 255) as u8, s[3]]);
    }
    let scaled = if (w, h) == (logo.width, logo.height) { pre } else { image::imageops::resize(&pre, w as u32, h as u32, image::imageops::FilterType::Lanczos3) };
    let mut rgba = vec![[0u8; 4]; lw * lh];
    for y in 0..h {
        for x in 0..w {
            let p = scaled.get_pixel(x as u32, y as u32).0;
            let a = p[3] as u32;
            let un = |c: u8| if a == 0 { 0 } else { ((c as u32 * 255 + a / 2) / a).min(255) as u8 };
            rgba[(y + pad) * lw + x + pad] = [un(p[0]), un(p[1]), un(p[2]), p[3]];
        }
    }
    let mut layer = Layer { w: lw, h: lh, rgba };
    if shadow {
        add_shadow(&mut layer, blur, offset);
    }
    Some(layer)
}

/// A soft black shadow (offset down and right) under the content of `layer`.
fn add_shadow(layer: &mut Layer, blur: usize, offset: usize) {
    let (w, h) = (layer.w, layer.h);
    let mut a: Vec<f32> = vec![0.0; w * h];
    for y in 0..h {
        for x in 0..w {
            if x >= offset && y >= offset {
                a[y * w + x] = layer.rgba[(y - offset) * w + (x - offset)][3] as f32 / 255.0;
            }
        }
    }
    for _ in 0..2 {
        box_blur(&mut a, w, h, blur);
    }
    for (p, s) in layer.rgba.iter_mut().zip(a) {
        let ta = p[3] as f32 / 255.0;
        let sa = (s * 0.75).clamp(0.0, 1.0) * (1.0 - ta);
        let out = ta + sa;
        if out <= 0.0 {
            continue;
        }
        for k in 0..3 {
            p[k] = ((p[k] as f32 * ta) / out).round() as u8;
        }
        p[3] = (out * 255.0).round() as u8;
    }
}

/// One box blur pass (radius `r`) in both directions.
fn box_blur(a: &mut [f32], w: usize, h: usize, r: usize) {
    let n = (2 * r + 1) as f32;
    let mut tmp = vec![0.0f32; a.len()];
    for y in 0..h {
        let row = &a[y * w..(y + 1) * w];
        let mut sum: f32 = (0..=r.min(w - 1)).map(|i| row[i]).sum();
        for x in 0..w {
            tmp[y * w + x] = sum / n;
            if x + r + 1 < w {
                sum += row[x + r + 1];
            }
            if x >= r {
                sum -= row[x - r];
            }
        }
    }
    for x in 0..w {
        let mut sum: f32 = (0..=r.min(h - 1)).map(|i| tmp[i * w + x]).sum();
        for y in 0..h {
            a[y * w + x] = sum / n;
            if y + r + 1 < h {
                sum += tmp[(y + r + 1) * w + x];
            }
            if y >= r {
                sum -= tmp[(y - r) * w + x];
            }
        }
    }
}
