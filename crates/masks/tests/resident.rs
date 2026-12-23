//! The local adjustments on the card, on the image that stays there (`masks::resident`), against the processor
//! (`masks::apply_view_graded` on linear light, samples no layer changed keep their 16-bit value: what
//! `develop::local::apply_view` does). The card works to within the rounding of its `pow` and sums: a few steps of 16 bit
//! at most, and almost every sample within one. Every test builds the kernels first and fails when the driver rejects
//! them; without a card it prints "skipped" (the equivalence script counts that as a failure).
use masks::resident::{self, Refused};
use masks::*;

const W: usize = 160;
const H: usize = 120;

fn to_linear(v: u16) -> f32 {
    let v = v as f32 / 65535.0;
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn to_srgb16(v: f32) -> u16 {
    let v = v.max(0.0);
    let s = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s.clamp(0.0, 1.0) * 65535.0).round() as u16
}

/// A picture with gradients, a noisy patch, pure black, pure white and saturated colours.
fn picture(w: usize, h: usize) -> Vec<u16> {
    let mut out = Vec::with_capacity(w * h * 3);
    let mut seed = 12345u32;
    let mut rnd = move || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 16) as f32 / 65535.0
    };
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let mut px = [u * 0.9 + 0.05, (1.0 - v) * 0.8 + 0.1 * u, (u * v).sqrt()];
            if x > w / 2 && y < h / 3 {
                px = px.map(|c| c + (rnd() - 0.5) * 0.15);
            }
            if y > h * 4 / 5 {
                px = [if x % 16 < 8 { 1.0 } else { 0.0 }, (x % 5) as f32 / 4.0, 0.9 - u];
            }
            out.extend(px.map(|c| (c.clamp(0.0, 1.0) * 65535.0) as u16));
        }
    }
    out
}

fn upload(dev: &'static pools::GpuDevice, w: usize, h: usize, data: &[u16]) -> pools::GpuImage {
    let img = pools::GpuImage::new(dev, w as u32, h as u32, 3, pools::GpuFormat::U16, 0).expect("image on the card");
    let mut bytes = bytemuck::cast_slice::<u16, u8>(data).to_vec();
    bytes.resize(bytes.len().div_ceil(4) * 4, 0);
    dev.queue.write_buffer(&img.buffer, 0, &bytes);
    img
}

fn download(dev: &'static pools::GpuDevice, img: &pools::GpuImage) -> Vec<u16> {
    let bytes = img.read_back(dev).wait(dev, pools::gpu_stage::PATIENCE).expect("read back");
    bytemuck::pod_collect_to_vec::<u8, u16>(&bytes[..img.pixels() * 6])
}

/// The processor's result: `apply_view_graded` on linear light, encoded only where a sample changed.
fn reference(data: &[u16], w: usize, h: usize, doc: &Document, view: View, tables: &GradeTables) -> Vec<u16> {
    let lin: Vec<f32> = data.iter().map(|&v| to_linear(v)).collect();
    let out = apply_view_graded(Image::new(w, h, &lin).unwrap(), doc, view, tables).unwrap();
    data.iter().zip(lin.iter().zip(&out)).map(|(&orig, (&before, &after))| if after.to_bits() != before.to_bits() { to_srgb16(after) } else { orig }).collect()
}

struct Diff {
    max: u32,
    over_one: usize,
    rmse: f64,
    changed: usize,
}

fn diff(a: &[u16], b: &[u16], original: &[u16]) -> Diff {
    let mut d = Diff { max: 0, over_one: 0, rmse: 0.0, changed: 0 };
    for ((&x, &y), &o) in a.iter().zip(b).zip(original) {
        let e = (x as i32 - y as i32).unsigned_abs();
        d.max = d.max.max(e);
        d.over_one += (e > 1) as usize;
        d.rmse += (e as f64).powi(2);
        d.changed += (x != o) as usize;
    }
    d.rmse = (d.rmse / a.len() as f64).sqrt();
    d
}

/// One test at a time: the store of kept weights and its counters ([`resident::stats`], [`resident::clear`]) belong to
/// the whole program, so a test that counts hits and misses must not run beside another one that fills the store.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn card() -> Option<&'static pools::GpuDevice> {
    if !resident::card_for_test() {
        eprintln!("masks resident: no graphics card, skipped");
        return None;
    }
    pools::shared_gpu().ok()
}

/// Runs the card path and the processor on `doc`, prints the numbers and returns the difference.
fn compare(name: &str, doc: &Document, view: Option<View>, tables: &GradeTables) -> Diff {
    compare_on(name, doc, view, tables, W, H)
}

fn compare_on(name: &str, doc: &Document, view: Option<View>, tables: &GradeTables, w: usize, h: usize) -> Diff {
    let dev = card().expect("a card (checked by the caller)");
    let data = picture(w, h);
    let view = view.unwrap_or(View { full: [w, h], offset: [0, 0] });
    let want = reference(&data, w, h, doc, view, tables);
    let input = upload(dev, w, h, &data);
    let out = resident::apply(&input, doc, view, tables).unwrap_or_else(|e| panic!("{name}: card path refused: {e:?}"));
    let got = download(dev, &out);
    // the input stays as it was (the output stage keeps it for the next change of the look)
    assert_eq!(download(dev, &input), data, "{name}: input changed");
    let d = diff(&got, &want, &data);
    println!("{name}: {w}x{h}, {} samples changed, max {} steps of 16 bit, {} over one step, rmse {:.4}", d.changed, d.max, d.over_one, d.rmse);
    d
}

fn adj(exposure: f32, contrast: f32, saturation: f32) -> Adjustments {
    Adjustments { exposure, contrast, saturation, ..Default::default() }
}

fn layer(mask: Mask, a: Adjustments) -> Layer {
    Layer::new(mask, a)
}

fn brush(points: &[[f32; 2]], radius: f32, hardness: f32) -> Mask {
    Mask::Brush { points: points.to_vec(), radius, hardness, flow: 0.8, density: 1.0, auto: None }
}

fn radial(c: [f32; 2], r: [f32; 2]) -> Mask {
    Mask::Radial { center: c, radii: r, angle: 0.3, feather: 0.4 }
}

fn doc(layers: Vec<Layer>) -> Document {
    Document { version: 4, layers }
}

fn assert_close(name: &str, d: &Diff) {
    // the rounding of the card adds up over layers: the 48-layer document reaches 11 steps in a few samples (lavapipe)
    let most = if name.starts_with("48") { 16 } else { 6 };
    assert!(d.max <= most, "{name}: {} steps", d.max);
    assert!(d.over_one * 200 < d.changed.max(1000), "{name}: {} of {} samples differ by more than one step", d.over_one, d.changed);
    assert!(d.rmse < 0.6, "{name}: rmse {}", d.rmse);
}

#[test]
fn every_kind_of_mask_and_blend() {
    let _serial = serial();
    if card().is_none() {
        return;
    }
    let stroke: Vec<[f32; 2]> = (0..40).map(|i| [0.15 + i as f32 * 0.01, 0.3 + (i as f32 * 0.2).sin() * 0.1]).collect();
    let id = masks::raster::remember(std::sync::Arc::new(masks::RasterData { width: 64, height: 48, data: (0..64 * 48).map(|i| if (i % 64 + i / 64) % 20 < 12 { 255 } else { 0 }).collect() }));
    let leaf = Mask::Raster { raster: id, source: RasterSource::Painted, feather: 0.0, range: None, edge: 0.0 };
    let combine = |op, l: Mask, r: Mask| Mask::Combine { operation: op, left: Box::new(l), right: Box::new(r) };
    let layers = vec![
        layer(brush(&stroke, 0.08, 0.5), adj(0.5, 0.2, 0.1)),
        layer(Mask::Linear { start: [0.2, 0.1], end: [0.8, 0.9] }, adj(-0.4, 0.0, -0.2)),
        layer(radial([0.5, 0.5], [0.4, 0.25]), adj(0.3, 0.3, 0.2)),
        layer(Mask::Luminance { low: 0.1, high: 0.6, feather: 0.2 }, adj(0.4, 0.0, 0.0)),
        layer(Mask::Color { reference: [0.6, 0.2, 0.1], radius: 0.4, feather: 0.2 }, Adjustments { temperature: 0.4, tint: -0.2, ..adj(0.0, 0.0, 0.3) }),
        layer(Mask::ColorRange { samples: vec![[0.2, 0.25, 0.1], [0.5, 0.4, 0.3]], radius: 0.1, feather: 0.1 }, adj(0.2, 0.1, 0.4)),
        layer(combine(Operation::Add, radial([0.3, 0.3], [0.2, 0.2]), radial([0.7, 0.6], [0.2, 0.3])), adj(0.2, 0.2, 0.0)),
        layer(combine(Operation::Subtract, Mask::Linear { start: [0.0, 0.5], end: [1.0, 0.5] }, radial([0.5, 0.5], [0.2, 0.2])), adj(-0.3, 0.1, 0.1)),
        layer(combine(Operation::Intersect, Mask::Luminance { low: 0.0, high: 0.8, feather: 0.1 }, radial([0.5, 0.5], [0.5, 0.4])), adj(0.25, -0.2, 0.2)),
        layer(Mask::Invert { mask: Box::new(radial([0.5, 0.5], [0.3, 0.3])) }, adj(-0.2, 0.0, -0.1)),
        layer(leaf, adj(0.3, 0.0, 0.2)),
        layer(Mask::Brush { points: vec![[0.5, 0.4], [0.55, 0.45]], radius: 0.2, hardness: 0.3, flow: 1.0, density: 1.0, auto: Some(AutoMask { reference: [0.4, 0.35, 0.3], tolerance: 0.5 }) }, adj(0.3, 0.0, 0.0)),
    ];
    let d = compare("every kind of mask and blend", &doc(layers), None, &[]);
    assert_close("every kind", &d);
}

#[test]
fn layers_with_spatial_filters_among_point_layers() {
    let _serial = serial();
    if card().is_none() {
        return;
    }
    let sp = |clarity, texture, sharpness, nr| Adjustments { clarity, texture, sharpness, noise_reduction: nr, ..Default::default() };
    let layers = vec![
        layer(radial([0.5, 0.5], [0.5, 0.4]), adj(0.2, 0.1, 0.0)),
        layer(Mask::Linear { start: [0.0, 0.0], end: [1.0, 1.0] }, sp(0.5, 0.0, 0.0, 0.0)),
        layer(radial([0.3, 0.4], [0.3, 0.3]), adj(0.3, 0.0, 0.1)),
        layer(radial([0.6, 0.5], [0.4, 0.3]), Adjustments { exposure: 0.2, ..sp(0.0, 0.6, 0.3, 0.4) }),
        // a layer that reads the picture after a spatial filter
        layer(Mask::Luminance { low: 0.2, high: 0.9, feather: 0.2 }, Adjustments { exposure: -0.3, ..sp(0.3, 0.3, 0.0, 0.0) }),
        layer(radial([0.5, 0.3], [0.5, 0.2]), adj(-0.2, 0.2, 0.1)),
    ];
    let d = compare("spatial filters among point layers", &doc(layers), None, &[]);
    assert_close("spatial", &d);
}

#[test]
fn sliders_of_version_4_curve_grading_table() {
    let _serial = serial();
    if card().is_none() {
        return;
    }
    let tone = Adjustments { whites: 0.4, blacks: -0.3, dehaze: 0.3, exposure: 0.1, shadows: 0.3, highlights: -0.3, ..Default::default() };
    let curve = Adjustments { curve: vec![[0.0, 0.0], [0.3, 0.2], [0.7, 0.8], [1.0, 1.0]], saturation: 0.1, ..Default::default() };
    let wheels = Adjustments { grade_shadows: [220.0, 0.6], grade_midtones: [40.0, 0.4], grade_highlights: [60.0, 0.5], grade_balance: 0.2, grade_blending: 0.3, grade_luminance: [0.2, 0.0, -0.1, 0.1], ..Default::default() };
    let wheel_with_table = Adjustments { grade_global: [10.0, 0.5], ..Default::default() };
    // a table that darkens blue and lifts red a little (an arbitrary smooth map of the encoded cube)
    let n = 9usize;
    let mut data = Vec::new();
    for r in 0..n {
        for g in 0..n {
            for b in 0..n {
                let (r, g, b) = (r as f32 / (n - 1) as f32, g as f32 / (n - 1) as f32, b as f32 / (n - 1) as f32);
                data.extend([r * 0.95 + 0.04 * g, g, b * 0.9 + 0.02]);
            }
        }
    }
    let table = std::sync::Arc::new(GradeTable::new(n, data).unwrap());
    let layers = vec![
        layer(radial([0.5, 0.5], [0.5, 0.5]), tone),
        layer(Mask::Linear { start: [0.0, 0.2], end: [1.0, 0.8] }, curve),
        layer(radial([0.4, 0.5], [0.4, 0.4]), wheels),
        layer(radial([0.6, 0.4], [0.4, 0.4]), wheel_with_table),
    ];
    let tables: Vec<Option<std::sync::Arc<GradeTable>>> = vec![None, None, None, Some(table)];
    let d = compare("sliders of version 4, curve, grading, table", &doc(layers), None, &tables);
    assert_close("version 4", &d);
}

#[test]
fn strength_switched_off_and_neutral_layers() {
    let _serial = serial();
    if card().is_none() {
        return;
    }
    let mut half = layer(radial([0.5, 0.5], [0.5, 0.5]), adj(0.6, 0.2, 0.2));
    half.amount = 0.5;
    let mut off = layer(radial([0.4, 0.4], [0.5, 0.5]), adj(1.0, 0.0, 0.0));
    off.enabled = false;
    let mut zero = layer(radial([0.4, 0.4], [0.5, 0.5]), adj(1.0, 0.0, 0.0));
    zero.amount = 0.0;
    let neutral = layer(radial([0.4, 0.4], [0.5, 0.5]), Adjustments::default());
    let mut refined = layer(radial([0.5, 0.5], [0.3, 0.3]), adj(0.4, 0.0, 0.0));
    refined.refine = 0.5;
    let d = compare("strength, off, neutral, refined edge", &doc(vec![half, off, zero, neutral, refined]), None, &[]);
    assert_close("strength", &d);
}

#[test]
fn a_crop_of_a_larger_image() {
    let _serial = serial();
    if card().is_none() {
        return;
    }
    let layers = vec![
        layer(radial([0.5, 0.5], [0.3, 0.3]), adj(0.4, 0.2, 0.1)),
        layer(Mask::Linear { start: [0.0, 0.0], end: [1.0, 0.0] }, Adjustments { clarity: 0.4, exposure: 0.1, ..Default::default() }),
        layer(Mask::Luminance { low: 0.1, high: 0.7, feather: 0.2 }, adj(-0.3, 0.0, 0.0)),
    ];
    let view = View { full: [640, 480], offset: [240, 180] };
    let d = compare("a crop of a larger image", &doc(layers), Some(view), &[]);
    assert_close("crop", &d);
}

#[test]
fn one_five_fifteen_and_the_most_layers() {
    let _serial = serial();
    if card().is_none() {
        return;
    }
    let make = |n: usize| -> Document {
        doc((0..n)
            .map(|i| {
                let f = i as f32 / n.max(1) as f32;
                let a = if i % 7 == 3 { Adjustments { clarity: 0.3, exposure: 0.1, ..Default::default() } } else { adj(0.15 - f * 0.3, f * 0.2, 0.1) };
                let mask = match i % 4 {
                    0 => radial([0.1 + f * 0.8, 0.5], [0.3, 0.3]),
                    1 => Mask::Linear { start: [f, 0.0], end: [1.0 - f, 1.0] },
                    2 => Mask::Luminance { low: f * 0.5, high: 0.5 + f * 0.5, feather: 0.2 },
                    _ => brush(&[[f, 0.4], [f + 0.1, 0.5], [f + 0.2, 0.4]], 0.1, 0.5),
                };
                layer(mask, a)
            })
            .collect())
    };
    for n in [1, 5, 15, resident::MAX_LAYERS] {
        let d = compare(&format!("{n} layers"), &make(n), None, &[]);
        assert_close(&format!("{n} layers"), &d);
    }
    // one more than the pages hold: the processor computes
    let dev = card().unwrap();
    let data = picture(W, H);
    let input = upload(dev, W, H, &data);
    match resident::apply(&input, &make(resident::MAX_LAYERS + 1), View { full: [W, H], offset: [0, 0] }, &[]) {
        Err(Refused::Cpu(_)) => {}
        other => panic!("expected the processor to be asked, got {:?}", other.map(|_| "an image")),
    }
}

#[test]
fn skin_smoothing_stays_on_the_processor() {
    let _serial = serial();
    let Some(dev) = card() else { return };
    let data = picture(W, H);
    let input = upload(dev, W, H, &data);
    let skin = doc(vec![layer(radial([0.5, 0.5], [0.4, 0.4]), Adjustments { skin_smooth: 0.5, exposure: 0.1, ..Default::default() })]);
    assert!(matches!(resident::apply(&input, &skin, View { full: [W, H], offset: [0, 0] }, &[]), Err(Refused::Cpu(_))));
}

/// Kept weights: a slider step uploads nothing (all hits), a changed mask uploads its own layer only, the picture is
/// the same whether the weights were kept or made anew.
#[test]
fn kept_weights_are_found_again_and_change_nothing() {
    let _serial = serial();
    let Some(dev) = card() else { return };
    resident::clear();
    let layers = vec![layer(radial([0.5, 0.5], [0.4, 0.4]), adj(0.3, 0.1, 0.0)), layer(Mask::Linear { start: [0.0, 0.0], end: [1.0, 1.0] }, adj(-0.2, 0.0, 0.1)), layer(brush(&[[0.3, 0.3], [0.5, 0.4]], 0.1, 0.5), adj(0.2, 0.0, 0.0))];
    let mut d = doc(layers);
    let data = picture(W, H);
    let view = View { full: [W, H], offset: [0, 0] };
    let input = upload(dev, W, H, &data);
    let first = download(dev, &resident::apply(&input, &d, view, &[]).unwrap());
    let s1 = resident::stats();
    let again = download(dev, &resident::apply(&input, &d, view, &[]).unwrap());
    let s2 = resident::stats();
    assert_eq!(first, again);
    assert_eq!(s2.misses, s1.misses, "kept weights are not made again");
    assert_eq!(s2.hits, s1.hits + 3);
    // a slider of one layer: no new weights
    d.layers[1].adjustments.exposure = 0.4;
    let slider = download(dev, &resident::apply(&input, &d, view, &[]).unwrap());
    let s3 = resident::stats();
    assert_eq!(s3.misses, s2.misses);
    assert_close("slider step on kept weights", &diff(&slider, &reference(&data, W, H, &d, view, &[]), &data));
    // the stroke grows by one point: its layer is made anew, the others are kept
    if let Mask::Brush { points, .. } = &mut d.layers[2].mask {
        points.push([0.6, 0.5]);
    }
    let grown = download(dev, &resident::apply(&input, &d, view, &[]).unwrap());
    let s4 = resident::stats();
    assert_eq!(s4.misses, s3.misses + 1);
    assert_close("grown stroke", &diff(&grown, &reference(&data, W, H, &d, view, &[]), &data));
    // memory pressure gives everything back (the owner is in the card's memory book)
    assert!(resident::stats().pages > 0);
    pools::gpu_ledger::relieve(pools::gpu_ledger::Relief::Critical);
    assert_eq!(resident::stats().pages, 0, "pressure empties the weight store");
    // and the next step makes the weights anew, with the same picture
    let after = download(dev, &resident::apply(&input, &d, view, &[]).unwrap());
    assert_eq!(after, grown);
}

/// Many layers with their own grading table: the tables share one buffer and each layer reads from its start. The start
/// was passed as an f32, which holds whole numbers only up to 2^24: from the 22nd table of 65^3 colours on it was
/// rounded and the table was read shifted by a channel.
#[test]
fn many_layers_with_grading_tables() {
    let _serial = serial();
    if card().is_none() {
        return;
    }
    let n = 65usize;
    let count = 25usize;
    let wheel = Adjustments { grade_global: [10.0, 0.5], ..Default::default() };
    let mut layers = Vec::new();
    let mut tables: Vec<Option<std::sync::Arc<GradeTable>>> = Vec::new();
    for i in 0..count {
        let k = i as f32 / count as f32;
        let mut data = Vec::with_capacity(n * n * n * 3);
        for r in 0..n {
            for g in 0..n {
                for b in 0..n {
                    let (r, g, b) = (r as f32 / (n - 1) as f32, g as f32 / (n - 1) as f32, b as f32 / (n - 1) as f32);
                    // every table is a different mild map of the cube, red, green and blue differ clearly
                    data.extend([r * (0.9 - 0.2 * k) + 0.1 * k * g, g * (0.8 + 0.2 * k) + 0.05 * b, b * (0.7 + 0.3 * k) + 0.1 * (1.0 - k) * r]);
                }
            }
        }
        tables.push(Some(std::sync::Arc::new(GradeTable::new(n, data).unwrap())));
        layers.push(layer(radial([0.5, 0.5], [0.9, 0.9]), wheel.clone()));
    }
    let d = compare("25 layers with their own 65^3 table", &doc(layers), None, &tables);
    assert_close("25 tables", &d);
}
