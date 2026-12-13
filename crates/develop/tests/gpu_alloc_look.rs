//! Look stage on the GPU when the card cannot give its buffers (`GRAINEO_GPU_FAIL=alloc`: every filled buffer fails as
//! on a card out of memory, report: GTX 1050 with 2 GB): the GPU path must refuse its result, leave the pixels
//! untouched and let the processor compute – the errors of the job end in its error scope (`pools::gpu_scope`) instead
//! of a cascade of "Buffer … is invalid" / "BindGroup … is invalid". Own test binary: the hook is process-wide.

#![cfg(target_os = "macos")]

use develop::look_gpu::Pixels;

fn picture(w: usize, h: usize) -> Vec<f32> {
    (0..w * h * 3).map(|i| ((i * 7919) % 1000) as f32 / 1000.0).collect()
}

#[test]
fn failed_buffers_fall_back_to_the_processor() {
    // read once by `pools` at the first GPU question: set before anything asks
    std::env::set_var("GRAINEO_GPU_FAIL", "alloc");
    if pools::gpu_device::shared().is_err() {
        eprintln!("no GPU, skipped");
        return;
    }
    let (w, h) = (1600, 1000);
    let errors = pools::gpu_errors();
    let src = picture(w, h);
    let mut direct = src.clone();
    let taken = develop::look_gpu::local_contrast(Pixels::F32(&mut direct), w, h, 0.8, 0.5, w as f32, 1.0, false, [0, 0]);
    assert!(!taken, "a GPU result was taken although its buffers failed");
    assert!(direct == src, "the refused GPU job changed the pixels");
    // one error per recorded batch at most, not one per dispatch (before: one per kernel, dozens per job)
    let cascade = pools::gpu_errors() - errors;
    assert!((1..=6).contains(&cascade), "{cascade} GPU errors for one failed job");
    let mut via = src.clone();
    develop::local_contrast::apply(&mut via, w, h, 0.8, 0.5, w as f32, 1.0, false, [0, 0]);
    let mut cpu = src.clone();
    develop::look_gpu::cpu_only(|| develop::local_contrast::apply(&mut cpu, w, h, 0.8, 0.5, w as f32, 1.0, false, [0, 0]));
    assert!(via == cpu, "the fallback is not the processor's result");
}
