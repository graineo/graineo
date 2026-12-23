//! The local adjustments on the card inside the look chain ([`crate::look::apply_on_card`], [`crate::local::on_card`])
//! against the processor ([`crate::look::apply`] with the card switched off): masks with and without a look, with
//! spatial filters, with a mask that reads the picture, on a crop of a larger image, and the cases that must stay on the
//! processor (retouching, an armed capture). Criterion as the look chain's: ΔE00 p99 < 0.1 and max < 1. Without a card
//! the tests are skipped.

use super::*;
use crate::look::Geo;

fn card() -> bool {
    if pools::shared_gpu().is_err() || !pools::gpu_allowed() {
        eprintln!("no graphics card, skipped");
        return false;
    }
    true
}

fn on_card(img: &Rgb16) -> pools::GpuImage {
    let dev = pools::shared_gpu().expect("card");
    let image = pools::GpuImage::new(dev, img.width as u32, img.height as u32, 3, pools::GpuFormat::U16, 0).expect("image on the card");
    let mut bytes = bytemuck::cast_slice::<u16, u8>(&img.data).to_vec();
    bytes.resize(bytes.len().div_ceil(4) * 4, 0);
    dev.queue.write_buffer(&image.buffer, 0, &bytes);
    image
}

fn layer(mask: masks::Mask, a: masks::Adjustments) -> masks::Layer {
    masks::Layer::new(mask, a)
}

fn radial(c: [f32; 2], r: [f32; 2]) -> masks::Mask {
    masks::Mask::Radial { center: c, radii: r, angle: 0.2, feather: 0.4 }
}

fn document() -> masks::Document {
    let adj = |exposure, contrast, saturation| masks::Adjustments { exposure, contrast, saturation, ..Default::default() };
    masks::Document {
        version: 4,
        layers: vec![
            layer(radial([0.5, 0.5], [0.4, 0.3]), adj(0.4, 0.2, 0.2)),
            layer(masks::Mask::Linear { start: [0.0, 0.2], end: [1.0, 0.8] }, adj(-0.3, 0.0, -0.1)),
            layer(masks::Mask::Luminance { low: 0.2, high: 0.8, feather: 0.2 }, masks::Adjustments { exposure: 0.3, clarity: 0.4, ..Default::default() }),
            layer(radial([0.3, 0.6], [0.3, 0.3]), masks::Adjustments { texture: 0.5, sharpness: 0.3, temperature: 0.3, ..Default::default() }),
        ],
    }
}

/// The card's result against the processor's for `s`, through the whole look stage.
fn check(name: &str, img: &Rgb16, geo: Geo, s: &Settings) {
    let _card = crate::look_gpu::CARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let mut reference = Rgb16 { width: img.width, height: img.height, data: img.data.clone() };
    crate::look_gpu::cpu_only(|| crate::look::apply(&mut reference, s, geo));
    let input = on_card(img);
    let (card, _) = crate::look::apply_on_card(&input, s, geo, None).expect("the look stage ran");
    let r = crate::visual_equivalence::compare(&reference, &card).unwrap();
    eprintln!("{name}: ΔE00 p99 {:.4} max {:.3} same {:.2} %", r.de_p99, r.de_max, r.identical * 100.0);
    assert!(r.de_p99 < 0.1 && r.de_max < 1.0, "{name}: p99 {:.4} max {:.3} at {:?}", r.de_p99, r.de_max, r.worst_at);
}

fn with_masks(s: Settings, doc: masks::Document) -> Settings {
    Settings { local: Some(doc), ..s }
}

#[test]
fn masks_on_the_card_equal_the_processor() {
    if !card() {
        return;
    }
    let (w, h) = (800, 533);
    let img = super::tests::synthetic(w, h);
    let geo = Geo::full(w, h);
    let base = Settings { process: crate::process::CURRENT, ..Settings::default() };
    // masks alone (no look: output stage → masks → read back), with a look, with a look that has neighbourhoods
    check("masks only", &img, geo, &with_masks(base.clone(), document()));
    let curve = crate::curve::ToneCurve { rgb: vec![[0.0, 0.05], [0.3, 0.25], [0.7, 0.8], [1.0, 0.97]], red: vec![], green: vec![], blue: vec![] };
    check("masks and tone curve", &img, geo, &with_masks(Settings { tone_curve: curve.clone(), ..base.clone() }, document()));
    check("masks and clarity, sharpening, grading", &img, geo, &with_masks(Settings { clarity: 0.5, sharpen: 1.0, grade_shadows: [220.0, 0.6], tone_curve: curve, ..base.clone() }, document()));
    // only point layers, a mask-free look
    let mut point = document();
    point.layers.truncate(2);
    check("point layers and vignette", &img, geo, &with_masks(Settings { vignette: -0.5, ..base.clone() }, point));
}

#[test]
fn masks_on_a_crop_and_a_preview_scale() {
    if !card() {
        return;
    }
    let base = Settings { process: crate::process::CURRENT, clarity: 0.3, ..Settings::default() };
    let img = super::tests::synthetic(640, 481);
    check("crop of a larger image", &img, Geo { off_x: 1200, off_y: 900, ..Geo::full(4000, 3000) }, &with_masks(base.clone(), document()));
    let img = super::tests::synthetic(800, 533);
    check("preview scale", &img, Geo { scale: 5.0, ..Geo::full(4000, 2665) }, &with_masks(base, document()));
}

/// Retouching and an armed capture keep the local stage on the processor, as before: the result is the processor's
/// own (bit-exact), and the capture holds the picture the masks see.
#[test]
fn retouching_and_capture_stay_on_the_processor() {
    if !card() {
        return;
    }
    let (w, h) = (400, 300);
    let img = super::tests::synthetic(w, h);
    let geo = Geo::full(w, h);
    let s = with_masks(Settings { process: crate::process::CURRENT, ..Settings::default() }, document());
    let input = on_card(&img);
    // an armed capture: the processor computes the stage and keeps the copy
    let (out, got) = crate::local::capture(64, || crate::look::apply_on_card(&input, &s, geo, None));
    assert!(got.is_some(), "the masks' picture was captured");
    let (card, _) = out.expect("look stage ran");
    let mut reference = Rgb16 { width: w, height: h, data: img.data.clone() };
    crate::look_gpu::cpu_only(|| crate::look::apply(&mut reference, &s, geo));
    assert_eq!(card.data, reference.data, "the processor's own result");
    assert!(!crate::local::needs_processor(&s));
    // `local::on_card` alone does not retouch: a document with spots stays with the caller
    let spots = vec![crate::spots::Spot { clone: false, center: [0.4, 0.4], source: [0.5, 0.4], radius: 0.03, opacity: 1.0 }];
    assert!(crate::local::needs_processor(&Settings { spots, ..s }));
}

/// Retouching on the card ([`crate::spots_card`], boxes only) then the masks on the card: retouching alone is bit
/// for bit the processor's, with masks the criterion of the chain; with an armed capture the masks run on the processor
/// after the retouching on the card.
#[test]
fn retouching_on_the_card_equals_the_processor() {
    if !card() {
        return;
    }
    let (w, h) = (640, 427);
    let img = super::tests::synthetic(w, h);
    let geo = Geo::full(w, h);
    let base = Settings { process: crate::process::CURRENT, ..Settings::default() };
    for n in [1usize, 10, 50] {
        let spots: Vec<crate::spots::Spot> = (0..n)
            .map(|i| {
                let f = i as f32;
                let (x, y) = (0.06 + (f * 0.137) % 0.80, 0.08 + (f * 0.211) % 0.76);
                crate::spots::Spot { clone: i % 3 == 1, center: [x, y], source: [x + 0.1, y + 0.05], radius: 0.015 + 0.002 * (i % 4) as f32, opacity: 1.0 }
            })
            .collect();
        let s = Settings { spots, ..base.clone() };
        // retouching alone: no look, no masks
        let input = on_card(&img);
        let done = {
            let _card = crate::look_gpu::CARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
            crate::look::apply_on_card(&input, &s, geo, None).expect("look stage ran").0
        };
        let mut reference = Rgb16 { width: w, height: h, data: img.data.clone() };
        crate::look_gpu::cpu_only(|| crate::look::apply(&mut reference, &s, geo));
        assert_eq!(done.data, reference.data, "{n} spots alone: bit for bit");
        // with masks and a look
        check(&format!("{n} spots, masks"), &img, geo, &with_masks(Settings { clarity: 0.3, ..s.clone() }, document()));
    }
    // an armed capture: retouching on the card, masks on the processor, the capture holds the retouched picture
    let spots = vec![crate::spots::Spot { clone: false, center: [0.4, 0.4], source: [0.5, 0.4], radius: 0.03, opacity: 1.0 }];
    let s = with_masks(Settings { spots, ..base }, document());
    let input = on_card(&img);
    let (out, got) = crate::local::capture(64, || {
        let _card = crate::look_gpu::CARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        crate::look::apply_on_card(&input, &s, geo, None)
    });
    assert!(got.is_some(), "the masks' picture was captured");
    let (card, _) = out.expect("look stage ran");
    let mut reference = Rgb16 { width: w, height: h, data: img.data.clone() };
    crate::look_gpu::cpu_only(|| crate::look::apply(&mut reference, &s, geo));
    assert_eq!(card.data, reference.data, "capture: the processor's own result");
}

/// An armed capture needs the picture the masks see also when there are no masks to run: with retouching spots only,
/// without any local stage and with an active look the chain used to stay on the card and kept nothing (the colour
/// sampler, the auto brush reference and the range overlay then got no image).
#[test]
fn capture_works_without_active_masks() {
    if !card() {
        return;
    }
    let (w, h) = (640, 427);
    let img = super::tests::synthetic(w, h);
    let geo = Geo::full(w, h);
    let base = Settings { process: crate::process::CURRENT, ..Settings::default() };
    let spot = crate::spots::Spot { clone: false, center: [0.4, 0.4], source: [0.5, 0.4], radius: 0.03, opacity: 1.0 };
    let cases = [
        ("one spot, no look", Settings { spots: vec![spot.clone()], ..base.clone() }),
        ("one spot, look", Settings { spots: vec![spot], clarity: 0.3, ..base.clone() }),
        ("no spots, look", Settings { clarity: 0.3, ..base.clone() }),
        ("no spots, no look", base.clone()),
    ];
    for (name, s) in cases {
        let input = on_card(&img);
        let (out, got) = crate::local::capture(64, || {
            let _card = crate::look_gpu::CARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
            crate::look::apply_on_card(&input, &s, geo, None)
        });
        assert!(got.is_some(), "{name}: the picture was captured");
        let (card_out, _) = out.expect("look stage ran");
        let mut reference = Rgb16 { width: w, height: h, data: img.data.clone() };
        crate::look_gpu::cpu_only(|| crate::look::apply(&mut reference, &s, geo));
        let r = crate::visual_equivalence::compare(&reference, &card_out).unwrap();
        assert!(r.de_p99 < 0.1 && r.de_max < 1.0, "{name}: result differs");
    }
}
