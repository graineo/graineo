//! `graineo-dev hlclip FILE…`: how much highlight information of a mosaic RAW lies above 1 after the as-shot white
//! balance although the photosite itself is below sensor saturation (red/blue with a white-balance gain > 1).
//!
//! Per file one line: camera, WB, share of red/blue photosites with `v·wb > 1` and `v < 0.987` (unclipped on the sensor),
//! share of sensor-clipped photosites per colour, and the share of 2×2 cells (≈ image area) that contain such a photosite.

use anyhow::{anyhow, Result};

pub fn run(args: &[String]) -> Result<()> {
    // `--mask FILE OUT.png`: 8-bit mask in crop size, 255 where a photosite of the 2×2 cell exceeds 1 after WB
    if args.first().map(String::as_str) == Some("--mask") {
        return mask(&args[1], &args[2]);
    }
    // `--timing FILE`: time of the highlight stage (mosaic, full resolution) for both methods, 3 runs each
    if args.first().map(String::as_str) == Some("--timing") {
        let rf = raw::RawFile::open(&args[1]).map_err(|e| anyhow!("{e}"))?;
        println!("{}x{} {:?}", rf.info.width, rf.info.height, rf.info.sensor);
        for mode in [raw::highlights::Mode::Opposed, raw::highlights::Mode::Segments, raw::highlights::Mode::Opposed, raw::highlights::Mode::Segments, raw::highlights::Mode::Opposed, raw::highlights::Mode::Segments] {
            rf.set_highlight_mode(mode);
            rf.forget_prepared();
            let b = rf.basis(raw::development::Demosaic::Auto, true, false, raw::development::Size::Preview(2048)).map_err(|e| anyhow!("{e}"))?;
            let t = b.timings.iter().find(|(n, _)| *n == "Lichter").map(|(_, d)| d.as_secs_f64() * 1000.0).unwrap_or(0.0);
            println!("{mode:?}\thighlights {t:.0} ms\tclipped photosites {}", b.clipped_frac);
        }
        return Ok(());
    }
    // `--compare FILE OUT.png`: base without and with the reconstruction for large areas, side by side as a 100 % crop
    // around the blown places (display: white-balanced camera RGB with a soft shoulder, so values above 1 stay
    // visible); prints the times and how many pixels changed
    if args.first().map(String::as_str) == Some("--compare") {
        return compare(&args[1], &args[2], false);
    }
    // `--compare-linear FILE OUT.png`: like `--compare`, but emulates an interpolated RAW (linear DNG, sRAW) from a
    // mosaic RAW: demosaiced without reconstruction, every colour clipped at its saturation; right: with the
    // reconstruction of interpolated images
    if args.first().map(String::as_str) == Some("--compare-linear") {
        return compare(&args[1], &args[2], true);
    }
    // `--base FILE [OUT.f32] [segments]`: base statistics (and dump); `segments`: reconstruction for large areas
    if args.first().map(String::as_str) == Some("--base") {
        let rf = raw::RawFile::open(&args[1]).map_err(|e| anyhow!("{e}"))?;
        if args.get(3).map(String::as_str) == Some("segments") {
            rf.set_highlight_mode(raw::highlights::Mode::Segments);
        }
        let t = std::time::Instant::now();
        let b = rf.basis(raw::development::Demosaic::Auto, true, false, raw::development::Size::Full).map_err(|e| anyhow!("{e}"))?;
        eprintln!("{:?} base {:.0} ms {:?}", rf.info.sensor, t.elapsed().as_secs_f64() * 1000.0, b.timings.iter().find(|(n, _)| *n == "Lichter"));
        let mut mx = [0f32; 3];
        let mut over = [0usize; 3];
        for p in &b.px {
            for c in 0..3 {
                mx[c] = mx[c].max(p[c]);
                over[c] += (p[c] > 1.0) as usize;
            }
        }
        let n = b.px.len() as f64;
        if let Some(out) = args.get(2) {
            // raw f32 dump: width, height (u32 LE), then RGB f32 LE
            let mut v = Vec::with_capacity(8 + b.px.len() * 12);
            v.extend((b.width as u32).to_le_bytes());
            v.extend((b.height as u32).to_le_bytes());
            v.extend(b.px.iter().flat_map(|p| p.iter().flat_map(|c| c.to_le_bytes())));
            std::fs::write(out, v)?;
        }
        println!("base max {:?} over1% {:.3} {:.3} {:.3} clippedPhotosites {}", mx, 100.0 * over[0] as f64 / n, 100.0 * over[1] as f64 / n, 100.0 * over[2] as f64 / n, b.clipped_frac);
        return Ok(());
    }
    let files = args;
    println!("FILE\tCAMERA\tSENSOR\tWB_R\tWB_B\tlostR%\tlostB%\tlostArea%\tlostAbove1.2%\tclipR%\tclipG%\tclipB%\tmaxR\tmaxG\tmaxB");
    for f in files {
        if let Err(e) = one(f) {
            println!("{f}\tERROR\t{e}");
        }
    }
    Ok(())
}

fn one(file: &str) -> Result<()> {
    let rf = raw::RawFile::open(file).map_err(|e| anyhow!("{e}"))?;
    let i = &rf.info;
    let name = std::path::Path::new(file).file_name().unwrap_or_default().to_string_lossy().to_string();
    let cam = raw::camera_display(&i.maker, &i.model);
    let (norm, pat) = match rf.mosaic_normalized() {
        Ok(x) => x,
        Err(e) => {
            println!("{name}\t{cam}\t{:?}\t-\t-\tno mosaic: {e}", i.sensor);
            return Ok(());
        }
    };
    let wb = i.wb.unwrap_or([1.0; 3]);
    let (w, h) = (i.width, i.height);
    let r = i.crop.or(i.active).unwrap_or(raw::Region { x: 0, y: 0, w, h });
    let mut n = [0usize; 3];
    let mut lost = [0usize; 3];
    let mut lost12 = 0usize;
    let mut clip = [0usize; 3];
    let mut max = [0f32; 3];
    let (cw, ch) = (r.w / 2 + 1, r.h / 2 + 1);
    let mut cell = vec![false; cw * ch];
    for y in r.y..(r.y + r.h).min(h) {
        for x in r.x..(r.x + r.w).min(w) {
            let c = pat[y % 6][x % 6] as usize;
            let v = norm[y * w + x];
            n[c] += 1;
            max[c] = max[c].max(v);
            if v >= 0.987 {
                clip[c] += 1;
            } else if v * wb[c] > 1.0 {
                lost[c] += 1;
                if v * wb[c] > 1.2 {
                    lost12 += 1;
                }
                cell[((y - r.y) / 2) * cw + (x - r.x) / 2] = true;
            }
        }
    }
    let pc = |a: usize, b: usize| 100.0 * a as f64 / b.max(1) as f64;
    let area = cell.iter().filter(|b| **b).count();
    println!(
        "{name}\t{cam}\t{:?}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}",
        i.sensor,
        wb[0],
        wb[2],
        pc(lost[0], n[0]),
        pc(lost[2], n[2]),
        pc(area, (r.w / 2) * (r.h / 2)),
        pc(lost12, n[0] + n[2]),
        pc(clip[0], n[0]),
        pc(clip[1], n[1]),
        pc(clip[2], n[2]),
        max[0],
        max[1],
        max[2]
    );
    Ok(())
}

fn mask(file: &str, out: &str) -> Result<()> {
    let rf = raw::RawFile::open(file).map_err(|e| anyhow!("{e}"))?;
    let i = &rf.info;
    let (norm, pat) = rf.mosaic_normalized().map_err(|e| anyhow!("{e}"))?;
    let wb = i.wb.unwrap_or([1.0; 3]);
    let (w, h) = (i.width, i.height);
    let r = i.crop.or(i.active).unwrap_or(raw::Region { x: 0, y: 0, w, h });
    let mut m = image::GrayImage::new(r.w as u32, r.h as u32);
    for y in r.y..(r.y + r.h).min(h) {
        for x in r.x..(r.x + r.w).min(w) {
            let c = pat[y % 6][x % 6] as usize;
            if norm[y * w + x] * wb[c] >= 0.98 {
                let (cx, cy) = ((x - r.x) & !1, (y - r.y) & !1);
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    if cx + dx < r.w && cy + dy < r.h {
                        m.put_pixel((cx + dx) as u32, (cy + dy) as u32, image::Luma([255]));
                    }
                }
            }
        }
    }
    m.save(out)?;
    Ok(())
}

fn compare(file: &str, out: &str, emulate_linear: bool) -> Result<()> {
    use raw::development::{Demosaic, Size};
    let rf = raw::RawFile::open(file).map_err(|e| anyhow!("{e}"))?;
    let mut bases = Vec::new();
    if emulate_linear {
        let wb = rf.info.wb.unwrap_or([1.0; 3]);
        let mut a = rf.basis(Demosaic::Auto, false, false, Size::Full).map_err(|e| anyhow!("{e}"))?;
        for p in a.px.iter_mut() {
            for c in 0..3 {
                p[c] = p[c].min(wb[c]);
            }
        }
        let mut b = rf.basis(Demosaic::Auto, false, false, Size::Full).map_err(|e| anyhow!("{e}"))?;
        b.px.clone_from(&a.px);
        let t = std::time::Instant::now();
        let n = raw::highlights::reconstruct_rgb(&mut b.px, b.width, b.height, wb, raw::highlights::Mode::Segments);
        println!("emulated linear {}×{}: reconstruction {:.0} ms, blown samples {n}", b.width, b.height, t.elapsed().as_secs_f64() * 1000.0);
        bases.push(a);
        bases.push(b);
    }
    for mode in [raw::highlights::Mode::Opposed, raw::highlights::Mode::Segments] {
        if emulate_linear {
            break;
        }
        rf.set_highlight_mode(mode);
        rf.forget_prepared();
        let t = std::time::Instant::now();
        let b = rf.basis(Demosaic::Auto, true, false, Size::Full).map_err(|e| anyhow!("{e}"))?;
        let full = t.elapsed().as_secs_f64() * 1000.0;
        rf.forget_prepared();
        let t = std::time::Instant::now();
        let p = rf.basis(Demosaic::Auto, true, false, Size::Preview(2048)).map_err(|e| anyhow!("{e}"))?;
        let prev = t.elapsed().as_secs_f64() * 1000.0;
        let hl = |b: &raw::development::Basis| b.timings.iter().find(|(n, _)| *n == "Lichter").map(|(_, d)| d.as_secs_f64() * 1000.0).unwrap_or(0.0);
        println!("{:?} {mode:?}: full {full:.0} ms (highlights {:.0} ms), preview 2048 {prev:.0} ms (highlights {:.0} ms), blown {}", rf.info.sensor, hl(&b), hl(&p), b.clipped_frac);
        bases.push(b);
    }
    let (a, b) = (&bases[0], &bases[1]);
    let (w, h) = (a.width, a.height);
    let changed = a.px.iter().zip(&b.px).filter(|(p, q)| p != q).count();
    println!("changed pixels {:.3} %", 100.0 * changed as f64 / (w * h) as f64);
    // centre of the changed pixels (or of the brightest ones)
    let (mut sx, mut sy, mut n) = (0f64, 0f64, 0f64);
    for (i, (p, q)) in a.px.iter().zip(&b.px).enumerate() {
        if p != q {
            sx += (i % w) as f64;
            sy += (i / w) as f64;
            n += 1.0;
        }
    }
    let (cx, cy) = if n > 0.0 { ((sx / n) as usize, (sy / n) as usize) } else { (w / 2, h / 2) };
    let s = 300usize.min(w / 2).min(h / 2);
    let (x0, y0) = (cx.saturating_sub(s).min(w - 2 * s), cy.saturating_sub(s).min(h - 2 * s));
    let mut img = image::RgbImage::new((4 * s + 8) as u32, (2 * s) as u32);
    let disp = |v: f32| -> u8 { (((v.max(0.0) / (1.0 + 0.25 * v.max(0.0)) * 1.25).min(1.0)).powf(1.0 / 2.2) * 255.0).round() as u8 };
    for y in 0..2 * s {
        for x in 0..2 * s {
            for (k, base) in [a, b].iter().enumerate() {
                let p = base.px[(y0 + y) * w + x0 + x];
                img.put_pixel((x + k * (2 * s + 8)) as u32, y as u32, image::Rgb([disp(p[0]), disp(p[1]), disp(p[2])]));
            }
        }
    }
    img.save(out)?;
    println!("crop at {x0},{y0} ({}×{}), left: standard, right: large areas", 2 * s, 2 * s);
    Ok(())
}
