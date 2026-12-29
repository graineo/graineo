//! Equivalence of the per-pixel loop on the card and on the processor ([`super::cpu`]), through the whole look stage
//! ([`crate::look::apply`]) with extreme sliders. Synthetic pictures always; real photos (16-bit PNG, the developed
//! base without look) from `GRAINEO_TEST_LOOK_PHOTOS` (paths separated by `:`); without a card the tests are skipped.
//! Limits per case: ΔE00 p99 < 0.1 and max < 1. `GRAINEO_TEST_LOOK_CROPS=<folder>` writes 1:1 crops of reference and
//! card (PNG) for looking at them.

use super::*;
use crate::look::Geo;

fn card() -> bool {
    if pools::shared_gpu().is_err() {
        eprintln!("no graphics card, skipped");
        return false;
    }
    FORCE_CARD.store(true, std::sync::atomic::Ordering::Relaxed);
    PATH.for_test(setup).is_some()
}

#[test]
fn shader_translates_for_all_backends() {
    let module = naga::front::wgsl::parse_str(SHADER).expect("parse");
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&module).expect("valid");
    let opts = naga::back::hlsl::Options::default();
    let mut s = String::new();
    naga::back::hlsl::Writer::new(&mut s, &opts, &Default::default()).write(&module, &info, None).expect("hlsl");
    naga::back::spv::write_vec(&module, &info, &Default::default(), None).expect("spir-v");
    naga::back::msl::write_string(&module, &info, &Default::default(), &naga::back::msl::PipelineOptions::default()).expect("msl");
}

/// The 64-bit grain hash of the shader against the processor's far from the origin (large lattice indices): a wrong
/// hash differs by thousands; the card's division `x / cell` may round differently by an ulp (a few 1/65535).
#[test]
fn grain_hash_matches_the_processor() {
    if !card() {
        return;
    }
    // integer positions with cell 1: value_noise returns the lattice value itself
    let s = Settings { grain_kind: crate::settings::GrainKind::Digital, grain_amount: 1.0, grain_size: 0.3, grain_rough: 0.0, ..Settings::default() };
    let mut img = Rgb16 { width: 300, height: 300, data: vec![32768; 300 * 300 * 3] };
    let geo = Geo { off_x: 7_000, off_y: 3, ..Geo::full(9_000, 6_000) };
    let plan = Plan::new(&s, geo, 300, 300, None, false, &[]);
    let mut gpu_img = Rgb16 { width: 300, height: 300, data: img.data.clone() };
    assert!(gpu(&mut gpu_img, &plan));
    cpu(&mut img, &plan);
    let max = img.data.iter().zip(&gpu_img.data).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap();
    assert!(max <= 16, "grain differs by {max} / 65535");
}

/// Picture with smooth gradients, saturated colours, greys, near black and near white.
fn synthetic(w: usize, h: usize) -> Rgb16 {
    let mut data = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let hue = u * 6.0;
            let c = [(hue - 3.0).abs() - 1.0, 2.0 - (hue - 2.0).abs(), 2.0 - (hue - 4.0).abs()].map(|c| c.clamp(0.0, 1.0));
            let sat = (v * 2.0).min(1.0);
            let val = if v > 0.5 { 1.0 - (v - 0.5) * 1.9 } else { 1.0 };
            for k in 0..3 {
                let skinish = if (x / 37 + y / 41) % 5 == 0 { [0.85, 0.62, 0.5][k] } else { 1.0 };
                data.push((((1.0 - sat) + sat * c[k]) * val * skinish * 65535.0) as u16);
            }
        }
    }
    Rgb16 { width: w, height: h, data }
}

fn load_png16(path: &str) -> Option<Rgb16> {
    let img = image::open(path).ok()?.into_rgb16();
    Some(Rgb16 { width: img.width() as usize, height: img.height() as usize, data: img.into_raw() })
}

/// Extreme cases: every pixel step at or near its limit, alone and together, in both processes, colour and mono.
fn cases() -> Vec<(&'static str, Settings)> {
    let curve = crate::curve::ToneCurve { rgb: vec![[0.0, 0.08], [0.25, 0.1], [0.6, 0.85], [1.0, 0.92]], red: vec![[0.0, 0.0], [0.5, 0.62], [1.0, 1.0]], green: vec![], blue: vec![[0.0, 0.1], [1.0, 0.9]] };
    let base = Settings { process: crate::process::CURRENT, ..Settings::default() };
    let legacy = Settings { process: crate::process::LEGACY, ..Settings::default() };
    let mut v = Vec::new();
    v.push(("curve", Settings { tone_curve: curve.clone(), ..base.clone() }));
    v.push(("vignette -1 rotated crop", Settings { vignette: -1.0, vignette_mid: 0.0, crop: [0.45, 0.55, 0.7, 0.6], crop_angle: 7.0, ..base.clone() }));
    v.push(("vignette +1 perspective", Settings { vignette: 1.0, vignette_mid: 1.0, perspective_v: 0.8, perspective_h: -0.5, ..base.clone() }));
    v.push(("grain max rough", Settings { grain_kind: crate::settings::GrainKind::Digital, grain_amount: 1.0, grain_size: 0.3, grain_rough: 1.0, ..base.clone() }));
    v.push(("grain coarse", Settings { grain_kind: crate::settings::GrainKind::Digital, grain_amount: 1.0, grain_size: 4.0, grain_rough: 0.5, ..base.clone() }));
    v.push(("matte", Settings { fade: 0.4, ..base.clone() }));
    v.push(("grading wheels", Settings { grade_shadows: [200.0, 1.0], grade_midtones: [40.0, 1.0], grade_highlights: [320.0, 1.0], grade_global: [90.0, 1.0], grade_balance: 1.0, ..base.clone() }));
    let mut fine = base.clone();
    fine.grade_fine.brilliance = [1.0, -1.0, 1.0];
    fine.grade_fine.saturation = [-1.0, 1.0, 1.0];
    fine.grade_fine.transition = -1.0;
    fine.grade_midtones = [130.0, 0.6];
    v.push(("grading fine", fine));
    v.push(("skin", Settings { skin_hue: 1.0, skin_sat: 1.0, ..base.clone() }));
    v.push(("skin negative", Settings { skin_hue: -1.0, skin_sat: -1.0, tone_curve: curve.clone(), ..base.clone() }));
    v.push(("legacy mixer", Settings { hsl: [[1.0, 1.0, 1.0], [-1.0, 1.0, -1.0], [1.0, -1.0, 1.0], [0.5, 1.0, -1.0], [-1.0, -1.0, 1.0], [1.0, 1.0, 1.0], [-0.5, 0.5, 0.5], [1.0, -1.0, -1.0]], hsl_width: [3.0, 0.3, 1.0, 2.0, 0.5, 1.0, 3.0, 0.3], tone_curve: curve.clone(), ..legacy.clone() }));
    v.push(("legacy toning", Settings { grade_shadows: [200.0, 1.0], grade_midtones: [40.0, 1.0], grade_highlights: [320.0, 1.0], grade_balance: -1.0, ..legacy.clone() }));
    let mut harmony = base.clone();
    harmony.harmony.kind = crate::harmony::Kind::Triad;
    harmony.harmony.strength = 1.0;
    v.push(("harmony + vignette + grain", Settings { vignette: -0.6, grain_kind: crate::settings::GrainKind::Digital, grain_amount: 0.5, ..harmony }));
    v.push((
        "everything",
        Settings {
            tone_curve: curve.clone(),
            skin_hue: 0.5,
            skin_sat: -0.5,
            grade_shadows: [250.0, 0.8],
            grade_highlights: [60.0, 0.8],
            vignette: -0.8,
            crop: [0.5, 0.5, 0.8, 0.8],
            crop_angle: -12.0,
            grain_kind: crate::settings::GrainKind::Digital, grain_amount: 0.8,
            fade: 0.2,
            ..base.clone()
        },
    ));
    v.push(("mono everything", Settings { monochrome: true, tone_curve: curve, vignette: 0.5, grain_kind: crate::settings::GrainKind::Digital, grain_amount: 1.0, fade: 0.3, grade_midtones: [30.0, 1.0], ..base }));
    v
}

fn check(name: &str, img: &Rgb16, geo: Geo, crops: Option<&str>) -> (f64, f64) {
    let _card = crate::look_gpu::CARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let mut fails = Vec::new();
    let mut worst = (0.0f64, 0.0f64);
    for (case, s) in cases() {
        let mut reference = Rgb16 { width: img.width, height: img.height, data: img.data.clone() };
        let t = std::time::Instant::now();
        crate::look_gpu::cpu_only(|| crate::look::apply(&mut reference, &s, geo));
        let t_cpu = t.elapsed();
        let mut card = Rgb16 { width: img.width, height: img.height, data: img.data.clone() };
        let t = std::time::Instant::now();
        crate::look::apply(&mut card, &s, geo);
        let t_gpu = t.elapsed();
        let r = crate::visual_equivalence::compare(&reference, &card).unwrap();
        eprintln!("{name} / {case}: ΔE00 p99 {:.4} max {:.3} same {:.2} % | cpu {:.0?} card {:.0?}", r.de_p99, r.de_max, r.identical * 100.0, t_cpu, t_gpu);
        worst = (worst.0.max(r.de_p99), worst.1.max(r.de_max));
        if !(r.de_p99 < 0.1 && r.de_max < 1.0) {
            fails.push(format!("{case}: p99 {:.4} max {:.3} at {:?}", r.de_p99, r.de_max, r.worst_at));
        }
        if let Some(dir) = crops {
            let (cx, cy) = r.worst_at;
            for (tag, im) in [("cpu", &reference), ("gpu", &card)] {
                let (cw, ch) = (400.min(im.width), 300.min(im.height));
                let (x0, y0) = (cx.saturating_sub(cw / 2).min(im.width - cw), cy.saturating_sub(ch / 2).min(im.height - ch));
                let mut out = image::ImageBuffer::<image::Rgb<u16>, Vec<u16>>::new(cw as u32, ch as u32);
                for y in 0..ch {
                    for x in 0..cw {
                        let i = ((y0 + y) * im.width + x0 + x) * 3;
                        out.put_pixel(x as u32, y as u32, image::Rgb([im.data[i], im.data[i + 1], im.data[i + 2]]));
                    }
                }
                let file = format!("{dir}/{}-{}-{tag}.png", name.replace(['/', ' ', '.'], "_"), case.replace(' ', "_"));
                out.save(&file).unwrap();
            }
        }
    }
    assert!(fails.is_empty(), "{name}: {fails:#?}");
    worst
}

#[test]
fn card_equals_processor_on_synthetic_pictures() {
    if !card() {
        return;
    }
    // odd sizes (last pair with one pixel), a crop of a larger image and a preview scale
    check("synthetic 1001×777", &synthetic(1001, 777), Geo::full(1001, 777), None);
    check("synthetic crop", &synthetic(640, 481), Geo { off_x: 1200, off_y: 900, ..Geo::full(4000, 3000) }, None);
    check("synthetic preview", &synthetic(800, 533), Geo { scale: 5.0, ..Geo::full(4000, 2665) }, None);
}

#[test]
fn card_equals_processor_on_photos() {
    let Ok(list) = std::env::var("GRAINEO_TEST_LOOK_PHOTOS") else {
        eprintln!("GRAINEO_TEST_LOOK_PHOTOS not set, skipped");
        return;
    };
    if !card() {
        return;
    }
    let crops = std::env::var("GRAINEO_TEST_LOOK_CROPS").ok();
    for path in list.split(':').filter(|p| !p.is_empty()) {
        let img = load_png16(path).unwrap_or_else(|| panic!("cannot read {path}"));
        let name = std::path::Path::new(path).file_stem().unwrap().to_string_lossy().to_string();
        let (p99, max) = check(&name, &img, Geo::full(img.width, img.height), crops.as_deref());
        eprintln!("{name}: worst p99 {p99:.4} max {max:.3}");
        // the preview: 2400 px on the long side of the same photo
        let k = (img.width.max(img.height) as f32 / 2400.0).max(1.0);
        let (pw, ph) = ((img.width as f32 / k) as usize, (img.height as f32 / k) as usize);
        let small = Rgb16 { width: pw, height: ph, data: (0..pw * ph * 3).map(|i| { let (p, c) = (i / 3, i % 3); let (x, y) = (((p % pw) as f32 * k) as usize, ((p / pw) as f32 * k) as usize); img.data[(y * img.width + x) * 3 + c] }).collect() };
        check(&format!("{name} preview"), &small, Geo { scale: k, ..Geo::full(img.width, img.height) }, None);
    }
}

/// Timing of the loop alone at full size, processor and card (`cargo test --release … -- --ignored look_pixel_speed
/// --nocapture`, with `GRAINEO_TEST_LOOK_PHOTOS`).
#[test]
#[ignore]
fn look_pixel_speed() {
    let Ok(list) = std::env::var("GRAINEO_TEST_LOOK_PHOTOS") else { return };
    if !card() {
        return;
    }
    for path in list.split(':').filter(|p| !p.is_empty()) {
        let img = load_png16(path).unwrap();
        for (case, s) in cases().into_iter().filter(|(c, _)| ["everything", "grading wheels", "curve"].contains(c)) {
            let geo = Geo::full(img.width, img.height);
            for round in 0..3 {
                let mut a = Rgb16 { width: img.width, height: img.height, data: img.data.clone() };
                let t = std::time::Instant::now();
                crate::look_gpu::cpu_only(|| crate::look::apply(&mut a, &s, geo));
                let cpu = t.elapsed();
                let mut b = Rgb16 { width: img.width, height: img.height, data: img.data.clone() };
                let t = std::time::Instant::now();
                crate::look::apply(&mut b, &s, geo);
                let gpu = t.elapsed();
                eprintln!("{} {}×{} {case} round {round}: look stage cpu {:.1} ms, card {:.1} ms", path.rsplit('/').next().unwrap(), img.width, img.height, cpu.as_secs_f64() * 1e3, gpu.as_secs_f64() * 1e3);
            }
        }
    }
}

/// The digital grain of a smaller render (fitted view, stored previews) is as strong as the one of the full resolution
/// (export) averaged down.
#[test]
fn reduced_render_has_the_digital_grain_of_the_export() {
    const FULL: usize = 4704;
    let sigma = |v: &[f32]| {
        let m = v.iter().sum::<f32>() / v.len() as f32;
        (v.iter().map(|x| (x - m).powi(2)).sum::<f32>() / v.len() as f32).sqrt()
    };
    for (size, rough) in [(0.5, 0.5), (1.0, 0.0), (1.0, 0.5), (2.0, 1.0)] {
        let s = Settings { grain_kind: crate::settings::GrainKind::Digital, grain_amount: 0.5, grain_size: size, grain_rough: rough, ..Settings::default() };
        let flat = |w: usize, h: usize| Rgb16 { width: w, height: h, data: vec![32768; w * h * 3] };
        let mut full = flat(FULL, 240);
        crate::look::apply(&mut full, &s, Geo::full(FULL, 240));
        for k in [2usize, 3, 4, 6] {
            let (w, h) = (FULL / k, 240 / k);
            let down: Vec<f32> = (0..w * h)
                .map(|i| (0..k * k).map(|j| full.data[((i / w * k + j / k) * FULL + i % w * k + j % k) * 3] as f32).sum::<f32>() / (k * k) as f32)
                .collect();
            let mut small = flat(w, h);
            crate::look::apply(&mut small, &s, Geo { full_w: FULL, full_h: 240, scale: k as f32, ..Geo::full(w, h) });
            let small: Vec<f32> = small.data.chunks_exact(3).map(|p| p[0] as f32).collect();
            let r = sigma(&small) / sigma(&down);
            eprintln!("digital grain size {size} rough {rough} scale {k}: ratio {r:.2}");
            assert!((r - 1.0).abs() < 0.12, "size {size} rough {rough} scale {k}: {r}");
        }
    }
}
