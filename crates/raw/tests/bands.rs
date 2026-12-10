//! The Bayer/X-Trans detail stage in fixed row bands (each with its margin, computed in shuffled order) against the
//! whole image at once: the same bits per stage and for the whole stage (`raw::bands`).
//!
//! Synthetic mosaics run with every `cargo test`. With `GRAINEO_TEST_BAND_PHOTOS=<folder>` the same comparison also
//! runs on every non-Sigma RAW in that folder (otherwise skipped). The report of the smallest margins and of the global
//! stages: `cargo test -p raw --release --test bands -- --ignored --nocapture margins_report`.

use raw::bands::{self, Detail, Margins, Mosaic};
use raw::development::Demosaic;
use raw::lens::{Correction, LensOptions};
use raw::noise::{self, NoiseModel, NoiseReduction};
use raw::sharpness::Sharpness;
use raw::{Region, Sensor};

const NR: NoiseReduction = NoiseReduction { luminance: 30.0, luminance_detail: 50.0, color: 25.0, color_detail: 50.0 };

struct Case {
    name: &'static str,
    norm: Vec<f32>,
    w: usize,
    h: usize,
    pat: [[u8; 6]; 6],
    sensor: Sensor,
    crop: Region,
}

impl Case {
    fn synthetic(sensor: Sensor) -> Self {
        // crop with an odd top row: the slices of the demosaic still start on the pattern period
        let (w, h) = (1206, 1560);
        let pat = if sensor == Sensor::Bayer { bands::BAYER_RGGB } else { bands::XTRANS };
        let name = if sensor == Sensor::Bayer { "Bayer (synthetisch)" } else { "X-Trans (synthetisch)" };
        Case { name, norm: bands::synthetic_mosaic(w, h, pat, 7), w, h, pat, sensor, crop: Region { x: 4, y: 9, w: 1196, h: 1540 } }
    }

    fn mosaic(&self) -> Mosaic<'_> {
        let demosaic = if self.sensor == Sensor::Bayer { Demosaic::Rcd } else { Demosaic::Markesteijn3 };
        Mosaic { norm: &self.norm, w: self.w, h: self.h, pat: self.pat, sensor: self.sensor, demosaic, crop: self.crop }
    }
}

/// Lens correction of the synthetic cases: a lensfun profile (distortion, lateral colour, vignetting) with strong manual
/// distortion and lateral colour on top (large source displacements at the edges).
fn synthetic_lens(w: usize, h: usize) -> Correction {
    let o = LensOptions { pinned: Some(format!("{}Canon EF 50mm f/1.4 USM", raw::lens::PIN_LENSFUN)), manual: [60.0, 40.0, -40.0], adobe: false, backup_enabled: false, ..Default::default() };
    let k = raw::lens::lensfun_img("SONY", "ILCE-7M4", None, Some(50.0), Some(2.0), w, h, &o).expect("lens correction").0;
    assert!(k.geometry.is_some() && k.vignette.is_some(), "profile with geometry and vignetting");
    k
}

fn profile() -> noise::Profile {
    noise::image_profile(NoiseModel { a: [2e-4; 3], b: [4e-5; 3] }, 1.0)
}

fn report(what: &str, case: &str, d: bands::Diff) {
    eprintln!("{case}: {what}: {}", if d.equal { "bitgleich".to_string() } else { format!("{} Werte anders, max {:.3e} bei {:?}", d.count, d.max, d.at) });
}

/// Put parts (x, y, w, h) computed by `f` together into an image `w × h` in a shuffled order.
fn assemble(w: usize, h: usize, size: [usize; 2], seed: u64, f: &dyn Fn([usize; 4]) -> Vec<[f32; 3]>) -> Vec<[f32; 3]> {
    let ps = bands::parts(w, h, size);
    let mut out = vec![[f32::NAN; 3]; w * h];
    for i in bands::shuffled(ps.len(), seed) {
        let r = ps[i];
        for (yy, row) in f(r).chunks_exact(r[2]).enumerate() {
            out[(r[1] + yy) * w + r[0]..(r[1] + yy) * w + r[0] + r[2]].copy_from_slice(row);
        }
    }
    out
}

/// Parts of the whole demosaic: same bits. `size`: parts of `size` pixels (full-width bands: `[w, rows]`).
fn check_demosaic(c: &Case, size: [usize; 2], margin: usize) -> bands::Diff {
    let m = c.mosaic();
    let whole = bands::demosaic_whole(&m);
    let out = assemble(c.w, c.h, size, 11, &|r| bands::demosaic_part(&m, r, margin));
    bands::diff(&whole, &out, c.w)
}

/// One step `f` of the detail stage in parts on the cropped demosaic.
fn check_step(c: &Case, size: [usize; 2], margin: usize, f: &dyn Fn(&mut Vec<[f32; 3]>, usize, usize)) -> bands::Diff {
    let m = c.mosaic();
    let src = bands::crop(&bands::demosaic_whole(&m), c.w, 0, c.crop);
    let (w, h) = (c.crop.w, c.crop.h);
    let mut whole = src.clone();
    f(&mut whole, w, h);
    let out = assemble(w, h, size, 23, &|r| bands::part_with(&src, w, h, r, margin, f));
    bands::diff(&whole, &out, w)
}

fn check_lens(c: &Case, size: [usize; 2], k: &Correction) -> bands::Diff {
    let m = c.mosaic();
    let src = bands::crop(&bands::demosaic_whole(&m), c.w, 0, c.crop);
    let (w, h) = (c.crop.w, c.crop.h);
    let mut whole = src.clone();
    k.apply(&mut whole, w, h);
    let out = assemble(w, h, size, 31, &|r| {
        let b = k.source_box(r);
        k.apply_box(&bands::cut(&src, w, 0, 0, b), b, r)
    });
    bands::diff(&whole, &out, w)
}

fn check_stage(c: &Case, d: &Detail, size: [usize; 2], mg: Margins) -> bands::Diff {
    let m = c.mosaic();
    let whole = bands::stage_whole(&m, d);
    let n = bands::parts(c.crop.w, c.crop.h, size).len();
    let out = bands::stage_in_parts(&m, d, size, mg, &bands::shuffled(n, 41));
    bands::diff(&whole, &out, c.crop.w)
}

fn sensors() -> [Sensor; 2] {
    [Sensor::Bayer, Sensor::XTrans]
}

#[test]
fn demosaic_bands_equal_whole() {
    for s in sensors() {
        let c = Case::synthetic(s);
        // full-width bands and 2-D parts (the parts start on the raster only where the image does: the box is rounded)
        for size in [[c.w, 240], [300, 220], [176, 176]] {
            let d = check_demosaic(&c, size, Margins::SAFE.demosaic);
            report(&format!("Demosaik (Teile {size:?})"), c.name, d);
            assert!(d.equal, "{}: demosaic in parts {size:?} differs: {d:?}", c.name);
        }
    }
}

#[test]
fn noise_bands_equal_whole() {
    let p = profile();
    let c = Case::synthetic(Sensor::XTrans);
    let nr = NR;
    for size in [[c.crop.w, 240], [400, 300]] {
        let d = check_step(&c, size, Margins::SAFE.noise, &|px, w, h| noise::apply(px, w, h, &p, &nr, Some(noise::REC709_LUMINANCE)));
        report(&format!("Rauschminderung (Teile {size:?})"), c.name, d);
        assert!(d.equal, "noise reduction in parts {size:?} differs: {d:?}");
    }
}

#[test]
fn sharpen_bands_equal_whole() {
    let c = Case::synthetic(Sensor::Bayer);
    for size in [[c.crop.w, 240], [250, 190]] {
        let d = check_step(&c, size, Margins::SAFE.sharpen, &|px, w, h| raw::sharpness::apply(px, w, h, &Sharpness::default(), 0.95));
        report(&format!("Grundschärfe (Teile {size:?})"), c.name, d);
        assert!(d.equal, "sharpening in parts {size:?} differs: {d:?}");
    }
}

#[test]
fn lens_bands_equal_whole() {
    let c = Case::synthetic(Sensor::Bayer);
    let k = synthetic_lens(c.crop.w, c.crop.h);
    for size in [[c.crop.w, 96], [c.crop.w, 240], [200, 150], [333, 251]] {
        let d = check_lens(&c, size, &k);
        report(&format!("Objektiv (Teile {size:?})"), c.name, d);
        assert!(d.equal, "lens correction in parts {size:?} differs: {d:?}");
    }
}

#[test]
fn detail_stage_bands_equal_whole() {
    let p = profile();
    for s in sensors() {
        let c = Case::synthetic(s);
        let k = synthetic_lens(c.crop.w, c.crop.h);
        let d = Detail { noise: Some((&p, NR, Some(noise::REC709_LUMINANCE))), sharpen: Some((Sharpness::default(), 0.95)), lens: Some(&k) };
        for (size, mg) in [([c.crop.w, 128], Margins::SAFE), ([c.crop.w, 512], Margins::SAFE), ([256, 256], Margins::SAFE), ([400, 300], Margins::TIGHT), ([333, 177], Margins::TIGHT)] {
            let r = check_stage(&c, &d, size, mg);
            report(&format!("ganze Detailstufe (Teile {size:?}, {mg:?})"), c.name, r);
            assert!(r.equal, "{}: detail stage in parts {size:?} differs: {r:?}", c.name);
        }
    }
}

/// Real photos (`GRAINEO_TEST_BAND_PHOTOS`): the whole detail stage with the photo's own mosaic stage, noise profile
/// and lens correction (embedded or lensfun), Bayer and X-Trans as the files come.
#[test]
fn detail_stage_bands_equal_whole_on_photos() {
    let Some(dir) = std::env::var_os("GRAINEO_TEST_BAND_PHOTOS") else {
        eprintln!("skipped: GRAINEO_TEST_BAND_PHOTOS not set");
        return;
    };
    let mut files: Vec<_> = std::fs::read_dir(&dir).expect("folder").flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| !e.eq_ignore_ascii_case("x3f") && !e.eq_ignore_ascii_case("xmp"))).collect();
    files.sort();
    let mut checked = 0;
    for path in files {
        let Ok(f) = raw::RawFile::open(&path) else { continue };
        if !matches!(f.info.sensor, Sensor::Bayer | Sensor::XTrans) {
            continue;
        }
        let b = f.base_mosaic(true).expect("mosaic");
        let Some(mp) = b.mosaic.as_ref() else { continue };
        let m = Mosaic { norm: &mp.norm, w: mp.w, h: mp.h, pat: mp.pat, sensor: mp.sensor, demosaic: b.demosaic, crop: mp.crop };
        let o = LensOptions { adobe: false, backup_enabled: false, ..Default::default() };
        let k = f.lens_correction(mp.crop.w, mp.crop.h, &o);
        let wb = f.info.wb.unwrap_or([1.0; 3]);
        let clip = 0.95 * wb[1].min(wb[0]).min(wb[2]);
        let p = b.profile.expect("noise profile");
        let d = Detail { noise: Some((&p, NR, Some(noise::REC709_LUMINANCE))), sharpen: Some((Sharpness::default(), clip)), lens: k.as_ref() };
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        eprintln!("{name}: {:?} {}×{} (Ausschnitt {:?}), Objektiv: {}", mp.sensor, mp.w, mp.h, mp.crop, k.as_ref().map_or("keins".to_string(), |k| format!("Geometrie {} Vignette {} Zoom {:.4}", k.geometry.is_some(), k.vignette.is_some(), k.zoom)));
        let whole = bands::stage_whole(&m, &d);
        for (size, mg) in [([mp.crop.w, 512], Margins::SAFE), ([1000, 700], Margins::TIGHT), ([777, 555], Margins::TIGHT)] {
            let n = bands::parts(mp.crop.w, mp.crop.h, size).len();
            let out = bands::stage_in_parts(&m, &d, size, mg, &bands::shuffled(n, 5));
            let r = bands::diff(&whole, &out, mp.crop.w);
            report(&format!("ganze Detailstufe (Teile {size:?}, {mg:?})"), &name, r);
            assert!(r.equal, "{name}: detail stage in parts {size:?} differs: {r:?}");
        }
        checked += 1;
    }
    eprintln!("{checked} Fotos geprüft");
}

/// Smallest margins per stage (synthetic, Bayer and X-Trans) and how far the global stages before the demosaic are from
/// band-wise computing.
#[test]
#[ignore]
fn margins_report() {
    let p = profile();
    for s in sensors() {
        let c = Case::synthetic(s);
        let dm = bands::smallest_margin(&(0..=240).collect::<Vec<_>>(), &|mg| check_demosaic(&c, [300, 240], mg).equal);
        eprintln!("{}: kleinster Rand Demosaik: {dm:?} (Zeilen, Slice-Anfang auf das Kachelraster {} abgerundet)", c.name, bands::demosaic_grid(&c.mosaic()));
        // slices only on the pattern period, not on the tile grid
        let m = c.mosaic();
        let whole = bands::demosaic_whole(&m);
        for mg in [24, 96, 200] {
            let out = assemble(c.w, c.h, [300, 240], 3, &|r| bands::demosaic_part_with(&m, r, mg, bands::PERIOD, &|s, w, h| raw::development::demosaic_mosaic(s, w, h, m.pat, m.demosaic, m.sensor)));
            report(&format!("Demosaik nur auf {} ausgerichtet, Rand {mg}", bands::PERIOD), c.name, bands::diff(&whole, &out, c.w));
        }
        let nr = NR;
        let nm = bands::smallest_margin(&(150..=noise::REACH).collect::<Vec<_>>(), &|mg| check_step(&c, [300, 240], mg, &|px, w, h| noise::apply(px, w, h, &p, &nr, Some(noise::REC709_LUMINANCE))).equal);
        eprintln!("{}: kleinster Rand Rauschminderung: {nm:?} (REACH = {})", c.name, noise::REACH);
        let sm = bands::smallest_margin(&(0..=48).collect::<Vec<_>>(), &|mg| check_step(&c, [300, 240], mg, &|px, w, h| raw::sharpness::apply(px, w, h, &Sharpness::default(), 0.95)).equal);
        eprintln!("{}: kleinster Rand Grundschärfe: {sm:?}", c.name);
        let k = synthetic_lens(c.crop.w, c.crop.h);
        let (w, h) = (c.crop.w, c.crop.h);
        let mut worst = 0usize;
        for r in bands::parts(w, h, [256, 256]) {
            let b = k.source_box(r);
            worst = worst.max(r[0] - b[0].min(r[0])).max(r[1] - b[1].min(r[1])).max((b[0] + b[2]).saturating_sub(r[0] + r[2])).max((b[1] + b[3]).saturating_sub(r[1] + r[3]));
        }
        eprintln!("{}: Objektiv: größter Quellrand über Teile 256 = {worst} px (Zoom {:.4}, Verzeichnung stark)", c.name, k.zoom);
        for size in [[w, 128], [512, 512]] {
            let d = Detail { noise: Some((&p, NR, None)), sharpen: Some((Sharpness::default(), 0.95)), lens: Some(&k) };
            let m = c.mosaic();
            let ps = bands::parts(w, h, size);
            let mid = bands::PartBoxes::new(&m, &d, ps[ps.len() / 2], Margins::SAFE);
            eprintln!("{}: Teile {size:?}: Mitte liest Mosaik {:?} für {:?} (×{:.2})", c.name, mid.mosaic, mid.out, mid.overhead());
        }
    }
    // global stages before the demosaic: highlight reconstruction and noise estimate on a band vs the whole mosaic
    let c = Case::synthetic(Sensor::Bayer);
    let pat = c.pat;
    let color_at = move |x: usize, y: usize| pat[y % 6][x % 6] as usize;
    let wb = [1.0; 3];
    let clip = [1.0; 3];
    let mut whole = c.norm.clone();
    let n = raw::highlights::reconstruct_mosaic(&mut whole, c.w, c.h, wb, clip, &color_at);
    let (y0, y1, mg) = (120, 360, 96);
    let mut part = c.norm[(y0 - mg) * c.w..(y1 + mg) * c.w].to_vec();
    raw::highlights::reconstruct_mosaic(&mut part, c.w, y1 - y0 + 2 * mg, wb, clip, &color_at);
    let (mut max, mut cnt) = (0f32, 0usize);
    for y in y0..y1 {
        for x in 0..c.w {
            let (a, b) = (whole[y * c.w + x], part[(y - y0 + mg) * c.w + x]);
            if a.to_bits() != b.to_bits() {
                cnt += 1;
                max = max.max((a - b).abs());
            }
        }
    }
    eprintln!("Lichter (opposed, {n} geklippte Photosites): Band {y0}..{y1} mit Rand {mg}: {cnt} Werte anders, max {max:.3e}");
    let mw = noise::estimate(&c.norm, c.w, c.h, &color_at, [0.98; 3], wb);
    let mb = noise::estimate(&c.norm[(y0 - mg) * c.w..(y1 + mg) * c.w], c.w, y1 - y0 + 2 * mg, &color_at, [0.98; 3], wb);
    eprintln!("Rauschmodell ganz: {mw:?}\nRauschmodell Band: {mb:?}");
}
