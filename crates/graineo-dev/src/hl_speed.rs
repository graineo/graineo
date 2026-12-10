//! `hl-speed <out-dir> <runs> <file.x3f>...`: Merrill highlight rebuild, the current solver against the reference
//! solver (`develop::highlight_rebuild::set_reference_solver`). Per file: time of the exact base (median of `runs`,
//! interleaved: rebuild off, reference, current; disk cache off), CIEDE2000 of the developed full-size images in the
//! whole frame and in the rebuilt areas (weight > 0), strongly magenta pixels, and 100 % crops side by side
//! (reference | current | ΔE00 × 20) at the block with the largest mean difference and at the busiest seam.

use anyhow::{Context, Result};
use develop::session::Session;
use rayon::prelude::*;
use std::path::Path;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Off,
    Reference,
    Current,
}

fn magenta(rgb: &[u16]) -> usize {
    rgb.chunks_exact(3).filter(|p| p[0] > 200 * 257 && p[2] > 200 * 257 && p[1] < 120 * 257).count()
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn base(path: &Path, s: &develop::Settings, mode: Mode) -> Result<(f64, develop::SppKey, develop::Linear)> {
    develop::highlight_rebuild::set_enabled_merrill(mode != Mode::Off);
    develop::highlight_rebuild::set_reference_solver(mode == Mode::Reference);
    let key = s.spp_key(path);
    let t = Instant::now();
    let lin = develop::diskcache::working_key(path, &key.with_engine(develop::SppEngine::Fast), &std::sync::atomic::AtomicBool::new(false)).map_err(anyhow::Error::msg)?;
    Ok((t.elapsed().as_secs_f64(), key, lin))
}

/// Stats of a set of ΔE values: mean, 99th percentile, max, share > 1, share > 2.
fn stats(mut v: Vec<f32>) -> String {
    if v.is_empty() {
        return "–".into();
    }
    let n = v.len() as f64;
    let mean = v.iter().map(|x| *x as f64).sum::<f64>() / n;
    let over1 = v.iter().filter(|x| **x > 1.0).count() as f64 / n * 100.0;
    let over2 = v.iter().filter(|x| **x > 2.0).count() as f64 / n * 100.0;
    v.par_sort_unstable_by(f32::total_cmp);
    let p99 = v[((n * 0.99) as usize).min(v.len() - 1)];
    let max = v[v.len() - 1];
    format!("mean {mean:.3}, p99 {p99:.2}, max {max:.2}, >1: {over1:.2} %, >2: {over2:.3} % ({} px)", v.len())
}

pub fn run(args: &[String]) -> Result<()> {
    let out = Path::new(args.first().context("out dir missing")?);
    let runs: usize = args.get(1).context("runs missing")?.parse()?;
    std::fs::create_dir_all(out)?;
    std::env::set_var("GRAINEO_NO_DISK_CACHE", "1");
    for file in &args[2..] {
        let path = Path::new(file);
        let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("photo").to_string();
        let s = develop::sppa::baseline(file).unwrap_or_default();
        // warm-up (file cache, GPU)
        base(path, &s, Mode::Off)?;
        let mut times: [Vec<f64>; 3] = Default::default();
        let mut last: [Option<(develop::SppKey, develop::Linear)>; 3] = Default::default();
        for _ in 0..runs {
            for (k, mode) in [Mode::Off, Mode::Reference, Mode::Current].into_iter().enumerate() {
                let (t, key, lin) = base(path, &s, mode)?;
                times[k].push(t);
                last[k] = (k > 0).then_some((key, lin));
            }
        }
        let [t_off, t_ref, t_cur] = times.map(|mut v| median(&mut v));
        println!("{name}: base median of {runs}: off {t_off:.2} s, reference {t_ref:.2} s, current {t_cur:.2} s");
        let weight = develop::highlight_post::weight(path).flatten();
        let render = |kl: (develop::SppKey, develop::Linear)| -> Result<develop::Rgb16> {
            let mut session = Session::open(file).map_err(|e| anyhow::anyhow!("{e}"))?;
            session.install_spp(kl.0, kl.1);
            Ok(session.render_full(&s))
        };
        develop::highlight_rebuild::set_enabled_merrill(true);
        let a = render(last[1].take().context("reference")?)?;
        let b = render(last[2].take().context("current")?)?;
        let (w, h) = (a.width, a.height);
        let lab = |p: &[u16]| develop_lab([p[0], p[1], p[2]]);
        let de: Vec<f32> = a.data.par_chunks_exact(3).zip(b.data.par_chunks_exact(3)).map(|(p, q)| crate::color_chart::de00(lab(p), lab(q)) as f32).collect();
        let wt = weight.as_ref().filter(|wt| wt.width == w && wt.height == h);
        let inside: Vec<f32> = match wt {
            Some(wt) => de.iter().zip(wt.values().iter()).filter(|(_, x)| **x > 0.0).map(|(d, _)| *d).collect(),
            None => Vec::new(),
        };
        println!("  ΔE00 whole frame: {}", stats(de.clone()));
        println!("  ΔE00 rebuilt areas: {}", stats(inside));
        println!("  magenta: reference {}, current {}", magenta(&a.data), magenta(&b.data));
        // crops: block of the largest mean ΔE, block with the most seam pixels
        let (cw, ch) = (512usize.min(w), 384usize.min(h));
        let block = 64;
        let (bw, bh) = (w / block, h / block);
        let score = |f: &dyn Fn(usize) -> f32| -> (usize, usize) {
            let mut best = (0.0f32, 0, 0);
            for by in 0..bh {
                for bx in 0..bw {
                    let mut sum = 0.0;
                    for y in by * block..(by + 1) * block {
                        for x in bx * block..(bx + 1) * block {
                            sum += f(y * w + x);
                        }
                    }
                    if sum > best.0 {
                        best = (sum, bx, by);
                    }
                }
            }
            (best.1 * block + block / 2, best.2 * block + block / 2)
        };
        let mut centres = vec![("max-de", score(&|i| de[i]))];
        if let Some(wt) = wt {
            let wv = wt.values();
            centres.push(("seam", score(&|i| f32::from(u8::from(wv[i] > 0.0 && wv[i] < 1.0)))));
        }
        for (tag, (cx, cy)) in centres {
            let (x0, y0) = (cx.saturating_sub(cw / 2).min(w - cw), cy.saturating_sub(ch / 2).min(h - ch));
            let mut img = image::RgbImage::new((3 * cw + 16) as u32, ch as u32);
            for y in 0..ch {
                for x in 0..cw {
                    let i = (y0 + y) * w + x0 + x;
                    let px = |d: &[u16]| image::Rgb([0, 1, 2].map(|c| ((d[i * 3 + c] as u32 * 255 + 32767) / 65535) as u8));
                    img.put_pixel(x as u32, y as u32, px(&a.data));
                    img.put_pixel((cw + 8 + x) as u32, y as u32, px(&b.data));
                    let g = (de[i] * 20.0).min(255.0) as u8;
                    img.put_pixel((2 * cw + 16 + x) as u32, y as u32, image::Rgb([g, g, g]));
                }
            }
            let p = out.join(format!("{name}-{tag}-x{x0}-y{y0}.png"));
            img.save(&p)?;
            println!("  crop {}", p.display());
        }
    }
    Ok(())
}

/// sRGB 16 bit → L*a*b* (D65 white).
fn develop_lab(p: [u16; 3]) -> [f64; 3] {
    crate::color_chart::lab(p.map(|v| v as f64 / 257.0))
}
