//! "Haut glätten" in a mask: written only when used (version 4), acts only inside the mask, a crop with margin
//! matches the whole image, the GPU path gives the processor's result.
use masks::*;

/// Synthetic skin: a skin tone with pores (single pixels) and blotches, a darker band (an edge) on the right.
fn skin(w: usize, h: usize) -> Vec<f32> {
    (0..w * h)
        .flat_map(|i| {
            let (x, y) = (i % w, i / w);
            let mut n = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            n ^= n >> 31;
            let pore = 0.06 * ((n % 2001) as f32 / 1000.0 - 1.0);
            let blotch = 0.1 * ((x as f32 * 0.35).sin() * (y as f32 * 0.29).cos());
            let edge = if x > w * 3 / 4 { -2.0 } else { 0.0 };
            let g = (pore + blotch + edge).exp2();
            [0.42 * g, 0.27 * g, 0.20 * g]
        })
        .collect()
}

fn radial() -> Mask {
    Mask::Radial { center: [0.45, 0.5], radii: [0.3, 0.35], angle: 0.0, feather: 0.4 }
}

fn smoothing(smooth: f32, pores: f32) -> Adjustments {
    Adjustments { skin_smooth: smooth, skin_pores: pores, ..Default::default() }
}

#[test]
fn written_only_when_used_and_version_4() {
    let mut d = Document { version: 2, layers: vec![Layer::new(radial(), Adjustments { exposure: 0.3, ..Default::default() })] };
    d.settle_version();
    let j = d.to_json().unwrap();
    assert!(!j.contains("skin"), "{j}");
    d.layers[0].adjustments.skin_smooth = 0.5;
    assert!(d.validate().is_err(), "needs version 4");
    d.settle_version();
    assert_eq!(d.version, 4);
    let j = d.to_json().unwrap();
    assert!(j.contains("\"skin_smooth\"") && !j.contains("skin_pores"), "{j}");
    assert_eq!(Document::from_json(&j).unwrap(), d);
    d.layers[0].adjustments.skin_pores = 1.5;
    assert!(d.validate().is_err(), "out of range");
}

#[test]
fn acts_only_inside_the_mask_and_keeps_the_hue() {
    let (w, h) = (240, 160);
    let data = skin(w, h);
    let image = Image::new(w, h, &data).unwrap();
    let d = Document { version: 4, layers: vec![Layer::new(radial(), smoothing(1.0, 0.0))] };
    let out = apply(image, &d).unwrap();
    let weights = rasterize(image, &radial()).unwrap();
    let mut changed = 0;
    for i in 0..w * h {
        let (p, q) = (&data[i * 3..i * 3 + 3], &out[i * 3..i * 3 + 3]);
        if weights[i] == 0.0 {
            assert_eq!(p, q, "outside the mask at {i}");
        } else if p != q {
            changed += 1;
            let g = q[0] / p[0];
            assert!((q[1] / p[1] - g).abs() < 1e-4 && (q[2] / p[2] - g).abs() < 1e-4, "hue at {i}");
        }
    }
    assert!(changed > 1000, "{changed}");
    // strength 0 or switched off: the picture as it was
    let off = Document { version: 4, layers: vec![Layer { amount: 0.0, ..Layer::new(radial(), smoothing(1.0, 0.0)) }] };
    assert_eq!(apply(image, &off).unwrap(), data);
}

#[test]
fn with_other_sliders_the_skin_step_comes_first() {
    let (w, h) = (160, 120);
    let data = skin(w, h);
    let image = Image::new(w, h, &data).unwrap();
    let both = Document { version: 4, layers: vec![Layer::new(radial(), Adjustments { exposure: 0.5, ..smoothing(0.7, 0.3) })] };
    let two = Document {
        version: 4,
        layers: vec![Layer::new(radial(), smoothing(0.7, 0.3)), Layer::new(radial(), Adjustments { exposure: 0.5, ..Default::default() })],
    };
    let a = apply(image, &both).unwrap();
    let b = apply(image, &two).unwrap();
    assert_eq!(a, b);
}

#[test]
fn crop_with_margin_matches_whole_image() {
    let (w, h) = (300, 200);
    let data = skin(w, h);
    let d = Document { version: 4, layers: vec![Layer::new(radial(), smoothing(0.8, 0.5))] };
    let whole = apply(Image::new(w, h, &data).unwrap(), &d).unwrap();
    let m = margin(&d, [w, h]);
    assert!(m >= 6, "{m}");
    let (x, y, cw, ch) = (110usize, 70usize, 60usize, 50usize);
    let (x0, y0) = (x - m, y - m);
    let (ew, eh) = (cw + 2 * m, ch + 2 * m);
    let crop: Vec<f32> = (y0..y0 + eh).flat_map(|yy| data[(yy * w + x0) * 3..(yy * w + x0 + ew) * 3].to_vec()).collect();
    let view = View { full: [w, h], offset: [x0, y0] };
    let part = apply_view(Image::new(ew, eh, &crop).unwrap(), &d, view).unwrap();
    for yy in 0..ch {
        for xx in 0..cw {
            for c in 0..3 {
                let a = whole[((y + yy) * w + x + xx) * 3 + c];
                let b = part[((m + yy) * ew + m + xx) * 3 + c];
                assert!((a - b).abs() < 1e-5, "{a} {b} at {xx},{yy}");
            }
        }
    }
}

#[test]
fn gpu_path_matches_the_processor() {
    // the skin step itself runs on the processor in both paths; the rest of the layer on the GPU when there is one
    let (w, h) = (200, 140);
    let data = skin(w, h);
    let image = Image::new(w, h, &data).unwrap();
    for a in [smoothing(0.6, 0.4), Adjustments { exposure: 0.4, clarity: 0.2, ..smoothing(0.6, 0.4) }] {
        let d = Document { version: 4, layers: vec![Layer { amount: 0.8, ..Layer::new(radial(), a) }] };
        let cpu = apply(image, &d).unwrap();
        let auto = gpu::apply_auto(image, &d).unwrap();
        let max = cpu.iter().zip(&auto).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        println!("GPU/CPU with Haut glätten: max {max:.7}");
        assert!(max < 2e-4, "{max}");
    }
}

/// Evidence (not a check): writes before / after side by side at 100 % as a PPM to `GRAINEO_SKIN_EVIDENCE`:
/// synthetic skin with pores, blotches, an "eye" and a "brow" (strong edges), a radial mask around the "face".
/// Columns: before, Glätten 0.6 / Poren 0.6, Glätten 1 / Poren 0, the mask.
#[test]
#[ignore = "writes evidence images"]
fn evidence() {
    let Ok(path) = std::env::var("GRAINEO_SKIN_EVIDENCE") else { return };
    let (w, h) = (360usize, 300usize);
    let mut data = skin(w, h);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32, y as f32);
            let eye = ((fx - 140.0) / 28.0).powi(2) + ((fy - 120.0) / 12.0).powi(2) < 1.0;
            let iris = ((fx - 140.0) / 9.0).powi(2) + ((fy - 120.0) / 9.0).powi(2) < 1.0;
            let brow = (fy - 92.0 + 0.004 * (fx - 140.0).powi(2)).abs() < 4.0 && (fx - 140.0).abs() < 38.0;
            let f: f32 = if iris { 0.05 } else if eye { 0.9 } else if brow { 0.12 } else { 1.0 };
            let edge_free = x <= w * 3 / 4;
            if f != 1.0 && edge_free {
                for c in 0..3 {
                    data[(y * w + x) * 3 + c] *= f;
                }
            }
        }
    }
    let image = Image::new(w, h, &data).unwrap();
    let mask = Mask::Radial { center: [0.42, 0.5], radii: [0.33, 0.42], angle: 0.0, feather: 0.3 };
    let run = |s: f32, p: f32| apply(image, &Document { version: 4, layers: vec![Layer::new(mask.clone(), smoothing(s, p))] }).unwrap();
    let a = run(0.6, 0.6);
    let b = run(1.0, 0.0);
    let m: Vec<f32> = rasterize(image, &mask).unwrap().iter().flat_map(|v| [*v; 3]).collect();
    let enc = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        let e = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        (e * 255.0).round() as u8
    };
    let gap = 6;
    let tw = 4 * w + 3 * gap;
    let mut out = format!("P6 {tw} {h} 255\n").into_bytes();
    for y in 0..h {
        for (k, img) in [&data, &a, &b, &m].into_iter().enumerate() {
            if k > 0 {
                out.extend(std::iter::repeat_n(255u8, gap * 3));
            }
            out.extend(img[y * w * 3..(y + 1) * w * 3].iter().map(|v| enc(*v)));
        }
    }
    std::fs::write(&path, out).unwrap();
}
