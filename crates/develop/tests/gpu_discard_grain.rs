//! Film grain without a film on the GPU ([`develop::free_grain`]): when the driver discards the GPU work silently, the
//! card path must refuse its result and leave the pixels untouched so the processor computes the grain; the GPU error
//! count moves. Own test binary: the hook `pools::set_discard_gpu_work` is process-wide. macOS only (Metal); skipped
//! without a GPU or without the film data.

#![cfg(target_os = "macos")]

use develop::look::Geo;
use develop::settings::{GrainKind, Settings};
use develop::Rgb16;

fn picture(w: usize, h: usize, seed: usize) -> Rgb16 {
    let mut data = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let v = (((x + seed) * 7 + y * 13) % 4096) as u16 * 8 + 12000;
            data.extend_from_slice(&[v, v.saturating_add(900), v.saturating_sub(700)]);
        }
    }
    Rgb16 { width: w, height: h, data }
}

#[test]
fn discarded_grain_work_is_refused_and_the_processor_computes() {
    if pools::gpu_device::shared().is_ok_and(|d| d.info.backend != wgpu::Backend::Metal) {
        eprintln!("discard hook is Metal-only, not applicable on this backend");
        return;
    }
    let s = Settings { grain_kind: GrainKind::Film, grain_amount: 0.7, ..Settings::default() };
    let (w, h) = (1200, 800);
    let geo = Geo::full(w, h);
    if !develop::free_grain::active(&s) {
        eprintln!("no film data, skipped");
        return;
    }
    // a first picture on the card: its buffers now hold that picture
    let mut first = picture(w, h, 0);
    let errors = pools::gpu_errors();
    develop::free_grain::apply_rgb16(&mut first, &s, geo);
    let src = picture(w, h, 97);
    let mut reference = picture(w, h, 97);
    develop::free_grain::apply_rgb16_reference(&mut reference, &s, geo);

    pools::set_discard_gpu_work(true);
    let mut via = picture(w, h, 97);
    develop::free_grain::apply_rgb16(&mut via, &s, geo);
    pools::set_discard_gpu_work(false);

    assert!(via.data != src.data, "the grain was not applied at all");
    assert!(pools::gpu_errors() > errors, "the discarded GPU work was not counted");
    let wrong = via.data.iter().zip(&reference.data).filter(|(a, b)| a != b).count();
    assert_eq!(wrong, 0, "the result is not the processor's (stale card buffers taken)");
}
