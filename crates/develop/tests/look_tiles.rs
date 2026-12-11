//! The look stage in tiles on the card (`develop::look_tiles`, a card whose budget is too small for the whole image)
//! against the whole image on the card: the same pixels up to the float order of the card, tile borders included. A
//! synthetic photo (gradients, fine texture, hard edges, saturated colours); skipped without a graphics card.

use develop::look::{self, Geo};
use develop::{Rgb16, Settings};

fn image(w: usize, h: usize) -> Rgb16 {
    let mut data = vec![0u16; w * h * 3];
    for (i, p) in data.chunks_exact_mut(3).enumerate() {
        let (x, y) = ((i % w) as f32, (i / w) as f32);
        let (u, v) = (x / w as f32, y / h as f32);
        let block = (((x as usize / 333) + (y as usize / 271)) % 2) as f32;
        let fine = (x * 0.9).sin() * (y * 0.7).cos() * 0.05;
        let l = (0.2 + 0.5 * v + 0.2 * block + fine).clamp(0.0, 1.0);
        let c = [l * (0.7 + 0.5 * u), l * (0.9 - 0.3 * block), l * (1.2 - 0.6 * u)];
        for k in 0..3 {
            p[k] = (c[k].clamp(0.0, 1.0) * 65535.0) as u16;
        }
    }
    Rgb16 { width: w, height: h, data }
}

#[test]
fn tiles_equal_the_whole_image_on_the_card() {
    let mut s = Settings { process: develop::process::CURRENT, clarity: 0.6, vignette: -0.4, ..Settings::default() };
    s.raw.texture = 0.4;
    s.hsl[2] = [0.2, 0.3, -0.1];
    s.hsl[5] = [-0.1, 0.4, 0.1];
    // the device first (a small rendering opens it and sets the card's budget)
    let mut small = image(64, 64);
    look::apply(&mut small, &s, Geo::full(64, 64));
    if pools::gpu_device::opened().is_none() {
        eprintln!("no graphics card, test skipped");
        return;
    }
    let (w, h) = (4000, 3000);
    let book = pools::gpu_ledger::process_book();
    let budget = book.budget();
    let watch = |f: &mut dyn FnMut()| pools::card::with_purpose(pools::card::Purpose::Export, || {
        let w = pools::compute_path::Watch::start();
        f();
        w.finish()
    });
    let mut whole = image(w, h);
    let o = watch(&mut || look::apply(&mut whole, &s, Geo::full(w, h)));
    assert_eq!(o.path(), "card", "whole image: {}", o.reason_keys());
    // a card of 200 MB: the whole image (12 MP) does not fit, tiles do
    book.set_card_budget(200 << 20, true);
    assert!(!pools::gpu_job_fits(2 * w * h));
    let mut tiled = image(w, h);
    let o = watch(&mut || look::apply(&mut tiled, &s, Geo::full(w, h)));
    book.set_card_budget(budget, true);
    assert_eq!(o.path(), "card", "tiles: {}", o.reason_keys());
    let worst = whole.data.iter().zip(&tiled.data).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
    let differing = whole.data.iter().zip(&tiled.data).filter(|(a, b)| a != b).count();
    let r = develop::visual_equivalence::compare(&whole, &tiled).expect("same size");
    eprintln!("tiles against the whole image: {differing} of {} values differ, at most by {worst}; ΔE00 mean {:.5} max {:.4}", whole.data.len(), r.de_mean, r.de_max);
    // Metal: at most 2/65535; lavapipe (llvmpipe) rounds some floats differently: 3/65535 (ΔE00 0.008) – not visible
    assert!(worst <= 4 && r.de_max < 0.05, "worst {worst}, ΔE00 max {}", r.de_max);
}
