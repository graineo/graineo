//! Baseline timings of the Poisson healing on the CPU, depending on the size of the spot. Runs only with
//! `GRAINEO_MEASURE_IMAGE=<png>`. Prints `measure …` lines. With `GRAINEO_MEASURE_CROPS=<folder>` also writes 1:1 crops
//! of the healed spots of radius 200 and 400 with both solvers (`heal-r<r>-<solver>.png`) for a visual check.
use retouch::{compute, Image, Mask, Method, Options, Solver, Source};
use std::time::Instant;

#[test]
fn measure_heal() {
    let Some(p) = std::env::var_os("GRAINEO_MEASURE_IMAGE") else { return };
    let img = image::open(p).unwrap().to_rgb8();
    let (w, h) = (img.width() as usize, img.height() as usize);
    let data: Vec<f32> = img.as_raw().iter().map(|&v| (v as f32 / 255.0).powf(2.2)).collect();
    let image = Image::new(w, h, &data).unwrap();
    let runs: usize = std::env::var("GRAINEO_MEASURE_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
    for r in [10.0f32, 25.0, 50.0, 100.0, 200.0, 400.0] {
        for method in [Method::Heal, Method::Clone] {
            let mask = Mask::circle([w as f32 * 0.6, h as f32 * 0.55], r, 0.7).unwrap();
            let src = Source { dx: -(3.0 * r) as i32, dy: 0 };
            let mut t_all = Vec::new();
            let mut rep = None;
            for _ in 0..runs {
                let t = Instant::now();
                let patch = compute(image, &mask, src, Options { method, ..Options::default() }).unwrap();
                t_all.push(t.elapsed().as_secs_f64() * 1000.0);
                rep = Some(patch.report);
            }
            t_all.sort_by(f64::total_cmp);
            let rep = rep.unwrap();
            println!("measure heal r {r} px {:.0} method {method:?} median_ms {:.1} min_ms {:.1} iterations {} converged {}", std::f32::consts::PI * r * r, t_all[runs / 2], t_all[0], rep.iterations, rep.converged);
        }
    }
}

#[test]
fn crops_of_both_solvers() {
    let (Some(p), Some(out)) = (std::env::var_os("GRAINEO_MEASURE_IMAGE"), std::env::var_os("GRAINEO_MEASURE_CROPS")) else { return };
    let out = std::path::PathBuf::from(out);
    let img = image::open(p).unwrap().to_rgb8();
    let (w, h) = (img.width() as usize, img.height() as usize);
    let data: Vec<f32> = img.as_raw().iter().map(|&v| (v as f32 / 255.0).powf(2.2)).collect();
    let image = Image::new(w, h, &data).unwrap();
    for r in [200.0f32, 400.0] {
        let mask = Mask::circle([w as f32 * 0.6, h as f32 * 0.55], r, 0.7).unwrap();
        let src = Source { dx: -(3.0 * r) as i32, dy: 0 };
        let mut healed = Vec::new();
        for (name, solver) in [("multigrid", Solver::Multigrid), ("cg", Solver::ConjugateGradient)] {
            let patch = compute(image, &mask, src, Options { solver, max_iterations: 20000, ..Options::default() }).unwrap();
            let full = patch.apply(image).unwrap();
            let [x, y, pw, ph] = patch.bounds();
            let m = 60usize;
            let (x0, y0) = (x.saturating_sub(m), y.saturating_sub(m));
            let (cw, ch) = ((pw + 2 * m).min(w - x0), (ph + 2 * m).min(h - y0));
            let crop = image::RgbImage::from_fn(cw as u32, ch as u32, |cx, cy| {
                let i = ((y0 + cy as usize) * w + x0 + cx as usize) * 3;
                image::Rgb([0, 1, 2].map(|c| (full[i + c].max(0.0).powf(1.0 / 2.2) * 255.0).round().clamp(0.0, 255.0) as u8))
            });
            crop.save(out.join(format!("heal-r{r}-{name}.png"))).unwrap();
            println!("measure crop r {r} {name} iterations {} converged {}", patch.report.iterations, patch.report.converged);
            healed.push(patch.rgb().to_vec());
        }
        let diff = healed[0].iter().zip(&healed[1]).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        println!("measure crop r {r} max difference multigrid/cg {diff:e}");
    }
}
