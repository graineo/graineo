//! Equivalence of the resident look stage ([`super::Chain`]) and the processor path, through the whole look stage
//! ([`crate::look::apply`]): each stage with neighbourhoods alone at strong settings, and all together. Synthetic
//! pictures (hard edges, fine texture, bright lamps, skin-like patches) always; real photos (16-bit PNG, the developed
//! base without look) from `GRAINEO_TEST_LOOK_PHOTOS` (paths separated by `:`), full size and as a 2400-px preview.
//! Limits per case: ΔE00 p99 < 0.1 and max < 1. `GRAINEO_TEST_LOOK_CROPS=<folder>` writes 1:1 crops around the worst
//! pixel of reference and card (PNG). Without a card the tests are skipped.

use super::*;
use crate::look::Geo;
use rayon::prelude::*;

fn card() -> bool {
    if pools::shared_gpu().is_err() || !pools::gpu_allowed() {
        eprintln!("no graphics card, skipped");
        return false;
    }
    true
}

#[test]
fn chain_shader_translates_for_all_backends() {
    let src = crate::look_gpu::shader_source("chain");
    let module = naga::front::wgsl::parse_str(&src).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&module).expect("valid");
    let mut hlsl = String::new();
    let opts = naga::back::hlsl::Options { shader_model: naga::back::hlsl::ShaderModel::V5_1, ..Default::default() };
    naga::back::hlsl::Writer::new(&mut hlsl, &opts, &Default::default()).write(&module, &info, None).expect("hlsl");
    naga::back::spv::write_vec(&module, &info, &Default::default(), None).expect("spir-v");
    naga::back::msl::write_string(&module, &info, &Default::default(), &Default::default()).expect("msl");
}

/// Gradients, saturated colours, hard edges (a checker), fine texture, small bright lamps and skin-like patches.
pub(crate) fn synthetic(w: usize, h: usize) -> Rgb16 {
    let mut data = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let hue = u * 6.0;
            let c = [(hue - 3.0).abs() - 1.0, 2.0 - (hue - 2.0).abs(), 2.0 - (hue - 4.0).abs()].map(|c| c.clamp(0.0, 1.0));
            let sat = (v * 1.6).min(0.9);
            let val = if v > 0.5 { 0.95 - (v - 0.5) * 1.5 } else { 0.85 };
            let edge = if (x / 61 + y / 47) % 2 == 0 { 1.0 } else { 0.55 };
            let tex = 1.0 + 0.06 * ((((x * 7 + y * 13) % 17) as f32 / 16.0) - 0.5);
            let lamp = {
                let (dx, dy) = ((x % 157) as f32 - 78.0, (y % 131) as f32 - 65.0);
                if dx * dx + dy * dy < 36.0 { 1.0 } else { 0.0 }
            };
            // dark branches against a white sky with violet and green fringes (3 px), every 97 columns
            let col = x % 97;
            if (y / 89) % 3 == 1 && (30..44).contains(&col) {
                let px: [f32; 3] = match col {
                    30..=32 => [0.62, 0.2, 0.75],
                    33..=40 => [0.05, 0.05, 0.06],
                    _ => [0.35, 0.6, 0.15],
                };
                data.extend(px.map(|v| (v * 65535.0) as u16));
                continue;
            }
            if (y / 89) % 3 == 1 && col < 30 {
                data.extend([0.96f32, 0.97, 0.98].map(|v| (v * tex * 65535.0).min(65535.0) as u16));
                continue;
            }
            for k in 0..3 {
                let skinish = if (x / 37 + y / 41) % 5 == 0 { [0.85, 0.62, 0.5][k] / 0.85 } else { 1.0 };
                let base = ((1.0 - sat) + sat * c[k]) * val * edge * tex * skinish;
                let px = base + lamp * (1.0 - base);
                data.push((px.clamp(0.0, 1.0) * 65535.0) as u16);
            }
        }
    }
    Rgb16 { width: w, height: h, data }
}

fn load_png16(path: &str) -> Option<Rgb16> {
    let img = image::open(path).ok()?.into_rgb16();
    Some(Rgb16 { width: img.width() as usize, height: img.height() as usize, data: img.into_raw() })
}

/// One case per stage of the chain at strong settings, then combinations.
pub(crate) fn cases() -> Vec<(&'static str, Settings)> {
    let curve = crate::curve::ToneCurve { rgb: vec![[0.0, 0.05], [0.3, 0.25], [0.7, 0.8], [1.0, 0.97]], red: vec![], green: vec![], blue: vec![] };
    let base = Settings { process: crate::process::CURRENT, ..Settings::default() };
    let legacy = Settings { process: crate::process::LEGACY, ..Settings::default() };
    let mut v = Vec::new();
    v.push(("only curve", Settings { tone_curve: curve.clone(), ..base.clone() }));
    // the film grain without a film (its own pass at the end of the chain, [`crate::free_grain_gpu`])
    if crate::film::film_available() {
        let film = |amount: f32, size: f32, model: &str| Settings { grain_kind: crate::settings::GrainKind::Film, grain_amount: amount, grain_size: size, grain_model_free: model.into(), ..base.clone() };
        v.push(("film grain", film(0.6, 1.0, "")));
        v.push(("film grain even coarse", film(0.9, 2.5, crate::film::GRAIN_EVEN)));
        v.push(("film grain fine + curve", Settings { tone_curve: curve.clone(), ..film(0.4, 0.5, "") }));
    }
    v.push(("sharpen classic", Settings { sharpen: 1.5, sharpen_radius: 2.0, sharpen_mask: 0.0, sharpen_noise: 0.0, ..base.clone() }));
    v.push(("sharpen mask noise", Settings { sharpen: 1.0, sharpen_radius: 1.0, sharpen_mask: 0.4, sharpen_noise: 1.0, ..base.clone() }));
    v.push(("sharpen halo-free", Settings { sharpen: 1.2, sharpen_radius: 1.0, sharpen_method: crate::detail_sharpen::Method::HaloFree, sharpen_noise: 1.0, ..base.clone() }));
    v.push(("halo-free r2 mask", Settings { sharpen: 2.0, sharpen_radius: 2.0, sharpen_mask: 0.3, sharpen_method: crate::detail_sharpen::Method::HaloFree, sharpen_noise: 0.0, ..base.clone() }));
    v.push(("lens deblur", Settings { lens_deblur: 1.0, sharpen_noise: 0.0, ..base.clone() }));
    v.push(("lens deblur noise", Settings { lens_deblur: 0.6, sharpen_noise: 2.0, ..base.clone() }));
    v.push(("defringe purple", Settings { defringe_purple_amount: 1.0, ..base.clone() }));
    v.push(("defringe both", Settings { defringe_purple_amount: 0.4, defringe_green_amount: 1.0, defringe_green_hue: [0.0, 100.0], ..base.clone() }));
    v.push((
        "detail all",
        Settings {
            lens_deblur: 0.8,
            sharpen: 1.5,
            sharpen_radius: 1.0,
            sharpen_mask: 0.1,
            sharpen_noise: 1.0,
            sharpen_method: crate::detail_sharpen::Method::HaloFree,
            defringe_purple_amount: 0.7,
            defringe_green_amount: 0.7,
            ..base.clone()
        },
    ));
    v.push(("clarity texture", Settings { clarity: 0.8, raw: crate::settings::RawAdjust { texture: 0.7, ..base.raw.clone() }, ..base.clone() }));
    v.push(("clarity legacy", Settings { clarity: -0.7, sharpen: 0.8, ..legacy.clone() }));
    v.push(("glow", Settings { glow: crate::glow::Glow { amount: 1.0, size: 0.6, threshold: 0.6 }, ..base.clone() }));
    v.push(("glow small", Settings { glow: crate::glow::Glow { amount: 0.7, size: 0.0, threshold: 0.3 }, ..base.clone() }));
    let mut hsl = [[0.0f32; 3]; 8];
    hsl[0] = [0.6, -0.8, 0.4];
    hsl[3] = [-0.7, 0.9, -0.5];
    hsl[5] = [0.4, 0.6, 0.7];
    v.push(("mixer", Settings { hsl, ..base.clone() }));
    let mut harmony = base.clone();
    harmony.harmony.kind = crate::harmony::Kind::Triad;
    harmony.harmony.strength = 1.0;
    harmony.harmony.protect_skin = false;
    v.push(("harmony", harmony.clone()));
    let mut harmony_skin = harmony.clone();
    harmony_skin.harmony.protect_skin = true;
    v.push(("harmony protect skin", harmony_skin.clone()));
    // colour grading: wide and HDR colours (outside the 65³ table) are graded by the formula on the card
    let wheels = Settings { grade_shadows: [200.0, 1.0], grade_midtones: [40.0, 1.0], grade_highlights: [320.0, 1.0], grade_global: [90.0, 1.0], grade_balance: 0.8, clarity: 0.3, ..base.clone() };
    v.push(("grading wheels", wheels.clone()));
    let mut fine = wheels.clone();
    fine.grade_fine.brilliance = [1.0, -1.0, 1.0];
    fine.grade_fine.saturation = [-1.0, 1.0, 1.0];
    fine.grade_fine.transition = -1.0;
    v.push(("grading fine", fine));
    v.push(("skin", Settings { skin_hue: 1.0, skin_sat: 1.0, tone_curve: curve.clone(), ..base.clone() }));
    v.push((
        "everything",
        Settings {
            tone_curve: curve.clone(),
            clarity: 0.5,
            raw: crate::settings::RawAdjust { texture: 0.4, ..base.raw.clone() },
            sharpen: 1.0,
            sharpen_noise: 1.0,
            sharpen_mask: 0.2,
            glow: crate::glow::Glow { amount: 0.6, size: 0.4, threshold: 0.7 },
            hsl,
            skin_hue: 0.5,
            skin_sat: -0.5,
            grade_shadows: [250.0, 0.8],
            vignette: -0.5,
            grain_kind: crate::settings::GrainKind::Digital, grain_amount: 0.5,
            harmony: harmony_skin.harmony,
            ..base.clone()
        },
    ));
    v.push(("mono", Settings { monochrome: true, tone_curve: curve, clarity: 0.6, sharpen: 1.0, glow: crate::glow::Glow { amount: 0.5, ..Default::default() }, ..base }));
    v
}

fn check(name: &str, img: &Rgb16, geo: Geo, crops: Option<&str>) -> (f64, f64) {
    let _card = crate::look_gpu::CARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let mut fails = Vec::new();
    let mut worst = (0.0f64, 0.0f64);
    for (case, s) in cases() {
        let Some(chain) = Chain::plan(&s, geo, img.width, img.height) else {
            // only the per-pixel loop left (look_pixel decides and is tested there); lens blur below half a pixel
            assert!(case == "only curve" || (geo.scale > 2.0 && case.starts_with("lens deblur")), "{case}: no chain");
            continue;
        };
        let mut reference = Rgb16 { width: img.width, height: img.height, data: img.data.clone() };
        let t = std::time::Instant::now();
        crate::look_gpu::cpu_only(|| crate::look::apply(&mut reference, &s, geo));
        let t_cpu = t.elapsed();
        let mut card = Rgb16 { width: img.width, height: img.height, data: img.data.clone() };
        let t = std::time::Instant::now();
        // the chain itself (look::apply would fall back silently)
        crate::local::apply_view(&mut card, &s, None);
        assert!(chain.run(&mut card), "{case}: the chain did not run");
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
fn chain_equals_processor_on_synthetic_pictures() {
    if !card() {
        return;
    }
    // odd sizes, a crop of a larger image and a preview scale
    check("synthetic 1001×777", &synthetic(1001, 777), Geo::full(1001, 777), None);
    check("synthetic crop", &synthetic(640, 481), Geo { off_x: 1200, off_y: 900, ..Geo::full(4000, 3000) }, None);
    check("synthetic preview", &synthetic(800, 533), Geo { scale: 5.0, ..Geo::full(4000, 2665) }, None);
}

#[test]
fn chain_equals_processor_on_photos() {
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
        let k = (img.width.max(img.height) as f32 / 2400.0).max(1.0);
        let (pw, ph) = ((img.width as f32 / k) as usize, (img.height as f32 / k) as usize);
        let small = Rgb16 {
            width: pw,
            height: ph,
            data: (0..pw * ph * 3)
                .map(|i| {
                    let (p, c) = (i / 3, i % 3);
                    let (x, y) = (((p % pw) as f32 * k) as usize, ((p / pw) as f32 * k) as usize);
                    img.data[(y * img.width + x) * 3 + c]
                })
                .collect(),
        };
        check(&format!("{name} preview"), &small, Geo { scale: k, ..Geo::full(img.width, img.height) }, crops.as_deref());
    }
}

/// The synthetic picture as extended encoded floats: the left half stretched below 0 and above 1 (colours outside
/// sRGB), the lamps up to 3 (HDR highlights).
fn synthetic_wide(w: usize, h: usize) -> Vec<f32> {
    let img = synthetic(w, h);
    img.data
        .chunks_exact(3)
        .enumerate()
        .flat_map(|(i, p)| {
            let x = i % w;
            let c: [f32; 3] = std::array::from_fn(|k| p[k] as f32 / 65535.0);
            let lamp = c.iter().all(|&v| v > 0.99);
            c.map(|v| if lamp { v * 3.0 } else if x < w / 2 { v * 1.4 - 0.12 } else { v })
        })
        .collect()
}

/// ΔE00 p99 and max of two extended encoded float images (Lab relative to sRGB white, so HDR values above 1 compare
/// as L* above 100), and the share of values above 1.
fn compare_wide(a: &[f32], b: &[f32]) -> (f64, f64, f64) {
    let lab = |p: &[f32]| crate::color_checker::lab_from_linear_srgb([0, 1, 2].map(|k| graineo_color::srgb_decode(p[k]) as f64));
    let mut d: Vec<f64> = a.par_chunks(3).zip(b.par_chunks(3)).map(|(p, q)| if p == q { 0.0 } else { crate::color_checker::de00(lab(p), lab(q)) }).collect();
    d.sort_by(|x, y| x.total_cmp(y));
    let above = a.iter().filter(|&&v| v > 1.0).count() as f64 / a.len() as f64;
    (d[((d.len() - 1) as f64 * 0.99) as usize], d[d.len() - 1], above)
}

/// The wide-gamut look on the card ([`Chain::run_f32`]) equals the processor's [`crate::look::wide::apply`], also for
/// values below 0 and above 1.
#[test]
fn wide_chain_equals_processor() {
    if !card() {
        return;
    }
    let _card = crate::look_gpu::CARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let mut fails = Vec::new();
    for (name, w, h, geo) in [
        ("wide 1001×777", 1001, 777, Geo::full(1001, 777)),
        ("wide crop", 640, 481, Geo { off_x: 1200, off_y: 900, ..Geo::full(4000, 3000) }),
        ("wide preview", 800, 533, Geo { scale: 5.0, ..Geo::full(4000, 2665) }),
    ] {
        let img = synthetic_wide(w, h);
        for (case, s) in cases() {
            let Some(chain) = Chain::plan(&s, geo, w, h) else { continue };
            let mut reference = img.clone();
            crate::look_gpu::cpu_only(|| crate::look::wide::apply(&mut reference, w, h, &s, geo)).unwrap();
            let mut card = img.clone();
            assert!(chain.run_f32(&mut card), "{name} / {case}: the chain did not run");
            let (p99, max, above) = compare_wide(&reference, &card);
            if max > 1.0 {
                let lab = |p: &[f32]| crate::color_checker::lab_from_linear_srgb([0, 1, 2].map(|k| graineo_color::srgb_decode(p[k]) as f64));
                let i = (0..w * h).max_by(|&a, &b| crate::color_checker::de00(lab(&reference[a * 3..a * 3 + 3]), lab(&card[a * 3..a * 3 + 3])).total_cmp(&crate::color_checker::de00(lab(&reference[b * 3..b * 3 + 3]), lab(&card[b * 3..b * 3 + 3])))).unwrap();
                eprintln!("  worst at {} {}: in {:?} cpu {:?} card {:?}", i % w, i / w, &img[i * 3..i * 3 + 3], &reference[i * 3..i * 3 + 3], &card[i * 3..i * 3 + 3]);
            }
            eprintln!("{name} / {case}: ΔE00 p99 {p99:.4} max {max:.3} (values > 1: {:.2} %)", above * 100.0);
            if !(p99 < 0.1 && max < 1.0) {
                fails.push(format!("{name} / {case}: p99 {p99:.4} max {max:.3}"));
            }
        }
    }
    assert!(fails.is_empty(), "{fails:#?}");
}
