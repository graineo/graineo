//! Synthetic focus stacks with known truth: layered scenes with a depth per pixel, disc-shaped defocus, focus breathing
//! (scale, radial term), hand movement, exposure drift and sensor noise. The truth is the same scene without defocus,
//! in the geometry and exposure of the reference.

use crate::geometry::Breathing;
use crate::Source;
use merge_core::align::Centre;
use merge_core::frames::{from_mosaic, Frame};
use merge_core::Error;
use rayon::prelude::*;

type Colour = Box<dyn Fn(f64, f64) -> [f64; 3] + Sync>;
type Scalar = Box<dyn Fn(f64, f64) -> f64 + Sync>;

/// One layer of a scene, back to front.
pub struct Layer {
    pub colour: Colour,
    /// coverage 0 … 1
    pub alpha: Scalar,
    /// frame (fractional) in which the place is in focus
    pub depth: Scalar,
}

/// How the frames of a stack are taken.
#[derive(Clone, Copy, Debug)]
pub struct Shot {
    pub w: usize,
    pub h: usize,
    pub n: usize,
    /// radius of the blur disc per frame of distance from the focus (pixels)
    pub blur: f64,
    /// scale change per frame
    pub breathing: f64,
    /// radial term per frame
    pub radial: f64,
    /// random shift per frame (pixels)
    pub shake: f64,
    /// random exposure change per frame (fraction)
    pub drift: f64,
    /// noise: variance = gain · value + read
    pub gain: f64,
    pub read: f64,
}

pub const WB: [f32; 3] = [2.0, 1.0, 1.5];

/// xorshift64* – the stacks are the same on every computer.
pub struct Rng(pub u64);

impl Rng {
    pub fn unit(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        ((self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
    pub fn normal(&mut self) -> f64 {
        (-2.0 * self.unit().ln()).sqrt() * (std::f64::consts::TAU * self.unit()).cos()
    }
}

fn hash(x: i64, y: i64, seed: u64) -> f64 {
    let mut v = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F) ^ seed.wrapping_mul(0x1656_67B1_9E37_79F9);
    v ^= v >> 29;
    v = v.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    v ^= v >> 32;
    (v & 0xFFFF_FFFF) as f64 / 4294967295.0
}

/// Smooth noise 0 … 1 with features of `size` pixels.
pub fn grain(x: f64, y: f64, size: f64, seed: u64) -> f64 {
    let (u, v) = (x / size, y / size);
    let (i, j) = (u.floor(), v.floor());
    let s = |t: f64| t * t * (3.0 - 2.0 * t);
    let (fx, fy) = (s(u - i), s(v - j));
    let (i, j) = (i as i64, j as i64);
    let a = hash(i, j, seed) * (1.0 - fx) + hash(i + 1, j, seed) * fx;
    let b = hash(i, j + 1, seed) * (1.0 - fx) + hash(i + 1, j + 1, seed) * fx;
    a * (1.0 - fy) + b * fy
}

/// Texture on several scales, 0 … 1.
pub fn texture(x: f64, y: f64, seed: u64) -> f64 {
    0.35 * grain(x, y, 2.2, seed) + 0.25 * grain(x, y, 5.0, seed + 1) + 0.2 * grain(x, y, 14.0, seed + 2) + 0.2 * grain(x, y, 60.0, seed + 3)
}

/// Coverage of a line of half width `r` through (x0, y0) in the direction `angle`, anti-aliased.
pub fn line(x: f64, y: f64, x0: f64, y0: f64, angle: f64, r: f64) -> f64 {
    let d = ((x - x0) * angle.sin() - (y - y0) * angle.cos()).abs();
    (r + 0.5 - d).clamp(0.0, 1.0)
}

pub fn paint(t: f64, dark: [f64; 3], light: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|c| dark[c] + (light[c] - dark[c]) * t)
}

/// Names of the scenes of [`scene`].
pub const SCENES: [&str; 7] = ["slope", "bristles", "steps", "smooth", "relief", "glint", "leaf"];

/// Blur per frame of distance (pixels) at which a scene shows what it is for.
pub fn blur(name: &str) -> f64 {
    if name == "leaf" {
        3.5
    } else {
        1.1
    }
}

/// A scene for `s.n` frames of `s.w` × `s.h` pixels. `slope`: a textured plane from front to back. `bristles`: thin
/// lines of different depth in front of a textured ground. `steps`: dark and bright cards with hard edges at different
/// depths. `smooth`: areas without structure, a highlight, a background that is never in focus. `relief`: hills. `glint`: blown
/// highlights and fine scratches on dark metal next to a matt ground. `leaf`: a leaf with leaflets far in front of
/// rough sand, which shines through the blur of the leaf where that is wider than the leaflets ([`blur`]).
pub fn scene(name: &str, s: &Shot) -> Vec<Layer> {
    let (w, h, last) = (s.w as f64, s.h as f64, (s.n - 1) as f64);
    let everywhere = || -> Scalar { Box::new(|_, _| 1.0) };
    match name {
        "slope" => vec![Layer { colour: Box::new(|x, y| paint(texture(x, y, 3), [0.03, 0.04, 0.02], [0.55, 0.5, 0.36])), alpha: everywhere(), depth: Box::new(move |x, y| last * (0.85 * y / h + 0.15 * x / w)) }],
        "relief" => vec![Layer {
            colour: Box::new(|x, y| paint(texture(x, y, 11), [0.05, 0.03, 0.02], [0.4, 0.42, 0.5])),
            alpha: everywhere(),
            depth: Box::new(move |x, y| last * (0.5 + 0.45 * (x / w * 7.0).sin() * (y / h * 5.0).cos())),
        }],
        "bristles" => {
            let mut v = vec![Layer { colour: Box::new(|x, y| paint(texture(x, y, 5), [0.06, 0.1, 0.04], [0.3, 0.45, 0.2])), alpha: everywhere(), depth: Box::new(move |_, y| last * (0.95 - 0.15 * y / h)) }];
            for k in 0..14 {
                let (x0, angle) = (w * (0.04 + 0.07 * k as f64), 1.2 + 0.05 * k as f64);
                let d = last * (0.6 - 0.04 * k as f64);
                let bright = k % 3 != 0;
                let r = 0.7 + 0.25 * (k % 4) as f64;
                v.push(Layer {
                    colour: Box::new(move |_, _| if bright { [0.8, 0.75, 0.6] } else { [0.02, 0.015, 0.01] }),
                    alpha: Box::new(move |x, y| line(x, y, x0, h * 0.5, angle, r)),
                    depth: Box::new(move |_, y| d + last * 0.1 * (y / h - 0.5)),
                });
            }
            v
        }
        "steps" => {
            let mut v = vec![Layer { colour: Box::new(|x, y| paint(texture(x, y, 21), [0.2, 0.22, 0.25], [0.6, 0.62, 0.66])), alpha: everywhere(), depth: Box::new(move |_, _| last * 0.92) }];
            for (k, (cx, cy, r, d)) in [(0.25, 0.35, 0.16, 0.65), (0.62, 0.3, 0.13, 0.4), (0.45, 0.68, 0.2, 0.18), (0.82, 0.7, 0.14, 0.05)].into_iter().enumerate() {
                let (cx, cy, r) = (cx * w, cy * h, r * h);
                let dark = k % 2 == 0;
                v.push(Layer {
                    colour: Box::new(move |x, y| if dark { paint(texture(x, y, 31 + k as u64), [0.01, 0.01, 0.012], [0.09, 0.07, 0.05]) } else { paint(texture(x, y, 31 + k as u64), [0.45, 0.4, 0.3], [0.85, 0.8, 0.7]) }),
                    alpha: Box::new(move |x, y| if k % 3 == 0 { (r - ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() + 0.5).clamp(0.0, 1.0) } else { (r - (x - cx).abs().max((y - cy).abs()) + 0.5).clamp(0.0, 1.0) }),
                    depth: Box::new(move |_, _| last * d),
                });
            }
            v
        }
        "glint" => {
            let (cx, cy, r) = (0.5 * w, 0.52 * h, 0.4 * h);
            let shade = move |x: f64, y: f64| {
                let (u, v) = ((x - cx) / r, (y - cy) / r);
                let spots = [(-0.3, -0.35, 0.05), (0.32, 0.1, 0.03), (0.05, 0.45, 0.02), (-0.55, 0.2, 0.015)];
                let hot = spots.iter().map(|(a, b, s)| ((s - (u - a).hypot(v - b)) * r + 0.5).clamp(0.0, 1.0)).fold(0.0, f64::max);
                let scratch = (0..9).map(|k| line(x, y, cx, cy - r * 0.8 + r * 0.2 * k as f64, 0.25 + 0.02 * k as f64, 0.1)).fold(0.0, f64::max);
                let base = 0.02 + 0.05 * (1.0 - u * u - v * v).max(0.0).sqrt() + 0.06 * scratch;
                [base * 0.9 + 4.0 * hot, base + 4.0 * hot, base * 1.2 + 4.0 * hot]
            };
            vec![
                Layer { colour: Box::new(|x, y| paint(0.8 * grain(x, y, 70.0, 51) + 0.2 * grain(x, y, 3.0, 52), [0.25, 0.24, 0.22], [0.4, 0.39, 0.36])), alpha: everywhere(), depth: Box::new(move |_, y| last * (1.0 - 0.3 * y / h)) },
                Layer {
                    colour: Box::new(shade),
                    alpha: Box::new(move |x, y| (r - (x - cx).hypot(y - cy) + 0.5).clamp(0.0, 1.0)),
                    depth: Box::new(move |x, y| last * (0.9 - 0.85 * (1.0 - (((x - cx) / r).powi(2) + ((y - cy) / r).powi(2)).min(1.0)).sqrt())),
                },
            ]
        }
        "smooth" => {
            let (cx, cy, r) = (0.55 * w, 0.5 * h, 0.36 * h);
            vec![
                Layer { colour: Box::new(move |x, y| paint(grain(x, y, 90.0, 41), [0.1, 0.14, 0.2], [0.35, 0.4, 0.5])), alpha: everywhere(), depth: Box::new(move |_, _| last * 1.6) },
                Layer {
                    colour: Box::new(move |x, y| {
                        let (u, v) = ((x - cx) / r, (y - cy) / r);
                        let shade = 0.25 + 0.3 * (1.0 - u * u - v * v).max(0.0).sqrt() - 0.12 * u;
                        let glint = (-((u + 0.35).powi(2) + (v + 0.35).powi(2)) * 260.0).exp();
                        // half of the ball carries faint marks, the other half nothing at all
                        let mark = if u > 0.1 { 1.0 - 0.25 * (line(x, y, cx + 0.45 * r, cy, 0.4, 1.0) + line(x, y, cx + 0.45 * r, cy, 2.0, 1.0)).min(1.0) } else { 1.0 };
                        [0.9 * shade * mark + glint * 0.6, 0.55 * shade * mark + glint * 0.6, 0.35 * shade * mark + glint * 0.6]
                    }),
                    alpha: Box::new(move |x, y| (r - ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() + 0.5).clamp(0.0, 1.0)),
                    depth: Box::new(move |x, y| {
                        let (u, v) = ((x - cx) / r, (y - cy) / r);
                        last * (0.95 - 0.85 * (1.0 - (u * u + v * v).min(1.0)).sqrt())
                    }),
                },
            ]
        }
        "leaf" => {
            let (cx, cy) = (0.5 * w, 0.5 * h);
            // a stalk with leaflets to both sides, shorter towards the tip
            let inside = move |x: f64, y: f64| {
                let (u, v) = (x - 0.12 * w, y - cy);
                let long = 0.4 * h * (1.0 - u / (0.8 * w));
                let leaflet = 30.0 * (1.0 - (v.abs() / long.max(1.0)).powi(2)) - ((u - 0.4 * v.abs()).rem_euclid(120.0) - 60.0).abs();
                let leaflet = if u > 0.0 && long > 8.0 { leaflet } else { -9.0 };
                leaflet.max(if (0.0..0.8 * w).contains(&u) { 4.0 - v.abs() } else { -9.0 })
            };
            vec![
                Layer { colour: Box::new(|x, y| paint((2.2 * texture(x, y, 61) - 0.6).clamp(0.0, 1.0), [0.03, 0.025, 0.02], [0.8, 0.72, 0.6])), alpha: everywhere(), depth: Box::new(move |_, y| last * (0.95 - 0.35 * y / h)) },
                Layer {
                    colour: Box::new(|x, y| paint((2.0 * texture(x, y, 62) - 0.5).clamp(0.0, 1.0), [0.05, 0.11, 0.01], [0.28, 0.5, 0.07])),
                    alpha: Box::new(move |x, y| (inside(x, y) + 0.5).clamp(0.0, 1.0)),
                    depth: Box::new(move |x, _| last * (0.06 + 0.1 * (x - cx).abs() / w)),
                },
            ]
        }
        other => panic!("no scene {other}"),
    }
}

/// Radii the layers are blurred with; between them the blur is interpolated.
const RADII: [f64; 13] = [0.0, 0.5, 1.0, 1.5, 2.0, 3.0, 4.0, 5.5, 7.5, 10.0, 13.0, 17.0, 22.0];

struct Blurred {
    /// per radius: premultiplied colour and coverage
    levels: Vec<Vec<[f32; 4]>>,
    depth: Vec<f32>,
}

fn disc(r: f64) -> Vec<(isize, isize, f32)> {
    let k = r.ceil() as isize;
    let mut v = Vec::new();
    for dy in -k..=k {
        for dx in -k..=k {
            // coverage of the pixel by the disc
            let mut c = 0;
            for sy in 0..8 {
                for sx in 0..8 {
                    let (x, y) = (dx as f64 + (sx as f64 + 0.5) / 8.0 - 0.5, dy as f64 + (sy as f64 + 0.5) / 8.0 - 0.5);
                    if x * x + y * y <= r.max(0.5) * r.max(0.5) {
                        c += 1;
                    }
                }
            }
            if c > 0 {
                v.push((dx, dy, c as f32));
            }
        }
    }
    let s: f32 = v.iter().map(|p| p.2).sum();
    v.iter().map(|p| (p.0, p.1, p.2 / s)).collect()
}

/// A stack that renders its frames on demand.
pub struct Stack {
    pub shot: Shot,
    layers: Vec<Blurred>,
    pub motion: Vec<Breathing>,
    /// exposure of each frame relative to the reference
    pub exposure: Vec<f64>,
    pub reference: usize,
    seed: u64,
    /// a disc that wanders: (x, y, radius) per frame, painted in the plane of focus
    pub wanderer: Option<Vec<(f64, f64, f64)>>,
    /// photosites that read this much more in every frame: (index, value)
    pub defects: Vec<(usize, f32)>,
    /// light from one side: how much brighter (log) the edge is than the middle, per frame (missing: not at all)
    pub lamp: Vec<f64>,
    /// width of a black border the sensor records around the picture
    pub masked: usize,
    /// Bayer, X-Trans, or `Linear`: all colours at every photosite, as Foveon
    pub sensor: raw::Sensor,
    /// how much larger red and blue are drawn than green, per frame (missing: not at all)
    pub lateral: Vec<[f64; 2]>,
    /// frames rendered so far (small, and measured with several methods)
    ready: std::sync::Mutex<std::collections::HashMap<usize, Frame>>,
}

impl Stack {
    pub fn new(scene: Vec<Layer>, shot: Shot, seed: u64) -> Stack {
        let (w, h) = (shot.w, shot.h);
        let layers = scene
            .iter()
            .map(|l| {
                let sharp: Vec<[f32; 4]> = (0..w * h)
                    .into_par_iter()
                    .map(|i| {
                        let (x, y) = ((i % w) as f64, (i / w) as f64);
                        let a = (l.alpha)(x, y);
                        let c = if a > 0.0 { (l.colour)(x, y) } else { [0.0; 3] };
                        [(c[0] * a) as f32, (c[1] * a) as f32, (c[2] * a) as f32, a as f32]
                    })
                    .collect();
                let levels = RADII
                    .iter()
                    .map(|&r| {
                        if r == 0.0 {
                            return sharp.clone();
                        }
                        let k = disc(r);
                        (0..w * h)
                            .into_par_iter()
                            .map(|i| {
                                let (x, y) = ((i % w) as isize, (i / w) as isize);
                                let mut s = [0f32; 4];
                                for &(dx, dy, c) in &k {
                                    let p = sharp[(y + dy).clamp(0, h as isize - 1) as usize * w + (x + dx).clamp(0, w as isize - 1) as usize];
                                    for j in 0..4 {
                                        s[j] += c * p[j];
                                    }
                                }
                                s
                            })
                            .collect()
                    })
                    .collect();
                let depth = (0..w * h).into_par_iter().map(|i| (l.depth)((i % w) as f64, (i / w) as f64) as f32).collect();
                Blurred { levels, depth }
            })
            .collect();
        let reference = shot.n / 2;
        let mut rng = Rng(seed | 1);
        let c = Centre::of(w, h);
        let (mut motion, mut exposure) = (Vec::new(), Vec::new());
        let (mut sx, mut sy) = (0.0, 0.0);
        for i in 0..shot.n {
            let d = i as f64 - reference as f64;
            sx += rng.normal() * shot.shake;
            sy += rng.normal() * shot.shake;
            let e = (rng.normal() * shot.drift).exp();
            let s = d * shot.breathing;
            motion.push(Breathing { a: [s, 0.0, sx / c.s, 0.0, s, sy / c.s], k: d * shot.radial });
            exposure.push(e);
        }
        let zero = motion[reference];
        for m in motion.iter_mut() {
            m.a[2] -= zero.a[2];
            m.a[5] -= zero.a[5];
        }
        let e0 = exposure[reference];
        exposure.iter_mut().for_each(|e| *e /= e0);
        Stack { shot, layers, motion, exposure, reference, seed, wanderer: None, defects: Vec::new(), lamp: Vec::new(), masked: 0, sensor: raw::Sensor::Bayer, lateral: Vec::new(), ready: Default::default() }
    }

    /// Something knocks against the tripod before frame `at`: from there on the picture lies `dx`, `dy` pixels further
    /// and turned by `degrees`.
    pub fn knock(&mut self, at: usize, dx: f64, dy: f64, degrees: f64) {
        let s = Centre::of(self.shot.w, self.shot.h).s;
        // the reference stays where it is
        let (moved, sign) = if at > self.reference { (at..self.shot.n, 1.0) } else { (0..at, -1.0) };
        for m in &mut self.motion[moved] {
            m.a[1] -= sign * degrees.to_radians();
            m.a[3] += sign * degrees.to_radians();
            m.a[2] += sign * dx / s;
            m.a[5] += sign * dy / s;
        }
    }

    /// Render the frames anew (after a change of what they record).
    pub fn forget(&self) {
        self.ready.lock().unwrap().clear();
    }

    /// The scene focused at `focus` in the geometry of the reference; `None`: sharp everywhere.
    pub(crate) fn view(&self, focus: Option<f64>) -> Vec<[f32; 3]> {
        let n = self.shot.w * self.shot.h;
        let mut out = vec![[0f32; 3]; n];
        for l in &self.layers {
            out.par_iter_mut().enumerate().for_each(|(i, o)| {
                let r = focus.map_or(0.0, |f| (l.depth[i] as f64 - f).abs() * self.shot.blur).min(RADII[RADII.len() - 1] - 1e-6);
                let k = RADII.iter().rposition(|&q| q <= r).unwrap_or(0);
                let t = ((r - RADII[k]) / (RADII[k + 1] - RADII[k])) as f32;
                let (a, b) = (l.levels[k][i], l.levels[k + 1][i]);
                let p: [f32; 4] = std::array::from_fn(|j| a[j] * (1.0 - t) + b[j] * t);
                for c in 0..3 {
                    o[c] = p[c] + (1.0 - p[3]) * o[c];
                }
            });
        }
        out
    }

    pub fn truth(&self) -> Vec<[f32; 3]> {
        self.view(None)
    }

    /// Frame in which the front-most layer is in focus, per pixel.
    pub fn depth(&self) -> Vec<f32> {
        (0..self.shot.w * self.shot.h).map(|i| self.layers.iter().rev().find(|l| l.levels[0][i][3] > 0.5).map_or(0.0, |l| l.depth[i])).collect()
    }

    /// Mosaic of the picture `rgb` (white-balanced, reference geometry) as frame `i` records it.
    fn record(&self, rgb: &[[f32; 3]], i: usize) -> Frame {
        let (w, h) = (self.shot.w, self.shot.h);
        let c = Centre::of(w, h);
        let m = self.motion[i];
        let lz = merge_core::img::Lanczos::new();
        let e = self.exposure[i];
        let lamp = self.lamp.get(i).copied().unwrap_or(0.0);
        let pattern = if self.sensor == raw::Sensor::XTrans { XTRANS } else { RGGB };
        let planar = self.sensor == raw::Sensor::Linear;
        let sites: Vec<[f32; 3]> = (0..h)
            .into_par_iter()
            .flat_map_iter(|y| {
                let mut rng = Rng((self.seed ^ ((i as u64 + 1) << 40) ^ ((y as u64 + 1) << 8)) | 1);
                for _ in 0..4 {
                    rng.unit();
                }
                let lz = &lz;
                let mut row = Vec::with_capacity(w);
                for x in 0..w {
                    // position of the reference this pixel sees: the inverse of the motion, by fixed point
                    let (mut u, mut v) = (x as f64, y as f64);
                    for _ in 0..12 {
                        let (a, b) = m.at(u, v, &c);
                        u += x as f64 - a;
                        v += y as f64 - b;
                    }
                    let at = |s: f64| merge_core::render::sample_rgb(rgb, w, h, lz, (c.cx + (u - c.cx) * (1.0 - s)).clamp(0.0, (w - 1) as f64), (c.cy + (v - c.cy) * (1.0 - s)).clamp(0.0, (h - 1) as f64));
                    let mut p = at(0.0);
                    if let Some(l) = self.lateral.get(i) {
                        (p[0], p[2]) = (at(l[0])[0], at(l[1])[2]);
                    }
                    let mut counted = |ch: usize| {
                        let value = p[ch] as f64 * e * (lamp * (u - c.cx) / c.s).exp() / WB[ch] as f64;
                        let noisy = value + rng.normal() * (self.shot.gain * value.max(0.0) + self.shot.read).sqrt();
                        ((noisy.min(1.0) * 15000.0).round() / 15000.0) as f32
                    };
                    row.push(if planar { [counted(0), counted(1), counted(2)] } else { [counted(pattern[y % 6][x % 6] as usize); 3] });
                }
                row
            })
            .collect();
        if planar {
            let mut sites = sites;
            // as a simple converter spreads the photosite over the pixels of its colour, with some of it in the others
            for (&(j, v), (dx, dy)) in self.defects.iter().flat_map(|d| (0..9).map(move |k| (d, (k % 3 - 1, k / 3 - 1)))) {
                let (j, c) = ((j as isize + dy * w as isize + dx) as usize, pattern[j / w % 6][j % w % 6] as usize);
                for (k, p) in sites[j].iter_mut().enumerate() {
                    let share = 0.5f32.powi((dx.abs() + dy.abs()) as i32) * if k == c { 1.0 } else { 0.15 };
                    *p = (*p + share * v).clamp(0.0, 1.0);
                }
            }
            let info = raw::Info { sensor: self.sensor, ..info(w, h) };
            return merge_core::frames::from_planar(format!("frame{i:03}.raw").into(), info, sites, w, h, [1.0; 3]);
        }
        let mut mosaic: Vec<f32> = sites.iter().map(|p| p[0]).collect();
        for &(j, v) in &self.defects {
            mosaic[j] = (mosaic[j] + v).clamp(0.0, 1.0);
        }
        let (mut info, m) = (raw::Info { sensor: self.sensor, ..info(w, h) }, self.masked);
        if m > 0 {
            let part = raw::Region { x: m, y: m, w: w - 2 * m, h: h - 2 * m };
            mosaic.iter_mut().enumerate().filter(|(j, _)| !(m..w - m).contains(&(j % w)) || !(m..h - m).contains(&(j / w))).for_each(|(_, v)| *v = 0.0);
            (info.active, info.crop) = (Some(part), Some(part));
        }
        from_mosaic(format!("frame{i:03}.raw").into(), info, mosaic, pattern)
    }

    /// The scene without defocus as the reference would record it: the best any merge of these files could be.
    pub fn sharp_frame(&self) -> Frame {
        self.record(&self.truth(), self.reference)
    }
}

impl Source for Stack {
    fn len(&self) -> usize {
        self.shot.n
    }

    fn load(&self, i: usize) -> Result<Frame, Error> {
        if let Some(f) = self.ready.lock().unwrap().get(&i) {
            return Ok(f.clone());
        }
        let mut v = self.view(Some(i as f64));
        if let Some((x0, y0, r)) = self.wanderer.as_ref().and_then(|p| p.get(i)).copied() {
            let w = self.shot.w;
            v.par_iter_mut().enumerate().for_each(|(j, o)| {
                let a = (r - ((j % w) as f64 - x0).hypot((j / w) as f64 - y0) + 0.5).clamp(0.0, 1.0) as f32;
                // uneven, a flat top would count as blown
                let t = (0.5 + 0.5 * grain((j % w) as f64 - x0, (j / w) as f64 - y0, 5.0, 77)) as f32;
                let c = [0.75 * t, 0.2 * t, 0.1 * t];
                for k in 0..3 {
                    o[k] += a * (c[k] - o[k]);
                }
            });
        }
        let f = self.record(&v, i);
        self.ready.lock().unwrap().insert(i, f.clone());
        Ok(f)
    }
}

pub const RGGB: [[u8; 6]; 6] = [[0, 1, 0, 1, 0, 1], [1, 2, 1, 2, 1, 2], [0, 1, 0, 1, 0, 1], [1, 2, 1, 2, 1, 2], [0, 1, 0, 1, 0, 1], [1, 2, 1, 2, 1, 2]];

pub const XTRANS: [[u8; 6]; 6] = [[1, 1, 0, 1, 1, 2], [1, 1, 2, 1, 1, 0], [2, 0, 1, 0, 2, 1], [1, 1, 2, 1, 1, 0], [1, 1, 0, 1, 1, 2], [0, 2, 1, 2, 0, 1]];

/// What a file would tell of a frame.
pub fn info(w: usize, h: usize) -> raw::Info {
    raw::Info {
        format: "TEST".into(),
        maker: "Test".into(),
        model: "Synthetic".into(),
        mode: String::new(),
        width: w,
        height: h,
        channels: 1,
        bits: 14,
        sensor: raw::Sensor::Bayer,
        cfa: "RGGB".into(),
        cfa_size: (2, 2),
        black: Vec::new(),
        black_pattern: (1, 1, 1),
        white: vec![1.0],
        wb: Some(WB),
        matrix: None,
        matrix_illuminants: Vec::new(),
        orientation: 1,
        active: None,
        crop: Some(raw::Region { x: 8, y: 8, w: w - 16, h: h - 16 }),
        fuji_rotated: false,
        baseline_exposure: 0.0,
        dng_profile: Vec::new(),
        exif: raw::Exif { iso: Some(100), exposure_time: Some(0.01), aperture: Some(4.0), ..Default::default() },
        corrections: Vec::new(),
        calibration: Vec::new(),
        analog_balance: None,
        fuji_dr: None,
    }
}

/// What a merge is measured by, against the truth of a [`Stack`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Score {
    /// signal to noise of the tone-mapped picture (square root), dB
    pub psnr: f64,
    /// mean colour difference (the camera colour taken as sRGB)
    pub de00: f64,
    /// error next to jumps of the depth, root mean square of the square-rooted values × 1000
    pub halo: f64,
    /// scatter in areas without structure relative to the sharp frame
    pub noise: f64,
    /// error around blown highlights (3 … 24 pixels from them), as `halo`; NaN without any
    pub glare: f64,
    /// fine structure lost next to jumps of the depth (2 … 14 pixels from them, blown highlights apart): 0 all there,
    /// 1 all gone; NaN without jumps
    pub seam: f64,
}

/// Rows and columns at the edge that do not count.
pub const MARGIN: usize = 24;

/// `px`: the whole picture of the reference.
pub fn score(stack: &Stack, px: &[[f32; 3]], area: raw::Region) -> Score {
    let (w, h) = (stack.shot.w, stack.shot.h);
    // blown highlights are white, whatever the merge makes of them above
    let shown = |p: &[[f32; 3]]| -> Vec<[f32; 3]> { p.iter().map(|p| p.map(|v| v.min(1.0))).collect() };
    let (truth, px) = (shown(&stack.truth()), shown(px));
    let depth = stack.depth();
    let root = |v: f32| v.max(0.0).sqrt() as f64;
    let inside = |i: usize| {
        let (x, y) = (i % w, i / w);
        x >= area.x + MARGIN && y >= area.y + MARGIN && x + MARGIN < area.x + area.w && y + MARGIN < area.y + area.h
    };
    let jump: Vec<bool> = near_jumps(&depth, w, h, 20);
    let (mut se, mut n, mut de, mut halo, mut hn) = (0.0, 0.0, 0.0, 0.0, 0.0);
    let (mut own, mut sharp, mut fl) = (0.0, 0.0, 0.0);
    let reference = {
        let mut f = stack.sharp_frame();
        merge_core::render::frame_rgb(&mut f, WB, false, None, &|| Ok(())).unwrap()
    };
    for i in (0..w * h).filter(|i| inside(*i)) {
        let e: f64 = (0..3).map(|c| (root(px[i][c]) - root(truth[i][c])).powi(2)).sum::<f64>() / 3.0;
        se += e;
        n += 1.0;
        if i % 7 == 0 {
            de += de00(lab(px[i]), lab(truth[i]));
        }
        if jump[i] {
            halo += e;
            hn += 1.0;
        }
        // flat: the truth hardly changes around the pixel
        let flat = [1, 3, w, 3 * w].iter().all(|d| (truth[i][1] - truth[i - d][1]).abs() < 0.0015 && (truth[i][1] - truth[i + d][1]).abs() < 0.0015);
        if flat {
            let fine = |p: &[[f32; 3]]| (root(p[i][1]) - 0.25 * (root(p[i - 2][1]) + root(p[i + 2][1]) + root(p[i - 2 * w][1]) + root(p[i + 2 * w][1]))).powi(2);
            own += fine(&px);
            sharp += fine(&reference);
            fl += 1.0;
        }
    }
    let (glare, seam) = (around_highlights(&truth, &px, w, h, &inside), 1.0 - detail_near_jumps(&depth, &truth, &px, w, h, &inside, 2, 14));
    Score { glare, seam, psnr: -10.0 * (se / n as f64).log10(), de00: de / (n / 7.0), halo: 1000.0 * (halo / f64::max(hn, 1.0)).sqrt(), noise: if fl > 500.0 { (own / sharp).sqrt() } else { f64::NAN } }
}

fn near_jumps(depth: &[f32], w: usize, h: usize, r: usize) -> Vec<bool> {
    let jump: Vec<f32> = (0..w * h).map(|i| ((i % w > 0 && (depth[i] - depth[i - 1]).abs() > 1.5) || (i >= w && (depth[i] - depth[i - w]).abs() > 1.5)) as u8 as f32).collect();
    merge_core::img::max_filter(&jump, w, h, r).iter().map(|v| *v > 0.0).collect()
}

/// Root mean square error next to blown highlights, × 1000 of the square-rooted values.
fn around_highlights(truth: &[[f32; 3]], px: &[[f32; 3]], w: usize, h: usize, inside: &dyn Fn(usize) -> bool) -> f64 {
    let white: Vec<f32> = truth.iter().map(|p| (p[0].max(p[1]).max(p[2]) >= 0.98) as u8 as f32).collect();
    let (close, far) = (merge_core::img::max_filter(&white, w, h, 2), merge_core::img::max_filter(&white, w, h, 24));
    let (mut e, mut n) = (0f64, 0f64);
    for i in (0..w * h).filter(|&i| far[i] > 0.0 && close[i] == 0.0 && inside(i)) {
        e += (0..3).map(|c| (px[i][c].max(0.0).sqrt() - truth[i][c].max(0.0).sqrt()).powi(2) as f64).sum::<f64>() / 3.0;
        n += 1.0;
    }
    1000.0 * (e / n).sqrt()
}

/// Share of the fine structure of the truth that is there `from` … `to` pixels from the next jump of the depth
/// (regression of the high-passed brightness on that of the truth).
fn detail_near_jumps(depth: &[f32], truth: &[[f32; 3]], px: &[[f32; 3]], w: usize, h: usize, inside: &dyn Fn(usize) -> bool, from: usize, to: usize) -> f64 {
    let (close, far) = (near_jumps(depth, w, h, from - 1), near_jumps(depth, w, h, to));
    let white: Vec<f32> = truth.iter().map(|p| (p[0].max(p[1]).max(p[2]) >= 0.98) as u8 as f32).collect();
    let white = merge_core::img::max_filter(&white, w, h, 24);
    let fine = |p: &[[f32; 3]]| -> Vec<f32> {
        let v = merge_core::pyramid::Plane { w, h, v: p.iter().map(|p| p[1].max(0.0).sqrt()).collect() };
        let low = crate::measure::smooth(&v);
        v.v.iter().zip(&low.v).map(|(a, b)| a - b).collect()
    };
    let (t, p) = (fine(truth), fine(px));
    let (mut tp, mut tt) = (0f64, 0f64);
    for i in (0..w * h).filter(|&i| far[i] && !close[i] && white[i] == 0.0 && inside(i)) {
        tp += (t[i] * p[i]) as f64;
        tt += (t[i] * t[i]) as f64;
    }
    tp / tt
}

pub fn lab(p: [f32; 3]) -> [f64; 3] {
    let p = p.map(|v| v.max(0.0) as f64);
    let x = (0.4124 * p[0] + 0.3576 * p[1] + 0.1805 * p[2]) / 0.9505;
    let y = 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
    let z = (0.0193 * p[0] + 0.1192 * p[1] + 0.9505 * p[2]) / 1.089;
    let f = |t: f64| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    [116.0 * f(y) - 16.0, 500.0 * (f(x) - f(y)), 200.0 * (f(y) - f(z))]
}

/// CIEDE2000.
pub fn de00(a: [f64; 3], b: [f64; 3]) -> f64 {
    let c = |v: [f64; 3]| v[1].hypot(v[2]);
    let m7 = (0.5 * (c(a) + c(b))).powi(7);
    let g = 0.5 * (1.0 - (m7 / (m7 + 25f64.powi(7))).sqrt());
    let (a1, a2) = (a[1] * (1.0 + g), b[1] * (1.0 + g));
    let (c1, c2) = (a1.hypot(a[2]), a2.hypot(b[2]));
    let hue = |x: f64, y: f64| if x == 0.0 && y == 0.0 { 0.0 } else { y.atan2(x).to_degrees().rem_euclid(360.0) };
    let (h1, h2) = (hue(a1, a[2]), hue(a2, b[2]));
    let mut dh = h2 - h1;
    if c1 * c2 == 0.0 {
        dh = 0.0;
    } else if dh > 180.0 {
        dh -= 360.0;
    } else if dh < -180.0 {
        dh += 360.0;
    }
    let (dl, dc, dhh) = (b[0] - a[0], c2 - c1, 2.0 * (c1 * c2).sqrt() * (dh / 2.0).to_radians().sin());
    let (l, cm) = (0.5 * (a[0] + b[0]), 0.5 * (c1 + c2));
    let hm = if c1 * c2 == 0.0 {
        h1 + h2
    } else if (h1 - h2).abs() <= 180.0 {
        0.5 * (h1 + h2)
    } else if h1 + h2 < 360.0 {
        0.5 * (h1 + h2 + 360.0)
    } else {
        0.5 * (h1 + h2 - 360.0)
    };
    let cos = |d: f64| d.to_radians().cos();
    let t = 1.0 - 0.17 * cos(hm - 30.0) + 0.24 * cos(2.0 * hm) + 0.32 * cos(3.0 * hm + 6.0) - 0.2 * cos(4.0 * hm - 63.0);
    let sl = 1.0 + 0.015 * (l - 50.0).powi(2) / (20.0 + (l - 50.0).powi(2)).sqrt();
    let (sc, sh) = (1.0 + 0.045 * cm, 1.0 + 0.015 * cm * t);
    let rc = 2.0 * (cm.powi(7) / (cm.powi(7) + 25f64.powi(7))).sqrt();
    let rt = -rc * (60.0 * (-((hm - 275.0) / 25.0).powi(2)).exp()).to_radians().sin();
    ((dl / sl).powi(2) + (dc / sc).powi(2) + (dhh / sh).powi(2) + rt * (dc / sc) * (dhh / sh)).max(0.0).sqrt()
}
