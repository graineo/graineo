//! GPU side of the banded detail stage (`raw::bands`, CPU side in `crates/raw/tests/bands.rs`): the GPU demosaic
//! (RCD, Markesteijn) and the GPU noise reduction + capture sharpening in fixed row bands (each with its margin, in
//! shuffled order) against the same GPU kernels on the whole image. Skipped without a GPU.
//!
//! The GPU lens correction is not compared: its kernel reads the lens grid at the pixel's position in the buffer, so a
//! band would need a row offset in the shader (see `docs/analyse-baender-bayer-xtrans-2026-12-09.md`).
//!
//! Times (whole detail stage against the bands of a 1 MP window at 100 %), release profile:
//! `GRAINEO_TEST_BAND_PHOTOS=<folder> cargo test -p rawdev --release --test bands_gpu -- --ignored --nocapture --test-threads 1`

use std::time::{Duration, Instant};

use raw::bands::{self, Detail, Margins, Mosaic};
use raw::development::Demosaic;
use raw::lens::{Correction, LensOptions};
use raw::noise::{self, NoiseModel, NoiseReduction};
use raw::sharpness::{self, Sharpness};
use raw::{Region, Sensor};

const NR: NoiseReduction = NoiseReduction { luminance: 30.0, luminance_detail: 50.0, color: 25.0, color_detail: 50.0 };

fn synthetic(sensor: Sensor, w: usize, h: usize) -> (Vec<f32>, [[u8; 6]; 6], Demosaic) {
    let (pat, dm) = if sensor == Sensor::Bayer { (bands::BAYER_RGGB, Demosaic::Rcd) } else { (bands::XTRANS, Demosaic::Markesteijn3) };
    (bands::synthetic_mosaic(w, h, pat, 7), pat, dm)
}

fn gpu_demosaic(sensor: Sensor, pat: [[u8; 6]; 6]) -> impl Fn(&[f32], usize, usize) -> Vec<[f32; 3]> {
    move |m, w, h| match sensor {
        Sensor::Bayer => rawdev::gpu::rcd::rcd(m, w, h, [[pat[0][0], pat[0][1]], [pat[1][0], pat[1][1]]]).expect("GPU RCD"),
        _ => rawdev::gpu::xtrans::markesteijn(m, w, h, pat).expect("GPU Markesteijn"),
    }
}

fn profile() -> noise::Profile {
    noise::image_profile(NoiseModel { a: [2e-4; 3], b: [4e-5; 3] }, 1.0)
}

fn job<'a>(p: &noise::Profile, w: usize, h: usize, clip: f32) -> rawdev::gpu::Job<'a> {
    let s = Sharpness::default();
    rawdev::gpu::Job {
        noise: noise::parameter(p, &NR, w, h, Some(noise::REC709_LUMINANCE)),
        sharpen: Some((s.strength, sharpness::kernel(s.sigma), s.iterations, s.threshold, clip)),
        lens: None,
    }
}

fn report(what: &str, case: &str, d: bands::Diff) {
    eprintln!("{case}: {what}: {}", if d.equal { "bitgleich".to_string() } else { format!("{} Werte anders, max {:.3e} bei {:?}", d.count, d.max, d.at) });
}

#[test]
fn gpu_demosaic_bands_equal_whole() {
    if rawdev::gpu::gpu_for_test().is_none() {
        eprintln!("skipped: no GPU");
        return;
    }
    for sensor in [Sensor::Bayer, Sensor::XTrans] {
        let (w, h) = (1206, 1560);
        let (norm, pat, dm) = synthetic(sensor, w, h);
        let m = Mosaic { norm: &norm, w, h, pat, sensor, demosaic: dm, crop: Region { x: 0, y: 0, w, h } };
        let f = gpu_demosaic(sensor, pat);
        let whole = f(&norm, w, h);
        let mut out = vec![[f32::NAN; 3]; w * h];
        // full-width bands (the GPU demosaic of a narrower box is not used by the app: with a card the whole stage)
        let ps = bands::parts(w, h, [w, 240]);
        for i in bands::shuffled(ps.len(), 3) {
            let r = ps[i];
            let part = bands::demosaic_part_with(&m, r, Margins::SAFE.demosaic, bands::PERIOD, &f);
            for (yy, row) in part.chunks_exact(r[2]).enumerate() {
                out[(r[1] + yy) * w + r[0]..(r[1] + yy) * w + r[0] + r[2]].copy_from_slice(row);
            }
        }
        let d = bands::diff(&whole, &out, w);
        report("GPU-Demosaik", &format!("{sensor:?}"), d);
        assert!(d.equal, "{sensor:?}: GPU demosaic in bands differs: {d:?}");
    }
}

#[test]
fn gpu_noise_sharpen_bands_equal_whole() {
    if rawdev::gpu::gpu_for_test().is_none() {
        eprintln!("skipped: no GPU");
        return;
    }
    let (w, h) = (1206, 1560);
    let (norm, pat, dm) = synthetic(Sensor::XTrans, w, h);
    let src = raw::development::demosaic_mosaic(&norm, w, h, pat, dm, Sensor::XTrans);
    let p = profile();
    let whole = rawdev::gpu::detail(&src, w, h, &job(&p, w, h, 0.95)).expect("GPU detail");
    let margin = Margins::SAFE.noise + Margins::SAFE.sharpen;
    let mut out = vec![[f32::NAN; 3]; w * h];
    let ps = bands::parts(w, h, [500, 240]);
    for i in bands::shuffled(ps.len(), 9) {
        let r = ps[i];
        let part = bands::part_with(&src, w, h, r, margin, &|px, ww, hh| {
            *px = rawdev::gpu::detail(px, ww, hh, &job(&p, ww, hh, 0.95)).expect("GPU detail");
        });
        for (yy, row) in part.chunks_exact(r[2]).enumerate() {
            out[(r[1] + yy) * w + r[0]..(r[1] + yy) * w + r[0] + r[2]].copy_from_slice(row);
        }
    }
    let d = bands::diff(&whole, &out, w);
    report("GPU-Rauschminderung + Grundschärfe", "X-Trans (synthetisch)", d);
    assert!(d.equal, "GPU noise reduction + sharpening in bands differs: {d:?}");
}

fn median(mut v: Vec<Duration>) -> f64 {
    v.sort();
    v[v.len() / 2].as_secs_f64() * 1000.0
}

fn time(runs: usize, f: &mut dyn FnMut()) -> f64 {
    f();
    median((0..runs).map(|_| {
        let t = Instant::now();
        f();
        t.elapsed()
    }).collect())
}

/// Processor time (user + system, all threads) of the process so far.
fn cpu_now() -> Duration {
    // SAFETY: getrusage fills the zeroed structure it is given
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    let tv = |t: libc::timeval| Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64);
    tv(u.ru_utime) + tv(u.ru_stime)
}

/// Median wall time and median processor time (ms): the processor time is the work, nearly independent of the load of
/// other processes on the machine.
fn time_cpu(runs: usize, f: &mut dyn FnMut()) -> (f64, f64) {
    f();
    let (mut wall, mut cpu) = (Vec::new(), Vec::new());
    for _ in 0..runs {
        let (t, c) = (Instant::now(), cpu_now());
        f();
        wall.push(t.elapsed());
        cpu.push(cpu_now() - c);
    }
    (median(wall), median(cpu))
}

struct Input {
    name: String,
    norm: Vec<f32>,
    w: usize,
    h: usize,
    pat: [[u8; 6]; 6],
    sensor: Sensor,
    dm: Demosaic,
    crop: Region,
    profile: noise::Profile,
    lens: Option<Correction>,
    clip: f32,
}

fn inputs() -> Vec<Input> {
    let mut v = Vec::new();
    if let Some(dir) = std::env::var_os("GRAINEO_TEST_BAND_PHOTOS") {
        let mut files: Vec<_> = std::fs::read_dir(&dir).expect("folder").flatten().map(|e| e.path()).collect();
        files.sort();
        for path in files {
            if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("x3f") || e.eq_ignore_ascii_case("xmp")) {
                continue;
            }
            let Ok(f) = raw::RawFile::open(&path) else { continue };
            let Ok(b) = f.base_mosaic(true) else { continue };
            let Some(mp) = b.mosaic else { continue };
            let o = LensOptions { adobe: false, backup_enabled: false, ..Default::default() };
            let wb = f.info.wb.unwrap_or([1.0; 3]);
            v.push(Input {
                name: path.file_name().unwrap().to_string_lossy().to_string(),
                norm: mp.norm.to_vec(),
                w: mp.w,
                h: mp.h,
                pat: mp.pat,
                sensor: mp.sensor,
                dm: b.demosaic,
                crop: mp.crop,
                profile: b.profile.expect("profile"),
                lens: f.lens_correction(mp.crop.w, mp.crop.h, &o),
                clip: 0.95 * wb[1].min(wb[0]).min(wb[2]),
            });
        }
    }
    // Bayer has no photo: a synthetic 24 MP mosaic, lens correction lensfun + manual
    let (w, h) = (6000, 4002);
    let (norm, pat, dm) = synthetic(Sensor::Bayer, w, h);
    let o = LensOptions { pinned: Some(format!("{}Canon EF 50mm f/1.4 USM", raw::lens::PIN_LENSFUN)), adobe: false, backup_enabled: false, ..Default::default() };
    let lens = raw::lens::lensfun_img("SONY", "ILCE-7M4", None, Some(50.0), Some(2.0), w, h, &o).map(|k| k.0);
    v.push(Input { name: "Bayer synthetisch 24 MP".into(), norm, w, h, pat, sensor: Sensor::Bayer, dm, crop: Region { x: 0, y: 0, w, h }, profile: profile(), lens: lens.clone(), clip: 0.95 });
    // X-Trans has no photo either: a synthetic 26 MP mosaic (6240 × 4160), same lens correction scaled to it
    let (w, h) = (6240, 4158);
    let (norm, pat, dm) = synthetic(Sensor::XTrans, w, h);
    let lens = raw::lens::lensfun_img("SONY", "ILCE-7M4", None, Some(50.0), Some(2.0), w, h, &o).map(|k| k.0);
    v.push(Input { name: "X-Trans synthetisch 26 MP".into(), norm, w, h, pat, sensor: Sensor::XTrans, dm, crop: Region { x: 0, y: 0, w, h }, profile: profile(), lens, clip: 0.95 });
    v
}

/// Whole detail stage against the bands of a 1 MP window (1224 × 816 at 100 % in the middle), CPU and GPU, median of 5.
#[test]
#[ignore]
fn band_times() {
    let runs = 5;
    let gpu = rawdev::gpu::gpu_for_test().is_some();
    for inp in inputs() {
        let m = Mosaic { norm: &inp.norm, w: inp.w, h: inp.h, pat: inp.pat, sensor: inp.sensor, demosaic: inp.dm, crop: inp.crop };
        let d = Detail { noise: Some((&inp.profile, NR, Some(noise::REC709_LUMINANCE))), sharpen: Some((Sharpness::default(), inp.clip)), lens: inp.lens.as_ref() };
        let (cw, ch) = (inp.crop.w, inp.crop.h);
        eprintln!("== {} ({:?}, {}×{}, Objektiv: {})", inp.name, inp.sensor, cw, ch, if inp.lens.is_some() { "ja" } else { "nein" });
        let (cpu_whole, work_whole) = time_cpu(runs, &mut || {
            std::hint::black_box(bands::stage_whole(&m, &d));
        });
        eprintln!("CPU ganz: {cpu_whole:.0} ms (Rechenzeit {work_whole:.0} ms)");
        // the 1-MP window in the middle as one part (both margin sets)
        let win = [(cw - 1224) / 2, (ch - 816) / 2, 1224, 816];
        for mg in [Margins::SAFE, Margins::TIGHT] {
            let b = bands::PartBoxes::new(&m, &d, win, mg);
            let (cpu_part, work_part) = time_cpu(runs, &mut || {
                std::hint::black_box(bands::stage_part(&m, &d, win, mg));
            });
            eprintln!("CPU Fenster {mg:?}: liest Mosaik {:?} (×{:.2}); {cpu_part:.0} ms / Rechenzeit {work_part:.0} ms ({:.0} % von ganz)", b.mosaic, b.overhead(), 100.0 * work_part / work_whole);
        }
        if !gpu {
            eprintln!("GPU: keine");
            continue;
        }
        let grid = inp.lens.as_ref().map(|k| k.grid(8));
        let f = gpu_demosaic(inp.sensor, inp.pat);
        let gpu_stage = |px: &[[f32; 3]], w: usize, h: usize, lens: Option<&raw::lens::Grid>| -> Vec<[f32; 3]> {
            let mut j = job(&inp.profile, w, h, inp.clip);
            j.lens = lens;
            rawdev::gpu::detail(px, w, h, &j).expect("GPU detail")
        };
        let gpu_whole = time(runs, &mut || {
            let rgb = f(&inp.norm, inp.w, inp.h);
            let px = bands::crop(&rgb, inp.w, 0, inp.crop);
            std::hint::black_box(gpu_stage(&px, cw, ch, grid.as_ref()));
        });
        eprintln!("GPU ganz (Demosaik-Auftrag + Detail-Auftrag, mit Hoch- und Zurückladen): {gpu_whole:.0} ms");
        // the window as one part: GPU demosaic of its mosaic box, then noise + sharpening (+ the lens kernel of the
        // whole grid on the box: the same work, positions not offset – time only)
        let r = bands::PartBoxes::new(&m, &d, win, Margins::SAFE);
        let gpu_part = time(runs, &mut || {
            let mb = r.mosaic;
            let rgb = f(&bands::cut(&inp.norm, inp.w, 0, 0, mb), mb[2], mb[3]);
            let n = r.noise;
            let px = bands::cut(&rgb, mb[2], mb[0], mb[1], [n[0] + inp.crop.x, n[1] + inp.crop.y, n[2], n[3]]);
            std::hint::black_box(gpu_stage(&px, n[2], n[3], grid.as_ref()));
        });
        eprintln!("GPU Fenster als ein Teil (Mosaik {:?}): {gpu_part:.0} ms ({:.0} % von ganz)", r.mosaic, 100.0 * gpu_part / gpu_whole);
    }
}
