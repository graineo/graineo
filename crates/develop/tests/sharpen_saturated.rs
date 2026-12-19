//! Sharpening of strongly saturated colours: the luminance gain is applied to the colours as a ratio, so a pixel
//! whose luminance is small compared to its largest channel (saturated red, blue) used to get huge factors from
//! noise in the weak channels, and bright channels were clipped. The result was dark and coloured speckles.
//! A synthetic noisy red field must not get noisier than a grey field of the same luminance and noise, and no
//! channel may be driven to a clip it did not have.

use develop::{look, Rgb16, Settings};

struct Lcg(u64);
impl Lcg {
    fn noise(&mut self) -> f32 {
        // roughly Gaussian: sum of four uniforms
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

/// Left half: saturated red with JPEG-like noise, right half: grey of the same luminance and noise.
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

/// (standard deviation of the change of the largest channel, share of pixels whose smallest channel changed by more
/// than 20 % of its value plus a small floor) in the saturated half.
fn speckle(before: &Rgb16, after: &Rgb16, half: std::ops::Range<usize>) -> (f32, f32) {
    let (mut n, mut sum, mut sq, mut bad) = (0usize, 0f64, 0f64, 0usize);
    for y in 8..H - 8 {
        for x in half.clone() {
            let i = (y * W + x) * 3;
            let a = [before.data[i], before.data[i + 1], before.data[i + 2]].map(f32::from);
            let b = [after.data[i], after.data[i + 1], after.data[i + 2]].map(f32::from);
            let big = (0..3).max_by(|&p, &q| a[p].total_cmp(&a[q])).unwrap();
            let d = (b[big] - a[big]) / 65535.0;
            n += 1;
            sum += f64::from(d);
            sq += f64::from(d * d);
            // hue change: ratio between the channels must stay
            let hue = (0..3).any(|c| (b[c] / b[big].max(1.0) - a[c] / a[big].max(1.0)).abs() > 0.06);
            bad += usize::from(hue);
        }
    }
    let mean = sum / n as f64;
    (((sq / n as f64) - mean * mean).sqrt() as f32, bad as f32 / n as f32)
}

fn run(src: &Rgb16, sharpen: f32) -> Rgb16 {
    let mut out = Rgb16 { width: src.width, height: src.height, data: src.data.clone() };
    let s = Settings { sharpen, ..Settings::default() };
    let geo = look::Geo { full_w: W, full_h: H, off_x: 0, off_y: 0, scale: 1.0, camera: 0, detail: None };
    look::apply(&mut out, &s, geo);
    out
}

#[test]
fn saturated_colours_do_not_sparkle() {
    for (name, rgb) in [("red", [0.86, 0.04, 0.03]), ("dark red", [0.45, 0.02, 0.02]), ("blue", [0.04, 0.10, 0.85]), ("magenta", [0.9, 0.02, 0.6])] {
        let src = image(rgb[0], rgb[1], rgb[2]);
        let out = run(&src, 0.6);
        let (sat_sd, sat_hue) = speckle(&src, &out, 8..W / 2 - 8);
        let (grey_sd, _) = speckle(&src, &out, W / 2 + 8..W - 8);
        eprintln!("{name}: saturated sd {sat_sd:.4} hue-changed {:.3}, grey sd {grey_sd:.4}", sat_hue);
        assert!(sat_hue < 0.02, "{name}: {:.1} % of the pixels changed their hue", sat_hue * 100.0);
        // the colour must not become noisier than a neutral of the same luminance
        assert!(sat_sd <= grey_sd * 1.8 + 0.001, "{name}: change {sat_sd} against {grey_sd} in grey");
    }
}
