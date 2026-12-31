//! Pictures of real photos through [`render`]: the same as the ways the views take, planned and carried out alike.
//! `GRAINEO_TEST_PICTURES=<file:file:…>` (Sigma and others, only read; needs a graphics card), skipped without it.

use super::*;
use crate::docs::Entry;
use crate::jobs::{load, output_source};
use develop::export::Engine;
use graineo_color::Space;
use pools::card::Purpose;
use pools::compute_path::{self, Row, Way};
use std::path::PathBuf;

fn photos() -> Vec<PathBuf> {
    crate::env::var("GRAINEO_TEST_PICTURES").map(|v| v.split(':').map(PathBuf::from).collect()).unwrap_or_default()
}

/// One after the other: the tests switch the card and compare lists of the whole session.
fn alone() -> std::sync::MutexGuard<'static, ()> {
    static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ALONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn cases() -> Vec<(&'static str, Settings)> {
    let d = Settings::default;
    let film = develop::film::FilmSettings { active: true, stock: "kodak_portra_400".into(), ..Default::default() };
    vec![
        ("default", d()),
        ("tones", Settings { exposure: 0.4, highlight: -0.6, fill_light: 0.4, clarity: 0.3, ..d() }),
        ("noise brake", Settings { noise_brake: develop::NoiseBrake::Color, fill_light: 0.5, ..d() }),
        ("black and white", Settings { monochrome: true, ..d() }),
        ("without noise reduction", Settings { denoise: false, ..d() }),
        ("film", Settings { film, ..d() }),
    ]
}

const CROP: Part = Part::Crop { region: [900, 700, 800, 600], stage: None };

fn view<'a>(e: &'a Entry, settings: &'a Settings, part: Part, size: Size, output: Output) -> Request<'a> {
    Request { photo: Photo::Open(e), settings, part, size, quality: Quality::Exact, output, purpose: Purpose::Region }
}

fn sum(rows: &[Row]) -> Vec<(pools::Stage, Way, &'static str, u64)> {
    rows.iter().map(|r| (r.stage, r.way, r.reason, r.count)).collect()
}

fn values(p: Picture) -> Vec<u16> {
    match p.pixels {
        Pixels::Rgb16(i) => i.data,
        Pixels::Scene(_) | Pixels::Light(_) => unreachable!("not asked for"),
        Pixels::Extended { rgb, .. } => rgb.iter().flat_map(|v| { let b = v.to_bits(); [b as u16, (b >> 16) as u16] }).collect(),
    }
}

/// With the card and with the card switched off the slip has the way of the plan, and no step evaded the card.
#[test]
fn the_slip_follows_the_plan() {
    let _alone = alone();
    for path in photos() {
        for (name, s) in cases() {
            let l = load(&path, &s, || true).unwrap().unwrap();
            let e = crate::docs::get(l.doc()).unwrap();
            for (part, output) in [(CROP, Output::Srgb8Tables), (CROP, Output::Extended), (Part::Whole, Output::Srgb8Tables)] {
                let r = view(&e, &s, part, Size::Full, output);
                let what = format!("{} {name} {part:?} {output:?}", path.display());
                for allowed in [true, false] {
                    pools::set_gpu_allowed(allowed);
                    let facts = match (&e.foreign, &e.session) {
                        (Some(d), _) => Facts::other(d, &s),
                        (_, Some(sess)) => Facts::sigma(&sess.lock().unwrap(), &s, false),
                        _ => unreachable!(),
                    };
                    let planned = plan(&r, &facts);
                    let before = compute_path::all();
                    let done = render(&r, &|| true);
                    let session = compute_path::since(&before);
                    pools::set_gpu_allowed(true);
                    let (planned, done) = match (planned, done) {
                        (Err(a), Err(b)) if a == b => continue,
                        (Ok(a), Ok(b)) => (a, b),
                        (a, b) => panic!("{what}: planned {a:?}, got {:?}", b.map(|p| p.origin)),
                    };
                    assert_eq!(done.origin, planned.origin, "{what}");
                    assert!(done.is_exact(), "{what}");
                    assert_eq!(done.slip.evaded().count(), 0, "{what}: {:?}", done.slip);
                    assert_eq!(sum(&done.slip.0), sum(&session), "{what}: the slip has every step of the session's list");
                    let output: Vec<_> = done.slip.of(planned.output.stage).map(|r| (r.way, r.reason)).collect();
                    eprintln!("{what} card {allowed}: planned {:?}, ran {output:?}", planned.output.processor);
                    match planned.output.processor {
                        // (with the card off and a reason of the settings as well the list names either of the two)
                        Some(c) => {
                            let named = |r: &str| r == c.text() || !allowed && facts.output_on_processor == Some(r);
                            assert!(!output.is_empty() && output.iter().all(|(w, r)| *w == Way::Processor && named(r)), "{what}: planned {c:?}, ran {output:?}")
                        }
                        None => assert!(output.iter().any(|(w, _)| *w == Way::Card), "{what}: planned on the card, ran {output:?}"),
                    }
                }
            }
        }
    }
}

/// The picture of the acceptance point is the one of the ways the views and outputs took before it.
#[test]
fn the_same_pictures_as_before() {
    let _alone = alone();
    for path in photos() {
        for (name, s) in cases() {
            let what = format!("{} {name}", path.display());
            let l = load(&path, &s, || true).unwrap().unwrap();
            let e = crate::docs::get(l.doc()).unwrap();
            let of = |part, size, output| render(&view(&e, &s, part, size, output), &|| true).map(values);
            let Part::Crop { region, .. } = CROP else { unreachable!() };
            let crop = of(CROP, Size::Full, Output::Srgb8Tables).unwrap();
            let whole = of(Part::Whole, Size::Full, Output::Srgb8Tables).unwrap();
            let wide = of(CROP, Size::Full, Output::Extended).ok();
            let floats = |v: Vec<f32>| v.iter().flat_map(|v| [v.to_bits() as u16, (v.to_bits() >> 16) as u16]).collect::<Vec<_>>();
            if let Some(d) = &e.foreign {
                assert!(crop == d.render_region(&s, region).unwrap().data, "{what}: crop");
                assert!(whole == d.render_full(&s).unwrap().data, "{what}: whole");
                assert!(wide == rawdev::color::render_region_encoded_in(d, &s, region, None).unwrap().map(|w| floats(w.rgb)), "{what}: wide");
                assert!(of(Part::Whole, Size::Fitted, Output::Srgb8Tables).unwrap() == d.render_preview(&s).data, "{what}: fitted");
            }
            if let Some(session) = &e.session {
                let mut sess = session.lock().unwrap();
                // (as the views asked: the shared base first)
                assert!(crop == sess.render_region(&s, region).unwrap().data, "{what}: crop");
                assert!(whole == sess.render_full(&s).unwrap().data, "{what}: whole");
                let from_base = sess.spp_snapshot().and_then(|b| develop::session::wide_from_base(&sess.cal.clone(), &b, &s, Some(region)));
                let want = from_base.or_else(|| sess.render_region_wide(&s, region).unwrap());
                assert!(wide == want.map(|w| floats(w.data)), "{what}: wide");
            }
            // the outputs, as they were made before this
            let src = output_source(&path, s.clone(), 0, false, true).unwrap();
            for space in [Space::Srgb, Space::DisplayP3] {
                let of = |size| render_output(&src, size, Quality::Exact, Output::Space(space), &|| true).and_then(|p| p.into_rgb16()).map(|i| i.data);
                let small_before = e.foreign.is_some().then(|| {
                    let mut doc = rawdev::RawDoc::open_preview_for(&src.path, &src.settings, &|| true).unwrap().unwrap();
                    rawdev::lightroom::apply_orientation(&mut doc);
                    rawdev::export::render_color_preview(&doc, &src.settings, space).unwrap().data
                });
                assert!(of(Size::Fitted).ok() == small_before, "{what}: small output {space:?}");
                let want = if e.foreign.is_some() {
                    let mut doc = rawdev::RawDoc::open_for_output(&src.path, &src.settings, &|| true).unwrap().unwrap();
                    rawdev::lightroom::apply_orientation(&mut doc);
                    rawdev::export::render_color(&doc, &src.settings, space).unwrap()
                } else {
                    let mut sess = develop::Session::open_for(&src.path, &src.settings).unwrap();
                    develop::export::picture(&mut sess, &src.settings, Engine::Spp, develop::export::Encoding::Wide(space)).unwrap()
                };
                assert!(of(Size::Full).unwrap() == want.data, "{what}: output {space:?}");
            }
            eprintln!("{what}: same");
        }
    }
}

/// The samples of an uncompressed 16-bit TIFF with one strip, as the export writes it.
fn samples(file: &std::path::Path) -> Vec<u16> {
    let b = std::fs::read(file).unwrap();
    let at = |i: usize, n: usize| (0..n).fold(0usize, |v, k| v | usize::from(b[i + k]) << (8 * k));
    let ifd = at(4, 4);
    let tag = |t: usize| (0..at(ifd, 2)).map(|k| ifd + 2 + 12 * k).find(|&e| at(e, 2) == t).map(|e| at(e + 8, 4)).unwrap();
    b[tag(273)..][..tag(279)].chunks_exact(2).map(|v| u16::from_le_bytes([v[0], v[1]])).collect()
}

#[test]
fn a_print_in_srgb_asks_for_the_values_of_the_srgb_file() {
    use develop::export::Encoding;
    assert_eq!(Output::for_print(Space::Srgb), Output::from(Encoding::Srgb { fine: true }));
    for space in [Space::DisplayP3, Space::AdobeRgb] {
        assert_eq!(Output::for_print(space), Output::from(Encoding::Wide(space)));
    }
}

/// A print is the exported 16-bit file of the same space, value for value.
#[test]
fn a_print_is_the_exported_file() {
    use crate::jobs::{run, Job, JobResult};
    use develop::export::{Format, Metadata, Options};
    let _alone = alone();
    let dir = std::env::temp_dir().join(format!("graineo-print-is-file-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for path in photos() {
        for (name, s) in cases() {
            for space in [Space::Srgb, Space::DisplayP3] {
                let written = std::sync::Mutex::new(None);
                let job = Job::Export {
                    items: vec![(path.clone(), s.clone(), 0, Default::default())],
                    format: Format::Tiff16,
                    engine: Engine::Spp,
                    dir: dir.clone(),
                    gain_map: false,
                    allow_missing_profiles: true,
                    as_print: false,
                    color_space: space,
                    options: Options { metadata: Metadata::None, ..Default::default() },
                    names: Default::default(),
                };
                run(job, &|r| {
                    if let JobResult::ExportProgress { written: Some(file), .. } = r {
                        *written.lock().unwrap() = Some(file);
                    }
                });
                let file = written.into_inner().unwrap().expect("exported");
                let src = output_source(&path, s.clone(), 0, false, true).unwrap();
                let print = render_output(&src, Size::Full, Quality::Exact, Output::for_print(space), &|| true).unwrap().into_rgb16().unwrap();
                assert!(print.data == samples(&file), "{} {name} {space:?}", path.display());
                std::fs::remove_file(&file).unwrap();
            }
        }
    }
    let _ = std::fs::remove_dir(&dir);
}

/// The fitted view says what it shows while the exact base is not there; the exact picture is refused, not replaced.
#[test]
fn a_preview_names_itself() {
    let _alone = alone();
    for path in photos() {
        let s = Settings::default();
        let l = load(&path, &s, || true).unwrap().unwrap();
        let e = crate::docs::get(l.doc()).unwrap();
        if e.session.is_none() || e.previews.as_ref().unwrap().spp.is_some() {
            continue;
        }
        let exact = view(&e, &s, Part::Whole, Size::Fitted, Output::Srgb8Tables);
        assert!(matches!(render(&exact, &|| true), Err(Refused::NoBase(_))));
        let quick = render(&Request { quality: Quality::Preview, ..exact }, &|| true).unwrap();
        assert_eq!((quick.origin, quick.is_exact()), (Origin::QuickPreview, false));
        // nobody waits any more: nothing is made
        assert_eq!(render(&view(&e, &s, CROP, Size::Full, Output::Srgb8Tables), &|| false).err(), Some(Refused::Superseded));
    }
}

/// The exact base cannot be made (test hook of `develop::diskcache`): no view and no output gets the quick development.
#[test]
fn without_the_exact_base_there_is_no_picture() {
    use crate::jobs::{run, EditStamp, Job, JobResult};
    let _alone = alone();
    for path in photos() {
        for film in [false, true] {
            let s = if film { cases().pop().unwrap().1 } else { Settings::default() };
            let l = load(&path, &s, || true).unwrap().unwrap();
            let e = crate::docs::get(l.doc()).unwrap();
            let Some(session) = e.session.clone() else { continue };
            session.lock().unwrap().release_heavy();
            std::env::set_var("GRAINEO_TEST_BASE_FAILS", "0");
            let generation = || crate::live::Generation::at(0, crate::live::Counter::new(0));
            let (id, edit, settings, region) = (l.doc(), EditStamp::none(), s.clone(), [900, 700, 800, 600]);
            let jobs = [
                Job::RenderRegion { index: 0, id, settings: settings.clone(), region, factor: 1, generation: generation(), edit: edit.clone(), part: None },
                Job::RenderDetailWide { index: 0, id, settings: settings.clone(), region: Some(region), generation: generation(), edit: edit.clone(), part: None },
                Job::RenderFull { index: 0, id, settings: settings.clone(), generation: generation(), edit: edit.clone() },
                Job::RenderDetailWide { index: 0, id, settings, region: None, generation: generation(), edit, part: None },
            ];
            let mut wrong = Vec::new();
            for (n, job) in jobs.into_iter().enumerate() {
                let got = std::sync::Mutex::new((false, false, false));
                run(job, &|r| {
                    let mut g = got.lock().unwrap();
                    match r {
                        JobResult::RegionRendered { .. } | JobResult::DetailWide { .. } | JobResult::FullRendered { .. } => g.0 = true,
                        JobResult::RegionFailed { superseded: false, .. } | JobResult::FullFailed { outdated: false, .. } => g.1 = true,
                        JobResult::SppFailed { .. } => g.2 = true,
                        _ => {}
                    }
                });
                let got = got.into_inner().unwrap();
                if got != (false, true, true) {
                    wrong.push(format!("job {n}: picture {}, failed {}, reason {}", got.0, got.1, got.2));
                }
            }
            let src = output_source(&path, s.clone(), 0, false, true).unwrap();
            for output in [Output::Srgb8Tables, Output::Srgb16, Output::Space(Space::DisplayP3), Output::Scene, Output::Light] {
                if !matches!(render_output(&src, Size::Full, Quality::Exact, output, &|| true), Err(Refused::NoBase(_))) {
                    wrong.push(format!("output {output:?}"));
                }
            }
            let file = std::env::temp_dir().join(format!("graineo-no-base-{}.jpg", std::process::id()));
            let mut sess = develop::Session::open_for(&path, &s).unwrap();
            if develop::export::export_with(&mut sess, &s, develop::export::Format::Jpeg { quality: 80 }, Engine::Spp, &file).is_ok() {
                wrong.push("file".into());
            }
            let _ = std::fs::remove_file(&file);
            std::env::remove_var("GRAINEO_TEST_BASE_FAILS");
            assert!(wrong.is_empty(), "{} film {film}: {wrong:?}", path.display());
        }
    }
}
