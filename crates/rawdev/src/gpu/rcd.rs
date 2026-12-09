//! RCD demosaicing (Bayer) on the GPU – the host code for `gpu_rcd.wgsl`. The CPU version (`raw::rcd`) remains the
//! reference and fallback; the result stays on the card for the detail and output stage ([`super::full_mosaic`]).

use super::*;

/// Rows per dispatch: every kernel runs strip by strip so a single dispatch stays short on slow cards (Windows
/// watchdog); [`Run`] submits between strips once enough work is queued.
const STRIP_PIXELS: usize = 4_000_000;

/// Queue the RCD kernels into job `l`. `mos` is the mosaic (w·h values on the GPU), `pat[y & 1][x & 1]` the colour
/// (0 R, 1 G, 2 B). Returns the RGB buffer (w·h·3, interleaved). `None`: image too small or too large.
pub(super) fn kernels(g: &Gpu, l: &mut Run, mos: &wgpu::Buffer, w: usize, h: usize, pat: [[u8; 2]; 2]) -> Option<wgpu::Buffer> {
    let n = w * h;
    if w < 64 || h < 64 || (n * 3 * 4) as u64 > g.max_buffer || !pools::gpu_fits_memory(n) {
        return None;
    }
    if pat.iter().flatten().any(|&c| c > 2) || pat.iter().flatten().filter(|&&c| c == 1).count() != 2 {
        return None;
    }
    let dirs = g.buffer(n);
    let work = g.buffer(n);
    let out = g.image_buffer(None, n * 3);
    let rows = (STRIP_PIXELS / w).clamp(16, h);
    let mut p = vec![0f32; 10];
    p[0] = w as f32;
    p[1] = h as f32;
    p[2] = pat[0][0] as f32;
    p[3] = pat[0][1] as f32;
    p[4] = pat[1][0] as f32;
    p[5] = pat[1][1] as f32;
    p[6] = raw::rcd::input_ceiling();
    p[8] = raw::rcd::RCD_BORDER as f32;
    for (name, bufs) in [
        ("rcd_vh", [mos, &dirs, &work, &out]),
        ("rcd_lpf", [mos, &dirs, &work, &out]),
        ("rcd_green", [mos, &dirs, &work, &out]),
        ("rcd_pq", [mos, &dirs, &work, &out]),
        ("rcd_rb_diag", [mos, &dirs, &work, &out]),
        ("rcd_rb_green", [mos, &dirs, &work, &out]),
        ("rcd_finish", [mos, &dirs, &work, &out]),
    ] {
        let mut y0 = 0;
        while y0 < h {
            let rh = rows.min(h - y0);
            p[7] = y0 as f32;
            p[9] = (y0 + rh) as f32;
            l.dispatch_p(name, &p, (w, rh, 1), &bufs);
            y0 += rh;
        }
    }
    Some(out)
}

/// Mosaic → RGB per pixel on the GPU and back (equivalence tests). `None`: no GPU or not possible.
pub fn rcd(mosaic: &[f32], w: usize, h: usize, pat: [[u8; 2]; 2]) -> Option<Vec<[f32; 3]>> {
    let g = gpu()?;
    if mosaic.len() != w * h {
        return None;
    }
    let mos = g.image_buffer(Some(mosaic), w * h);
    let mut l = Run::new(g, w, h);
    let out = kernels(g, &mut l, &mos, w, h, pat)?;
    l.finish_rgb(&out)
}
