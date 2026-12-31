//! `graineo-dev compute-paths <file> [--only=<text>] [--places=<text>] [--csv] [--compare]`: the list of the computing steps
//! ([`pools::compute_path`]) for one photo. A set of settings is computed at the places where the app needs a picture (fitted
//! view, wide-gamut view, crop, whole image, files and print in two colour spaces); below each picture stand its time,
//! a checksum of its pixels, and every step with a card path that ran on the processor, with the reason and the time.
//!
//! The checksums tell whether two builds make the same pictures. Every picture is computed twice and the second one is
//! listed: the first also pays for what is computed once per photo (`--first`: list the first one). `--only`: settings
//! whose name contains the text, `--places`: places likewise. `--csv`: one line per step for a table.
//!
//! `--compare`: also how far the crop and the export in sRGB are from the same place of the whole image, in steps of 255;
//! (Sigma) a crop whose exact base is missing must be an error.
//!
//! `--files`: instead the files and prints of the photo, see [`crate::compute_paths_files`].
//!
//! Run it with `GRAINEO_DATA_DIR`; only reads the photo.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use develop::Settings;
use pools::compute_path::{self, Way};

/// Longest edge of the fitted view.
const EDGE: usize = 2048;

/// A picture as the checksum sees it.
type Pixels = (usize, usize, u64, Vec<u16>);
type Draw<'a> = Box<dyn FnMut(&Settings) -> Result<Option<Pixels>, String> + 'a>;

pub(crate) fn checksum(values: impl Iterator<Item = u32>) -> u64 {
    values.fold(0xcbf2_9ce4_8422_2325, |h, v| (h ^ u64::from(v)).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(23))
}

fn rgb16(i: develop::Rgb16) -> Option<Pixels> {
    Some((i.width, i.height, checksum(i.data.iter().map(|&v| v.into())), i.data))
}

fn floats(w: usize, h: usize, data: &[f32]) -> Option<Pixels> {
    Some((w, h, checksum(data.iter().map(|v| v.to_bits())), Vec::new()))
}

/// Mean, 99.9th percentile and largest deviation of `part` (`w` wide, from `at` on) from `full`, in steps of 255.
fn difference(full: &[u16], fw: usize, at: [usize; 2], part: &[u16], w: usize) -> String {
    let mut d: Vec<u16> = Vec::with_capacity(part.len());
    for (y, row) in part.chunks_exact(3 * w).enumerate() {
        let from = 3 * ((at[1] + y) * fw + at[0]);
        d.extend(row.iter().zip(&full[from..from + row.len()]).map(|(a, b)| a.abs_diff(*b)));
    }
    let mean = d.iter().map(|&v| f64::from(v)).sum::<f64>() / d.len().max(1) as f64;
    d.sort_unstable();
    let at = |q: f64| f64::from(d[((d.len() - 1) as f64 * q) as usize]) / 257.0;
    format!("mean {:.3}, 99.9 % {:.2}, largest {:.2}", mean / 257.0, at(0.999), at(1.0))
}

/// The settings: each step outside the kernels on its own, and the usual ones.
pub(crate) fn cases() -> Vec<(&'static str, Settings)> {
    let d = Settings::default;
    let film = develop::film::FilmSettings { active: true, stock: "kodak_portra_400".into(), ..Default::default() };
    let mut zones = d();
    zones.tone_eq.zones[2] = 0.5;
    let mut fringe = d();
    fringe.spp_defringe.green = Some(develop::spp_defringe::Band { hue: 30.0, range: 0.5, amount: 0.8 });
    let mut hsl = [[0.0f32; 3]; 8];
    hsl[1] = [0.2, 0.3, 0.1];
    let look = Settings { clarity: 0.3, sharpen: 0.8, hsl, vignette: -0.3, ..d() };
    let mut gray = Settings { monochrome: true, ..d() };
    gray.gray_mix[1] = 0.4;
    let mut tint = d();
    tint.raw.calibration[6] = 0.3;
    let old = |s: Settings| Settings { process: develop::process::LEGACY, ..s };
    let spots = Settings { spots: vec![develop::spots::Spot { clone: false, center: [0.4, 0.4], source: [0.5, 0.5], radius: 0.02, opacity: 1.0 }], ..d() };
    vec![
        ("default", d()),
        ("exposure and tones", Settings { exposure: 0.4, contrast: 0.3, highlight: -0.6, shadow: 0.5, ..d() }),
        ("look stage", look.clone()),
        ("look stage, process 1", old(look)),
        ("dehaze and fill light", Settings { dehaze: 0.4, fill_light: 0.5, ..d() }),
        ("tone equalizer", zones.clone()),
        ("tone equalizer, process 1", old(zones.clone())),
        ("tone equalizer mask view", Settings { tone_eq_mask: true, ..zones }),
        ("noise brake", Settings { noise_brake: develop::NoiseBrake::Color, fill_light: 0.5, ..d() }),
        ("black and white", Settings { monochrome: true, ..d() }),
        ("black and white mixer", gray),
        ("shadow tint", tint),
        ("Sigma sharpness", Settings { sigma_sharpness: 1.0, ..d() }),
        ("Sigma fringe correction", fringe),
        ("vignette alone", Settings { vignette: -0.3, ..d() }),
        ("retouching", spots),
        ("crop and angle", Settings { crop: [0.5, 0.5, 0.8, 0.8], crop_angle: 1.5, ..d() }),
        ("film", Settings { film: film.clone(), ..d() }),
        ("film, half amount", Settings { film, profile_amount: 0.5, ..d() }),
        ("colour mode", Settings { color_mode: Some("Vivid".into()), ..d() }),
    ]
}

pub fn run(args: &[String]) -> Result<()> {
    let file = Path::new(args.first().context("file missing")?);
    let text = |n: &str| args.iter().find_map(|a| a.strip_prefix(n)).unwrap_or_default().to_string();
    let (only, only_places) = (text("--only="), text("--places="));
    if args.iter().any(|a| a == "--files") {
        return crate::compute_paths_files::run(file, &only, &only_places);
    }
    let (csv, first) = (args.iter().any(|a| a == "--csv"), args.iter().any(|a| a == "--first"));
    let compare = args.iter().any(|a| a == "--compare");
    // where the crop starts
    let mut corner = [0; 2];
    let sigma = file.extension().is_some_and(|e| e.eq_ignore_ascii_case("x3f"));
    // as an output (`engine::picture::render_output`)
    let export = |s: &Settings, space| -> Result<Option<Pixels>, String> {
        pools::card::with_purpose(pools::card::Purpose::Export, || {
            if sigma {
                let mut session = develop::Session::open_for(file, s).map_err(|e| e.to_string())?;
                return develop::export::picture(&mut session, s, develop::export::Engine::Spp, develop::export::Encoding::Wide(space)).map(rgb16).map_err(|e| e.to_string());
            }
            let mut doc = rawdev::RawDoc::open_for_output(file, s, &|| true)?.ok_or("not opened")?;
            rawdev::lightroom::apply_orientation(&mut doc);
            rawdev::export::render_color(&doc, s, space).map(rgb16)
        })
    };
    let mut places: Vec<(&str, Draw)> = Vec::new();
    if sigma {
        let session = develop::Session::open(file).map_err(|e| anyhow::anyhow!("{e}"))?;
        let cal = session.cal.clone();
        let [w, h] = session.size();
        corner = [w / 4, h / 4];
        let region = [w / 4, h / 4, 1200, 900];
        let session = std::rc::Rc::new(session);
        let base = {
            let session = session.clone();
            std::rc::Rc::new(move |s: &Settings| session.ensure_spp(s))
        };
        use develop::session as ses;
        let (b, c) = (base.clone(), cal.clone());
        places.push(("fitted view", Box::new(move |s| { let b = b(s)?; Ok(rgb16(ses::Preview::from_spp(&b, b.matrix(&c), EDGE).render(&c, s))) })));
        let (b, c) = (base.clone(), cal.clone());
        places.push(("wide-gamut view", Box::new(move |s| { let b = b(s)?; Ok(ses::Preview::from_spp(&b, b.matrix(&c), EDGE).render_wide(&c, s)?.and_then(|i| floats(i.width, i.height, &i.data))) })));
        let (b, c) = (base.clone(), cal.clone());
        places.push(("crop 100 %", Box::new(move |s| Ok(ses::region_from_base(&c, &*b(s)?, s, region).and_then(rgb16)))));
        let (b, c) = (base.clone(), cal.clone());
        places.push(("grain loupe 200 %", Box::new(move |s| if s.film.is_active() { ses::grain_region_from_base(&c, &*b(s)?, s, [region[0], region[1], 400, 300], 2).map(rgb16) } else { Ok(None) })));
        let (b, c) = (base, cal);
        places.push(("whole image", Box::new(move |s| Ok(ses::full_from_base(&c, &*b(s)?, s).and_then(rgb16)))));
    } else {
        let mut doc = rawdev::RawDoc::open(file, &|| true).map_err(anyhow::Error::msg)?.context("not opened")?;
        rawdev::lightroom::apply_orientation(&mut doc);
        let doc = std::rc::Rc::new(doc);
        let [w, h] = doc.full_size;
        corner = [w / 4, h / 4];
        let region = [w / 4, h / 4, 1200.min(w / 2), 900.min(h / 2)];
        let d = doc.clone();
        places.push(("fitted view", Box::new(move |s| Ok(rgb16(d.render_preview(s))))));
        let d = doc.clone();
        places.push(("wide-gamut view", Box::new(move |s| Ok(rawdev::color::render_preview_encoded(&d, s)?.and_then(|i| floats(i.width, i.height, &i.rgb))))));
        let d = doc.clone();
        places.push(("crop 100 %", Box::new(move |s| d.render_region(s, region).map(rgb16))));
        let d = doc.clone();
        places.push(("grain loupe 200 %", Box::new(move |s| if s.film.is_active() { d.render_grain_region(s, [region[0], region[1], 400, 300], 2).map(rgb16) } else { Ok(None) })));
        places.push(("whole image", Box::new(move |s| doc.render_full(s).map(rgb16))));
    }
    if sigma {
        // the sRGB files of a Sigma photo take the way of the view, printing always the one with the wide gamut
        let file_of = |fine: bool| {
            move |s: &Settings| {
                pools::card::with_purpose(pools::card::Purpose::Export, || {
                    let mut session = develop::Session::open_for(file, s).map_err(|e| e.to_string())?;
                    if fine { session.render_full_fine_cropped(s) } else { session.render_full_cropped(s) }.map(rgb16)
                })
            }
        };
        places.push(("file sRGB, 8 bit", Box::new(file_of(false))));
        places.push(("file sRGB, 16 bit", Box::new(file_of(true))));
    }
    places.push((if sigma { "print sRGB" } else { "file and print sRGB" }, Box::new(move |s| export(s, graineo_color::Space::Srgb))));
    places.push(("file and print Display P3", Box::new(move |s| export(s, graineo_color::Space::DisplayP3))));
    if compare && sigma {
        // a session that never made the exact base
        let mut quick = develop::Session::open(file).map_err(|e| anyhow::anyhow!("{e}"))?;
        places.push(("crop, base missing", Box::new(move |s| quick.render_region(s, [corner[0], corner[1], 1200, 900]).map(rgb16))));
    }
    let name = file.file_name().unwrap_or_default().to_string_lossy().to_string();
    if csv {
        println!("file;settings;place;picture ms;step;way;reason;times;step ms");
    }
    for (case, s) in cases().into_iter().filter(|(n, _)| n.contains(&only)) {
        let mut pictures = Vec::new();
        for (place, draw) in places.iter_mut().filter(|(n, _)| n.contains(&only_places)) {
            if !first {
                drop(draw(&s));
            }
            let before = compute_path::all();
            let t = Instant::now();
            let (done, slip) = compute_path::collect(|| draw(&s));
            let time = t.elapsed();
            let steps = compute_path::since(&before);
            // the steps of this picture alone name the same as the list of the session (nothing else runs)
            let named = |v: &[compute_path::Row]| v.iter().map(|r| (r.stage, r.way, r.reason, r.count)).collect::<Vec<_>>();
            if named(&slip) != named(&steps) {
                println!("{name} | {case} | {place}: steps missing on the slip: {:?}, listed {:?}", named(&slip), named(&steps));
            }
            let (w, h, sum, data) = match done {
                Ok(Some(p)) => p,
                Ok(None) => continue,
                Err(e) => {
                    println!("{name} | {case} | {place}: {e}");
                    continue;
                }
            };
            let ms = |t: Duration| t.as_secs_f64() * 1e3;
            if csv {
                for r in &steps {
                    println!("{name};{case};{place};{:.0};{:?};{};{};{};{:.0}", ms(time), r.stage, r.way.key(), r.reason, r.count, ms(r.total));
                }
                continue;
            }
            println!("{name} | {case} | {place}: {w}×{h} {sum:016x} {:.0} ms", ms(time));
            for r in steps.iter().filter(|r| r.way != Way::Card) {
                println!("    {}", r.line());
            }
            if compare && !data.is_empty() {
                pictures.push((*place, w, h, data));
            }
        }
        // a crop setting moves the crop inside the whole image: only whole pictures are comparable then
        let whole = pictures.iter().find(|p| p.0 == "whole image");
        for (place, w, h, data) in &pictures {
            let Some((_, fw, _, full)) = whole.filter(|f| *place != "whole image" && *place != "file and print Display P3" && f.1 >= *w && f.2 >= *h) else { continue };
            let at = match () {
                _ if place.starts_with("crop") && s.crop_angle == 0.0 => corner,
                _ if (*fw) == *w => [0, 0],
                _ => continue,
            };
            println!("    {place} against the whole image: {}", difference(full, *fw, at, data, *w));
        }
    }
    Ok(())
}
