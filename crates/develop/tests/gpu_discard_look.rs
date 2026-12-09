//! Look stage on the GPU (clarity/texture of large images, e.g. an export): when the driver discards the GPU work
//! silently (an aborted Metal command buffer, no wgpu error), the GPU path must refuse its result and leave the pixels
//! untouched, so the processor computes them; the GPU error count moves.
//!
//! The test hook `pools::set_discard_gpu_work` drops every compute submission unrun, as an abort does (the buffers keep
//! the previous image's data). Own test binary: the hook is process-wide. macOS only (Metal); skipped without a GPU.

#![cfg(target_os = "macos")]

use develop::look_gpu::Pixels;

/// Synthetic picture (encoded sRGB, 0 … 1): gradients, hard edges, fine texture; `seed` shifts the pattern.
fn picture(w: usize, h: usize, seed: usize) -> Vec<f32> {
    let mut v = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let (u, t) = (x as f32 / w as f32, y as f32 / h as f32);
            let tex = 0.04 * ((((x + seed) * 7 + y * 13) % 17) as f32 / 16.0 - 0.5);
            let edge = if ((x + seed) / 211 + y / 157) % 2 == 0 { 0.25 } else { 0.0 };
            v.extend_from_slice(&[(0.15 + 0.6 * u + edge + tex).clamp(0.0, 1.0), (0.1 + 0.7 * t + tex * 0.5).clamp(0.0, 1.0), (0.85 - 0.6 * u * t + edge * 0.5).clamp(0.0, 1.0)]);
        }
    }
    v
}

#[test]
fn discarded_gpu_work_is_refused_and_the_processor_computes() {
    // the hook lives in the patched Metal backend; on another backend (equivalence run on lavapipe) it drops nothing
    if pools::gpu_device::shared().is_ok_and(|d| d.info.backend != wgpu::Backend::Metal) {
        eprintln!("discard hook is Metal-only, not applicable on this backend");
        return;
    }
    let (w, h) = (2600, 1700);
    let (clarity, texture) = (0.8f32, 0.5f32);
    // a first image on the GPU: its buffers now hold that image
    let mut first = picture(w, h, 0);
    if !develop::look_gpu::local_contrast(Pixels::F32(&mut first), w, h, clarity, texture, w as f32, 1.0, false, [0, 0]) {
        eprintln!("no GPU used, skipped");
        return;
    }
    let src = picture(w, h, 97);

    // the next image while the driver discards every GPU job
    let errors = pools::gpu_errors();
    pools::set_discard_gpu_work(true);
    let mut direct = src.clone();
    let taken = develop::look_gpu::local_contrast(Pixels::F32(&mut direct), w, h, clarity, texture, w as f32, 1.0, false, [0, 0]);
    // the public path (as an export uses it): GPU first, the processor when the GPU refuses
    let mut via = src.clone();
    develop::local_contrast::apply(&mut via, w, h, clarity, texture, w as f32, 1.0, false, [0, 0]);
    pools::set_discard_gpu_work(false);

    let mut cpu = src.clone();
    develop::look_gpu::cpu_only(|| develop::local_contrast::apply(&mut cpu, w, h, clarity, texture, w as f32, 1.0, false, [0, 0]));
    let wrong = via.iter().zip(&cpu).filter(|(a, b)| a != b).count();
    assert!(wrong == 0, "the result is not the processor's (stale GPU buffers taken): {wrong} of {} values differ", cpu.len());
    assert!(!taken, "the GPU result was taken although its work was discarded");
    assert!(direct == src, "the refused GPU job changed the pixels");
    assert!(pools::gpu_errors() > errors, "the discarded GPU work was not counted");
}
