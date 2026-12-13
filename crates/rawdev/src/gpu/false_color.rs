//! False color suppression (X-Trans) on the GPU: the same 5×5 color median as [`crate::false_color`], which stays
//! the reference and the fallback (no GPU, setting "Grafikkarte verwenden" off, image too small or too large).
//! [`kernels`] is the resident step inside the output job (16-bit or wide output stays on the card for the look
//! chain); [`suppress`] uploads a finished 16-bit image for the paths that end on the processor (film).

use super::*;

/// Add the two kernels to the output job `l`: suppress false colors in the `w` × `h` output `out` in place, 16-bit
/// packed or (`wide`) extended floats, which keep values below 0 and above 1. Two scratch buffers of `w·h` floats ×3.
pub(super) fn kernels(g: &Gpu, l: &mut Run, out: &wgpu::Buffer, w: usize, h: usize, strength: f32, wide: bool) {
    let n = w * h;
    let (y, u, v) = (g.buffer(n), g.buffer(n), g.buffer(n));
    let e = l.empty.clone();
    let mode = wide as u8 as f32;
    l.dispatch_dim("aus_fc_yuv", (w, h), &[(3, mode)], &[&y, &u, &v, &e, &e, out]);
    l.dispatch_dim("aus_fc_median", (w, h), &[(2, strength.clamp(0.0, 1.0)), (3, mode)], &[&y, &u, &v, &e, &e, out]);
    l.stage_boundary("GPU Falschfarben");
}

/// Suppress false colors in the finished 16-bit image `data` (w·h·3 values) in place. `None`: not computed (no GPU,
/// buffers do not fit, the GPU did not deliver) – the caller computes on the CPU; `data` is then unchanged.
pub fn suppress(data: &mut [u16], w: usize, h: usize, strength: f32) -> Option<()> {
    let g = gpu()?;
    let n = w * h;
    if data.len() != n * 3 || w < 16 || h < 16 || (n * 3 * 2) as u64 > g.max_buffer || (n * 4) as u64 > g.max_buffer || !pools::gpu_fits_memory(n) {
        return None;
    }
    let t0 = sysdirs::clock::Instant::now();
    let packed = g.packed_u16_buffer(data);
    let mut l = Run::new(g, w, h);
    crate::timings::lap("GPU Hochladen (Falschfarben)", t0.elapsed());
    l.started = sysdirs::clock::Instant::now();
    kernels(g, &mut l, &packed, w, h, strength, false);
    let out = l.finish_u16(&packed, n)?;
    data.copy_from_slice(&out);
    crate::timings::lap("GPU Falschfarben gesamt", t0.elapsed());
    Some(())
}

/// The wide step alone on extended floats (tests: card against [`crate::false_color::suppress_wide_cpu`]).
#[cfg(test)]
pub(crate) fn suppress_wide(data: &mut [f32], w: usize, h: usize, strength: f32) -> Option<()> {
    let g = gpu()?;
    let buf = g.buffer_with(data);
    let mut l = Run::new(g, w, h);
    kernels(g, &mut l, &buf, w, h, strength, true);
    let out = l.finish_words(&buf, w * h * 3)?;
    data.iter_mut().zip(out).for_each(|(d, v)| *d = f32::from_bits(v));
    Some(())
}
