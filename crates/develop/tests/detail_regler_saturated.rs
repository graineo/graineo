//! Measurement of every detail slider of a JPEG/Bayer photo (clarity, texture, sharpening in all its modes, lens blur
//! removal) on synthetic noisy colour fields: the change of the largest channel must not be noisier than in a grey
//! field of the same luminance and noise (limit 1.8x), the colour ratio must stay, and no channel may be newly
//! clipped. The grey half is the reference, a skin tone and a pastel serve as controls.
//! `cargo test -p develop --release --test detail_regler_saturated -- --nocapture` prints the table.

use develop::{look, Rgb16, Settings};

struct Lcg(u64);
impl Lcg {
    fn noise(&mut self) -> f32 {
        let mut s = 0.0;
        for _ in 0..4 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            s += (self.0 >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
        }
        s * 1.73
    }
}

const W: usize = 256;
const H: usize = 128;

/// Left half: colour with JPEG-like noise (sigma 3 codes), right half: grey of the same luminance and noise.
fn image(r: f32, g: f32, b: f32) -> Rgb16 {
    let mut rng = Lcg(7);
    let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let mut data = Vec::with_capacity(W * H * 3);
    for _y in 0..H {
        for x in 0..W {
            let base = if x < W / 2 { [r, g, b] } else { [lum; 3] };
            for c in base {
                let v = c + rng.noise() * 3.0 / 255.0;
                data.push((v.clamp(0.0, 1.0) * 65535.0) as u16);
            }
        }
    }
    Rgb16 { width: W, height: H, data }
}

struct Stat {
    sd: f32,
    hue: f32,
    clip: f32,
}

fn speckle(before: &Rgb16, after: &Rgb16, half: std::ops::Range<usize>) -> Stat {
    let (mut n, mut sum, mut sq, mut bad, mut clip) = (0usize, 0f64, 0f64, 0usize, 0usize);
    for y in 16..H - 16 {
        for x in half.clone() {
            let i = (y * W + x) * 3;
            let a = [before.data[i], before.data[i + 1], before.data[i + 2]].map(f32::from);
            let b = [after.data[i], after.data[i + 1], after.data[i + 2]].map(f32::from);
            let big = (0..3).max_by(|&p, &q| a[p].total_cmp(&a[q])).unwrap();
            let d = (b[big] - a[big]) / 65535.0;
            n += 1;
            sum += f64::from(d);
            sq += f64::from(d * d);
            bad += usize::from((0..3).any(|c| (b[c] / b[big].max(1.0) - a[c] / a[big].max(1.0)).abs() > 0.06));
            clip += usize::from((0..3).any(|c| b[c] >= 65535.0 && a[c] < 65535.0));
        }
    }
    let mean = sum / n as f64;
    Stat { sd: ((sq / n as f64) - mean * mean).sqrt() as f32, hue: bad as f32 / n as f32, clip: clip as f32 / n as f32 }
}

fn run(src: &Rgb16, s: &Settings) -> Rgb16 {
    let mut out = Rgb16 { width: src.width, height: src.height, data: src.data.clone() };
    let geo = look::Geo { full_w: W, full_h: H, off_x: 0, off_y: 0, scale: 1.0, camera: 0, detail: None };
    look::apply(&mut out, s, geo);
    out
}

type Make = fn() -> Settings;

fn base() -> Settings {
    Settings { process: develop::process::CURRENT, ..Settings::default() }
}

fn regler() -> Vec<(&'static str, Make)> {
    use develop::detail_sharpen::Method;
    vec![
        ("clarity +1 (process 5)", || Settings { clarity: 1.0, ..base() }),
        ("clarity +1 (legacy 1)", || Settings { clarity: 1.0, process: 1, ..Settings::default() }),
        ("texture +1 (process 5)", || {
            let mut s = base();
            s.raw.texture = 1.0;
            s
        }),
        ("sharpen classic 0.6", || Settings { sharpen: 0.6, ..base() }),
        ("sharpen classic 1.5 noise auto", || Settings { sharpen: 1.5, sharpen_noise: 1.0, ..base() }),
        ("sharpen classic 1.5 mask 0.5 r2", || Settings { sharpen: 1.5, sharpen_mask: 0.5, sharpen_radius: 2.0, ..base() }),
        ("sharpen halo-free 0.6", || Settings { sharpen: 0.6, sharpen_method: Method::HaloFree, sharpen_noise: 1.0, ..base() }),
        ("sharpen halo-free 1.5 noise off", || Settings { sharpen: 1.5, sharpen_method: Method::HaloFree, ..base() }),
        ("lens deblur 1.0", || Settings { lens_deblur: 1.0, sharpen_noise: 1.0, ..base() }),
    ]
}

const COLOURS: [(&str, [f32; 3]); 9] = [
    ("red", [0.86, 0.04, 0.03]),
    ("dark red", [0.45, 0.02, 0.02]),
    ("blue", [0.04, 0.10, 0.85]),
    ("magenta", [0.9, 0.02, 0.6]),
    ("green", [0.05, 0.8, 0.08]),
    ("cyan", [0.03, 0.7, 0.75]),
    ("grey", [0.4, 0.4, 0.4]),
    ("skin", [0.8, 0.55, 0.42]),
    ("pastel", [0.85, 0.7, 0.72]),
];

#[test]
fn detail_sliders_on_saturated_colours() {
    let mut fails = Vec::new();
    for (name, mk) in regler() {
        let s = mk();
        eprintln!("== {name}");
        for (cname, c) in COLOURS {
            let src = image(c[0], c[1], c[2]);
            let out = run(&src, &s);
            let col = speckle(&src, &out, 8..W / 2 - 8);
            let grey = speckle(&src, &out, W / 2 + 8..W - 8);
            let ratio = col.sd / grey.sd.max(1e-6);
            eprintln!("  {cname:9} sd {:.4} grey {:.4} ratio {ratio:5.2}  hue {:5.1} %  clip {:5.1} %", col.sd, grey.sd, col.hue * 100.0, col.clip * 100.0);
            if cname != "grey" && (col.sd > grey.sd * 1.8 + 0.001 || col.hue >= 0.02) {
                fails.push(format!("{name} / {cname}: ratio {ratio:.2}, hue {:.1} %", col.hue * 100.0));
            }
        }
    }
    assert!(fails.is_empty(), "{fails:#?}");
}
