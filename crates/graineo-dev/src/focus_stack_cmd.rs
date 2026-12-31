//! Focus stacks for the test bench (crate `focus`):
//!
//! `graineo-dev focus-stack make SCENE FOLDER [--frames N] [--size WxH] [--tiles K] [--shaken I] [--dark I] [--missing I]`: a synthetic stack as DNG files
//! (scenes: `focus::synth::SCENES`); `--tiles` repeats the picture K × K times without breathing and shake, for large
//! files to measure time and memory with. `--shaken`, `--dark` (a quarter of the light, as without the flash) and
//! `--missing` spoil frame I (from 1; each may be given several times).
//!
//! `graineo-dev focus-stack merge FRAME... --out OUT.png [--fill] [--all] [--preview] [--motions FILE.json] [--method auto|pyramid|depth] [--threads N]
//! [--budget-gb G] [--leave-defects] [--without I] [--again I] [--cancel N]`: merges the files; prints times, the report and peak memory. `--again`: then once more
//! without frame I, with what the first pass had found out kept in memory, as the app does it, and the time to get it
//! from a file; the picture goes to OUT-again.png (the same as with `--without I` alone).
//! `--cancel`: then N times more, cancelled at N moments spread over the time the whole took, and how long each took to
//! end.

use anyhow::{bail, Context, Result};
use focus::{synth, Source};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

pub fn run(args: &[String]) -> Result<()> {
    match args.first().map(String::as_str) {
        Some("make") => make(&args[1..]),
        Some("merge") => merge(&args[1..]),
        _ => bail!("focus-stack make|merge … (see focus_stack_cmd.rs)"),
    }
}

fn make(args: &[String]) -> Result<()> {
    let (mut plain, mut n, mut size, mut tiles) = (Vec::new(), 10usize, (1440usize, 960usize), 1usize);
    let (mut shaken, mut dark, mut missing) = (Vec::<usize>::new(), Vec::<usize>::new(), Vec::<usize>::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().with_context(|| format!("{a}: value missing"));
        match a.as_str() {
            "--frames" => n = value()?.parse()?,
            "--shaken" => shaken.push(value()?.parse()?),
            "--dark" => dark.push(value()?.parse()?),
            "--missing" => missing.push(value()?.parse()?),
            "--tiles" => tiles = value()?.parse()?,
            "--size" => {
                let (w, h) = value()?.split_once('x').context("--size WxH")?;
                size = (w.parse()?, h.parse()?);
            }
            _ => plain.push(a.as_str()),
        }
    }
    let [scene, folder] = plain[..] else { bail!("SCENE FOLDER") };
    if !synth::SCENES.contains(&scene) {
        bail!("scenes: {:?}", synth::SCENES);
    }
    let still = tiles > 1;
    let shot = synth::Shot {
        w: size.0,
        h: size.1,
        n,
        blur: 24.0 / n as f64,
        breathing: if still { 0.0 } else { 0.04 / n as f64 },
        radial: if still { 0.0 } else { 0.004 / n as f64 },
        shake: if still { 0.0 } else { 0.5 },
        drift: 0.02,
        gain: 0.0004,
        read: 1e-6,
    };
    std::fs::create_dir_all(folder)?;
    let stack = synth::Stack::new(synth::scene(scene, &shot), shot, 7);
    for i in 0..n {
        if missing.contains(&(i + 1)) {
            continue;
        }
        let mut f = focus::Source::load(&stack, i)?;
        if shaken.contains(&(i + 1)) {
            f = shake(f);
        }
        if dark.contains(&(i + 1)) {
            let v = f.mosaic.iter().map(|v| 0.25 * v).collect();
            f = focus::frames::from_mosaic(f.path, f.info, v, f.pattern);
        }
        write_dng(&Path::new(folder).join(format!("{scene}_{:03}.dng", i + 1)), &f, tiles, i)?;
    }
    println!("{n} frames of {} x {} in {folder}", size.0 * tiles, size.1 * tiles);
    Ok(())
}

/// The camera moved by a dozen photosites while the frame was taken.
fn shake(f: focus::frames::Frame) -> focus::frames::Frame {
    let (w, h, step, n) = (f.w, f.h, f.pf, 7);
    let at = |x: usize, y: usize| f.mosaic[y * w + x];
    let v = (0..w * h).map(|j| (0..n).map(|k| at((j % w + k * step).min(w - step + j % w % step), (j / w + k / 2 * step).min(h - step + j / w % step))).sum::<f32>() / n as f32).collect();
    focus::frames::from_mosaic(f.path, f.info, v, f.pattern)
}

fn write_dng(path: &Path, f: &focus::frames::Frame, tiles: usize, i: usize) -> Result<()> {
    use develop::tiffw::{rat, srat, Ifd, Value::*};
    let (black, white) = (256.0f32, 16383.0f32);
    let (w, h) = (f.w * tiles, f.h * tiles);
    let mut data = Vec::with_capacity(w * h * 2);
    for y in 0..h {
        let row = &f.mosaic[(y % f.h) * f.w..][..f.w];
        for _ in 0..tiles {
            data.extend(row.iter().flat_map(|v| ((black + (white - black) * v).clamp(0.0, white).round() as u16).to_le_bytes()));
        }
    }
    let date = format!("2026:11:01 10:{:02}:{:02}", i / 60, i % 60);
    let exif = Ifd {
        tags: vec![(33434, Rational(vec![rat(0.01)])), (33437, Rational(vec![rat(4.0)])), (34855, Short(vec![100])), (36864, Undefined(b"0230".to_vec())), (36867, Ascii(date.clone())), (36868, Ascii(date.clone())), (37386, Rational(vec![rat(100.0)]))],
        ..Default::default()
    };
    let tags = vec![
        (254, Long(vec![0])),
        (256, Long(vec![w as u32])),
        (257, Long(vec![h as u32])),
        (258, Short(vec![16])),
        (259, Short(vec![1])),
        (262, Short(vec![32803])),
        (271, Ascii("Testcam".into())),
        (272, Ascii("Stack One".into())),
        (274, Short(vec![1])),
        (277, Short(vec![1])),
        (278, Long(vec![h as u32])),
        (284, Short(vec![1])),
        (306, Ascii(date)),
        (33421, Short(vec![2, 2])),
        (33422, Byte(vec![0, 1, 1, 2])),
        (50706, Byte(vec![1, 4, 0, 0])),
        (50707, Byte(vec![1, 1, 0, 0])),
        (50708, Ascii("Testcam Stack One".into())),
        (50714, Short(vec![black as u16])),
        (50717, Short(vec![white as u16])),
        (50721, SRational([0.8, -0.2, -0.1, -0.4, 1.2, 0.2, -0.1, 0.2, 0.7].iter().map(|v| srat(*v)).collect())),
        (50728, Rational(synth::WB.iter().map(|v| rat(1.0 / *v as f64)).collect())),
        (50778, Short(vec![21])),
    ];
    let ifd = Ifd { tags, strips: vec![data], sub_ifds: Vec::new(), exif: Some(Box::new(exif)) };
    develop::tiffw::write_ifd(std::io::BufWriter::new(std::fs::File::create(path)?), ifd)?;
    Ok(())
}

fn save(m: &focus::Merged, to: &Path) -> Result<()> {
    let px: Vec<u8> = m.px.iter().flat_map(|p| p.map(|v| (v.clamp(0.0, 1.0).sqrt() * 255.0).round() as u8)).collect();
    Ok(image::RgbImage::from_raw(m.w as u32, m.h as u32, px).context("size")?.save(to)?)
}

fn merge(args: &[String]) -> Result<()> {
    let (mut preview, mut leave, mut motions, mut again, mut cancels) = (false, false, None, None, 0usize);
    let (mut files, mut out, mut settings, mut method, mut threads) = (Vec::new(), None, focus::Settings::default(), focus::Method::Auto, 4usize);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--out" => out = it.next().map(PathBuf::from),
            // as the app calls the first pass, with the early picture
            "--preview" => preview = true,
            // how every frame lies on the reference, for comparing two runs
            "--motions" => motions = it.next().map(PathBuf::from),
            "--again" => again = it.next().and_then(|v| v.parse::<usize>().ok()),
            "--cancel" => cancels = it.next().and_then(|v| v.parse().ok()).unwrap_or(20),
            "--without" => settings.left_out = it.next().and_then(|v| v.parse::<usize>().ok()).map(|i| vec![i]),
            "--fill" => settings.border = focus::Border::Fill,
            // for comparing: what they leave behind
            "--leave-defects" => leave = true,
            "--all" => settings.left_out = Some(Vec::new()),
            "--threads" => threads = it.next().and_then(|v| v.parse().ok()).unwrap_or(4),
            "--budget-gb" => {
                if let Some(g) = it.next().and_then(|v| v.parse::<f64>().ok()) {
                    hdr::merge::set_memory_budget((g * 1e9) as u64);
                }
            }
            "--method" => {
                method = match it.next().map(String::as_str) {
                    Some("pyramid") => focus::Method::Sharpest,
                    Some("depth") => focus::Method::Depth,
                    _ => focus::Method::Auto,
                }
            }
            _ => files.push(PathBuf::from(a)),
        }
    }
    // finished pictures the way the app reads them
    if files.first().is_some_and(|f| rawdev::finished_frames::is_finished(f)) {
        let source = rawdev::focus_merged::Files::new(&files);
        return merge_from(&source, &|| 0, [preview, leave], motions, again, cancels, out, settings, method, threads);
    }
    let source = focus::files::RawFiles::new(files);
    merge_from(&source, &|| source.decoded(), [preview, leave], motions, again, cancels, out, settings, method, threads)
}

/// `decoded`: how many files were decoded so far.
#[allow(clippy::too_many_arguments)]
fn merge_from(source: &dyn Source, decoded: &(dyn Fn() -> usize + Sync), [preview, leave]: [bool; 2], motions: Option<PathBuf>, again: Option<usize>, cancels: usize, out: Option<PathBuf>, settings: focus::Settings, method: focus::Method, threads: usize) -> Result<()> {
    let cancel = AtomicBool::new(false);
    let ctl = focus::Control { cancel: &cancel, progress: &|_| {} };
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build()?;
    pool.install(|| -> Result<()> {
        let t = Instant::now();
        let (planned, first_most, first_live) = crate::footprint::highest(|| -> Result<_> {
            let survey = focus::survey(source, preview || again.is_some(), &ctl)?;
            let plan = survey.plan(&settings, &ctl)?;
            survey.preview(&plan, &ctl)?;
            Ok((survey, plan))
        });
        let (survey, mut plan) = planned?;
        println!("{} defects of the sensor", plan.defects.len());
        if leave {
            plan.defects.clear();
        }
        let first = t.elapsed().as_secs_f64();
        let (between, held) = (crate::footprint::now().unwrap_or(0), crate::footprint::allocated());
        let told = focus::memory::Forecast::of(source, &plan);
        println!("need: {} MB beside {} MB held (footprint {} MB), room {:?} MB, card {}, {:?}", told.bytes >> 20, held >> 20, crate::footprint::now().unwrap_or(0) >> 20, told.room.map(|r| r >> 20), told.card, told.cut);
        let (m, second_most, second_live) = crate::footprint::highest(|| focus::fuse(source, &plan, method, None, &ctl));
        let m = m?;
        println!("footprint: first pass {} MB ({} allocated), between {} MB ({}), second pass {} MB ({})", first_most >> 20, first_live >> 20, between >> 20, held >> 20, second_most >> 20, second_live >> 20);
        let r = &plan.report;
        println!("{} frames, {} x {}: plan {first:.1} s, merge {:.1} s, peak {:.0} MB, {} files decoded", source.len(), m.w, m.h, t.elapsed().as_secs_f64() - first, crate::hdr_cmd::peak_rss_mb(), decoded());
        println!("reference {}, left out {:?}, breathing {:.3}, {:?}", r.reference, r.left_out, r.breathing, r.warnings);
        if let Some(to) = motions {
            std::fs::write(to, serde_json::to_string(&(plan.w, plan.h, &plan.motion))?)?;
        }
        if let Some(out) = &out {
            save(&m, out)?;
        }
        drop((plan, m));
        if cancels > 0 {
            time_to_end(source, &settings, method, t.elapsed().as_secs_f64(), cancels);
        }
        if let Some(i) = again {
            let before = decoded();
            let t = Instant::now();
            let plan = survey.plan(&focus::Settings { left_out: Some(vec![i]), ..settings.clone() }, &ctl)?;
            let planned = t.elapsed().as_secs_f64();
            let early = survey.preview(&plan, &ctl)?.context("pictures")?;
            let first = t.elapsed().as_secs_f64();
            let m = focus::fuse(source, &plan, method, None, &ctl)?;
            println!("again without {i}: first picture ({} x {}) {first:.2} s (plan {planned:.2} s), merge {:.1} s, kept {} MB, peak {:.0} MB, {} files decoded", early.w, early.h, t.elapsed().as_secs_f64() - first, survey.bytes() >> 20, crate::hdr_cmd::peak_rss_mb(), decoded() - before);
            if let Some(out) = &out {
                save(&m, &out.with_file_name(format!("{}-again.png", out.file_stem().unwrap_or_default().to_string_lossy())))?;
                drop(m);
                let file = out.with_extension("survey");
                let t = Instant::now();
                survey.write(&file, b"")?;
                let (written, t) = (t.elapsed().as_secs_f64(), Instant::now());
                focus::Survey::read(&file, b"", source, &ctl)?.context("survey file")?;
                println!("as a file: {} MB, written in {written:.2} s, read in {:.2} s", std::fs::metadata(&file)?.len() >> 20, t.elapsed().as_secs_f64());
                std::fs::remove_file(&file)?;
            }
        }
        Ok(())
    })
}

/// Computes the stack `n` times, each cancelled at another moment of the `whole` seconds it takes, and prints how long
/// it went on after that.
fn time_to_end(source: &dyn Source, settings: &focus::Settings, method: focus::Method, whole: f64, n: usize) {
    let mut late: Vec<(f64, f64)> = Vec::new();
    for k in 0..n {
        let after = (k as f64 + 0.5) / n as f64 * whole;
        let cancel = AtomicBool::new(false);
        let ctl = focus::Control { cancel: &cancel, progress: &|_| {} };
        let compute = || -> Result<focus::Merged, focus::Error> {
            let survey = focus::survey(source, true, &ctl)?;
            let plan = survey.plan(settings, &ctl)?;
            survey.preview(&plan, &ctl)?;
            focus::fuse(source, &plan, method, None, &ctl)
        };
        let (ended, asked) = std::thread::scope(|s| {
            let asked = s.spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs_f64(after));
                cancel.store(true, Ordering::Relaxed);
                Instant::now()
            });
            let cancelled = compute().is_err();
            (cancelled.then(Instant::now), asked.join().expect("timer"))
        });
        if let Some(ended) = ended {
            late.push((ended.duration_since(asked).as_secs_f64(), after));
        }
    }
    late.sort_by(|a, b| a.0.total_cmp(&b.0));
    if let Some(most) = late.last() {
        let mean = late.iter().map(|l| l.0).sum::<f64>() / late.len() as f64;
        println!("cancelled {} times: ended after {mean:.2} s, median {:.2} s, at most {:.2} s (asked at {:.1} s of {whole:.1} s)", late.len(), late[late.len() / 2].0, most.0, most.1);
        println!("  {}", late.iter().rev().take(6).map(|l| format!("{:.2} s at {:.1} s", l.0, l.1)).collect::<Vec<_>>().join(", "));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key no earlier run left a result under in the cache.
    fn key(file: i64, number: u64) -> String {
        format!("f{file}-{:08x}{number:08x}", std::process::id())
    }

    /// Room for all frames: each file is decoded once. Room for one, or for none: the others are read again. The picture is
    /// the same.
    #[test]
    fn a_file_is_decoded_once_when_there_is_room() {
        let folder = std::env::temp_dir().join(format!("graineo-focus-files-{}", std::process::id()));
        make(&["slope", &folder.to_string_lossy(), "--frames", "4", "--size", "464x304"].map(String::from)).unwrap();
        let paths: Vec<PathBuf> = (1..=4).map(|i| folder.join(format!("slope_{i:03}.dng"))).collect();
        let cancel = AtomicBool::new(false);
        let ctl = focus::Control { cancel: &cancel, progress: &|_| {} };
        let one = 464 * 304 * 2;
        let merged = [u64::MAX, one, 0].map(|room| {
            let source = focus::files::RawFiles::with_room(paths.clone(), room);
            let plan = focus::plan(&source, &focus::Settings { left_out: Some(Vec::new()), ..Default::default() }, None, &ctl).unwrap();
            assert_eq!(source.decoded(), 4);
            let m = focus::fuse(&source, &plan, focus::Method::Auto, None, &ctl).unwrap();
            (m.px, source.decoded())
        });
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(merged.each_ref().map(|m| m.1), [4, 7, 8]);
        assert!(merged[0].0 == merged[1].0 && merged[0].0 == merged[2].0);
    }

    /// As the app computes it: a frame left out, taken back and another border use what the first computation found out,
    /// and give the pictures a computation from the files gives.
    #[test]
    fn a_change_of_the_stack_gives_the_picture_of_a_new_computation() {
        use rawdev::merged::{self, MergedSource};
        let folder = std::env::temp_dir().join(format!("graineo-focus-change-{}", std::process::id()));
        make(&["slope", &folder.to_string_lossy(), "--frames", "6", "--size", "464x304"].map(String::from)).unwrap();
        let paths: Vec<PathBuf> = (1..=6).map(|i| folder.join(format!("slope_{i:03}.dng"))).collect();
        let cancel = AtomicBool::new(false);
        let mut number = 0;
        // early picture and result
        let mut compute = |left_out: &[usize], border| {
            number += 1;
            let settings = focus::Settings { border, left_out: Some(left_out.to_vec()), ..Default::default() };
            let src = MergedSource::new_focus(815, paths.clone(), settings, key(815, number), String::new());
            let (mut early, mut full) = (None, None);
            merged::compute_with(&src, &cancel, &|_, _| {}, &mut |m, _| drop(early.get_or_insert_with(|| m.px.clone())), &mut |m, _| full = Some(m.px.clone())).unwrap();
            (early.unwrap(), full.unwrap())
        };
        use focus::Border::{Crop, Fill};
        let choices: [(&[usize], _); 4] = [(&[], Crop), (&[2], Crop), (&[], Crop), (&[2, 4], Fill)];
        merged::set_live(Some(815));
        let kept = choices.map(|(l, b)| compute(l, b));
        merged::set_live(None);
        assert_eq!(merged::live_bytes(), 0);
        for (k, (l, b)) in kept.iter().zip(choices) {
            let new = compute(l, b);
            let most = |a: &[[f32; 3]], b: &[[f32; 3]]| {
                assert_eq!(a.len(), b.len());
                a.iter().flatten().zip(b.iter().flatten()).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max)
            };
            let off = (most(&k.0, &new.0), most(&k.1, &new.1));
            println!("without {l:?}, {b:?}: largest difference {off:?}");
            assert!(off.0 < 1e-3 && off.1 < 1e-3, "without {l:?}, {b:?}: {off:?}");
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// Corrections as the app computes them: off they change nothing, on only their place, and a second one leaves the
    /// first as it was; computed anew after the photo was left the picture is the same. With `GRAINEO_FOCUS_FILES` the
    /// times on a real stack are measured.
    #[test]
    fn corrections_lie_on_the_stack() {
        use rawdev::merged::{self, MergedSource};
        let real = std::env::var_os("GRAINEO_FOCUS_FILES").map(PathBuf::from);
        let folder = real.clone().unwrap_or_else(|| std::env::temp_dir().join(format!("graineo-focus-corrections-{}", std::process::id())));
        if real.is_none() {
            make(&["steps", &folder.to_string_lossy(), "--frames", "6", "--size", "464x304"].map(String::from)).unwrap();
        }
        let mut paths: Vec<PathBuf> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_file()).collect();
        paths.sort();
        let last = paths.len() - 1;
        let stroke = |x: f32, from: usize, to: usize| focus::Correction {
            from,
            to,
            mask: masks::Mask::Brush { points: vec![[x, 0.5], [x + 0.04, 0.52]], radius: 0.05, hardness: 0.6, flow: 1.0, density: 1.0, auto: None },
            off: false,
            within: None,
        };
        let cancel = AtomicBool::new(false);
        let mut number = 0;
        let mut compute = |name: &str, corrections: Vec<focus::Correction>| {
            number += 1;
            let base = key(817, if corrections.is_empty() { number } else { 1 });
            let settings = focus::Settings { left_out: Some(Vec::new()), corrections, ..Default::default() };
            let src = MergedSource::new_focus(817, paths.clone(), settings, key(817, number), base);
            let t = Instant::now();
            let (mut early, mut full, mut at) = (None, None, 0.0);
            let meta = merged::compute_with(&src, &cancel, &|_, _| {}, &mut |_, _| drop(early.get_or_insert(t.elapsed().as_secs_f64())), &mut |m, _| (full, at) = (Some(m.px.clone()), t.elapsed().as_secs_f64())).unwrap();
            println!("{name}: early picture {:.2} s, full resolution {at:.2} s, stored {:.2} s; {} MB kept", early.unwrap(), t.elapsed().as_secs_f64(), merged::live_bytes() >> 20);
            (full.unwrap(), meta.size().unwrap())
        };
        merged::set_live(Some(817));
        let (none, [w, _]) = compute("stack", Vec::new());
        let (a, b) = (stroke(0.3, last, last), stroke(0.6, 1, 3));
        let off = |c: &focus::Correction| focus::Correction { off: true, ..c.clone() };
        let one = compute("painted from one frame", vec![a.clone()]).0;
        let two = compute("a second place, stacked from three", vec![a.clone(), b.clone()]).0;
        let first_off = compute("the first switched off", vec![off(&a), b.clone()]).0;
        let none_on = compute("both off", vec![off(&a), off(&b)]).0;
        merged::set_live(None);
        assert_eq!(merged::live_bytes(), 0);
        let anew = compute("both, the photo opened anew", vec![a.clone(), b.clone()]).0;
        assert!(none_on == none, "switched off a correction changes nothing");
        assert!(anew == two, "kept or computed anew");
        let differ = |a: &[[f32; 3]], b: &[[f32; 3]]| a.iter().zip(b).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| (i % w) as f32 / w as f32).fold((1f32, 0f32, 0usize), |m, x| (m.0.min(x), m.1.max(x), m.2 + 1));
        let (x0, x1, n) = differ(&none, &one);
        assert!(n > 100 && x0 > 0.2 && x1 < 0.45, "{x0} {x1} {n}");
        let (x0, x1, n) = differ(&one, &two);
        assert!(n > 100 && x0 > 0.5 && x1 < 0.75, "{x0} {x1} {n}");
        let (x0, x1, _) = differ(&two, &first_off);
        assert!(x0 > 0.2 && x1 < 0.45);
        if real.is_none() {
            std::fs::remove_dir_all(&folder).unwrap();
        }
    }

    /// Time and progress shown (0 … 1) while `src` is computed.
    fn course(src: &rawdev::merged::MergedSource) -> Vec<(f32, f32)> {
        let ended = AtomicBool::new(false);
        std::thread::scope(|s| {
            let watch = s.spawn(|| {
                let (t, mut seen) = (Instant::now(), Vec::new());
                while !ended.load(Ordering::Relaxed) {
                    if let Some(j) = rawdev::merged::jobs().iter().find(|j| j.file == src.file) {
                        seen.push((t.elapsed().as_secs_f32(), j.overall()));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                seen
            });
            let done = rawdev::merged::run_job(src, "stack", &mut |_, _| {});
            ended.store(true, Ordering::Relaxed);
            done.unwrap();
            watch.join().unwrap()
        })
    }

    /// The progress never goes back and starts where the work does: a kept first pass takes no share of it. With
    /// `GRAINEO_FOCUS_FILES` (a folder of frames) it is measured on them how far the progress is from the time passed.
    #[test]
    fn the_progress_follows_the_work() {
        use rawdev::merged::{self, MergedSource};
        let real = std::env::var_os("GRAINEO_FOCUS_FILES").map(PathBuf::from);
        let folder = real.clone().unwrap_or_else(|| std::env::temp_dir().join(format!("graineo-focus-progress-{}", std::process::id())));
        if real.is_none() {
            make(&["slope", &folder.to_string_lossy(), "--frames", "8", "--size", "464x304"].map(String::from)).unwrap();
        }
        let mut paths: Vec<PathBuf> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_file()).collect();
        paths.sort();
        let compute = |number: u64, left_out: Vec<usize>| {
            let settings = focus::Settings { left_out: Some(left_out), ..Default::default() };
            course(&MergedSource::new_focus(816, paths.clone(), settings, key(816, number), String::new()))
        };
        merged::set_live(Some(816));
        let new = compute(1, Vec::new());
        let memory = compute(2, vec![1]);
        merged::set_live(None);
        for (name, seen) in [("new", new), ("first pass kept", memory)] {
            let all = seen.last().unwrap().0;
            let off = seen.iter().map(|(t, p)| (p - t / all).abs()).fold(0f32, f32::max);
            let jump = seen.windows(2).map(|w| w[1].1 - w[0].1).fold(0f32, f32::max);
            println!("{name}: {all:.1} s, at most {:.0} % from the time passed, largest step {:.0} %", off * 100.0, jump * 100.0);
            let at = |q: f32| seen.iter().find(|s| s.0 >= q * all).unwrap().1 * 100.0;
            println!("  shown at each tenth of the time: {:?}", (1..10).map(|k| at(k as f32 / 10.0).round()).collect::<Vec<_>>());
            assert!(seen.windows(2).all(|w| w[1].1 >= w[0].1), "{name}: {seen:?}");
            assert!(jump < 0.25, "{name}: a step of {jump}");
        }
        if real.is_none() {
            std::fs::remove_dir_all(&folder).unwrap();
        }
    }
}
