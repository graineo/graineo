//! Report of the colour-mixer change of process 3 (1.8.1, continuous mixer): old process-3 kernel against the new one on
//! real photos, as CIEDE2000 statistics, the response to one input code, graphics card against processor, and 100 %
//! crops of the largest differences. Prints and writes files only.
//!
//! `GRAINEO_MIXER_REPORT=<out folder>` and `GRAINEO_MIXER_REPORT_PHOTOS=<comma-separated photos>` (X3F, RAF, …);
//! skipped without them. The mixer input is the photo rendered without the mixer (process 3), so the comparison is of
//! the mixer kernel alone.

use std::path::{Path, PathBuf};

use develop::{Rgb16, Settings};

fn photos() -> Vec<PathBuf> {
    std::env::var("GRAINEO_MIXER_REPORT_PHOTOS").map(|v| v.split(',').map(PathBuf::from).filter(|p| p.exists()).collect()).unwrap_or_default()
}

fn render(path: &Path) -> Rgb16 {
    let s = Settings { process: develop::process::CURRENT, ..Settings::default() };
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("x3f")) {
        let mut session = develop::Session::open(path).expect("open");
        develop::look_gpu::cpu_only(|| session.render_full(&s).expect("exact base"))
    } else {
        let doc = rawdev::RawDoc::open(path, &|| true).expect("open").expect("not cancelled");
        develop::look_gpu::cpu_only(|| doc.render_full(&s)).expect("render")
    }
}

/// Mixer states of the report: a moderate everyday edit, the edit of the original finding, and every range at full
/// strength.
fn cases() -> Vec<(&'static str, [[f32; 3]; 8])> {
    let mut everyday = [[0.0f32; 3]; 8];
    everyday[1] = [0.0, 0.1, 0.1];
    everyday[3] = [0.2, -0.3, 0.0];
    everyday[5] = [0.0, -0.2, -0.3];
    let mut finding = [[0.0f32; 3]; 8];
    finding[0] = [0.4, -0.6, 0.3];
    finding[4] = [-0.5, 0.8, -0.4];
    vec![("everyday", everyday), ("finding", finding), ("all ranges strong", [[0.6, 1.0, -0.8]; 8])]
}

fn lab(c: [f32; 3]) -> [f64; 3] {
    let lin = c.map(|v| graineo_color::srgb_decode(v.clamp(0.0, 1.0)) as f64);
    let x = 0.4124564 * lin[0] + 0.3575761 * lin[1] + 0.1804375 * lin[2];
    let y = 0.2126729 * lin[0] + 0.7151522 * lin[1] + 0.0721750 * lin[2];
    let z = 0.0193339 * lin[0] + 0.1191920 * lin[1] + 0.9503041 * lin[2];
    let f = |t: f64| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
    let (fx, fy, fz) = (f(x / 0.95047), f(y), f(z / 1.08883));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// CIEDE2000 (Sharma, Wu, Dalal 2005).
fn de00(a: [f64; 3], b: [f64; 3]) -> f64 {
    use std::f64::consts::PI;
    let (l1, a1, b1) = (a[0], a[1], a[2]);
    let (l2, a2, b2) = (b[0], b[1], b[2]);
    let c1 = (a1 * a1 + b1 * b1).sqrt();
    let c2 = (a2 * a2 + b2 * b2).sqrt();
    let cm = (c1 + c2) / 2.0;
    let g = 0.5 * (1.0 - (cm.powi(7) / (cm.powi(7) + 25f64.powi(7))).sqrt());
    let (a1p, a2p) = ((1.0 + g) * a1, (1.0 + g) * a2);
    let (c1p, c2p) = ((a1p * a1p + b1 * b1).sqrt(), (a2p * a2p + b2 * b2).sqrt());
    let hp = |b: f64, a: f64| if b == 0.0 && a == 0.0 { 0.0 } else { b.atan2(a).rem_euclid(2.0 * PI) };
    let (h1p, h2p) = (hp(b1, a1p), hp(b2, a2p));
    let dl = l2 - l1;
    let dc = c2p - c1p;
    let mut dh = h2p - h1p;
    if c1p * c2p != 0.0 {
        if dh > PI {
            dh -= 2.0 * PI;
        } else if dh < -PI {
            dh += 2.0 * PI;
        }
    } else {
        dh = 0.0;
    }
    let dhh = 2.0 * (c1p * c2p).sqrt() * (dh / 2.0).sin();
    let lm = (l1 + l2) / 2.0;
    let cmp = (c1p + c2p) / 2.0;
    let hm = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= PI {
        (h1p + h2p) / 2.0
    } else if h1p + h2p < 2.0 * PI {
        (h1p + h2p + 2.0 * PI) / 2.0
    } else {
        (h1p + h2p - 2.0 * PI) / 2.0
    };
    let t = 1.0 - 0.17 * (hm - PI / 6.0).cos() + 0.24 * (2.0 * hm).cos() + 0.32 * (3.0 * hm + PI / 30.0).cos() - 0.20 * (4.0 * hm - 63.0 * PI / 180.0).cos();
    let dtheta = 30.0 * PI / 180.0 * (-((hm * 180.0 / PI - 275.0) / 25.0).powi(2)).exp();
    let rc = 2.0 * (cmp.powi(7) / (cmp.powi(7) + 25f64.powi(7))).sqrt();
    let sl = 1.0 + 0.015 * (lm - 50.0).powi(2) / (20.0 + (lm - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cmp;
    let sh = 1.0 + 0.015 * cmp * t;
    let rt = -(2.0 * dtheta).sin() * rc;
    ((dl / sl).powi(2) + (dc / sc).powi(2) + (dhh / sh).powi(2) + rt * (dc / sc) * (dhh / sh)).sqrt()
}

fn stats(mut v: Vec<f64>) -> String {
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    let q = |p: f64| v[((n as f64 * p) as usize).min(n - 1)];
    let mean = v.iter().sum::<f64>() / n as f64;
    let over = |t: f64| v.iter().filter(|x| **x > t).count() as f64 / n as f64 * 100.0;
    format!("mean {mean:.3}  p99 {:.3}  p99.9 {:.3}  max {:.2}  (>1: {:.3} %, >2: {:.4} %)", q(0.99), q(0.999), v[n - 1], over(1.0), over(2.0))
}

/// Largest difference in 16-bit codes as the output sees it (clamped to 0 … 1).
fn max_codes(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x.clamp(0.0, 1.0) - y.clamp(0.0, 1.0)).abs() * 65535.0).fold(0f32, f32::max)
}

/// 100 % crop (`size` px around `centre`) of an encoded float image as 16-bit PNG.
fn crop_png(d: &[f32], w: usize, h: usize, centre: (usize, usize), size: usize, path: &Path) {
    let x0 = centre.0.saturating_sub(size / 2).min(w.saturating_sub(size));
    let y0 = centre.1.saturating_sub(size / 2).min(h.saturating_sub(size));
    let (cw, ch) = (size.min(w), size.min(h));
    let mut data = Vec::with_capacity(cw * ch * 3);
    for y in y0..y0 + ch {
        for x in x0..x0 + cw {
            for c in 0..3 {
                data.push((d[(y * w + x) * 3 + c].clamp(0.0, 1.0) * 65535.0 + 0.5) as u16);
            }
        }
    }
    develop::png16::write(&Rgb16 { width: cw, height: ch, data }, path, None).expect("write crop");
}

#[test]
fn mixer_report() {
    let (Ok(out), photos) = (std::env::var("GRAINEO_MIXER_REPORT"), photos()) else { return };
    if photos.is_empty() {
        return;
    }
    let out = PathBuf::from(out);
    std::fs::create_dir_all(&out).expect("out folder");
    let width = [1.0f32; 8];
    for path in photos {
        let name = path.file_stem().unwrap().to_string_lossy().to_string();
        let img = render(&path);
        let (w, h) = (img.width, img.height);
        let src: Vec<f32> = img.data.iter().map(|v| *v as f32 / 65535.0).collect();
        // one code more on a tenth of the values (as a neighbourhood stage before the mixer rounds differently)
        let mut seed = 99u32;
        let pert: Vec<f32> = src
            .iter()
            .map(|v| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                if seed % 10 == 0 {
                    (v + 1.0 / 65535.0).min(1.0)
                } else {
                    *v
                }
            })
            .collect();
        for (label, hsl) in cases() {
            let run = |d: &[f32], steady: bool| {
                let mut d = d.to_vec();
                develop::look_gpu::cpu_only(|| develop::color_eq::apply_with(&mut d, w, h, &hsl, &width, true, steady, 1.0));
                d
            };
            let (old, new) = (run(&src, false), run(&src, true));
            let (old_p, new_p) = (run(&pert, false), run(&pert, true));
            let de: Vec<f64> = old.chunks_exact(3).zip(new.chunks_exact(3)).map(|(a, b)| de00(lab([a[0], a[1], a[2]]), lab([b[0], b[1], b[2]]))).collect();
            let (worst_i, _) = de.iter().enumerate().fold((0, 0f64), |acc, (i, v)| if *v > acc.1 { (i, *v) } else { acc });
            eprintln!("{name} {w}×{h}  {label}");
            eprintln!("  ΔE00 old P3 → new P3: {}", stats(de.clone()));
            // pixels where the old kernel is unstable (one input code moves it by more than 8 codes), widened by 3 px
            let mut unstable = vec![false; w * h];
            for p in 0..w * h {
                if (0..3).any(|c| (old[p * 3 + c] - old_p[p * 3 + c]).abs() * 65535.0 > 8.0) {
                    let (x, y) = (p % w, p / w);
                    for yy in y.saturating_sub(3)..(y + 4).min(h) {
                        for xx in x.saturating_sub(3)..(x + 4).min(w) {
                            unstable[yy * w + xx] = true;
                        }
                    }
                }
            }
            let n_unstable = unstable.iter().filter(|u| **u).count();
            let stable_de: Vec<f64> = de.iter().zip(&unstable).filter(|(_, u)| !**u).map(|(d, _)| *d).collect();
            let unstable_de: Vec<f64> = de.iter().zip(&unstable).filter(|(_, u)| **u).map(|(d, _)| *d).collect();
            eprintln!("  stable pixels ({:.2} %): {}", 100.0 - n_unstable as f64 / (w * h) as f64 * 100.0, stats(stable_de));
            if !unstable_de.is_empty() {
                eprintln!("  unstable pixels ({:.2} %): {}", n_unstable as f64 / (w * h) as f64 * 100.0, stats(unstable_de));
            }
            let (si, sv) = de.iter().zip(&unstable).enumerate().filter(|(_, (_, u))| !**u).fold((0, 0f64), |acc, (i, (d, _))| if *d > acc.1 { (i, *d) } else { acc });
            eprintln!("  largest stable ΔE {sv:.2} at x {} y {}: in {:?} old {:?} new {:?}", si % w, si / w, &src[si * 3..si * 3 + 3], &old[si * 3..si * 3 + 3], &new[si * 3..si * 3 + 3]);
            for (suffix, d) in [("input", &src), ("old", &old), ("new", &new)] {
                crop_png(d, w, h, (si % w, si / w), 200, &out.join(format!("{name}-{}-stable-{suffix}.png", label.replace(' ', "_"))));
            }
            // ΔE map (×20, 8 bit as 16-bit gray in RGB)
            let map: Vec<f32> = de.iter().flat_map(|d| [(*d as f32 / 12.75).min(1.0); 3]).collect();
            crop_png(&map, w, h, (w / 2, h / 2), w.max(h), &out.join(format!("{name}-{}-de-map.png", label.replace(' ', "_"))));
            eprintln!("  one input code → old P3 {:.0} codes, new P3 {:.0} codes", max_codes(&old, &old_p), max_codes(&new, &new_p));
            let (ni, nv) = new.iter().zip(&new_p).enumerate().fold((0, 0f32), |acc, (i, (a, b))| if (a - b).abs() > acc.1 { (i, (a - b).abs()) } else { acc });
            let np = ni / 3;
            eprintln!("  largest new response {:.1} codes at x {} y {}: in {:?} → old {:?} new {:?}", nv * 65535.0, np % w, np / w, &src[np * 3..np * 3 + 3], &old[np * 3..np * 3 + 3], &new[np * 3..np * 3 + 3]);
            // where the old kernel jumps: the pixel of its largest response to one code
            let (jump_i, _) = old.iter().zip(&old_p).enumerate().fold((0, 0f32), |acc, (i, (a, b))| if (a - b).abs() > acc.1 { (i, (a - b).abs()) } else { acc });
            let jp = jump_i / 3;
            eprintln!("  at the largest old jump (x {}, y {}): new P3 responds with {:.1} codes", jp % w, jp / w, (0..3).map(|c| (new[jp * 3 + c] - new_p[jp * 3 + c]).abs() * 65535.0).fold(0f32, f32::max));
            // graphics card against processor, both processes
            let mut gpu_new = src.clone();
            develop::color_eq::apply_with(&mut gpu_new, w, h, &hsl, &width, true, true, 1.0);
            let mut gpu_old = src.clone();
            develop::color_eq::apply_with(&mut gpu_old, w, h, &hsl, &width, true, false, 1.0);
            let (gi, gv) = new.iter().zip(&gpu_new).enumerate().fold((0, 0f32), |acc, (i, (a, b))| {
                let d = (a.clamp(0.0, 1.0) - b.clamp(0.0, 1.0)).abs();
                if d > acc.1 {
                    (i, d)
                } else {
                    acc
                }
            });
            let gp = gi / 3;
            eprintln!("  largest GPU difference {:.1} codes at x {} y {}: in {:?}, response to one code there {:.1}", gv * 65535.0, gp % w, gp / w, &src[gp * 3..gp * 3 + 3], (0..3).map(|c| (new[gp * 3 + c] - new_p[gp * 3 + c]).abs() * 65535.0).fold(0f32, f32::max));
            let off = new.iter().zip(&gpu_new).filter(|(a, b)| (a.clamp(0.0, 1.0) - b.clamp(0.0, 1.0)).abs() * 65535.0 > 1.0).count();
            eprintln!("  GPU vs CPU: old P3 max {:.0} codes, new P3 max {:.1} codes ({off} values > 1 code)", max_codes(&old, &gpu_old), max_codes(&new, &gpu_new));
            let tag = format!("{name}-{}", label.replace(' ', "_"));
            let wp = worst_i;
            for (suffix, d) in [("input", &src), ("old", &old), ("new", &new)] {
                crop_png(d, w, h, (wp % w, wp / w), 300, &out.join(format!("{tag}-maxdE-{suffix}.png")));
                crop_png(d, w, h, (jp % w, jp / w), 300, &out.join(format!("{tag}-jump-{suffix}.png")));
            }
            for (suffix, d) in [("old", &old_p), ("new", &new_p)] {
                crop_png(d, w, h, (jp % w, jp / w), 300, &out.join(format!("{tag}-jump-{suffix}+1.png")));
            }
        }
    }
}
