//! A crop at full resolution (the 1:1 view while a slider is dragged) equals the same crop of the whole image for every
//! stage with a neighbourhood: the crop is computed with the margin of [`develop::region::margin`] and cut afterwards.
//! Needs Sigma photos: `GRAINEO_TEST_REGION_X3F` = comma-separated paths (skipped without it).
//! The look stage runs on the processor here (whole image and crop alike): the graphics card path of a large whole
//! image has its own comparison (`look_gpu` tests); this test is about the margin only.

use std::path::PathBuf;
use std::time::Instant;

use develop::{Rgb16, Session, Settings};

fn files() -> Vec<PathBuf> {
    std::env::var("GRAINEO_TEST_REGION_X3F").map(|v| v.split(',').map(PathBuf::from).filter(|p| p.exists()).collect()).unwrap_or_default()
}

/// The slider states of the table: one stage with a neighbourhood each, and some without one as a control.
fn cases() -> Vec<(&'static str, Settings)> {
    let base = Settings { process: develop::process::CURRENT, ..Settings::default() };
    let with = |f: &dyn Fn(&mut Settings)| {
        let mut s = base.clone();
        f(&mut s);
        s
    };
    vec![
        ("clarity +1", with(&|s| s.clarity = 1.0)),
        ("clarity -1", with(&|s| s.clarity = -1.0)),
        ("texture +1", with(&|s| s.raw.texture = 1.0)),
        ("texture +1 (process 2)", with(&|s| {
            s.process = develop::process::MODERN;
            s.raw.texture = 1.0
        })),
        ("clarity +1 (process 1)", with(&|s| {
            s.process = develop::process::legacy();
            s.clarity = 1.0
        })),
        ("sharpen 1.5 r3", with(&|s| {
            s.sharpen = 1.5;
            s.sharpen_radius = 3.0
        })),
        ("sharpen halo-free r2", with(&|s| {
            s.sharpen = 1.5;
            s.sharpen_radius = 2.0;
            s.sharpen_method = develop::detail_sharpen::Method::HaloFree
        })),
        ("colour mixer", with(&|s| {
            s.hsl[0] = [0.4, -0.6, 0.3];
            s.hsl[4] = [-0.5, 0.8, -0.4]
        })),
        ("skin tones", with(&|s| {
            s.skin_hue = 0.8;
            s.skin_sat = 0.5
        })),
        ("defringe", with(&|s| s.defringe_purple_amount = 1.0)),
        ("glow", with(&|s| s.glow.amount = 0.8)),
        ("rotated, clarity, vignette", with(&|s| {
            s.rotate = 1;
            s.clarity = 0.6;
            s.vignette = -0.5
        })),
        // the colour mixer after stages that round differently in a crop: continuous since 1.8.1 (process 3), so one
        // code in its input stays a few codes in its output
        ("sharpen + colour mixer", with(&|s| {
            s.sharpen = 1.5;
            s.sharpen_radius = 2.0;
            s.sharpen_method = develop::detail_sharpen::Method::HaloFree;
            s.hsl[0] = [0.4, -0.6, 0.3];
            s.hsl[4] = [-0.5, 0.8, -0.4]
        })),
        ("clarity + colour mixer", with(&|s| {
            s.clarity = 1.0;
            s.hsl = [[0.6, 1.0, -0.8]; 8]
        })),
        ("all together", with(&|s| {
            s.clarity = 0.7;
            s.raw.texture = 0.6;
            s.sharpen = 1.0;
            s.glow.amount = 0.5;
            s.defringe_green_amount = 0.6;
            s.hsl[0] = [0.4, -0.6, 0.3];
            s.hsl[4] = [-0.5, 0.8, -0.4]
        })),
        ("fill light (control)", with(&|s| s.fill_light = 1.0)),
        ("dehaze (control)", with(&|s| s.dehaze = 0.5)),
    ]
}

/// Crops of the table: inside, at each image corner, off the moment grid.
fn regions([w, h]: [usize; 2]) -> Vec<[usize; 4]> {
    vec![[w / 2 - 400, h / 2 - 300, 800, 600], [0, 0, 700, 500], [w - 700, h - 500, 700, 500], [37, h / 2 + 13, 611, 401], [w - 523, 0, 523, 389]]
}

/// Allowed difference in 16-bit codes: rounding (1); running f32 sums of the look blur start at the crop instead of the
/// image edge (the halo-free sharpening amplifies them over its steps), the tiles of the guided filter of the skin
/// weights start at the crop. The colour mixer after such a stage passes the difference of its input on with a small
/// gain (process 3 is continuous since 1.8.1; before, one code there became thousands).
fn tolerance(label: &str) -> i32 {
    match label {
        l if l.ends_with("+ colour mixer") || l == "all together" => 6,
        l if l.starts_with("sharpen halo-free") || l.starts_with("texture") => 4,
        "skin tones" => 10,
        _ => 1,
    }
}

fn worst(full: &Rgb16, crop: &Rgb16, r: [usize; 4]) -> (i32, usize) {
    let (mut worst, mut edge) = (0i32, 0usize);
    for y in 0..r[3] {
        for x in 0..r[2] {
            for c in 0..3 {
                let a = full.data[((r[1] + y) * full.width + r[0] + x) * 3 + c] as i32;
                let b = crop.data[(y * crop.width + x) * 3 + c] as i32;
                let d = (a - b).abs();
                if d > worst {
                    worst = d;
                    edge = x.min(y).min(r[2] - 1 - x).min(r[3] - 1 - y);
                }
            }
        }
    }
    (worst, edge)
}

#[test]
fn region_equals_crop_of_whole_image() {
    let files = files();
    if files.is_empty() {
        eprintln!("GRAINEO_TEST_REGION_X3F not set, skipped");
        return;
    }
    let mut bad = Vec::new();
    for path in &files {
        let mut session = Session::open(path).expect("open");
        let size = session.size();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        for (label, s) in cases() {
            let full = develop::look_gpu::cpu_only(|| session.render_full(&s).expect("exact base"));
            assert_eq!([full.width, full.height], size);
            let margin = develop::region::margin(&s, size);
            for r in regions(size) {
                let crop = develop::look_gpu::cpu_only(|| session.render_region(&s, r).expect("exact base"));
                let (d, at) = worst(&full, &crop, r);
                eprintln!("{name}\t{label}\t{r:?}\tmargin {margin}\tmax {d} codes\t(at {at} px from the crop edge)");
                if d > tolerance(label) {
                    bad.push(format!("{name} {label} {r:?}: {d} codes at {at} px from the edge"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "crops differ from the whole image:\n{}", bad.join("\n"));
}

/// The wide-gamut crop (EDR display) against the same crop of the wide whole image.
#[test]
fn wide_region_equals_crop_of_whole_image() {
    let files = files();
    let Some(path) = files.first() else { return };
    let mut session = Session::open(path).expect("open");
    let size = session.size();
    let mut bad = Vec::new();
    for (label, s) in cases() {
        let Ok(Some(full)) = develop::look_gpu::cpu_only(|| session.render_full_wide(&s, true)) else { continue };
        if [full.width, full.height] != size {
            continue;
        }
        for r in regions(size) {
            let Ok(Some(crop)) = develop::look_gpu::cpu_only(|| session.render_region_wide(&s, r)) else { continue };
            let mut d = 0f32;
            for y in 0..r[3] {
                for x in 0..r[2] * 3 {
                    let a = full.data[((r[1] + y) * full.width + r[0]) * 3 + x];
                    let b = crop.data[(y * crop.width) * 3 + x];
                    d = d.max((a - b).abs());
                }
            }
            let codes = d * 65535.0;
            eprintln!("wide\t{label}\t{r:?}\tmax {codes:.1} codes");
            // floats without the 16-bit rounding: the drift of the running sums shows (at the far image corner)
            if codes > (3 * tolerance(label)) as f32 + 0.5 {
                bad.push(format!("{label} {r:?}: {codes:.1} codes"));
            }
        }
    }
    assert!(bad.is_empty(), "wide crops differ from the whole image:\n{}", bad.join("\n"));
}

/// Time of a crop while a slider is dragged (clarity, sharpening): the 1:1 view of a large window, ten slider steps.
/// Prints only (`--nocapture`).
#[test]
fn drag_timing() {
    let files = files();
    let Some(path) = files.first() else { return };
    let mut session = Session::open(path).expect("open");
    let size = session.size();
    let r = [size[0] / 2 - 1100, size[1] / 2 - 700, 2200, 1400];
    for (label, set) in [("clarity", (|s: &mut Settings, v: f32| s.clarity = v) as fn(&mut Settings, f32)), ("texture", |s, v| s.raw.texture = v), ("sharpen", |s, v| s.sharpen = v)] {
        let mut s = Settings { process: develop::process::CURRENT, ..Settings::default() };
        set(&mut s, 0.3);
        // warm up: base, statistics, caches
        session.render_full(&s).expect("exact base");
        session.render_region(&s, r).expect("exact base");
        let t = Instant::now();
        for k in 0..10 {
            set(&mut s, 0.3 + 0.05 * k as f32);
            session.render_region(&s, r).expect("exact base");
        }
        eprintln!("drag {label}: {:.0} ms per step, margin {} px", t.elapsed().as_secs_f64() * 100.0, develop::region::margin(&s, size));
    }
}
