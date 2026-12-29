use super::*;
use crate::settings::GrainKind;

const W: usize = 2400;
const PATCH: usize = 240;
const H: usize = 240;

/// Grey wedge from −7 to +2 EV around middle grey (0.18), ten patches of 240 px, as the analysis measured it.
fn wedge(w: usize, h: usize) -> Rgb16 {
    let mut img = Rgb16 { width: w, height: h, data: vec![0; w * h * 3] };
    for y in 0..h {
        for x in 0..w {
            let ev = -7.0 + (x * 10 / w) as f32;
            let v = (graineo_color::srgb_encode(0.18 * 2f32.powf(ev)) * 65535.0).round() as u16;
            img.data[(y * w + x) * 3..(y * w + x) * 3 + 3].fill(v);
        }
    }
    img
}

fn dup(i: &Rgb16) -> Rgb16 {
    Rgb16 { width: i.width, height: i.height, data: i.data.clone() }
}

fn film_grain(amount: f32, size: f32, model: &str) -> Settings {
    Settings { grain_kind: GrainKind::Film, grain_amount: amount, grain_size: size, grain_model_free: model.into(), ..Settings::default() }
}

fn lstar(v: u16) -> f32 {
    let y = graineo_color::srgb_decode(v as f32 / 65535.0);
    let f = if y > 216.0 / 24389.0 { y.cbrt() } else { (24389.0 / 27.0 * y + 16.0) / 116.0 };
    116.0 * f - 16.0
}

/// L* of the green channel of patch `k` (interior), row-major, with its width.
fn patch(img: &Rgb16, k: usize) -> (Vec<f32>, usize) {
    let (x0, x1) = (k * img.width / 10 + 20, (k + 1) * img.width / 10 - 20);
    let mut v = Vec::new();
    for y in 20..img.height - 20 {
        for x in x0..x1 {
            v.push(lstar(img.data[(y * img.width + x) * 3 + 1]));
        }
    }
    (v, x1 - x0)
}

fn sigma(v: &[f32]) -> f32 {
    let m = v.iter().sum::<f32>() / v.len() as f32;
    (v.iter().map(|x| (x - m) * (x - m)).sum::<f32>() / v.len() as f32).sqrt()
}

/// Share of the noise that stays after a 3 × 3 average: the larger, the coarser the grain.
fn coarseness(v: &[f32], w: usize) -> f32 {
    let h = v.len() / w;
    let mut avg = Vec::new();
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let mut s = 0.0;
            for dy in 0..3 {
                for dx in 0..3 {
                    s += v[(y + dy - 1) * w + x + dx - 1];
                }
            }
            avg.push(s / 9.0);
        }
    }
    sigma(&avg) / sigma(v)
}

fn available() -> bool {
    crate::film::film_available() && crate::film::data_dir().is_some()
}

fn sigmas(model: &str, amount: f32) -> (Vec<f32>, Vec<f32>) {
    let mut img = wedge(W, H);
    apply_rgb16(&mut img, &film_grain(amount, 1.0, model), Geo::full(W, H));
    let sg = (0..10).map(|k| sigma(&patch(&img, k).0)).collect();
    let co = (0..10).map(|k| { let (v, w) = patch(&img, k); coarseness(&v, w) }).collect();
    (sg, co)
}

/// The grain sits in the tones a print shows it: none in deep black, some in the middle.
#[test]
fn black_is_quiet_and_the_middle_grainy() {
    if !available() {
        return;
    }
    let (sg, _) = sigmas("", 0.6);
    eprintln!("sigma L* per EV (-7 … +2): {sg:.2?}");
    assert!(sg[0] < 0.3, "-7 EV: {}", sg[0]);
    let mid = sg[5..7].iter().cloned().fold(0.0, f32::max);
    assert!(mid > 1.0, "middle: {mid}");
    assert!(mid > 5.0 * sg[0]);
}

/// "Wie Film": coarser grain in the shadows than in the lights; "Gleichmäßig": the same size everywhere.
#[test]
fn grain_size_follows_the_tone_only_with_the_film_model() {
    if !available() {
        return;
    }
    let (_, film) = sigmas("", 0.8);
    let (_, even) = sigmas(crate::film::GRAIN_EVEN, 0.8);
    eprintln!("coarseness film {film:.2?}\ncoarseness even {even:.2?}");
    // patch 3 = −4 EV (shadow), patch 8 = +1 EV (light)
    assert!(film[3] > film[8] + 0.03, "film: {} vs {}", film[3], film[8]);
    assert!((even[3] - even[8]).abs() < 0.04, "even: {} vs {}", even[3], even[8]);
}

/// A crop at full resolution holds exactly the grain of the same place of the whole picture.
#[test]
fn crop_equals_the_whole_picture() {
    if !available() {
        return;
    }
    let s = film_grain(0.7, 1.0, "");
    let (w, h) = (1200, 800);
    let mut whole = wedge(w, h);
    // some structure besides the steps
    for (i, v) in whole.data.iter_mut().enumerate() {
        *v = v.saturating_add(((i / 3 % 97) * 3) as u16);
    }
    let src = dup(&whole);
    apply_rgb16(&mut whole, &s, Geo::full(w, h));
    let (cx, cy, cw, ch) = (333, 211, 512, 512);
    let m = reach(&s);
    assert!(m > 0);
    let (ex, ey) = (cx - m, cy - m);
    let (ew, eh) = (cw + 2 * m, ch + 2 * m);
    let mut crop = crate::film::crop_rgb16(&src, ex, ey, ew, eh);
    apply_rgb16(&mut crop, &s, Geo { off_x: ex, off_y: ey, ..Geo::full(w, h) });
    for y in 0..ch {
        for x in 0..cw {
            let a = &whole.data[((cy + y) * w + cx + x) * 3..][..3];
            let b = &crop.data[((y + m) * ew + x + m) * 3..][..3];
            assert_eq!(a, b, "({x},{y})");
        }
    }
}

/// The same picture rendered at twice the size and averaged down shows the grain at the same size: σ(L*) within 15 %.
#[test]
fn scale_keeps_the_grain_size() {
    if !available() {
        return;
    }
    let s = film_grain(0.7, 1.0, "");
    let small = {
        let mut img = Rgb16 { width: 1500, height: 100, data: vec![0; 1500 * 100 * 3] };
        let v = (graineo_color::srgb_encode(0.18 * 0.5) * 65535.0) as u16;
        img.data.fill(v);
        img
    };
    let mut a = dup(&small);
    // the same photo of 3000 px, rendered at half size (scale 2) like a smaller export
    apply_rgb16(&mut a, &s, Geo { full_w: 3000, full_h: 200, scale: 2.0, ..Geo::full(1500, 100) });
    let mut big = Rgb16 { width: 3000, height: 200, data: vec![small.data[0]; 3000 * 200 * 3] };
    apply_rgb16(&mut big, &s, Geo::full(3000, 200));
    // average the big one 2 × 2 down in linear light
    let mut down = Vec::new();
    for y in 0..100 {
        for x in 0..1500 {
            let mut acc = 0.0;
            for (dy, dx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                acc += graineo_color::srgb_decode(big.data[((2 * y + dy) * 3000 + 2 * x + dx) * 3 + 1] as f32 / 65535.0);
            }
            down.push(lstar((graineo_color::srgb_encode(acc / 4.0) * 65535.0) as u16));
        }
    }
    let sa = sigma(&a.data.chunks_exact(3).map(|p| lstar(p[1])).collect::<Vec<_>>());
    let sb = sigma(&down);
    eprintln!("sigma L*: {sa:.3} at 1500 px, {sb:.3} at 3000 px averaged down");
    assert!(sa > 0.3 && (sb / sa - 1.0).abs() < 0.15, "{sa} {sb}");
}

/// Neutral: the three channels get the same gain (no colour), and without a film flag or amount nothing happens.
#[test]
fn grain_is_neutral_and_off_when_it_should_be() {
    if !available() {
        return;
    }
    let mut img = wedge(W, 60);
    let src = dup(&img);
    apply_rgb16(&mut img, &film_grain(0.0, 1.0, ""), Geo::full(W, 60));
    assert_eq!(img.data, src.data, "amount 0");
    apply_rgb16(&mut img, &Settings { grain_kind: GrainKind::Digital, grain_amount: 0.6, ..Settings::default() }, Geo::full(W, 60));
    assert_eq!(img.data, src.data, "digital grain is not this module's");
    apply_rgb16(&mut img, &film_grain(0.6, 1.0, ""), Geo::full(W, 60));
    for p in img.data.chunks_exact(3) {
        assert!((p[0] as i32 - p[1] as i32).abs() <= 2 && (p[2] as i32 - p[1] as i32).abs() <= 2, "{p:?}");
    }
}

/// With a film chosen only the film's grain acts, whatever kind and amount the effects hold.
#[test]
fn a_film_takes_over() {
    if !available() {
        return;
    }
    let mut s = film_grain(0.6, 1.0, "");
    assert!(active(&s));
    s.film.active = true;
    s.film.stock = "kodak_portra_400".into();
    assert!(!active(&s));
    assert_eq!(s.effective().grain_amount, 0.0);
}

/// Old stored edits: a grain before 1.12 stays digital, a missing amount gets the film grain, the kind round trips.
#[test]
fn reading_old_edits() {
    let old: Settings = serde_json::from_str(r#"{"grain_amount":0.4}"#).unwrap();
    assert_eq!(old.grain_kind, GrainKind::Digital);
    assert!(!serde_json::to_string(&old).unwrap().contains("grain_kind"), "inferred kinds are not written");
    assert_eq!(old.reader_format(), None, "an old edit stays as it was");
    let none: Settings = serde_json::from_str(r#"{"grain_amount":0}"#).unwrap();
    assert_eq!(none.grain_kind, GrainKind::DEFAULT);
    assert_eq!(Settings::default().grain_kind, GrainKind::DEFAULT);
    assert_eq!(GrainKind::infer(0.0), GrainKind::DEFAULT);
    assert!(!serde_json::to_string(&Settings::default()).unwrap().contains("grain_kind"), "a default edit stays as it was");
    let new = film_grain(0.5, 1.0, "even");
    let j = serde_json::to_string(&new).unwrap();
    assert!(j.contains(r#""grain_kind":"film""#) && j.starts_with(r#"{"readerFormat":5,"#), "{j}");
    assert_eq!(serde_json::from_str::<Settings>(&j).unwrap(), new);
    let dig0 = Settings { grain_kind: GrainKind::Digital, ..Settings::default() };
    assert_eq!(serde_json::from_str::<Settings>(&serde_json::to_string(&dig0).unwrap()).unwrap(), dig0);
}

/// Measurement helper (ignored): σ of L* at several scales against the full-resolution render averaged down.
#[test]
#[ignore]
fn measure_scales() {
    if !available() {
        return;
    }
    for (amount, ev, size, model) in [(0.7f32, -1.0f32, 1.0, ""), (0.7, 0.0, 1.0, ""), (0.7, -3.0, 1.0, ""), (0.3, -1.0, 1.0, ""), (0.5, -1.0, 2.0, ""), (0.5, -1.0, 1.0, "even"), (0.5, -1.0, 2.0, "even")] {
        let s = film_grain(amount, size, model);
        let v = (graineo_color::srgb_encode(0.18 * 2f32.powf(ev)) * 65535.0).round() as u16;
        let mut big = Rgb16 { width: 3000, height: 240, data: vec![v; 3000 * 240 * 3] };
        apply_rgb16(&mut big, &s, Geo::full(3000, 240));
        for k in [1usize, 2, 3, 4, 5] {
            let (w, h) = (3000 / k, 240 / k);
            let mut down = Vec::new();
            for y in 0..h {
                for x in 0..w {
                    let mut acc = 0.0;
                    for dy in 0..k {
                        for dx in 0..k {
                            acc += graineo_color::srgb_decode(big.data[((k * y + dy) * 3000 + k * x + dx) * 3 + 1] as f32 / 65535.0);
                        }
                    }
                    down.push(lstar((graineo_color::srgb_encode(acc / (k * k) as f32) * 65535.0) as u16));
                }
            }
            let mut small = Rgb16 { width: w, height: h, data: vec![v; w * h * 3] };
            apply_rgb16(&mut small, &s, Geo { full_w: 3000, full_h: 240, scale: k as f32, ..Geo::full(w, h) });
            let ss = sigma(&small.data.chunks_exact(3).map(|p| lstar(p[1])).collect::<Vec<_>>());
            eprintln!("amount {amount} ev {ev} size {size} {model} scale {k}: down {:.3} small {ss:.3} ratio small/down {:.2}", sigma(&down), ss / sigma(&down));
        }
    }
}

/// ±0.3 EV on the exposure keeps the grain where it is (the pattern is fixed to the position, only its strength follows
/// the tone): the grain of a flat middle grey and of the same grey 0.3 EV brighter/darker correlate above 0.9.
#[test]
fn exposure_changes_leave_the_grain_calm() {
    if !available() {
        return;
    }
    let s = film_grain(0.7, 1.0, "");
    let noise = |ev: f32| {
        let v = (graineo_color::srgb_encode(0.18 * 2f32.powf(ev)) * 65535.0).round() as u16;
        let mut img = Rgb16 { width: 800, height: 300, data: vec![v; 800 * 300 * 3] };
        apply_rgb16(&mut img, &s, Geo::full(800, 300));
        let l: Vec<f32> = img.data.chunks_exact(3).map(|p| lstar(p[1])).collect();
        let m = l.iter().sum::<f32>() / l.len() as f32;
        l.iter().map(|x| x - m).collect::<Vec<f32>>()
    };
    let base = noise(-1.0);
    for ev in [-0.3, 0.3] {
        let other = noise(-1.0 + ev);
        let dot: f32 = base.iter().zip(&other).map(|(a, b)| a * b).sum();
        let r = dot / (base.iter().map(|a| a * a).sum::<f32>().sqrt() * other.iter().map(|a| a * a).sum::<f32>().sqrt());
        eprintln!("correlation at {ev:+} EV: {r:.3}");
        assert!(r > 0.9, "{ev} EV: {r}");
    }
}

/// The card computes the grain of the processor: by itself ([`apply_rgb16`] against [`apply_rgb16_reference`]) at
/// full size, as a crop of a larger picture and as a reduced preview, with the size classes and with one size
/// (the whole look chain against the processor is in `look_chain_tests`). Limits as the other look tests: ΔE00 p99 < 0.1,
/// max < 1.
#[test]
fn card_equals_processor() {
    if !available() || pools::shared_gpu().is_err() || !pools::gpu_allowed() {
        eprintln!("no film data or no card, skipped");
        return;
    }
    let _card = crate::look_gpu::CARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    for (name, w, h, geo) in [
        ("full", 1201, 801, Geo::full(1201, 801)),
        ("crop", 900, 700, Geo { off_x: 1300, off_y: 900, ..Geo::full(4000, 3000) }),
        ("preview", 800, 533, Geo { scale: 5.0, ..Geo::full(4000, 2665) }),
    ] {
        for (case, s) in [("film", film_grain(0.7, 1.0, "")), ("even", film_grain(0.9, 2.0, crate::film::GRAIN_EVEN)), ("fine", film_grain(0.5, 0.4, ""))] {
            let mut img = wedge(w, h);
            for (i, v) in img.data.iter_mut().enumerate() {
                *v = (*v as usize * (900 + (i * 7) % 200) / 1000).min(65535) as u16;
            }
            let mut reference = dup(&img);
            apply_rgb16_reference(&mut reference, &s, geo);
            let mut card = dup(&img);
            assert!(crate::free_grain_gpu::run_u16(&mut card, &s, geo), "{name} / {case}: the card did not run");
            let r = crate::visual_equivalence::compare(&reference, &card).unwrap();
            eprintln!("{name} / {case}: dE00 p99 {:.4} p99.9 {:.4} max {:.3} over 2: {:.6} same {:.2} %", r.de_p99, r.de_p999, r.de_max, r.over2, r.identical * 100.0);
            assert!(r.de_p99 < 0.1 && r.de_max < 1.0, "{name} / {case}: p99 {:.4} max {:.3} at {:?}", r.de_p99, r.de_max, r.worst_at);
        }
    }
}

/// Timing of the film grain on a 24 MP picture, processor against card (run with --ignored and --nocapture).
#[test]
#[ignore]
fn timing_24mp() {
    if !available() {
        return;
    }
    let _card = crate::look_gpu::CARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let (w, h) = (6000, 4000);
    let img = wedge(w, h);
    for (case, s) in [("film", film_grain(0.6, 1.0, "")), ("even", film_grain(0.6, 1.0, crate::film::GRAIN_EVEN))] {
        let mut a = dup(&img);
        let t = std::time::Instant::now();
        apply_rgb16_reference(&mut a, &s, Geo::full(w, h));
        let cpu = t.elapsed();
        for run in 0..3 {
            let mut b = dup(&img);
            let t = std::time::Instant::now();
            assert!(crate::free_grain_gpu::run_u16(&mut b, &s, Geo::full(w, h)));
            eprintln!("24 MP {case}: processor {cpu:.2?}, card by itself run {run} {:.2?}", t.elapsed());
        }
    }
}

/// The loop's digital grain belongs to the kind "Digital" alone: a film grain that cannot be computed (no film data
/// in the build, profile not readable) leaves the photo without grain instead of drawing the digital one.
#[test]
fn the_digital_grain_never_stands_in_for_the_film_grain() {
    let film = film_grain(0.6, 1.0, "");
    assert_eq!(crate::look_pixel::digital_grain_amount(&film), 0.0);
    let digital = Settings { grain_kind: GrainKind::Digital, ..film.clone() };
    assert_eq!(crate::look_pixel::digital_grain_amount(&digital), 0.6);
    // whether or not the film grain is available, the plan of the loop has no grain for the kind "Film"
    let plan = crate::look_pixel::Plan::new(&film, Geo::full(8, 8), 8, 8, None, false, &[]);
    assert!(!plan.has_grain());
    assert!(crate::look_pixel::Plan::new(&digital, Geo::full(8, 8), 8, 8, None, false, &[]).has_grain());
}
