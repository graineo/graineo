use super::*;
use std::sync::Arc;

fn prepared(spec: Spec, text: &str, logo: Option<Logo>) -> Prepared {
    let assets = Assets::new(&spec, logo);
    Prepared { spec: Arc::new(spec), assets: Arc::new(assets), text: text.into() }
}

fn gray(w: usize, h: usize, v: u16) -> Vec<u16> {
    vec![v; w * h * 3]
}

/// Bounding box (x0, y0, x1, y1) of the pixels that changed, `None` when nothing did.
fn changed(img: &[u16], w: usize, h: usize, v: u16) -> Option<(usize, usize, usize, usize)> {
    let mut b: Option<(usize, usize, usize, usize)> = None;
    for y in 0..h {
        for x in 0..w {
            if img[(y * w + x) * 3..(y * w + x) * 3 + 3] != [v, v, v] {
                b = Some(match b {
                    None => (x, y, x, y),
                    Some((a, c, d, e)) => (a.min(x), c.min(y), d.max(x), e.max(y)),
                });
            }
        }
    }
    b
}

fn text_spec() -> Spec {
    Spec { on: true, shadow: false, opacity: 100.0, text_size: 6.0, inset: 3.0, ..Spec::default() }
}

#[test]
fn text_lands_at_the_bottom_right_by_default() {
    let (w, h) = (600, 400);
    let mut img = gray(w, h, 20000);
    apply(&mut img, w, h, 3, &prepared(text_spec(), "© 2026 Test", None));
    let (x0, y0, x1, y1) = changed(&img, w, h, 20000).expect("drawn");
    assert!(x0 > w / 2 && y0 > h / 2, "{x0},{y0}");
    // the inset to the edge is 3 % of the short edge = 12 px
    assert!(x1 < w - 8 && y1 < h - 8 && x1 > w - 40 && y1 > h - 40, "{x1},{y1}");
    // white on gray: brighter than before
    assert!(img[(y1 * w + (x0 + x1) / 2) * 3] >= 20000);
    assert!(img.iter().any(|&v| v == 65535));
}

#[test]
fn every_anchor_stays_in_its_third() {
    let (w, h) = (600, 400);
    for anchor in 0..9u8 {
        let mut img = gray(w, h, 20000);
        apply(&mut img, w, h, 3, &prepared(Spec { anchor, ..text_spec() }, "Mark", None));
        let (x0, y0, x1, y1) = changed(&img, w, h, 20000).unwrap_or_else(|| panic!("anchor {anchor}"));
        let (col, row) = (anchor % 3, anchor / 3);
        let (cx, cy) = ((x0 + x1) as f32 / 2.0, (y0 + y1) as f32 / 2.0);
        assert!((cx > w as f32 * col as f32 / 3.0) && (cx < w as f32 * (col + 1) as f32 / 3.0), "anchor {anchor}: cx {cx}");
        assert!((cy > h as f32 * row as f32 / 3.0) && (cy < h as f32 * (row + 1) as f32 / 3.0), "anchor {anchor}: cy {cy}");
    }
}

#[test]
fn the_size_follows_the_short_edge() {
    // the same share of the short edge: twice the pixels give twice the text
    let measure = |w: usize, h: usize| {
        let mut img = gray(w, h, 20000);
        apply(&mut img, w, h, 3, &prepared(text_spec(), "Mark", None));
        let (x0, _, x1, _) = changed(&img, w, h, 20000).unwrap();
        (x1 - x0) as f32 / w.min(h) as f32
    };
    let (small, big) = (measure(300, 200), measure(900, 600));
    assert!((small - big).abs() < 0.03, "{small} vs {big}");
    // portrait: the short edge is the width
    let portrait = measure(200, 300);
    assert!((portrait - small).abs() < 0.03, "{portrait} vs {small}");
}

#[test]
fn opacity_blends_towards_the_colour() {
    let (w, h) = (300, 200);
    let mut full = gray(w, h, 0);
    let mut half = gray(w, h, 0);
    apply(&mut full, w, h, 3, &prepared(Spec { opacity: 100.0, text_size: 15.0, ..text_spec() }, "MM", None));
    apply(&mut half, w, h, 3, &prepared(Spec { opacity: 50.0, text_size: 15.0, ..text_spec() }, "MM", None));
    let max = |v: &[u16]| v.iter().copied().max().unwrap();
    assert_eq!(max(&full), 65535);
    assert!((max(&half) as i32 - 32768).abs() < 600, "{}", max(&half));
}

#[test]
fn tiles_cover_the_whole_image() {
    let (w, h) = (600, 400);
    let mut img = gray(w, h, 10000);
    apply(&mut img, w, h, 3, &prepared(Spec { tiled: true, rotation: -30.0, ..text_spec() }, "PROOF", None));
    // every quarter of the image has marks
    for (qx, qy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        let mut n = 0;
        for y in qy * h / 2..(qy + 1) * h / 2 {
            for x in qx * w / 2..(qx + 1) * w / 2 {
                if img[(y * w + x) * 3] != 10000 {
                    n += 1;
                }
            }
        }
        assert!(n > 50, "quarter {qx},{qy}: {n}");
    }
}

#[test]
fn an_image_watermark_is_placed_and_keeps_its_colour() {
    let logo = Logo { width: 20, height: 10, rgba: [255u8, 0, 0, 255].repeat(200) };
    let spec = Spec { on: true, kind: Kind::Image, image: "x.png".into(), image_size: 25.0, shadow: false, opacity: 100.0, anchor: 0, inset: 5.0, ..Spec::default() };
    let (w, h) = (400, 300);
    let mut img = gray(w, h, 30000);
    apply(&mut img, w, h, 3, &prepared(spec, "", Some(logo)));
    let (x0, y0, x1, y1) = changed(&img, w, h, 30000).expect("drawn");
    // long side 25 % of 300 = 75 px, 15 px from the top left
    assert!((x0 as i32 - 15).abs() <= 1 && (y0 as i32 - 15).abs() <= 1, "{x0},{y0}");
    assert!((x1 - x0 + 1) as i32 - 75 <= 1 && ((x1 - x0 + 1) as i32 - 75).abs() <= 2, "{}", x1 - x0 + 1);
    assert!(y1 > y0);
    let i = ((y0 + 5) * w + x0 + 5) * 3;
    assert_eq!(&img[i..i + 3], &[65535, 0, 0]);
}

#[test]
fn works_on_8_bit_buffers_and_leaves_alpha_alone() {
    let (w, h) = (200, 100);
    let mut img = vec![40u8; w * h * 4];
    apply(&mut img, w, h, 4, &prepared(Spec { text_size: 15.0, ..text_spec() }, "MM", None));
    assert!(img.chunks(4).any(|p| p[0] == 255));
    assert!(img.chunks(4).all(|p| p[3] == 40));
}

#[test]
fn nothing_happens_when_off_or_empty() {
    let (w, h) = (100, 80);
    let mut img = gray(w, h, 500);
    apply(&mut img, w, h, 3, &prepared(Spec { on: false, ..text_spec() }, "x", None));
    apply(&mut img, w, h, 3, &prepared(text_spec(), "  ", None));
    apply(&mut img, w, h, 3, &prepared(Spec { kind: Kind::Image, image: "a".into(), ..text_spec() }, "x", None));
    assert!(changed(&img, w, h, 500).is_none());
}

#[test]
fn a_text_too_long_for_the_image_is_shrunk_to_fit() {
    let (w, h) = (200, 100);
    let mut img = gray(w, h, 20000);
    apply(&mut img, w, h, 3, &prepared(Spec { text_size: 20.0, ..text_spec() }, "A very long copyright notice that cannot fit", None));
    let (x0, _, x1, _) = changed(&img, w, h, 20000).expect("drawn");
    assert!(x0 < 20 && x1 > w - 30, "{x0}..{x1}");
}

#[test]
fn the_shadow_darkens_beside_the_text() {
    let (w, h) = (300, 200);
    let mut with = gray(w, h, 40000);
    let mut without = gray(w, h, 40000);
    apply(&mut with, w, h, 3, &prepared(Spec { shadow: true, ..text_spec() }, "MMM", None));
    apply(&mut without, w, h, 3, &prepared(Spec { shadow: false, ..text_spec() }, "MMM", None));
    assert!(with.iter().any(|&v| v < 40000));
    assert!(without.iter().all(|&v| v >= 40000));
}

#[test]
fn placement_helpers() {
    assert_eq!(place::anchor_pos(0, 100.0, 20.0, 5.0), 5.0);
    assert_eq!(place::anchor_pos(1, 100.0, 20.0, 5.0), 40.0);
    assert_eq!(place::anchor_pos(2, 100.0, 20.0, 5.0), 75.0);
    assert_eq!(place::anchor_pos(2, 100.0, 120.0, 5.0), 0.0);
    let (w, h) = place::rotated_size(100.0, 20.0, 90.0);
    assert!((w - 20.0).abs() < 0.01 && (h - 100.0).abs() < 0.01);
}

#[test]
fn plex_serif_round_trips_draws_and_falls_back() {
    let spec = Spec { font: "plex-serif".into(), ..text_spec() };
    let json = serde_json::to_string(&spec).unwrap();
    let back: Spec = serde_json::from_str(&json).unwrap();
    assert_eq!(back.font, "plex-serif");
    let (w, h) = (600, 400);
    let mut serif = gray(w, h, 20000);
    apply(&mut serif, w, h, 3, &prepared(back, "© 2026 Test", None));
    assert!(changed(&serif, w, h, 20000).is_some(), "serif text drawn");
    let mut sans = gray(w, h, 20000);
    apply(&mut sans, w, h, 3, &prepared(text_spec(), "© 2026 Test", None));
    assert_ne!(serif, sans, "another font gives another picture");
    // a missing system font falls back to the default (no panic, still drawn)
    let missing = Spec { font: "system:No Such Family 12345".into(), ..text_spec() };
    let mut m = gray(w, h, 20000);
    apply(&mut m, w, h, 3, &prepared(missing, "© 2026 Test", None));
    assert!(changed(&m, w, h, 20000).is_some());
}

#[test]
fn a_preset_without_a_style_is_regular_and_every_cut_draws_differently() {
    let old: Spec = serde_json::from_str(r#"{"on":true,"font":"plex-serif"}"#).unwrap();
    assert_eq!(old.style, Style::Regular);
    let json = serde_json::to_string(&Spec { style: Style::Italic, ..old.clone() }).unwrap();
    assert!(json.contains("\"style\":\"italic\""), "{json}");
    assert_eq!(serde_json::from_str::<Spec>(&json).unwrap().style, Style::Italic);
    let (w, h) = (600, 400);
    let mut seen: Vec<Vec<u16>> = Vec::new();
    for font in ["plex-sans", "plex-sans-condensed", "plex-serif", "plex-mono"] {
        for style in Style::ALL {
            let mut img = gray(w, h, 20000);
            apply(&mut img, w, h, 3, &prepared(Spec { font: font.into(), style, ..text_spec() }, "Hamburg 2026", None));
            assert!(changed(&img, w, h, 20000).is_some(), "{font} {style:?}");
            assert!(!seen.contains(&img), "{font} {style:?} looks like another cut");
            seen.push(img);
        }
    }
    // a system font that is not there: default font, asked cut
    let missing = Assets::new(&Spec { font: "system:Nope 1".into(), style: Style::Bold, ..text_spec() }, None);
    assert!(missing.font_missing && missing.style == Style::Bold);
}

/// The layer's size is known before it is rasterised, and it is what the raster then has.
#[test]
fn the_size_is_predicted_exactly() {
    let logo = Logo { width: 40, height: 20, rgba: vec![255; 40 * 20 * 4] };
    for shadow in [false, true] {
        for scale in [1.0, 0.37] {
            let t = prepared(Spec { shadow, ..text_spec() }, "© 2026 A longer line of text", None);
            let l = layer::build(&t, 400.0, scale).unwrap();
            assert_eq!(layer::size(&t, 400.0, scale), Some((l.w, l.h)));
            let i = prepared(Spec { kind: Kind::Image, image: "x.png".into(), shadow, ..text_spec() }, "", Some(logo.clone()));
            let l = layer::build(&i, 400.0, scale).unwrap();
            assert_eq!(layer::size(&i, 400.0, scale), Some((l.w, l.h)));
        }
    }
}

/// A layer never takes more than the bound: tiles of a very long text at the largest size (it was rasterised in full,
/// about 1.5 GB for a moment) come from a coarser raster, and a text too long for the photo is fitted before it is
/// rasterised.
#[test]
fn the_layer_is_bounded_before_it_is_rasterised() {
    let long = "graineo ".repeat(400);
    // tiled, 30 % of a 6000 px short edge: 1800 px letters, 3200 characters
    let tiled = prepared(Spec { tiled: true, text_size: 30.0, shadow: true, ..text_spec() }, &long, None);
    let (w, h) = layer::size(&tiled, 6000.0, 1.0).unwrap();
    assert!(w * h > 20 * place::MAX_LAYER_PIXELS, "the full raster would be {} MP", w * h / 1_000_000);
    let plan = place::plan(&tiled, 9000, 6000).unwrap();
    assert!(plan.scale == 1.0 && plan.res < 1.0);
    let (w, h) = layer::size(&tiled, 6000.0, plan.scale * plan.res).unwrap();
    assert!(w * h <= place::MAX_LAYER_PIXELS * 11 / 10, "{} MP", w * h / 1_000_000);
    // not tiled: fitted to the photo first, so the raster is at most the photo
    let single = prepared(Spec { text_size: 30.0, ..text_spec() }, &long, None);
    let plan = place::plan(&single, 9000, 6000).unwrap();
    assert!(plan.scale < 1.0 && plan.res == 1.0);
    let (w, h) = layer::size(&single, 6000.0, plan.scale).unwrap();
    assert!(w <= 9000 && h <= 6000);
    // ordinary watermarks are rasterised as they were
    assert_eq!(place::plan(&prepared(text_spec(), "© 2026 Test", None), 600, 400), Some(place::Plan { scale: 1.0, res: 1.0 }));
    assert_eq!(place::plan(&prepared(Spec { tiled: true, ..text_spec() }, "© 2026 Test", None), 9000, 6000), Some(place::Plan { scale: 1.0, res: 1.0 }));
}

/// A coarser raster keeps the watermark's place and size in the photo (only its sharpness differs).
#[test]
fn a_coarser_raster_draws_at_the_same_place() {
    let logo = Logo { width: 64, height: 64, rgba: [255, 0, 0, 255].repeat(64 * 64) };
    // 5200 × 5200 photo, image watermark over the whole short edge: 27 MP, over the bound
    let (w, h) = (5200usize, 5200usize);
    let spec = Spec { kind: Kind::Image, image: "x.png".into(), image_size: 100.0, anchor: 4, inset: 0.0, shadow: false, ..text_spec() };
    let p = prepared(spec, "", Some(logo));
    let plan = place::plan(&p, w, h).unwrap();
    assert!(plan.res < 1.0, "{plan:?}");
    let mut img = vec![0u8; w * h * 3];
    apply(&mut img, w, h, 3, &p);
    let red = |x: usize, y: usize| img[(y * w + x) * 3] > 200;
    assert!(red(w / 2, h / 2) && red(120, 120) && red(w - 120, h - 120), "the image covers the photo as before");
}
