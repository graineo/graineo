//! Placing the layer: one of nine anchors with the distance to the edge, or tiled over the whole image; rotated by
//! inverse mapping with bilinear sampling, blended into the pixels.

use rayon::prelude::*;

use crate::layer::{build, size, Layer};
use crate::{Channel, Prepared};

/// Size of the rotated layer's bounding box.
pub(crate) fn rotated_size(w: f32, h: f32, deg: f32) -> (f32, f32) {
    let (s, c) = deg.to_radians().sin_cos();
    (w * c.abs() + h * s.abs(), w * s.abs() + h * c.abs())
}

/// Left/top of a box of `size` in `total` for anchor column/row `k` (0 start, 1 middle, 2 end) with `inset` to the edge.
pub(crate) fn anchor_pos(k: u8, total: f32, size: f32, inset: f32) -> f32 {
    let v = match k {
        0 => inset,
        1 => (total - size) / 2.0,
        _ => total - inset - size,
    };
    // a box wider than the space sits at the start, never outside to the left
    v.max(0.0).min((total - size).max(0.0))
}

fn blend<T: Channel>(px: &mut [T], color: [f32; 3], alpha: f32) {
    for k in 0..3 {
        let d = px[k].get();
        px[k] = T::put(d + (color[k] / 255.0 * T::MAX - d) * alpha);
    }
}

/// Most pixels a rasterised layer may have (24 MP ≈ 96 MB, with the shadow's working copies about three times that).
/// A layer that would be bigger is rasterised coarser and sampled enlarged: same place and size in the photo, softer.
/// Only reached by tiles of a very long text or a watermark image filling a photo of more than 24 MP.
pub(crate) const MAX_LAYER_PIXELS: usize = 24_000_000;

/// How a layer is rasterised for a photo: `scale` shrinks the watermark to fit the photo, `res` (≤ 1) is the
/// resolution of the raster relative to the photo's pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Plan {
    pub scale: f32,
    pub res: f32,
}

/// Decide [`Plan`] from the layer's size alone, before anything is rasterised. `None`: nothing can be drawn.
pub(crate) fn plan(p: &Prepared, width: usize, height: usize) -> Option<Plan> {
    let s = &*p.spec;
    let short = width.min(height) as f32;
    let (mut w, mut h) = size(p, short, 1.0)?;
    let mut scale = 1.0;
    if !s.tiled {
        // too big for the image (long text, large image): shrunk to fit once
        let (bw, bh) = rotated_size(w as f32, h as f32, s.rotation);
        let fit = (width as f32 / bw).min(height as f32 / bh);
        if fit < 1.0 {
            scale = fit * 0.98;
            (w, h) = size(p, short, scale)?;
        }
    }
    let pixels = w.saturating_mul(h);
    let res = if pixels > MAX_LAYER_PIXELS { (MAX_LAYER_PIXELS as f32 / pixels as f32).sqrt() } else { 1.0 };
    if res < 1.0 {
        // the smallest size of a layer is fixed: a text that is still too big at it is not drawn at all
        let (w, h) = size(p, short, scale * res)?;
        if w.saturating_mul(h) > MAX_LAYER_PIXELS * 2 {
            return None;
        }
    }
    Some(Plan { scale, res })
}

pub(crate) fn apply<T: Channel>(pixels: &mut [T], width: usize, height: usize, channels: usize, p: &Prepared) {
    let s = &*p.spec;
    let short = width.min(height) as f32;
    let opacity = (s.opacity / 100.0).clamp(0.0, 1.0);
    let angle = s.rotation.to_radians();
    let (sin, cos) = angle.sin_cos();
    let Some(Plan { scale, res }) = plan(p, width, height) else { return };
    let Some(layer) = build(p, short, scale * res) else { return };
    // the layer's size in the photo's pixels
    let (lw, lh) = if res < 1.0 { (layer.w as f32 / res, layer.h as f32 / res) } else { (layer.w as f32, layer.h as f32) };
    if s.tiled {
        tile(pixels, width, height, channels, &layer, (lw, lh, res), opacity, (sin, cos));
        return;
    }
    let (bw, bh) = rotated_size(lw, lh, s.rotation);
    let inset = s.inset / 100.0 * short;
    let (col, row) = (s.anchor.min(8) % 3, s.anchor.min(8) / 3);
    let x0 = anchor_pos(col, width as f32, bw, inset).round();
    let y0 = anchor_pos(row, height as f32, bh, inset).round();
    let (cx, cy) = (x0 + bw / 2.0, y0 + bh / 2.0);
    let (xa, xb) = (x0 as usize, ((x0 + bw).ceil() as usize).min(width));
    let (ya, yb) = (y0 as usize, ((y0 + bh).ceil() as usize).min(height));
    pixels[..width * height * channels].par_chunks_mut(width * channels).enumerate().for_each(|(y, row)| {
        if y < ya || y >= yb {
            return;
        }
        for x in xa..xb {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let (u, v) = (dx * cos + dy * sin + lw / 2.0, -dx * sin + dy * cos + lh / 2.0);
            let (c, a) = layer.sample(u * res, v * res);
            if a > 0.0 {
                blend(&mut row[x * channels..x * channels + 3], c, a * opacity);
            }
        }
    });
}

/// The layer repeated over the whole image, in rows that are shifted by half a cell, turned by the rotation. `lw` ×
/// `lh`: the layer's size in the photo's pixels, `res` its raster's resolution relative to them.
#[allow(clippy::too_many_arguments)]
fn tile<T: Channel>(pixels: &mut [T], width: usize, height: usize, channels: usize, layer: &Layer, (lw, lh, res): (f32, f32, f32), opacity: f32, (sin, cos): (f32, f32)) {
    let (gap_x, gap_y) = (lw * 0.9, lh * 1.2);
    let (cw, ch) = (lw + gap_x, lh + gap_y);
    let (cx, cy) = (width as f32 / 2.0, height as f32 / 2.0);
    pixels[..width * height * channels].par_chunks_mut(width * channels).enumerate().for_each(|(y, row)| {
        for x in 0..width {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let (pu, pv) = (dx * cos + dy * sin, -dx * sin + dy * cos);
            let r = (pv / ch).floor();
            let shifted = pu + if (r as i64).rem_euclid(2) == 1 { cw / 2.0 } else { 0.0 };
            let (lu, lv) = (shifted - (shifted / cw).floor() * cw, pv - r * ch);
            let (u, v) = (lu - gap_x / 2.0, lv - gap_y / 2.0);
            if u < -1.0 || v < -1.0 || u > lw + 1.0 || v > lh + 1.0 {
                continue;
            }
            let (c, a) = layer.sample(u * res, v * res);
            if a > 0.0 {
                blend(&mut row[x * channels..x * channels + 3], c, a * opacity);
            }
        }
    });
}
