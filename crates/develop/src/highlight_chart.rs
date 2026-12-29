//! Synthetic test chart for the reconstruction of clipped Merrill highlights ([`crate::merrill_highlights`]): one image
//! that holds every case a reconstruction has to handle, with a known truth. Purely computed, no photo in it.
//!
//! The chart is made in the layers of the sensor (bottom, middle, top, in the counts of the float frontend), not in
//! finished RGB: a wanted colour goes back through the camera's colour matrix ([`Camera::layers_of`]), is lit, blurred
//! by the lens, gets the noise of the sensor and is then cut off layer by layer at the level where that layer saturates
//! ([`Camera::onset`]); clipped samples stand at the flat value of a saturated layer ([`Camera::plateau`]), and both
//! follow the lens shading gain, as in the camera's files. The truth is the same chart without the cut.
//!
//! - **Strips** ([`COLOURS`]): one colour each under light that rises without a step from "every layer measures" to
//!   "every layer is clipped"; hues all around in three saturations, neutrals, and the colours of common surfaces.
//! - **Scenes** ([`SCENES`]): clouds in a sky, twigs and leaves in front of both, colour in white, colours side by side,
//!   small lights, areas without a measured border or at the image border, a sunset, metal, petals, skin, textures …
//!
//! The tests below run the reconstruction on the strips and on every scene and limit what it may add and lose there.

/// Colour matrix (layers → linear RGB, grey stays grey) and saturation of a camera at one white balance.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub matrix: [[f64; 3]; 3],
    /// highest value a layer still measures (counts, image centre)
    pub onset: [f32; 3],
    /// value of a saturated sample (counts, image centre)
    pub plateau: [f32; 3],
}

/// Typical Merrill values in daylight: the saturated value of the two lower layers lies above their last measured one.
pub const DAYLIGHT: Camera = Camera {
    matrix: [[3.13, -3.60, 1.47], [-1.62, 3.61, -0.99], [1.04, -4.55, 4.51]],
    onset: [13900.0, 7050.0, 4160.0],
    plateau: [15750.0, 7520.0, 4160.0],
};

/// A second set for cross-checks: other levels, no gap between the last measured and the saturated value.
pub const SECOND: Camera = Camera {
    matrix: [[2.99, -3.42, 1.43], [-1.50, 3.51, -1.01], [1.01, -4.46, 4.45]],
    onset: [21900.0, 8650.0, 4700.0],
    plateau: [21900.0, 8650.0, 4700.0],
};

impl Camera {
    /// Layer values (relative) of a linear RGB colour. A colour no sensor layer combination gives is moved towards grey
    /// until every layer keeps a share of the light.
    pub fn layers_of(&self, rgb: [f64; 3]) -> [f64; 3] {
        let inverse = invert(&self.matrix);
        let grey = (rgb[0] + rgb[1] + rgb[2]) / 3.0;
        let mut k = 1.0;
        loop {
            let c = rgb.map(|v| grey + k * (v - grey));
            let l = mul(&inverse, c);
            let hi = l[0].max(l[1]).max(l[2]);
            if l.iter().all(|v| *v > 0.12 * hi) || k <= 0.0 {
                return l;
            }
            k -= 0.02;
        }
    }

    /// Linear RGB of layer values.
    pub fn rgb_of(&self, l: [f64; 3]) -> [f64; 3] {
        mul(&self.matrix, l)
    }
}

fn mul(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|r| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2])
}

fn invert(m: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let c = |a: usize, b: usize, d: usize, e: usize| m[a][d] * m[b][e] - m[a][e] * m[b][d];
    let det = m[0][0] * c(1, 2, 1, 2) - m[0][1] * c(1, 2, 0, 2) + m[0][2] * c(1, 2, 0, 1);
    [
        [c(1, 2, 1, 2) / det, -c(0, 2, 1, 2) / det, c(0, 1, 1, 2) / det],
        [-c(1, 2, 0, 2) / det, c(0, 2, 0, 2) / det, -c(0, 1, 0, 2) / det],
        [c(1, 2, 0, 1) / det, -c(0, 2, 0, 1) / det, c(0, 1, 0, 1) / det],
    ]
}

/// Name and linear RGB of the colours of common surfaces; the hues around the circle are added by [`colours`].
const SURFACES: [(&str, [f64; 3]); 16] = [
    ("white", [1.0, 1.0, 1.0]),
    ("warm white", [1.0, 0.92, 0.80]),
    ("cool white", [0.88, 0.95, 1.0]),
    ("grey in shade", [0.80, 0.90, 1.0]),
    ("light skin", [0.80, 0.52, 0.40]),
    ("dark skin", [0.42, 0.24, 0.16]),
    ("pale sky", [0.55, 0.75, 1.0]),
    ("deep sky", [0.22, 0.42, 0.85]),
    ("foliage", [0.28, 0.42, 0.10]),
    ("young leaf", [0.55, 0.72, 0.16]),
    ("wood", [0.62, 0.40, 0.22]),
    ("sand", [0.78, 0.66, 0.48]),
    ("brass", [0.86, 0.62, 0.22]),
    ("red petal", [0.85, 0.12, 0.10]),
    ("yellow petal", [0.98, 0.74, 0.06]),
    ("sunset", [1.0, 0.45, 0.14]),
];

/// The colours of the strips: [`SURFACES`], then twelve hues in three saturations.
pub fn colours() -> Vec<(String, [f64; 3])> {
    let mut out: Vec<(String, [f64; 3])> = SURFACES.iter().map(|(n, c)| (n.to_string(), *c)).collect();
    for (name, s) in [("pale", 0.25), ("medium", 0.55), ("strong", 0.88)] {
        for h in 0..12 {
            let hue = h as f64 * 30.0;
            // hue circle in linear RGB, the brightest channel at 1
            let f = |n: f64| {
                let k = (n + hue / 60.0) % 6.0;
                1.0 - s * k.min(4.0 - k).clamp(0.0, 1.0)
            };
            out.push((format!("{name} {hue:.0}°"), [f(5.0), f(3.0), f(1.0)]));
        }
    }
    out
}

/// The scenes in order; the name says what is in it.
pub const SCENES: [&str; 24] = [
    "soft cloud in blue sky",
    "hard cloud in blue sky",
    "twigs before cloud and sky",
    "leaves before sky gradient",
    "colour discs in white",
    "strong colours side by side",
    "small lights",
    "white without measured border",
    "sky at the image border",
    "sunset",
    "metal with speculars",
    "red petals",
    "skin with shine",
    "glossy leaves",
    "wood in sun",
    "sand in sun",
    "snow with blue shadows",
    "white wall in warm light",
    "white letters on blue",
    "red and white stripes",
    "yellow petals",
    "coloured glass lamp",
    "white house before sky",
    "grass before cloud",
];

/// Size the scenes are laid out for (pixels); the widths of thin things refer to it.
const SCENE: usize = 580;
/// Height of a strip and its gap to the next one.
const STRIP: usize = 20;
const STRIP_STEP: usize = 26;

/// Layers bottom, middle, top interleaved, and the clip bits (bit c = layer c) of a chart.
pub struct Chart {
    pub width: usize,
    pub height: usize,
    pub truth: Vec<f32>,
    pub clipped: Vec<f32>,
    pub bits: Vec<u8>,
}

/// Smooth pseudo-random field 0 … 1 (value noise over a lattice of 1).
fn field(x: f64, y: f64, seed: u32) -> f64 {
    let lattice = |i: i64, j: i64| {
        let mut h = (i as u32).wrapping_mul(0x9E37_79B1) ^ (j as u32).wrapping_mul(0x85EB_CA77) ^ seed.wrapping_mul(0xC2B2_AE3D);
        h ^= h >> 15;
        h = h.wrapping_mul(0x2C1B_3C6D);
        h ^= h >> 12;
        h = h.wrapping_mul(0x297A_2D39);
        h ^= h >> 15;
        h as f64 / u32::MAX as f64
    };
    let (i, j) = (x.floor(), y.floor());
    let s = |t: f64| t * t * t * (t * (6.0 * t - 15.0) + 10.0);
    let (u, v) = (s(x - i), s(y - j));
    let (i, j) = (i as i64, j as i64);
    let a = lattice(i, j) * (1.0 - u) + lattice(i + 1, j) * u;
    let b = lattice(i, j + 1) * (1.0 - u) + lattice(i + 1, j + 1) * u;
    a * (1.0 - v) + b * v
}

/// Several octaves of [`field`], 0 … 1.
fn fractal(x: f64, y: f64, seed: u32, octaves: u32) -> f64 {
    let (mut sum, mut amp, mut total, mut f) = (0.0, 1.0, 0.0, 1.0);
    for o in 0..octaves {
        sum += amp * field(x * f, y * f, seed + o);
        total += amp;
        amp *= 0.5;
        f *= 2.03;
    }
    sum / total
}

fn smooth(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    std::array::from_fn(|c| a[c] + (b[c] - a[c]) * t)
}

fn lit(c: [f64; 3], k: f64) -> [f64; 3] {
    c.map(|v| v * k)
}

/// Distance of (x, y) from the segment a–b.
fn segment(x: f64, y: f64, a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((x - a.0) * dx + (y - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    ((x - a.0 - t * dx).powi(2) + (y - a.1 - t * dy).powi(2)).sqrt()
}

const WHITE: [f64; 3] = [1.0, 1.0, 1.0];
const SKY: [f64; 3] = [0.40, 0.58, 0.90];
const BARK: [f64; 3] = [0.10, 0.08, 0.06];
const LEAF: [f64; 3] = [0.10, 0.17, 0.04];

/// Cover of the twigs at (u, v) (0 … 1 across the scene): thin lines between lattice points, 1 to 8 pixels wide.
fn twigs(u: f64, v: f64, n: f64) -> bool {
    const LINES: [((f64, f64), (f64, f64), f64); 9] = [
        ((-0.1, 0.75), (1.1, 0.12), 4.0),
        ((0.25, 0.57), (0.55, 1.1), 2.5),
        ((0.45, 0.46), (0.30, -0.1), 2.0),
        ((0.60, 0.39), (1.1, 0.70), 1.5),
        ((0.75, 0.31), (0.70, -0.1), 1.0),
        ((0.10, 0.65), (0.05, 1.1), 1.0),
        ((0.38, 0.80), (0.75, 0.95), 0.7),
        ((0.80, 0.51), (0.95, 1.1), 0.6),
        ((0.36, 0.20), (0.10, 0.10), 0.5),
    ];
    let bend = 0.012 * (field(u * 7.0, v * 7.0, 91) - 0.5);
    LINES.iter().any(|(a, b, r)| segment(u + bend, v - bend, *a, *b) * n < *r)
}

/// Cover of leaves: blobs along a lattice.
fn leaves(u: f64, v: f64, share: f64) -> bool {
    fractal(u * 11.0, v * 9.0, 40, 3) > 1.0 - share
}

/// Light (linear RGB, 1 = a white surface at which the middle layer is just at its last measured value) of scene
/// `scene` at (u, v), `n` pixels wide.
fn scene_light(scene: usize, u: f64, v: f64, n: f64) -> [f64; 3] {
    let cloud = |soft: f64| {
        let f = fractal(u * 3.2, v * 3.2, 7, 5);
        smooth(0.5 - soft, 0.5 + soft, f)
    };
    let cloud_light = 1.05 + 1.1 * fractal(u * 4.0 + 9.0, v * 4.0, 23, 4);
    let sky_light = 0.62 + 0.62 * v;
    let sky = lit(SKY, sky_light);
    let shade = |f: f64, seed: u32| fractal(u * f, v * f, seed, 5);
    match scene {
        0 => mix(sky, lit(WHITE, cloud_light), cloud(0.16)),
        1 => mix(sky, lit(WHITE, cloud_light), cloud(0.008)),
        2 | 23 => {
            let back = mix(sky, lit(WHITE, cloud_light), cloud(0.12));
            let dark = if scene == 2 { twigs(u, v, n) } else { (0..26).any(|k| { let b = k as f64 / 26.0; let lean = 0.25 * (field(k as f64, 0.5, 3) - 0.5); segment(u, v, (b, 1.05), (b + lean, 0.25 + 0.5 * field(k as f64, 7.5, 5))) * n < 0.6 + 2.4 * field(k as f64, 3.5, 6) }) };
            if dark { if scene == 2 { lit(BARK, 0.9) } else { lit(LEAF, 2.4) } } else { back }
        }
        3 => if leaves(u, v, 0.42) { lit(LEAF, 0.8 + 1.4 * shade(20.0, 41)) } else { lit(SKY, 0.45 + 1.15 * v) },
        4 => {
            let discs = [([0.80, 0.10, 0.08], 0.2, 0.22), ([0.95, 0.72, 0.06], 0.5, 0.2), ([0.10, 0.22, 0.75], 0.8, 0.22), ([0.12, 0.50, 0.16], 0.2, 0.55), ([0.80, 0.35, 0.60], 0.5, 0.55), ([0.95, 0.45, 0.12], 0.8, 0.55), ([0.30, 0.65, 0.75], 0.2, 0.85), ([0.62, 0.40, 0.22], 0.5, 0.85), ([0.45, 0.30, 0.70], 0.8, 0.85)];
            let light = 0.9 + 0.7 * v + 0.3 * u;
            discs.iter().find(|(_, x, y)| ((u - x).powi(2) + (v - y).powi(2)).sqrt() < 0.09).map_or(lit(WHITE, light), |(c, _, _)| lit(*c, 1.3 * light))
        }
        5 => {
            let pairs = [([0.85, 0.12, 0.10], [0.98, 0.74, 0.06]), ([0.10, 0.25, 0.80], [0.95, 0.45, 0.12]), ([0.15, 0.60, 0.20], [0.80, 0.30, 0.62]), ([0.30, 0.70, 0.80], [0.90, 0.20, 0.15])];
            let (a, b) = pairs[((v * 4.0) as usize).min(3)];
            let light = 0.5 + 2.2 * (4.0 * v).fract();
            lit(if u + 0.05 * (field(v * 12.0, 0.0, 8) - 0.5) < 0.5 { a } else { b }, light)
        }
        6 => {
            let (i, j) = ((u * 8.0).floor(), (v * 8.0).floor());
            let r = 0.6 + 7.0 * field(i + 0.5, j + 0.5, 77).powi(2);
            let d = (((u * 8.0).fract() - 0.5).powi(2) + ((v * 8.0).fract() - 0.5).powi(2)).sqrt() * n / 8.0;
            let c = [WHITE, [1.0, 0.72, 0.38], [0.45, 0.62, 1.0], [1.0, 0.25, 0.12]][((i + 2.0 * j) as usize) % 4];
            let glow = 0.25 * (-d / 9.0).exp();
            lit(c, if d < r { 4.0 } else { 0.02 + glow })
        }
        7 => if u < 0.03 || u > 0.97 || v < 0.03 || v > 0.97 { [0.02; 3] } else { lit([1.0, 0.97, 0.94], 1.35 + 0.5 * shade(3.0, 12)) },
        8 => lit(mix(SKY, WHITE, 0.55 + 0.4 * smooth(0.7, 0.0, u)), 0.8 + 1.1 * smooth(0.95, 0.0, u) + 0.1 * shade(5.0, 13)),
        9 => {
            let d = ((u - 0.5).powi(2) + (v - 0.72).powi(2)).sqrt();
            let c = mix([1.0, 0.86, 0.60], mix([1.0, 0.45, 0.14], [0.35, 0.22, 0.40], smooth(0.3, 0.95, d)), smooth(0.03, 0.34, d));
            if v > 0.8 { lit(c, 0.05 + 0.25 * shade(40.0, 14)) } else { lit(c, 0.22 + 3.6 * (-d / 0.14).exp() + 0.3 * (1.0 - v)) }
        }
        10 => {
            let c = [[0.86, 0.62, 0.22], [0.80, 0.82, 0.86], [0.90, 0.50, 0.32]][((u * 3.0) as usize).min(2)];
            let x = (u * 3.0).fract() - 0.5;
            let brushed = 0.85 + 0.3 * field(u * 240.0, v * 6.0, 15);
            let gloss = (-(x / 0.12).powi(2)).exp() * (0.4 + 3.2 * (-((v - 0.4) / 0.12).powi(2)).exp());
            // the shine of a metal keeps its colour, the brightest spot goes to that of the light
            lit(mix(c, WHITE, 0.35 * smooth(0.8, 3.0, gloss)), (0.35 + gloss) * brushed)
        }
        11 | 20 => {
            let (x, y) = (u - 0.5, v - 0.5);
            let (r, a) = ((x * x + y * y).sqrt(), y.atan2(x));
            let petal = (a * 4.0).cos().abs().powf(0.35) * 0.47;
            let vein = 0.88 + 0.24 * field(a * 40.0, r * 8.0, 16);
            let c = if scene == 11 { [0.86, 0.13, 0.12] } else { [0.98, 0.76, 0.07] };
            if r < 0.06 { [0.25, 0.18, 0.03] } else if r < petal { lit(mix(c, WHITE, 0.12 * smooth(0.3, 0.05, r)), (0.45 + if scene == 11 { 5.0 } else { 1.9 } * shade(4.0, 17) * smooth(0.0, 0.4, r)) * vein) } else { lit(LEAF, 0.6 + 2.0 * shade(14.0, 18)) }
        }
        12 => {
            let light = 0.7 + 0.9 * shade(2.5, 19) * (1.0 + 0.06 * (field(u * 150.0, v * 150.0, 20) - 0.5));
            let shine = 1.2 * smooth(0.62, 0.8, shade(5.0, 21));
            let s = lit([0.80, 0.52, 0.40], light);
            [s[0] + shine, s[1] + 0.95 * shine, s[2] + 0.9 * shine]
        }
        13 => {
            let shine = 1.6 * smooth(0.6, 0.72, shade(9.0, 22));
            let s = lit([0.28, 0.44, 0.10], 0.3 + 1.9 * shade(12.0, 24));
            [s[0] + 0.9 * shine, s[1] + 0.96 * shine, s[2] + shine]
        }
        14 => lit([0.62, 0.40, 0.22], (0.5 + 1.9 * u) * (0.72 + 0.56 * fractal(u * 5.0, v * 70.0, 25, 4))),
        15 => lit([0.78, 0.66, 0.48], (0.6 + 1.0 * u) * (0.6 + 0.8 * fractal(u * 110.0, v * 110.0, 26, 3))),
        16 => {
            let s = smooth(0.42, 0.52, shade(3.0, 27));
            lit(mix([0.42, 0.56, 0.80], WHITE, s), (0.85 + 0.5 * s) * (0.85 + 0.35 * fractal(u * 60.0, v * 60.0, 28, 3)))
        }
        17 => lit([1.0, 0.86, 0.66], 0.35 + 1.7 * (-((u - 0.4).powi(2) + (v - 0.5).powi(2)) / 0.09).exp()),
        18 | 19 => {
            let on = if scene == 18 { let (x, y) = ((u * 9.0).fract(), (v * 6.0).fract()); (0.2..0.35).contains(&x) || ((0.2..0.8).contains(&x) && ((0.15..0.3).contains(&y) || (0.5..0.6).contains(&y))) } else { (v * n / 9.0 + 0.6 * (u * 9.0).sin()).rem_euclid(1.0) < 0.5 };
            let c = if scene == 18 { [0.10, 0.28, 0.78] } else { [0.82, 0.12, 0.10] };
            lit(if on { WHITE } else { c }, 0.6 + 1.1 * u)
        }
        21 => {
            let c = [[0.95, 0.25, 0.10], [0.15, 0.70, 0.30], [0.20, 0.35, 0.95], [1.0, 0.70, 0.15]][usize::from(u > 0.5) + 2 * usize::from(v > 0.5)];
            let d = (((u * 2.0).fract() - 0.5).powi(2) + ((v * 2.0).fract() - 0.5).powi(2)).sqrt();
            lit(mix(c, WHITE, 0.75 * smooth(0.16, 0.02, d)), 0.12 + 3.4 * (-(d / 0.2).powi(2)).exp())
        }
        _ => {
            let house = v > 0.35 + 0.5 * (u - 0.5).abs();
            let window = house && (u * 6.0).fract() > 0.6 && (v * 5.0).fract() > 0.5;
            if window { [0.05, 0.06, 0.08] } else if house { lit([1.0, 0.98, 0.93], 0.8 + 0.75 * u) } else { lit(SKY, 0.6 + 0.6 * v) }
        }
    }
}

/// Noise of the bottom, middle and top layer at ISO 100: variance = a + b · value (counts), as measured on flat areas
/// of Merrill photos.
const NOISE: [(f64, f64); 3] = [(230.0, 0.31), (45.0, 0.20), (40.0, 0.24)];

/// Normal deviate from a position and seed (Box–Muller on two hashes).
fn gauss(i: usize, c: usize, seed: u64) -> f64 {
    let hash = |k: u64| {
        let mut z = (i as u64 * 6 + c as u64 * 2 + k).wrapping_add(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z ^= z >> 30;
        z = z.wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        z = z.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z ^= z >> 32;
        ((z >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    };
    (-2.0 * hash(0).ln()).sqrt() * (std::f64::consts::TAU * hash(1)).cos()
}

/// Lens shading gain at (x, y) of a `w × h` image: up to 14 % in the corners.
fn shading(x: f64, y: f64, w: f64, h: f64) -> f64 {
    let (dx, dy) = (x / w - 0.5, (y / h - 0.5) * h / w);
    1.0 + 0.14 * (dx * dx + dy * dy) / (0.25 + 0.25 * (h / w) * (h / w))
}

impl Chart {
    /// The strips of all [`colours`] below each other, `width` pixels wide, at `iso` (0 = without noise): the light rises
    /// from 0.35 of the level at which the first layer clips to 1.35 of that of the last.
    pub fn strips(camera: &Camera, width: usize, iso: f64) -> Chart {
        let strips: Vec<([f64; 3], f64, f64)> = colours()
            .into_iter()
            .map(|(_, c)| {
                let l = camera.layers_of(c);
                let at: [f64; 3] = std::array::from_fn(|k| camera.onset[k] as f64 / l[k]);
                (l, 0.35 * at.iter().copied().fold(f64::MAX, f64::min), 1.35 * at.iter().copied().fold(0.0, f64::max))
            })
            .collect();
        Self::from_light(camera, width, strips.len() * STRIP_STEP, iso, [0.0; 2], |x, y| {
            let strip = y.max(0.0) as usize / STRIP_STEP;
            match strips.get(strip) {
                Some((l, a, b)) if y - ((strip * STRIP_STEP) as f64) < STRIP as f64 => lit(*l, a * (b / a).powf(x / width as f64)),
                _ => camera.layers_of_light([0.05; 3]),
            }
        })
    }

    /// Scene `scene` alone, `size × size`.
    pub fn scene(camera: &Camera, scene: usize, size: usize, iso: f64) -> Chart {
        let n = size as f64;
        Self::from_light(camera, size, size, iso, [0.0; 2], |x, y| camera.layers_of_light(scene_light(scene, (x / n).clamp(0.0, 1.0), (y / n).clamp(0.0, 1.0), SCENE as f64)))
    }

    /// Glints on dark metal: spots and lines of 2 to 7 pixels, white and gold, the images of the layers `fringe` pixels
    /// (across, down) apart as in the corner of a photo.
    pub fn glints(camera: &Camera, size: usize, iso: f64, fringe: [f64; 2]) -> Chart {
        const STEP: f64 = 40.0;
        Self::from_light(camera, size, size, iso, fringe, |x, y| {
            let (i, j) = ((x / STEP).floor(), (y / STEP).floor());
            let (dx, dy) = (x - (i + 0.5) * STEP, y - (j + 0.5) * STEP);
            let half = 1.0 + 2.5 * field(i + 0.5, j + 0.5, 61);
            // every second one a line, the others spots
            let d = if (i + j).rem_euclid(2.0) < 1.0 { segment(dx, dy, (-6.0, -9.0), (6.0, 9.0)) } else { dx.hypot(dy) };
            let metal = if j.rem_euclid(2.0) < 1.0 { [0.13, 0.13, 0.13] } else { [0.20, 0.145, 0.05] };
            camera.layers_of_light(if d < half { lit(WHITE, 1.2 + 1.6 * field(i + 0.5, j + 0.5, 62)) } else { metal })
        })
    }

    /// Exposes `light(x, y)` (layer values, counts): lens blur (nine samples), lateral colour (the layers' images differ
    /// by up to a pixel in size, and lie `fringe` pixels apart), shading, noise, then the cut.
    fn from_light(camera: &Camera, width: usize, height: usize, iso: f64, fringe: [f64; 2], light: impl Fn(f64, f64) -> [f64; 3] + Sync) -> Chart {
        use rayon::prelude::*;
        let (w, h) = (width as f64, height as f64);
        let mut truth = vec![0f32; width * height * 3];
        truth.par_chunks_mut(3 * width).enumerate().for_each(|(y, row)| {
            for x in 0..width {
                let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                let gain = shading(px, py, w, h);
                for c in 0..3 {
                    // lateral colour: bottom layer larger, top layer smaller, 0.6 px at the corner of a whole photo
                    let s = 1.0 + (1.0 - c as f64) * 0.6 / 2885.0;
                    let apart = fringe.map(|f| (1.0 - c as f64) * f);
                    let (cx, cy) = (w / 2.0 + (px - w / 2.0) * s + apart[0], h / 2.0 + (py - h / 2.0) * s + apart[1]);
                    let mut sum = 0.0;
                    for (dx, wx) in [(-0.7, 0.25), (0.0, 0.5), (0.7, 0.25)] {
                        for (dy, wy) in [(-0.7, 0.25), (0.0, 0.5), (0.7, 0.25)] {
                            sum += wx * wy * light(cx + dx, cy + dy)[c];
                        }
                    }
                    let mut v = sum * gain;
                    if iso > 0.0 {
                        let g = iso / 100.0;
                        v += (NOISE[c].0 * g * g + NOISE[c].1 * g * v.max(0.0)).sqrt() * gauss(y * width + x, c, 5);
                    }
                    row[3 * x + c] = v as f32;
                }
            }
        });
        let mut clipped = truth.clone();
        let mut bits = vec![0u8; width * height];
        clipped.par_chunks_mut(3 * width).zip(bits.par_chunks_mut(width)).enumerate().for_each(|(y, (row, bits))| {
            for x in 0..width {
                let gain = shading(x as f64 + 0.5, y as f64 + 0.5, w, h) as f32;
                for c in 0..3 {
                    if row[3 * x + c] >= camera.onset[c] * gain {
                        row[3 * x + c] = camera.plateau[c] * gain;
                        bits[x] |= 1 << c;
                    }
                }
            }
        });
        Chart { width, height, truth, clipped, bits }
    }
}

impl Camera {
    /// Layer counts of a light in the units of [`scene_light`].
    fn layers_of_light(&self, rgb: [f64; 3]) -> [f64; 3] {
        lit(self.layers_of(rgb), self.onset[1] as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Errors of the colour in the clipped pixels of a scene, in the units of CIELAB, averaged over 3 × 3 pixels.
    #[derive(Debug, Default)]
    struct Errors {
        /// colour that is not in the scene: distance from the nearest shade between the true colour and grey (mean, and
        /// share of the pixels above 15)
        invented: f64,
        strong: f64,
        /// colour of the scene that is missing (mean)
        lost: f64,
        /// share of the pixels in which purple or pink was invented
        purple: f64,
        /// share of the pixels in which green was invented
        green: f64,
    }

    fn lab(rgb: [f64; 3]) -> [f64; 3] {
        let [r, g, b] = rgb.map(|v| v.max(0.0));
        let xyz = [(0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.9505, 0.2126 * r + 0.7152 * g + 0.0722 * b, (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.089];
        let f = xyz.map(|v| if v > 0.008_856 { v.cbrt() } else { 7.787 * v + 16.0 / 116.0 });
        [116.0 * f[1] - 16.0, 500.0 * (f[0] - f[1]), 200.0 * (f[1] - f[2])]
    }

    /// Mean layers of the 3 × 3 pixels around (x, y) as CIELAB; the scene's middle layer clips at white.
    fn seen(chart: &Chart, camera: &Camera, data: &[f32], x: usize, y: usize) -> [f64; 3] {
        let mut sum = [0f64; 3];
        for yy in y - 1..y + 2 {
            for xx in x - 1..x + 2 {
                for c in 0..3 {
                    sum[c] += data[3 * (yy * chart.width + xx) + c] as f64;
                }
            }
        }
        lab(camera.rgb_of(sum.map(|v| v / 9.0 / (2.0 * camera.onset[1] as f64))))
    }

    fn rebuilt(chart: &Chart) -> Vec<f32> {
        crate::highlight_rebuild::set_enabled_merrill(true);
        let mut data = chart.clipped.clone();
        let (width, height) = (chart.width, chart.height);
        let mut input = x3f_core::HighlightInput { data: &mut data, width, height, row_stride: 3 * width, clipped: &chart.bits, valid: [0, 0, width - 1, height - 1], threshold: 7000.0, repaired: None };
        assert!(matches!(crate::merrill_highlights::hook(&mut input), Some(Some(_))), "nothing rebuilt");
        data
    }

    fn errors(chart: &Chart, camera: &Camera, data: &[f32]) -> Errors {
        let mut e = Errors::default();
        let mut n = 0.0;
        for y in 1..chart.height - 1 {
            for x in 1..chart.width - 1 {
                if chart.bits[y * chart.width + x] == 0 {
                    continue;
                }
                let (t, v) = (seen(chart, camera, &chart.truth, x, y), seen(chart, camera, data, x, y));
                let chroma = t[1].hypot(t[2]).max(1e-6);
                let along = ((v[1] * t[1] + v[2] * t[2]) / chroma).clamp(0.0, chroma);
                let (da, db) = (v[1] - along * t[1] / chroma, v[2] - along * t[2] / chroma);
                let d = da.hypot(db);
                n += 1.0;
                e.invented += d;
                e.lost += chroma - along;
                e.strong += f64::from(u8::from(d > 15.0));
                e.purple += f64::from(u8::from(d > 12.0 && da > 0.0 && db < 0.0));
                e.green += f64::from(u8::from(d > 12.0 && da < 0.0));
            }
        }
        assert!(n > 200.0, "too little is clipped: {n}");
        for v in [&mut e.invented, &mut e.strong, &mut e.lost, &mut e.purple, &mut e.green] {
            *v /= n;
        }
        e
    }

    /// Size of the scenes in the tests.
    const SIZE: usize = 320;

    fn cameras() -> [(&'static str, Camera); 2] {
        [("daylight", DAYLIGHT), ("second", SECOND)]
    }

    /// Limits per scene: invented colour (mean), share of strongly wrong pixels, missing colour (mean); a quarter above
    /// what the reconstruction reaches.
    const LIMITS: [(f64, f64, f64); 24] = [
        (0.9, 0.005, 2.0),
        (0.6, 0.005, 1.5),
        (0.8, 0.005, 2.0),
        (1.1, 0.005, 1.5),
        (2.9, 0.095, 9.5),
        (2.7, 0.030, 8.0),
        (2.3, 0.010, 30.0),
        (0.6, 0.005, 3.0),
        (0.8, 0.005, 4.0),
        (2.2, 0.005, 4.0),
        (0.9, 0.005, 7.5),
        (2.3, 0.005, 7.5),
        (1.1, 0.005, 1.5),
        (2.7, 0.045, 12.5),
        (1.1, 0.005, 1.5),
        (1.7, 0.005, 6.5),
        (0.6, 0.005, 1.5),
        (0.9, 0.005, 2.0),
        (2.4, 0.005, 3.2),
        (4.1, 0.010, 3.0),
        (1.2, 0.005, 12.0),
        (4.3, 0.100, 14.5),
        (0.6, 0.005, 3.0),
        (4.2, 0.055, 4.5),
    ];

    #[test]
    fn scenes_stay_within_their_limits() {
        let mut out = Vec::new();
        for (name, camera) in cameras() {
            for (i, scene) in SCENES.iter().enumerate() {
                let chart = Chart::scene(&camera, i, SIZE, 100.0);
                let e = errors(&chart, &camera, &rebuilt(&chart));
                let (invented, strong, lost) = LIMITS[i];
                if e.invented > invented || e.strong > strong || e.lost > lost {
                    out.push(format!("{name}, {scene}: {e:.3?}, limits {:?}", LIMITS[i]));
                }
            }
        }
        assert!(out.is_empty(), "{}", out.join("\n"));
    }

    /// Every hue under light that rises until all layers are clipped.
    #[test]
    fn strips_of_all_colours() {
        for (name, camera) in cameras() {
            let chart = Chart::strips(&camera, 600, 100.0);
            let e = errors(&chart, &camera, &rebuilt(&chart));
            assert!(e.invented < 2.1 && e.strong < 0.025 && e.lost < 26.0 && e.purple < 0.025 && e.green < 0.008, "{name}: {e:.3?}");
        }
    }

    /// Clouds in a blue sky: white stays white. No purple veil and no coloured seam where the layers clip one by one.
    #[test]
    fn clouds_stay_white() {
        for (name, camera) in cameras() {
            for scene in [0, 1, 2, 8, 16] {
                let chart = Chart::scene(&camera, scene, SIZE, 100.0);
                let e = errors(&chart, &camera, &rebuilt(&chart));
                assert!(e.purple < 0.002 && e.green < 0.003, "{name}, {}: {e:.3?}", SCENES[scene]);
            }
        }
    }

    /// Red petals: no pink where only the bottom layer still measures, and the red is still there.
    #[test]
    fn red_petals_stay_red() {
        for (name, camera) in cameras() {
            let chart = Chart::scene(&camera, 11, SIZE, 100.0);
            let e = errors(&chart, &camera, &rebuilt(&chart));
            assert!(e.purple < 0.002 && e.green < 0.002 && e.lost < 8.0, "{name}: {e:.3?}");
        }
    }

    /// Glints of a few pixels: the fringe the lens draws on their rims is not carried on into the light. Compared with
    /// the same glints without the fringe.
    #[test]
    fn small_glints_have_no_fringe() {
        let mut out = Vec::new();
        for (name, camera) in cameras() {
            let chart = Chart::glints(&camera, SIZE, 100.0, [0.35, 0.2]);
            let data = rebuilt(&chart);
            let true_colour = Chart::glints(&camera, SIZE, 100.0, [0.0; 2]).truth;
            let e = errors(&Chart { truth: true_colour, ..chart }, &camera, &data);
            if e.invented > 6.5 || e.strong > 0.13 {
                out.push(format!("{name}: {e:.3?}"));
            }
        }
        assert!(out.is_empty(), "{}", out.join("\n"));
    }

    /// What the sensor measured is never changed, except on the rims of small lights ([`crate::highlight_fringe`]).
    #[test]
    fn measured_pixels_are_untouched() {
        let chart = Chart::scene(&DAYLIGHT, 2, SIZE, 100.0);
        let data = rebuilt(&chart);
        for (i, bits) in chart.bits.iter().enumerate() {
            for c in 0..3 {
                if bits >> c & 1 == 0 && bits & 1 == 0 {
                    assert_eq!(data[3 * i + c], chart.clipped[3 * i + c], "pixel {i}, layer {c}");
                }
            }
        }
    }

    /// A photo without clipped samples comes back as it is.
    #[test]
    fn nothing_clipped_nothing_changed() {
        crate::highlight_rebuild::set_enabled_merrill(true);
        let chart = Chart::scene(&DAYLIGHT, 0, 96, 100.0);
        let mut data = chart.truth.clone();
        let mut input = x3f_core::HighlightInput { data: &mut data, width: 96, height: 96, row_stride: 288, clipped: &[0; 96 * 96], valid: [0, 0, 95, 95], threshold: 7000.0, repaired: None };
        assert!(matches!(crate::merrill_highlights::hook(&mut input), Some(None)));
        assert_eq!(data, chart.truth);
    }
}
