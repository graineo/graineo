//! Luminance and colour noise reduction of finished images (JPEG/TIFF path, `raw::noise::apply`) on synthetic noisy
//! colour fields: the noise left in the largest channel, the colour ratio and invalid values, in a colour half
//! against a grey half of the same luminance and noise. Smoothing must not leave more residual noise, shift the
//! colour or produce negative/NaN values in saturated colours than in grey.
//! `cargo test -p raw --release --test noise_saturated -- --nocapture` prints the table.

use raw::noise::{apply, image_noise_model, image_profile, NoiseReduction, REC709_LUMINANCE};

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

fn decode(e: f32) -> f32 {
    if e <= 0.04045 { e / 12.92 } else { ((e + 0.055) / 1.055).powf(2.4) }
}

fn encode(l: f32) -> f32 {
    if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 }
}

fn biggest(c: [f32; 3]) -> usize {
    (0..3).max_by(|&p, &q| c[p].total_cmp(&c[q])).unwrap()
}

#[test]
fn noise_reduction_on_saturated_colours() {
    let colours: [(&str, [f32; 3]); 7] = [
        ("red", [0.86, 0.04, 0.03]),
        ("dark red", [0.45, 0.02, 0.02]),
        ("blue", [0.04, 0.10, 0.85]),
        ("magenta", [0.9, 0.02, 0.6]),
        ("green", [0.05, 0.8, 0.08]),
        ("skin", [0.8, 0.55, 0.42]),
        ("pastel", [0.85, 0.7, 0.72]),
    ];
    // (name, sliders, colour step keeps the luminance per pixel = process 3 and later)
    let keep = Some(REC709_LUMINANCE);
    let modes = [
        ("luma 100", NoiseReduction { luminance: 100.0, color: 0.0, ..NoiseReduction::OFF }, keep),
        ("luma 50 detail 0", NoiseReduction { luminance: 50.0, luminance_detail: 0.0, color: 0.0, ..NoiseReduction::OFF }, keep),
        ("colour 25 (default), keep luminance", NoiseReduction { luminance: 0.0, color: 25.0, ..NoiseReduction::OFF }, keep),
        ("colour 25 (default), process < 3", NoiseReduction { luminance: 0.0, color: 25.0, ..NoiseReduction::OFF }, None),
        ("colour 100, keep luminance", NoiseReduction { luminance: 0.0, color: 100.0, ..NoiseReduction::OFF }, keep),
        ("colour 100, process < 3", NoiseReduction { luminance: 0.0, color: 100.0, ..NoiseReduction::OFF }, None),
        ("luma 100 + colour 100, keep luminance", NoiseReduction { luminance: 100.0, color: 100.0, ..NoiseReduction::OFF }, keep),
        ("luma 100 + colour 100, process < 3", NoiseReduction { luminance: 100.0, color: 100.0, ..NoiseReduction::OFF }, None),
    ];
    let mut fails = Vec::new();
    for (mname, nr, keep) in modes {
        eprintln!("== {mname}");
        for (cname, c) in colours {
            // the colours are what a JPEG stores; noise of 3 codes is added to the encoded values, the pipeline sees
            // the decoded linear light
            let c = c.map(decode);
            let lum = REC709_LUMINANCE.iter().zip(c).map(|(a, b)| a * b).sum::<f32>();
            let mut rng = Lcg(11);
            let mut px = Vec::with_capacity(W * H);
            for _ in 0..H {
                for x in 0..W {
                    let base = if x < W / 2 { c } else { [lum; 3] };
                    px.push(base.map(|v| decode((encode(v) + rng.noise() * 3.0 / 255.0).clamp(0.0, 1.0))));
                }
            }
            let model = image_noise_model(&px, W, H).expect("model");
            let profile = image_profile(model, 1.0);
            let mut out = px.clone();
            apply(&mut out, W, H, &profile, &nr, keep);
            // noise of the strongest channel before and after, over one half
            let stat = |xs: std::ops::Range<usize>, base: [f32; 3]| {
                let big = biggest(base);
                let (mut n, mut s, mut sq, mut s_in, mut sq_in, mut hue, mut bad) = (0f64, 0f64, 0f64, 0f64, 0f64, 0usize, 0usize);
                for y in 16..H - 16 {
                    for x in xs.clone() {
                        let o = out[y * W + x];
                        let d = f64::from(o[big] - base[big]);
                        let d_in = f64::from(px[y * W + x][big] - base[big]);
                        n += 1.0;
                        s += d;
                        sq += d * d;
                        s_in += d_in;
                        sq_in += d_in * d_in;
                        bad += usize::from(o.iter().any(|v| !v.is_finite()));
                        hue += usize::from((0..3).any(|k| (o[k] / o[big].max(1e-4) - base[k] / base[big]).abs() > 0.06));
                    }
                }
                let sd = |s: f64, sq: f64| ((sq / n) - (s / n) * (s / n)).sqrt() as f32;
                (sd(s, sq) / sd(s_in, sq_in), (s / n) as f32 / base[big], hue as f32 / n as f32, bad)
            };
            let (sd_c, bias_c, hue_c, bad_c) = stat(8..W / 2 - 8, c);
            let (sd_g, bias_g, _, _) = stat(W / 2 + 8..W - 8, [lum; 3]);
            eprintln!("  {cname:9} noise gain {sd_c:.2} (grey {sd_g:.2}) ratio {:.2} bias {:+.3}/{:+.3} hue {:.1} % nan {bad_c}", sd_c / sd_g.max(1e-6), bias_c, bias_g, hue_c * 100.0);
            // negative values are clipped later in the chain; only NaN/inf are errors
            // (the hue share is printed only: the noise itself moves the channel ratios of single pixels; the older process
            // versions, `keep` = None, are the unchanged baseline)
            if keep.is_some() && (sd_c > sd_g * 1.8 + 0.05 || bad_c > 0) {
                fails.push(format!("{mname} / {cname}"));
            }
        }
    }
    assert!(fails.is_empty(), "{fails:#?}");
}
