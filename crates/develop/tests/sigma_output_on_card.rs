//! Every usual picture of a Sigma photo takes its output from the graphics card: fast and exact preview, whole picture and
//! crop, "Lichter zurückholen" at every kind of value and held with ⌥, sRGB and wide gamut, and the other sliders. What
//! still goes to the processor stands in [`EXCEPTIONS`] with its reason; a case that falls back without standing there, or
//! for another reason, turns this test red – and so does an exception that has come to the card meanwhile.
//!
//! Runs only with a graphics card and when `GRAINEO_TEST_LIGHTS_PHOTOS` lists Merrill or Quattro X3F files (separated by
//! `:`); `cargo test -p develop --features spp-gpu --test sigma_output_on_card -- --nocapture` prints the times.

use develop::highlight_return as hr;
use develop::reveal::Reveal;
use develop::session::Preview;
use develop::sigma_out_gpu::{card_runs, processor_reason};
use develop::{Session, Settings};
use std::time::Instant;

/// Settings whose output the processor computes: the name of the case here, the reason the program gives, and why.
const EXCEPTIONS: [(&str, &str); 6] = [
    // the exposure of a film is a picture of linear light that the film model takes on the processor
    ("film", "film"),
    // Merrill in black and white from Sigma's base: a base of its own with one value per pixel
    ("black and white (Merrill, exact)", "grey base"),
    // needs the sharpening planes of the base, which stay in main memory
    ("Sigma sharpness (Merrill, exact)", "sharpness"),
    // needs a smoothed picture of the whole base
    ("noise brake (full size)", "noise brake"),
    // a hue band is desaturated; no kernel has this step
    ("SPP fringe correction", "fringe correction"),
    // a picture for looking at the mask only
    ("mask of the tone equalizer", "tone equalizer mask view"),
];

struct Case {
    name: String,
    settings: Settings,
}

fn cases() -> Vec<Case> {
    let own = |v: f32| {
        let mut s = Settings::default();
        hr::set_own(&mut s, v);
        s
    };
    let half = own(0.5);
    let film = develop::film::FilmSettings { active: true, stock: "kodak_portra_400".into(), ..Default::default() };
    let mut fringe = half.clone();
    fringe.spp_defringe.green = Some(develop::spp_defringe::Band { hue: 30.0, range: 0.5, amount: 0.8 });
    let mut zones = half.clone();
    zones.tone_eq.zones[2] = 0.5;
    let held = |v: f32| Settings { reveal: Reveal::HighlightReturn { film: false }, ..own(v) };
    [
        ("return 0", own(0.0)),
        ("return automatic", Settings::default()),
        ("return 50", half.clone()),
        ("return 100", own(1.0)),
        ("return 0 held", held(0.0)),
        ("return 50 held", held(0.5)),
        ("return 100 held", held(1.0)),
        ("exposure, contrast", Settings { exposure: -0.5, contrast: 0.4, ..half.clone() }),
        ("Highlights, Shadows", Settings { highlight: -1.0, shadow: 0.8, ..half.clone() }),
        ("temperature, tint", Settings { wb_temp: 0.4, wb_tint: 0.2, ..half.clone() }),
        ("saturation, vibrance", Settings { saturation: 0.3, vibrance: 0.3, ..half.clone() }),
        ("fill light", Settings { fill_light: 0.5, ..half.clone() }),
        ("dehaze", Settings { dehaze: 0.4, ..half.clone() }),
        ("tone equalizer", zones.clone()),
        ("black and white", Settings { monochrome: true, ..half.clone() }),
        ("Sigma sharpness", Settings { sigma_sharpness: 1.0, ..half.clone() }),
        ("noise brake", Settings { noise_brake: develop::NoiseBrake::Color, fill_light: 0.5, ..half.clone() }),
        ("film", Settings { film, ..half.clone() }),
        ("profile amount", Settings { profile_amount: 0.5, ..half.clone() }),
        ("SPP fringe correction", fringe),
        ("mask of the tone equalizer", Settings { tone_eq_mask: true, ..zones }),
    ]
    .map(|(name, settings)| Case { name: name.into(), settings })
    .into()
}

/// The exception a case falls under in this kind of picture.
fn exception(case: &str, place: &str, merrill: bool) -> Option<&'static str> {
    let exact = place.contains("exact") || place.contains("developed");
    let full = !place.contains("preview");
    let name = match case {
        "black and white" if merrill && exact => "black and white (Merrill, exact)",
        "Sigma sharpness" if merrill && exact => "Sigma sharpness (Merrill, exact)",
        "noise brake" if full => "noise brake (full size)",
        other => other,
    };
    EXCEPTIONS.iter().find(|(n, _)| *n == name).map(|(_, reason)| *reason)
}

#[test]
fn usual_pictures_come_from_the_card() {
    develop::highlight_rebuild::set_enabled_merrill(true);
    develop::highlight_rebuild::set_enabled_quattro(true);
    let photos: Vec<_> = std::env::var_os("GRAINEO_TEST_LIGHTS_PHOTOS").map(|l| std::env::split_paths(&l).collect()).unwrap_or_default();
    let mut wrong = Vec::new();
    for path in photos {
        if !develop::quattro_hi::gpu::available_for_test() {
            eprintln!("no graphics card, skipped");
            return;
        }
        let photo = path.file_name().unwrap_or_default().to_string_lossy().to_string();
        let mut session = Session::open_for(&path, &Settings::default()).expect("open");
        let cal = session.cal.clone();
        let merrill = !cal.is_quattro();
        let edge = develop::detail_stats::MEASURE_EDGE;
        let (small, factor) = session.preview_linear(edge);
        let fast = Preview::developed_at(session.with_highlights(small, factor), factor, &cal, &Settings::default(), &path);
        let [w, h] = session.size();
        let region = [w / 4, h / 4, 1200, 900];
        for case in cases() {
            let s = &case.settings;
            // as the app does: the base for these settings is there before the exact pictures are asked for
            let base = session.ensure_spp(s).expect("base");
            let exact = Preview::from_spp(&base, base.matrix(&cal), edge);
            let plain = Settings { denoise: false, ..s.clone() };
            let wide_too = develop::session::wide_display_possible(&*cal, s);
            type Draw<'a> = Box<dyn FnMut(&mut Session, bool) + 'a>;
            let places: Vec<(&str, Draw)> = vec![
                ("fast preview", Box::new(|_, wide| if wide { drop(fast.render_wide(&cal, s)) } else { drop(fast.render(&cal, s)) })),
                ("exact preview", Box::new(|_, wide| if wide { drop(exact.render_wide(&cal, s)) } else { drop(exact.render(&cal, s)) })),
                ("developed, whole", Box::new(|n, wide| if wide { drop(n.render_full_wide(s, true)) } else { drop(n.render_full(s).expect("exact base")) })),
                ("developed, crop", Box::new(|n, wide| if wide { drop(n.render_region_wide(s, region)) } else { drop(n.render_region(s, region).expect("exact base")) })),
                ("without noise reduction, whole", Box::new(|n, wide| if wide { drop(n.render_full_wide(&plain, true)) } else { drop(n.render_full(&plain).expect("exact base")) })),
                ("without noise reduction, crop", Box::new(|n, wide| if wide { drop(n.render_region_wide(&plain, region)) } else { drop(n.render_region(&plain, region).expect("exact base")) })),
            ];
            for (place, mut draw) in places {
                for wide in [false, true] {
                    if wide && !wide_too {
                        continue;
                    }
                    // once for everything that is computed once per photo, then the picture that counts
                    draw(&mut session, wide);
                    let before = card_runs();
                    let t = Instant::now();
                    draw(&mut session, wide);
                    let ms = t.elapsed().as_secs_f64() * 1e3;
                    let card = card_runs() > before;
                    let what = format!("{photo}, {place}{}: {}", if wide { ", wide" } else { "" }, case.name);
                    match (card, exception(&case.name, place, merrill)) {
                        (true, None) => eprintln!("card      {ms:6.0} ms  {what}"),
                        (false, Some(reason)) if processor_reason() == reason => eprintln!("processor {ms:6.0} ms  {what} ({reason})"),
                        (false, expected) => wrong.push(format!("{what}: on the processor because of \"{}\", listed: {expected:?}", processor_reason())),
                        (true, Some(reason)) => wrong.push(format!("{what}: on the card, take \"{reason}\" off the list")),
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} pictures on another way than listed:\n{}", wrong.len(), wrong.join("\n"));
}
