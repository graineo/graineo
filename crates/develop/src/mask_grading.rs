//! Colour grading of mask layers in process 3: the global kernel ([`crate::color_balance::Grade`]) with the wheel
//! values of the layer, handed to `masks` as a 3D table (`masks` cannot depend on this crate). A layer at full strength
//! then tints exactly as the global colour grading with the same values. Processes 1 and 2 keep the offsets of
//! `masks` (no tables).
//!
//! Mapping of the layer sliders: wheels shadows, midtones, highlights and global as the global wheels, "Balance" as
//! the global balance, "Übergang" as the transition, luminance per wheel as the brilliance of its range (luminance of
//! the global wheel: added to all three ranges).
use crate::color_balance::Grade;
use crate::Settings;
use std::sync::{Arc, Mutex};

/// Settings of the global grading that equal the grading of mask layer `a` (process 3).
pub fn settings(a: &masks::Adjustments) -> Settings {
    let mut s = Settings { process: crate::process::CURRENT, ..Settings::default() };
    s.grade_shadows = a.grade_shadows;
    s.grade_midtones = a.grade_midtones;
    s.grade_highlights = a.grade_highlights;
    s.grade_global = a.grade_global;
    s.grade_balance = a.grade_balance;
    s.grade_fine.transition = a.grade_blending;
    let l = a.grade_luminance;
    s.grade_fine.brilliance = std::array::from_fn(|k| (l[k] + l[3]).clamp(-1.0, 1.0));
    s
}

/// The grading values of a layer (key of the cache).
fn key(a: &masks::Adjustments) -> [f32; 15] {
    let mut k = [0f32; 15];
    for (i, g) in [a.grade_shadows, a.grade_midtones, a.grade_highlights, a.grade_global].iter().enumerate() {
        k[i * 2..i * 2 + 2].copy_from_slice(g);
    }
    k[8] = a.grade_balance;
    k[9] = a.grade_blending;
    k[10..14].copy_from_slice(&a.grade_luminance);
    k[14] = 1.0;
    k
}

/// Recently built tables: a slider drag changes one layer, the others are reused.
static CACHE: Mutex<Vec<([f32; 15], Option<Arc<masks::GradeTable>>)>> = Mutex::new(Vec::new());
const CACHE_MAX: usize = 8;

/// Table of one layer, `None` when its grading is neutral.
pub fn table(a: &masks::Adjustments) -> Option<Arc<masks::GradeTable>> {
    let k = key(a);
    if let Some(hit) = CACHE.lock().ok().and_then(|c| c.iter().find(|e| e.0 == k).map(|e| e.1.clone())) {
        return hit;
    }
    let t = Grade::new(&settings(a)).and_then(|g| {
        let (n, lut) = g.table();
        masks::GradeTable::new(n, lut.iter().flatten().copied().collect()).map(Arc::new)
    });
    if let Ok(mut c) = CACHE.lock() {
        if c.len() >= CACHE_MAX {
            c.remove(0);
        }
        c.push((k, t.clone()));
    }
    t
}

/// Tables of all layers of the local adjustments of `s` (empty before process 3: the layers keep their offsets).
pub fn tables(s: &Settings, doc: &masks::Document) -> Vec<Option<Arc<masks::GradeTable>>> {
    if s.process < crate::process::V18 {
        return Vec::new();
    }
    doc.layers.iter().map(|l| if l.active() { table(&l.adjustments) } else { None }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color_checker::{de00, lab_from_linear_srgb};
    use graineo_color::{srgb_decode, srgb_encode};

    /// Grey ramp and colour patches (linear sRGB).
    fn chart() -> Vec<f32> {
        let mut v = Vec::new();
        for i in 0..32 {
            v.extend([srgb_decode(i as f32 / 31.0); 3]);
        }
        for p in [[0.6, 0.3, 0.2], [0.2, 0.5, 0.25], [0.15, 0.25, 0.7], [0.8, 0.7, 0.15], [0.45, 0.35, 0.3], [0.05, 0.1, 0.12], [0.9, 0.85, 0.8], [0.3, 0.1, 0.4]] {
            v.extend(p.map(|c: f32| srgb_decode(c)));
        }
        v
    }

    fn graded_layer() -> masks::Adjustments {
        masks::Adjustments {
            grade_shadows: [220.0, 0.6],
            grade_midtones: [40.0, 0.4],
            grade_highlights: [60.0, 0.5],
            grade_global: [300.0, 0.3],
            grade_balance: 0.2,
            grade_blending: -0.3,
            ..Default::default()
        }
    }

    /// A layer covering the whole picture (weight 1 everywhere).
    fn doc(a: masks::Adjustments) -> masks::Document {
        let l = masks::Layer::new(masks::Mask::Linear { start: [0.0, -2.0], end: [0.0, -1.0] }, a);
        masks::Document { version: 4, layers: vec![l] }
    }

    fn max_de(a: &[f32], b: &[f32]) -> f64 {
        a.chunks(3)
            .zip(b.chunks(3))
            .map(|(x, y)| de00(lab_from_linear_srgb([x[0], x[1], x[2]].map(f64::from)), lab_from_linear_srgb([y[0], y[1], y[2]].map(f64::from))))
            .fold(0.0, f64::max)
    }

    /// Process 3: a mask at full strength grades as the global colour grading with the same values, on the processor
    /// and on the GPU; luminance per wheel = brilliance of its range.
    #[test]
    fn full_mask_grades_as_global() {
        let data = chart();
        let w = data.len() / 3;
        for lum in [[0.0; 4], [0.3, -0.2, 0.4, 0.1]] {
            let a = masks::Adjustments { grade_luminance: lum, ..graded_layer() };
            let d = doc(a.clone());
            let img = masks::Image::new(w, 1, &data).unwrap();
            let weights = masks::rasterize(img, &d.layers[0].mask).unwrap();
            assert!(weights.iter().all(|v| *v == 1.0), "{weights:?}");
            let s = Settings { process: crate::process::CURRENT, ..Settings::default() };
            let tables = tables(&s, &d);
            let view = masks::View::whole(&img);
            let cpu = masks::apply_view_graded(img, &d, view, &tables).unwrap();
            let g = Grade::new(&settings(&a)).unwrap();
            let global: Vec<f32> = data.chunks(3).flat_map(|p| g.apply([p[0], p[1], p[2]].map(srgb_encode)).map(srgb_decode)).collect();
            let de = max_de(&cpu, &global);
            assert!(de <= 1.0, "ΔE00 {de}");
            // the grading changed the picture
            assert!(max_de(&cpu, &data) > 3.0);
            eprintln!("luminance {lum:?}: ΔE00 mask vs global {de:.5}");
            if let Ok(Some(gpu)) = masks::gpu::apply_view_graded(img, &d, view, &tables) {
                let diff = cpu.iter().zip(&gpu).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
                assert!(diff <= 5e-4, "CPU vs GPU {diff}");
                eprintln!("CPU vs GPU {diff:.2e}");
            }
        }
    }

    /// Time of a graded layer on a 2.8 MP picture, offsets (process 2) against the table (process 3), processor and
    /// GPU: `cargo test --release -p develop mask_grading_timing -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn mask_grading_timing() {
        let (w, h) = (2048usize, 1366usize);
        let data: Vec<f32> = (0..w * h * 3).map(|i| srgb_decode(((i * 7919) % 1000) as f32 / 1000.0)).collect();
        let a = masks::Adjustments { grade_luminance: [0.2, 0.0, -0.1, 0.0], ..graded_layer() };
        let d = masks::Document { version: 4, layers: vec![masks::Layer::new(masks::Mask::Radial { center: [0.5, 0.5], radii: [0.4, 0.3], angle: 0.0, feather: 0.5 }, a)] };
        let img = masks::Image::new(w, h, &data).unwrap();
        let view = masks::View::whole(&img);
        let best = |f: &dyn Fn()| (0..5).map(|_| { let t = sysdirs::clock::Instant::now(); f(); t.elapsed().as_secs_f64() * 1e3 }).fold(f64::MAX, f64::min);
        let p3 = Settings { process: crate::process::CURRENT, ..Settings::default() };
        CACHE.lock().unwrap().clear();
        let t = sysdirs::clock::Instant::now();
        let tables = tables(&p3, &d);
        eprintln!("table build (65³): {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
        eprintln!("CPU p2 {:.1} ms, p3 {:.1} ms", best(&|| { masks::apply_view(img, &d, view).unwrap(); }), best(&|| { masks::apply_view_graded(img, &d, view, &tables).unwrap(); }));
        if masks::gpu::apply_view(img, &d, view).ok().flatten().is_some() {
            eprintln!("GPU p2 {:.1} ms, p3 {:.1} ms", best(&|| { masks::gpu::apply_view(img, &d, view).unwrap(); }), best(&|| { masks::gpu::apply_view_graded(img, &d, view, &tables).unwrap(); }));
        }
    }

    /// Processes 1 and 2 get no tables: the layer keeps its offsets.
    #[test]
    fn older_processes_keep_offsets() {
        let d = doc(graded_layer());
        for p in [crate::process::LEGACY, crate::process::MODERN] {
            let s = Settings { process: p, ..Settings::default() };
            assert!(tables(&s, &d).is_empty());
        }
        let s = Settings { process: crate::process::CURRENT, ..Settings::default() };
        assert!(tables(&s, &d)[0].is_some());
        assert!(tables(&s, &doc(masks::Adjustments { exposure: 0.5, ..Default::default() }))[0].is_none());
    }
}
