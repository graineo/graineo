//! Measurements that say whether something is worth building: colour fringes that change with the focus, the noise a
//! result tells of, the alignment in the corners, and how far a merge is from the best its frames allow.
//! `cargo test --release -p focus --features synth limits -- --ignored --nocapture`

use crate::bench::{cross, disc, fine, kept, seen, CROSSES};
use crate::synth::{blur, grain, line, paint, scene, score, texture, Layer, Rng, Shot, Stack, WB};
use crate::tests::{fuse, plan, quiet, save, whole};
use crate::{Control, Error, Method, Plan, Settings, Source};
use merge_core::align::Centre;
use merge_core::frames::{from_mosaic, Frame};
use rayon::prelude::*;

const SHOT: Shot = Shot { w: 960, h: 640, n: 12, blur: 1.1, breathing: 0.0025, radial: 0.0004, shake: 0.5, drift: 0.02, gain: 0.0002, read: 5e-7 };

fn slope(shot: &Shot) -> Vec<Layer> {
    // black marks on a light ground: edges in all directions, everywhere
    let last = (shot.n - 1) as f64;
    let (w, h) = (shot.w as f64, shot.h as f64);
    let mark = |x: f64, y: f64| ((4.5 - ((x.rem_euclid(24.0) - 12.0).hypot(y.rem_euclid(24.0) - 12.0))) + 0.5).clamp(0.0, 1.0);
    vec![Layer { colour: Box::new(move |x, y| paint((1.0 - mark(x, y)) * (0.8 + 0.2 * texture(x, y, 3)), [0.03; 3], [0.6; 3])), alpha: Box::new(|_, _| 1.0), depth: Box::new(move |x, y| last * (0.85 * y / h + 0.15 * x / w)) }]
}

/// Colour at the edges: how far red and blue are from green, root × 1000, in the middle and in the corners.
fn fringe(px: &[[f32; 3]], area: raw::Region, w: usize, h: usize) -> [f64; 2] {
    let c = Centre::of(w, h);
    let mut sums = [(0.0, 0.0); 2];
    for y in area.y + 16..area.y + area.h - 16 {
        for x in area.x + 16..area.x + area.w - 16 {
            let far = (x as f64 - c.cx).hypot(y as f64 - c.cy) / c.s;
            let k = if far < 0.35 { 0 } else if far > 0.8 { 1 } else { continue };
            let p = px[y * w + x].map(|v| v.max(0.0).sqrt() as f64);
            sums[k].0 += ((p[0] - p[1]).powi(2) + (p[2] - p[1]).powi(2)) / 2.0;
            sums[k].1 += 1.0;
        }
    }
    sums.map(|(s, n)| 1000.0 * (s / f64::max(n, 1.0)).sqrt())
}

/// `px` with red and blue brought back by `scale` (as a correction of the lens does it on the finished picture).
fn corrected(px: &[[f32; 3]], w: usize, h: usize, scale: [f64; 2]) -> Vec<[f32; 3]> {
    let (c, lz) = (Centre::of(w, h), merge_core::img::Lanczos::new());
    (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = ((i % w) as f64, (i / w) as f64);
            let at = |s: f64| merge_core::render::sample_rgb(px, w, h, &lz, (c.cx + (x - c.cx) * (1.0 + s)).clamp(0.0, (w - 1) as f64), (c.cy + (y - c.cy) * (1.0 + s)).clamp(0.0, (h - 1) as f64));
            [at(scale[0])[0], px[i][1], at(scale[1])[2]]
        })
        .collect()
}

/// Red and blue a little larger and smaller than green, the same in all frames or changing with the focus; the result
/// corrected as one photo.
#[test]
#[ignore]
fn limits_lateral_colour() {
    let corner = (SHOT.w as f64 / 2.0).hypot(SHOT.h as f64 / 2.0);
    for (sensor, px, change) in [raw::Sensor::Linear, raw::Sensor::Bayer].into_iter().flat_map(|s| [(0.0, 0.0), (1.0, 0.0), (1.0, 0.2), (3.0, 0.0), (3.0, 0.1), (3.0, 0.2), (3.0, 0.4)].map(|(p, c)| (s, p, c))) {
        let mut s = Stack::new(slope(&SHOT), SHOT, 5);
        s.sensor = sensor;
        let at = |i: usize| px / corner * (1.0 + change * (2.0 * i as f64 / (SHOT.n - 1) as f64 - 1.0));
        s.lateral = (0..SHOT.n).map(|i| [at(i), -0.7 * at(i)]).collect();
        let of = [at(s.reference), -0.7 * at(s.reference)];
        quiet(|ctl| {
            let p = plan(&s, &Settings::default(), None, ctl).unwrap();
            let m = whole(&fuse(&s, &p, Method::Auto, None, ctl).unwrap(), p.area, SHOT.w, SHOT.h);
            let one = merge_core::render::frame_rgb(&mut s.sharp_frame(), WB, false, None, &|| Ok(())).unwrap();
            let show = |p: &[[f32; 3]], area| { let (a, b) = (fringe(p, area, SHOT.w, SHOT.h), fringe(&corrected(p, SHOT.w, SHOT.h, of), area, SHOT.w, SHOT.h)); format!("{:.1} / {:.1}, corrected {:.1} / {:.1}", a[0], a[1], b[0], b[1]) };
            println!("{sensor:?}, {px} px at the corner, ±{:.0} % over the stack: middle / corner {}; one sharp photo {}", 100.0 * change, show(&m, p.area), show(&one, p.area));
        });
    }
}

fn real_files() -> Option<Vec<std::path::PathBuf>> {
    let mut v: Vec<_> = std::fs::read_dir(std::env::var_os("GRAINEO_FOCUS_FILES")?).ok()?.flatten().map(|e| e.path()).filter(|p| !p.to_string_lossy().ends_with(".md")).collect();
    v.sort();
    Some(v)
}

/// How far red and blue lie from green in the corner of every frame of a real stack (pixels of the sensor).
#[test]
#[ignore]
fn limits_lateral_colour_of_real_frames() {
    let Some(files) = real_files() else { return };
    for f in &files {
        let frame = crate::files::RawFiles::with_room(vec![f.clone()], 0).load(0).unwrap();
        println!("{}: {}", f.file_name().unwrap().to_string_lossy(), [0, 2].map(|c| { let (k, n) = lateral(&frame, c); format!("{} {:+.2} px ({n} blocks)", ["red", "", "blue"][c], k) }).join(", "));
    }
}

/// Radial shift of a colour against green at the corner, and the blocks it follows from.
fn lateral(f: &Frame, colour: usize) -> (f64, usize) {
    const B: usize = 48;
    let (w, h) = (f.w / 2, f.h / 2);
    let of = |c: usize| -> Vec<f32> {
        let v: Vec<f32> = (0..w * h).into_par_iter().map(|i| {
            let (mut s, mut n) = (0f32, 0f32);
            for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(a, b)| (2 * (i % w) + a, 2 * (i / w) + b)) {
                if f.color_at(x, y) == c {
                    (s, n) = (s + f.mosaic[y * f.w + x], n + 1.0);
                }
            }
            (s / n.max(1.0) + 0.002).max(1e-4).ln()
        }).collect();
        // over the surroundings, without the finest
        let v = crate::measure::smooth(&merge_core::pyramid::Plane { w, h, v });
        let mut low = v.clone();
        for _ in 0..6 { low = crate::measure::smooth(&low); }
        v.v.iter().zip(&low.v).map(|(a, b)| a - b).collect()
    };
    let (g, c) = (of(1), of(colour));
    let blocks: Vec<[f64; 5]> = (0..(w / B) * (h / B)).into_par_iter().filter_map(|b| {
        let (x0, y0) = ((b % (w / B)) * B, (b / (w / B)) * B);
        let mut m = least_squares::Normal::<3>::default();
        let (mut all, mut n) = (0.0, 0.0);
        for y in y0.max(1)..(y0 + B).min(h - 1) {
            for x in x0.max(1)..(x0 + B).min(w - 1) {
                let i = y * w + x;
                let (gx, gy) = ((g[i + 1] - g[i - 1]) as f64 / 2.0, (g[i + w] - g[i - w]) as f64 / 2.0);
                m.add([g[i] as f64, -gx, -gy], c[i] as f64);
                all += (g[i] as f64).powi(2);
                n += 1.0;
            }
        }
        let [a, sx, sy] = m.solve()?;
        // sharp, and the two colours look alike
        (all / n > 4e-4 && (0.6..1.5).contains(&a) && sx.abs() + sy.abs() < 3.0).then_some([(x0 + B / 2) as f64, (y0 + B / 2) as f64, sx / a, sy / a, all / n])
    }).collect();
    let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
    let mut used = blocks.clone();
    let mut k = [0.0; 3];
    for _ in 0..6 {
        let mut m = least_squares::Normal::<3>::default();
        for b in &used {
            m.add([b[0] - cx, 1.0, 0.0], b[2]);
            m.add([b[1] - cy, 0.0, 1.0], b[3]);
        }
        k = m.solve().unwrap_or_default();
        let off = |b: &[f64; 5]| (b[2] - k[0] * (b[0] - cx) - k[1]).hypot(b[3] - k[0] * (b[1] - cy) - k[2]);
        let mut o: Vec<f64> = blocks.iter().map(off).collect();
        o.sort_by(f64::total_cmp);
        let limit = 2.0 * o.get(o.len() / 2).copied().unwrap_or(0.0);
        used = blocks.iter().filter(|b| off(b) <= limit).copied().collect();
    }
    (2.0 * k[0] * cx.hypot(cy), used.len())
}

mod least_squares {
    /// Least squares with a few unknowns.
    pub struct Normal<const N: usize>([[f64; N]; N], [f64; N]);
    impl<const N: usize> Default for Normal<N> {
        fn default() -> Self {
            Normal([[0.0; N]; N], [0.0; N])
        }
    }
    impl<const N: usize> Normal<N> {
        pub fn add(&mut self, row: [f64; N], y: f64) {
            for i in 0..N {
                for j in 0..N {
                    self.0[i][j] += row[i] * row[j];
                }
                self.1[i] += row[i] * y;
            }
        }
        pub fn solve(mut self) -> Option<[f64; N]> {
            for i in 0..N {
                let p = (i..N).max_by(|a, b| self.0[*a][i].abs().total_cmp(&self.0[*b][i].abs()))?;
                self.0.swap(i, p);
                self.1.swap(i, p);
                let d = self.0[i][i];
                if d.abs() < 1e-12 {
                    return None;
                }
                for r in 0..N {
                    if r != i {
                        let q = self.0[r][i] / d;
                        for c in 0..N {
                            self.0[r][c] -= q * self.0[i][c];
                        }
                        self.1[r] -= q * self.1[i];
                    }
                }
            }
            Some(std::array::from_fn(|i| self.1[i] / self.0[i][i]))
        }
    }
}

/// The noise of the result against what it tells of: scatter over several takes of the same stack, where there is
/// nothing to see and where there is structure.
#[test]
#[ignore]
fn limits_noise() {
    const TAKES: u64 = 6;
    for (name, gain, read) in [("low", 0.0002, 5e-7), ("high", 0.003, 2e-5)] {
        for n in [4, 12, 32] {
            let shot = Shot { w: 480, h: 320, n, blur: 13.2 / n as f64, breathing: 0.03 / n as f64, gain, read, ..SHOT };
            let (last, half) = ((n - 1) as f64, shot.w as f64 / 2.0);
            let layers = || vec![Layer { colour: Box::new(move |x, y| paint(if x < half { 0.5 } else { texture(x, y, 3) }, [0.1; 3], [0.3; 3])), alpha: Box::new(|_, _| 1.0), depth: Box::new(move |_, y| last * y / 320.0) }];
            quiet(|ctl| {
                let mut told = None;
                let mut takes = Vec::new();
                for t in 0..TAKES {
                    let mut s = Stack::new(layers(), shot, 900 + t);
                    // the same movement in every take
                    let first = Stack::new(vec![], shot, 900);
                    (s.motion, s.exposure) = (first.motion, first.exposure);
                    let mut by = crate::compare::Comparer::processor();
                    by.known = Some(s.motion.clone());
                    let p = crate::plan::plan_with(&s, &Settings { border: crate::Border::Fill, ..Default::default() }, None, ctl, &mut by).unwrap();
                    let m = fuse(&s, &p, Method::Auto, None, ctl).unwrap();
                    told = Some(m.noise.clone());
                    let one = merge_core::render::frame_rgb(&mut s.sharp_frame(), WB, false, None, &|| Ok(())).unwrap();
                    takes.push((whole(&m, p.area, shot.w, shot.h), one));
                }
                let told = told.unwrap();
                let scatter = |of: &dyn Fn(usize, usize) -> f64, from: usize, to: usize| {
                    let (mut v, mut c, mut value) = (0.0, 0.0, 0.0);
                    for i in (0..shot.w * shot.h).filter(|i| (from..to).contains(&(i % shot.w)) && (40..280).contains(&(i / shot.w))) {
                        let x: Vec<f64> = (0..TAKES as usize).map(|t| of(t, i)).collect();
                        let mean = x.iter().sum::<f64>() / TAKES as f64;
                        v += x.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (TAKES - 1) as f64;
                        (c, value) = (c + 1.0, value + mean);
                    }
                    ((v / c).sqrt(), value / c)
                };
                let line = |from, to| {
                    let (m, v) = scatter(&|t, i| takes[t].0[i][1] as f64, from, to);
                    let (o, _) = scatter(&|t, i| takes[t].1[i][1] as f64, from, to);
                    let model = (told.a[1] as f64 * v + told.b[1] as f64).sqrt();
                    format!("told {model:.4}, one photo {o:.4}, result {m:.4} = {:.2} of one photo", m / o)
                };
                println!("{name:4} {n:2} frames  empty: {}   structure: {}", line(40, 200), line(280, 440));
            });
        }
    }
}

/// A frame in the middle that is not sharp anywhere.
struct Spoiled<'a>(&'a Stack, usize);

impl Source for Spoiled<'_> {
    fn len(&self) -> usize {
        self.0.len()
    }
    fn load(&self, i: usize) -> Result<Frame, Error> {
        let f = self.0.load(i)?;
        if i != self.1 {
            return Ok(f);
        }
        const R: isize = 7;
        let m = (0..f.w * f.h).into_par_iter().map(|p| {
            let (x, y) = ((p % f.w) as isize, (p / f.w) as isize);
            let (mut s, mut n) = (0.0, 0.0);
            for dy in -R..=R {
                for dx in -R..=R {
                    let (x, y) = (x + 2 * dx, y + 2 * dy);
                    if x >= 0 && y >= 0 && x < f.w as isize && y < f.h as isize {
                        (s, n) = (s + f.mosaic[y as usize * f.w + x as usize], n + 1.0);
                    }
                }
            }
            s / n
        }).collect();
        Ok(from_mosaic(f.path.clone(), f.info.clone(), m, f.pattern))
    }
}

/// Error of the alignment in the four corners, in pixels of the sensor.
#[test]
#[ignore]
fn limits_corners() {
    let big = Shot { w: 2400, h: 1600, n: 16, ..SHOT };
    let cases: [(&str, Shot, bool, bool); 12] = [
        ("no breathing, 1200", Shot { w: 1200, h: 800, breathing: 0.0, radial: 0.0, ..big }, false, false),
        ("no breathing, 3000", Shot { w: 3000, h: 2000, breathing: 0.0, radial: 0.0, ..big }, false, false),
        ("breathing, 1200", Shot { w: 1200, h: 800, ..big }, false, false),
        ("breathing, 3000", Shot { w: 3000, h: 2000, ..big }, false, false),
        ("cloth", big, false, true),
        ("no breathing", Shot { breathing: 0.0, radial: 0.0, ..big }, false, false),
        ("breathing", big, false, false),
        ("free hand", Shot { shake: 12.0, ..big }, false, false),
        ("rail", Shot { breathing: 0.008, radial: 0.0, ..big }, false, false),
        ("long, 60 frames", Shot { n: 60, breathing: 0.0008, radial: 0.0001, blur: 0.25, ..big }, false, false),
        ("blurred in the middle", big, true, false),
        ("repeating pattern", big, false, true),
    ];
    for (name, shot, spoiled, repeats) in cases {
        let mut layers = scene("slope", &shot);
        if repeats {
            layers = cloth(&shot, 24.0, if name == "cloth" { 0.2 } else { 0.0 });
        }
        let mut rng = Rng(5);
        let mut s = Stack::new(layers, shot, 5);
        if name == "free hand" {
            for (i, m) in s.motion.iter_mut().enumerate() {
                let turn = if i == s.reference { 0.0 } else { 0.003 * rng.normal() };
                (m.a[1], m.a[3]) = (m.a[1] - turn, m.a[3] + turn);
            }
        }
        quiet(|ctl| {
            let of = |r: Result<Plan, Error>| match r {
                Err(e) => println!("{name}: {e:?}"),
                Ok(p) => {
                    let c = Centre::of(shot.w, shot.h);
                    let mut e: Vec<(f64, usize)> = p.used().into_iter().filter(|i| !(spoiled && *i == shot.n / 2)).map(|i| {
                        let worst = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)].map(|(x, y)| {
                            let (x, y) = (x * (shot.w - 1) as f64, y * (shot.h - 1) as f64);
                            let (a, b) = (s.motion[i].at(x, y, &c), p.motion[i].at(x, y, &c));
                            (a.0 - b.0).hypot(a.1 - b.1)
                        }).into_iter().fold(0.0, f64::max);
                        (worst, i)
                    }).collect();
                    e.sort_by(|a, b| a.0.total_cmp(&b.0));
                    println!("{name}: corner median {:.2}, worst {:.2} px (frame {}), reference {}, {:?}, left out {:?}", e[e.len() / 2].0, e[e.len() - 1].0, e[e.len() - 1].1, p.report.reference, p.report.warnings, p.report.left_out);
                }
            };
            let none = Settings { left_out: Some(Vec::new()), ..Default::default() };
            if spoiled { of(plan(&Spoiled(&s, shot.n / 2), &none, None, ctl)) } else { of(plan(&s, &none, None, ctl)) }
        });
    }
}

/// The frames without noise in the geometry of the reference; from them the truth is put together as well as it goes:
/// per pixel one frame, or a mixture of all with weights that are not negative and sum to one. Judged by the error over
/// a small area, of which the mixture has one set of weights.
fn bounds(s: &Stack) -> [Vec<[f32; 3]>; 2] {
    let (w, h, n) = (s.shot.w, s.shot.h, s.shot.n);
    let truth = s.truth();
    let root = |p: &[[f32; 3]]| -> Vec<[f32; 3]> { p.iter().map(|p| p.map(|v| v.clamp(0.0, 1.0).sqrt())).collect() };
    let (t, v): (_, Vec<_>) = (root(&truth), (0..n).map(|i| root(&s.view(Some(i as f64)))).collect());
    let off: Vec<Vec<[f32; 3]>> = v.iter().map(|p| p.iter().zip(&t).map(|(a, b)| std::array::from_fn(|c| a[c] - b[c])).collect()).collect();
    let mut out = [vec![[0f32; 3]; w * h], vec![[0f32; 3]; w * h]];
    let made: Vec<[[f32; 3]; 2]> = (0..w * h).into_par_iter().map(|i| {
        let (x, y) = (i % w, i / w);
        let mut e = vec![0f64; n * n];
        for yy in y.saturating_sub(1)..(y + 2).min(h) {
            for xx in x.saturating_sub(1)..(x + 2).min(w) {
                let j = yy * w + xx;
                for a in 0..n {
                    for b in 0..=a {
                        e[a * n + b] += (0..3).map(|c| (off[a][j][c] * off[b][j][c]) as f64).sum::<f64>();
                    }
                }
            }
        }
        let e = |a: usize, b: usize| if a >= b { e[a * n + b] } else { e[b * n + a] };
        let best = (0..n).min_by(|a, b| e(*a, *a).total_cmp(&e(*b, *b))).unwrap();
        // Frank and Wolfe with steps away
        let mut q = vec![0f64; n];
        q[best] = 1.0;
        for _ in 0..60 {
            let g: Vec<f64> = (0..n).map(|a| (0..n).map(|b| e(a, b) * q[b]).sum()).collect();
            let to = (0..n).min_by(|a, b| g[*a].total_cmp(&g[*b])).unwrap();
            let from = (0..n).filter(|a| q[*a] > 0.0).max_by(|a, b| g[*a].total_cmp(&g[*b])).unwrap();
            let (gain, bend) = (g[from] - g[to], e(to, to) + e(from, from) - 2.0 * e(to, from));
            if gain <= 1e-12 || bend <= 0.0 {
                break;
            }
            let step = (gain / bend).min(q[from]);
            q[to] += step;
            q[from] -= step;
        }
        let mixed: [f32; 3] = std::array::from_fn(|c| (0..n).map(|a| q[a] as f32 * v[a][i][c]).sum());
        [v[best][i], mixed].map(|p| p.map(|v| v * v))
    }).collect();
    for (i, m) in made.into_iter().enumerate() {
        (out[0][i], out[1][i]) = (m[0], m[1]);
    }
    out
}

/// How far the merge is from what its frames allow.
#[test]
#[ignore]
fn limits_of_the_frames() {
    let out = std::env::var("GRAINEO_FOCUS_OUT").ok();
    // hardly any noise: what is wrong is wrong by choice; and the noise of a real photo
    for (noise, gain, read) in [("none", 1e-6, 1e-9), ("low", 0.0002, 5e-7)] {
    println!("noise: {noise}");
    let only = std::env::var("GRAINEO_FOCUS_SCENE").unwrap_or_default();
    let small = |name: &str| Shot { w: 480, h: 320, n: 12, gain, read, blur: blur(name), ..SHOT };
    let mut all: Vec<(String, Stack)> = ["bristles", "leaf", "steps", "glint"].map(|n| (n.to_string(), Stack::new(scene(n, &small(n)), small(n), 5))).into();
    all.extend(CROSSES.map(|n| (n.to_string(), cross(n, gain, read, 0).0)));
    all.extend(["blown", "bright", "dark"].map(|n| (format!("disc {n}"), disc(n, gain, read, 0))));
    println!("root mean square error next to jumps × 1000 | next to highlights | fine structure lost next to jumps");
    for (name, s) in all.into_iter().filter(|a| a.0.contains(&only)) {
        quiet(|ctl: &Control| {
            let mut by = crate::compare::Comparer::processor();
            by.known = Some(s.motion.clone());
            let p = crate::plan::plan_with(&s, &Settings::default(), None, ctl, &mut by).unwrap();
            let m = whole(&fuse(&s, &p, Method::Auto, None, ctl).unwrap(), p.area, s.shot.w, s.shot.h);
            let [one, mixed] = bounds(&s);
            // what taking the picture and the demosaic alone cost
            let sharp = merge_core::render::frame_rgb(&mut s.sharp_frame(), WB, false, None, &|| Ok(())).unwrap();
            for (tag, px) in [("merge", &m), ("best frame", &one), ("best mixture", &mixed), ("true depth", &by_depth(&s)), ("sharp photo", &sharp)] {
                if noise != "none" && (tag.starts_with("best") || tag == "true depth") {
                    continue;
                }
                let r = score(&s, px, p.area);
                println!("{name:14} {tag:12} {:6.1} | {:6.1} | {:6.3}", r.halo, r.glare, r.seam);
                if let Some(o) = &out {
                    save(&format!("{o}/{}-{noise}-{}.png", name.replace(' ', "-"), tag.replace(' ', "-")), px, s.shot.w, s.shot.h);
                }
            }
            if let Some(o) = &out {
                save(&format!("{o}/{}-truth.png", name.replace(' ', "-")), &s.truth(), s.shot.w, s.shot.h);
            }
        });
    }
    }
}

/// Per pixel the frame focused at what lies in front there: a depth map without a fault.
fn by_depth(s: &Stack) -> Vec<[f32; 3]> {
    let v: Vec<_> = (0..s.shot.n).map(|i| s.view(Some(i as f64))).collect();
    s.depth().iter().enumerate().map(|(i, d)| v[(d.round().max(0.0) as usize).min(s.shot.n - 1)][i]).collect()
}

/// What the noise reduction of the app leaves of faint texture, with the noise the result tells of and with less.
#[test]
#[ignore]
fn limits_noise_reduction() {
    let (gain, read) = (0.003, 2e-5);
    for n in [4, 12, 32] {
        let shot = Shot { w: 480, h: 320, n, blur: 13.2 / n as f64, breathing: 0.03 / n as f64, gain, read, ..SHOT };
        let last = (n - 1) as f64;
        // empty, faint, clear
        let layers = vec![Layer { colour: Box::new(|x, y| paint(0.5 + (if x < 160.0 { 0.0 } else if x < 320.0 { 0.25 } else { 1.0 }) * (texture(x, y, 3) - 0.5), [0.1; 3], [0.3; 3])), alpha: Box::new(|_, _| 1.0), depth: Box::new(move |_, y| last * y / 320.0) }];
        let s = Stack::new(layers, shot, 900);
        quiet(|ctl| {
            let mut by = crate::compare::Comparer::processor();
            by.known = Some(s.motion.clone());
            let p = crate::plan::plan_with(&s, &Settings { border: crate::Border::Fill, ..Default::default() }, None, ctl, &mut by).unwrap();
            let m = fuse(&s, &p, Method::Auto, None, ctl).unwrap();
            let px = whole(&m, p.area, shot.w, shot.h);
            let told = hdr_profile(m.noise);
            let truth = fine(&seen(&s.truth()), shot.w, shot.h);
            for luma in [0.0, 25.0, 50.0] {
                // as one frame has it, and as the result tells
                for (tag, k) in [("frame", (p.noise.0 / m.noise.a[1]).sqrt()), ("result", 1.0)] {
                    let mut out = px.clone();
                    raw::noise::apply(&mut out, shot.w, shot.h, &told.scaled(k), &raw::noise::NoiseReduction { luminance: luma, ..Default::default() }, None);
                    let f = fine(&seen(&out), shot.w, shot.h);
                    if let Some(o) = std::env::var_os("GRAINEO_FOCUS_OUT") {
                        save(&format!("{}/nr-{n}-{luma}-{tag}.png", o.display()), &out, shot.w, shot.h);
                    }
                    let zone = |x0: usize| (0..shot.w * shot.h).filter(move |i| (x0 + 20..x0 + 140).contains(&(i % shot.w)) && (40..280).contains(&(i / shot.w)));
                    let empty = (zone(0).map(|i| (f[i] as f64).powi(2)).sum::<f64>() / zone(0).count() as f64).sqrt();
                    println!("{n:2} frames, luminance {luma:2}, noise of the {tag} ({k:.2}): kept faint {:.2}, clear {:.2}; noise in the empty part {:.2} × 10⁻³", kept(&truth, &f, zone(160)).0, kept(&truth, &f, zone(320)).0, 1000.0 * empty);
                }
            }
        });
    }
}

fn hdr_profile(model: raw::noise::NoiseModel) -> raw::noise::Profile {
    let pattern = crate::synth::RGGB;
    let demosaic = move |m: &[f32], w: usize, h: usize| raw::development::demosaic_mosaic(m, w, h, pattern, raw::development::Demosaic::Rcd, raw::Sensor::Bayer);
    raw::noise::simulate_profile(model, &move |x: usize, y: usize| pattern[y % 6][x % 6] as usize, &demosaic)
}

/// The same scenes on every kind of sensor, with everything found out from the frames.
#[test]
#[ignore]
fn limits_sensors() {
    println!("off by (px) | psnr | next to jumps | next to highlights | fine structure lost | noise");
    for name in ["slope", "bristles", "steps", "glint", "leaf"] {
        let shot = Shot { w: 720, h: 480, n: 12, blur: blur(name), gain: 0.0004, read: 1e-6, ..SHOT };
        let mut s = Stack::new(scene(name, &shot), shot, 5);
        for sensor in [raw::Sensor::Bayer, raw::Sensor::XTrans, raw::Sensor::Linear] {
            s.sensor = sensor;
            s.forget();
            quiet(|ctl| {
                let p = plan(&s, &Settings::default(), None, ctl).unwrap();
                let m = whole(&fuse(&s, &p, Method::Auto, None, ctl).unwrap(), p.area, shot.w, shot.h);
                let one = merge_core::render::frame_rgb(&mut s.sharp_frame(), WB, false, None, &|| Ok(())).unwrap();
                let off = crate::tests::alignment_error(&s, &p).into_iter().fold(0.0, f64::max);
                for (tag, px) in [("merge", &m), ("sharp photo", &one)] {
                    let r = score(&s, px, p.area);
                    println!("{name:9} {sensor:?} {tag:12} {off:5.2} | {:5.2} | {:5.1} | {:5.1} | {:5.3} | {:4.2}", r.psnr, r.halo, r.glare, r.seam, r.noise);
                    if let Some(o) = std::env::var_os("GRAINEO_FOCUS_OUT") {
                        save(&format!("{}/{name}-{sensor:?}-{}.png", o.display(), tag.replace(' ', "-")), px, shot.w, shot.h);
                    }
                }
            });
        }
    }
}


/// Patterns that repeat: per frame how far it lies from where it belongs, next to what the report says of it.
#[test]
#[ignore]
fn limits_repeating() {
    let big = Shot { w: 1500, h: 1000, n: 12, ..SHOT };
    // period, unevenness of the threads, movement (pixels per frame), breathing per frame
    let cases = [(24.0, 0.0, 0.5, 0.0025), (24.0, 0.2, 0.5, 0.0025), (24.0, 0.2, 0.5, 0.0), (24.0, 0.0, 0.5, 0.0), (24.0, 0.2, 4.0, 0.0025), (24.0, 0.2, 12.0, 0.0025), (24.0, 0.0, 12.0, 0.0025), (11.0, 0.2, 0.5, 0.0025), (60.0, 0.0, 0.5, 0.0025), (60.0, 0.2, 12.0, 0.0025), (7.0, 0.2, 2.0, 0.0025), (24.0, 0.05, 2.0, 0.0025)];
    let only: Option<usize> = std::env::var("ONLY").ok().and_then(|v| v.parse().ok());
    for (period, uneven, shake, breathing) in cases.into_iter().enumerate().filter(|(k, _)| only.is_none_or(|o| o == *k)).map(|c| c.1) {
        let shot = Shot { shake, breathing, ..big };
        let s = Stack::new(cloth(&shot, period, uneven), shot, 5);
        quiet(|ctl| {
            println!("period {period}, uneven {uneven}, moved {shake}, breathing {breathing}");
            let p = plan(&s, &Settings { left_out: Some(Vec::new()), ..Default::default() }, None, ctl).unwrap();
            let named: Vec<usize> = p.report.warnings.iter().flat_map(|w| if let crate::Warning::Alignment { frames } = w { frames.clone() } else { Vec::new() }).collect();
            let off = corners_off(&s, &p);
            let missed: Vec<usize> = (0..shot.n).filter(|i| off[*i] > 1.0 && !named.contains(i)).collect();
            println!("   off {:.1?}\n   named {named:?}, wrong and not named {missed:?}", off);
        });
    }
}

/// Cloth from front to back; no thread is quite like the next (`uneven`).
pub(crate) fn cloth(shot: &Shot, period: f64, uneven: f64) -> Vec<Layer> {
    let (last, h, half) = ((shot.n - 1) as f64, shot.h as f64, period / 2.0);
    let threads = move |x: f64, y: f64| line(x.rem_euclid(period), 0.0, half, 0.0, std::f64::consts::FRAC_PI_2, period / 12.0).max(line(0.0, y.rem_euclid(period), 0.0, half, 0.0, period / 12.0));
    vec![Layer { colour: Box::new(move |x, y| paint(threads(x, y), [0.5, 0.48, 0.4], [0.05; 3]).map(|v| v * (1.0 - uneven * grain(x, y, 40.0, 9)))), alpha: Box::new(|_, _| 1.0), depth: Box::new(move |_, y| last * y / h) }]
}

/// Largest error of the alignment in the four corners per frame, in pixels of the sensor.
pub(crate) fn corners_off(s: &Stack, p: &Plan) -> Vec<f64> {
    let c = Centre::of(s.shot.w, s.shot.h);
    let (r, b) = ((s.shot.w - 1) as f64, (s.shot.h - 1) as f64);
    s.motion.iter().zip(&p.motion).map(|(a, m)| {
        [(0.0, 0.0), (r, 0.0), (0.0, b), (r, b)].map(|(x, y)| {
            let (a, b) = (a.at(x, y, &c), m.at(x, y, &c));
            (a.0 - b.0).hypot(a.1 - b.1)
        }).into_iter().fold(0.0, f64::max)
    }).collect()
}

/// How the frames of every scene lie, for a few stacks each: largest error of a frame, in pixels where there is something
/// to see.
#[test]
#[ignore]
fn limits_alignment() {
    let mut all = Vec::new();
    for name in crate::synth::SCENES {
        for (w, h, n, shake, gain) in [(480, 320, 12, 0.5, 0.0004), (480, 320, 12, 4.0, 0.0004), (1200, 800, 12, 0.5, 0.0002), (1200, 800, 12, 12.0, 0.003), (960, 640, 24, 2.0, 0.0002)] {
            for seed in [7, 8] {
                let shot = Shot { w, h, n, shake, gain, blur: blur(name), ..SHOT };
                let s = Stack::new(scene(name, &shot), shot, seed);
                let p = quiet(|ctl| plan(&s, &Settings { left_out: Some(Vec::new()), ..Default::default() }, None, ctl)).unwrap();
                let e = crate::tests::alignment_error(&s, &p).into_iter().fold(0.0, f64::max);
                let named = p.report.warnings.iter().any(|w| matches!(w, crate::Warning::Alignment { .. }));
                all.push(format!("{e:.2}{}", if named { "!" } else { "" }));
            }
        }
        println!("{name:9} {}", all.join(" "));
        all.clear();
    }
}
