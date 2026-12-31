//! From the normalised mosaic of a frame to white-balanced colour, and sampling it at a warped position.

use crate::frames::Frame;
use crate::img::Lanczos;
use crate::Error;
use raw::development::{demosaic_mosaic_while, Demosaic};
use raw::Sensor;
use rayon::prelude::*;

/// Demosaic of a scaled mosaic (values ≤ 1) elsewhere, e.g. on the GPU: `(mosaic, w, h, pattern, sensor)` → RGB, or
/// `None` to compute on the CPU.
pub type DemosaicHook = dyn Fn(&[f32], usize, usize, [[u8; 6]; 6], Sensor) -> Option<Vec<[f32; 3]>> + Sync;

/// Full-resolution RGB of a frame in the white balance `wb` (the reference's). The mosaic is demosaiced **scaled by
/// 1/max(WB)**, so the demosaic never clips the white-balanced values at 1.0 (cause of the green highlight cast of the
/// first prototype), and scaled back; Foveon layers are the colour already. `keep`: the frame keeps its pixels (they are
/// needed again), otherwise they are taken.
pub fn frame_rgb(f: &mut Frame, wb: [f32; 3], keep: bool, hook: Option<&DemosaicHook>, check: &(dyn Fn() -> Result<(), Error> + Sync)) -> Result<Vec<[f32; 3]>, Error> {
    let (w, h, sensor, pat) = (f.w, f.h, f.info.sensor, f.pattern);
    if let Some(pl) = f.planar.as_mut() {
        // Foveon: only the reference white balance is applied
        let planes = if keep { pl.clone() } else { std::mem::take(pl) };
        f.mosaic = Vec::new();
        if planes.is_empty() {
            return Err(Error::Internal("planes already consumed".into()));
        }
        return Ok(planes.into_par_iter().map(|p| [p[0] * wb[0], p[1] * wb[1], p[2] * wb[2]]).collect());
    }
    let smax = wb[0].max(wb[1]).max(wb[2]).max(1e-6);
    let mut m = if keep { f.mosaic.clone() } else { std::mem::take(&mut f.mosaic) };
    if m.is_empty() {
        return Err(Error::Internal("mosaic already consumed".into()));
    }
    m.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, v) in row.iter_mut().enumerate() {
            *v *= wb[pat[y % 6][x % 6] as usize] / smax;
        }
    });
    check()?;
    let dm = if sensor == Sensor::XTrans { Demosaic::Markesteijn3 } else { Demosaic::Rcd };
    let mut rgb = crate::profile("demosaic", || match hook.and_then(|hk| hk(&m, w, h, pat, sensor)) {
        Some(r) => r,
        None => demosaic_mosaic_while(&m, w, h, pat, dm, sensor, &|| check().is_ok()),
    });
    check()?;
    drop(m);
    rgb.par_iter_mut().for_each(|p| *p = p.map(|v| v * smax));
    Ok(rgb)
}

/// The colour at (xs, ys), which must lie inside the image (0 ≤ xs ≤ w − 1, 0 ≤ ys ≤ h − 1): Lanczos 3, de-ringed
/// (clamped to the range of the 4 nearest samples); bilinear where the kernel does not fit (edges); the sample itself
/// at a whole position.
#[inline]
pub fn sample_rgb(rgb: &[[f32; 3]], w: usize, h: usize, lz: &Lanczos, xs: f64, ys: f64) -> [f32; 3] {
    let (x0, y0) = (xs as usize, ys as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (xs - x0 as f64, ys - y0 as f64);
    let p00 = rgb[y0 * w + x0];
    let p10 = rgb[y0 * w + x1];
    let p01 = rgb[y1 * w + x0];
    let p11 = rgb[y1 * w + x1];
    let mut v = [0f32; 3];
    if fx < 1e-6 && fy < 1e-6 {
        v = p00;
    } else if x0 >= 2 && y0 >= 2 && x0 + 3 < w && y0 + 3 < h {
        let (wx, wy) = (lz.w(fx), lz.w(fy));
        for (jy, wyv) in wy.iter().enumerate() {
            let row = (y0 + jy - 2) * w;
            let mut s = [0f32; 3];
            for (jx, wxv) in wx.iter().enumerate() {
                let p = rgb[row + x0 + jx - 2];
                s[0] += wxv * p[0];
                s[1] += wxv * p[1];
                s[2] += wxv * p[2];
            }
            for c in 0..3 {
                v[c] += wyv * s[c];
            }
        }
        for c in 0..3 {
            let lo = p00[c].min(p10[c]).min(p01[c]).min(p11[c]);
            let hi = p00[c].max(p10[c]).max(p01[c]).max(p11[c]);
            v[c] = v[c].clamp(lo, hi);
        }
    } else {
        let (fx, fy) = (fx as f32, fy as f32);
        for c in 0..3 {
            v[c] = (p00[c] * (1.0 - fx) + p10[c] * fx) * (1.0 - fy) + (p01[c] * (1.0 - fx) + p11[c] * fx) * fy;
        }
    }
    v
}

/// Mean colour per proxy block (`f.pf` sensor pixels a side) in the white balance `wb`: the frame at proxy resolution
/// without a demosaic.
pub fn binned_rgb(f: &Frame, wb: [f32; 3]) -> Vec<[f32; 3]> {
    let (pf, pw, ph) = (f.pf, f.g.w, f.g.h);
    let mut rgb = vec![[0f32; 3]; pw * ph];
    rgb.par_chunks_mut(pw.max(1)).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            let mut s = [0f32; 3];
            let mut n = [0f32; 3];
            for dy in 0..pf {
                for dx in 0..pf {
                    let (xx, yy) = (pf * x + dx, pf * y + dy);
                    if let Some(pl) = &f.planar {
                        let p = pl[yy * f.w + xx];
                        for c in 0..3 {
                            s[c] += p[c];
                            n[c] += 1.0;
                        }
                    } else {
                        let c = f.color_at(xx, yy);
                        s[c] += f.mosaic[yy * f.w + xx];
                        n[c] += 1.0;
                    }
                }
            }
            *o = std::array::from_fn(|c| s[c] / n[c].max(1.0) * wb[c]);
        }
    });
    rgb
}

/// Noise model (a, b) of a frame in white-balanced green units, measured on its mosaic: physically one line for all
/// colours, a_g = wb_g · a, b_g = wb_g² · b.
pub fn frame_noise(f: &Frame, wb: [f32; 3]) -> (f32, f32) {
    let col = |x: usize, y: usize| f.color_at(x, y);
    let m = raw::noise::estimate(&f.mosaic, f.w, f.h, &col, [0.98; 3], [1.0; 3]);
    m.map(|m| (m.a[1] * wb[1], m.b[1] * wb[1] * wb[1])).unwrap_or((1e-4, 1e-7))
}

/// The highlight handling of a single RAW on the mosaic of `frame` (blown colours rebuilt from the others, fully
/// blown places neutral; `wb`: the white balance of the merge). Returns the number of pixels changed.
pub fn reconstruct_highlights(frame: &mut Frame, wb: [f32; 3]) -> usize {
    if std::env::var("GRAINEO_HDR_BLOWN_LEGACY").as_deref() == Ok("1") || frame.mosaic.is_empty() || frame.planar.is_some() {
        return 0;
    }
    let (pattern, clip, w, h) = (frame.pattern, frame.clip, frame.w, frame.h);
    let col = move |x: usize, y: usize| pattern[y % 6][x % 6] as usize;
    raw::highlights::reconstruct_mosaic(&mut frame.mosaic, w, h, wb, clip, &col)
}

/// The part of the sensor a merged photo shows, as the single-frame development crops it.
pub fn output_crop(info: &raw::Info, w: usize, h: usize) -> raw::Region {
    let c = info.crop.or(info.active).unwrap_or(raw::Region { x: 0, y: 0, w, h });
    raw::Region { x: c.x.min(w), y: c.y.min(h), w: c.w.min(w - c.x.min(w)), h: c.h.min(h - c.y.min(h)) }
}
