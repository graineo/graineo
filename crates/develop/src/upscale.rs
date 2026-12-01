//! Doubling the resolution on export ("2× hochrechnen"): Lanczos-3 in linear light, each output value limited to the
//! smallest and largest value of the 2×2 source pixels around it, so the kernel's overshoot never draws halos or dark
//! rims at hard edges (the sharpness of Foveon files stays, without ringing). The finished, gamma-encoded 16-bit image
//! goes in and comes out; output sharpening follows afterwards ([`crate::export::finish_output`]).
//!
//! Memory: only the source and the result are held (each output row computes its own vertical pass from the source,
//! rows in parallel), so a 25 MP photo needs about 150 + 600 MB. Above [`MAX_OUTPUT_MP`] the export stops with a
//! message instead of risking the memory of the computer.

use rayon::prelude::*;

use crate::Rgb16;

/// Largest result in megapixels (a 50 MP source); larger photos are refused with [`TOO_LARGE`].
pub const MAX_OUTPUT_MP: f64 = 200.0;

/// Message when the doubled photo would exceed [`MAX_OUTPUT_MP`] (German text = translation key of the app).
pub const TOO_LARGE: &str = "2× hochrechnen: das Foto ist dafür zu groß (höchstens 200 MP nach dem Verdoppeln)";

/// Does the doubled `w`×`h` stay within [`MAX_OUTPUT_MP`]?
pub fn fits(w: usize, h: usize) -> bool {
    (4 * w * h) as f64 / 1e6 <= MAX_OUTPUT_MP
}

/// Lanczos-3 kernel.
fn lanczos3(x: f32) -> f32 {
    let x = x.abs();
    if x >= 3.0 {
        return 0.0;
    }
    if x < 1e-6 {
        return 1.0;
    }
    let a = std::f32::consts::PI * x;
    3.0 * a.sin() * (a / 3.0).sin() / (a * a)
}

/// Weights of the six source taps for the two output phases: output `2k` sits at source `k − 0.25`, output `2k + 1` at
/// `k + 0.25` (pixel centres); taps `k − 3 … k + 2` resp. `k − 2 … k + 3`, normalised to a sum of 1.
fn phase_weights() -> [[f32; 6]; 2] {
    let mut out = [[0.0; 6]; 2];
    for (p, first, pos) in [(0usize, -3i32, -0.25f32), (1, -2, 0.25)] {
        let w: [f32; 6] = std::array::from_fn(|i| lanczos3((first + i as i32) as f32 - pos));
        let sum: f32 = w.iter().sum();
        out[p] = w.map(|v| v / sum);
    }
    out
}

/// First source tap of output position `o` (phase `o & 1`) and the two source pixels around it (for the limit).
#[inline]
fn taps_of(o: usize) -> (isize, [isize; 2]) {
    let k = (o / 2) as isize;
    if o % 2 == 0 {
        (k - 3, [k - 1, k])
    } else {
        (k - 2, [k, k + 1])
    }
}

/// Encoding table indexed by the square root of the linear value (fine steps in the shadows, where the gamma curve is
/// steep): entry `i` = encoded value of `(i / N)²`.
struct Encoder {
    table: Vec<u16>,
}

const ENCODE_STEPS: usize = 1 << 16;

impl Encoder {
    fn new(space: graineo_color::Space) -> Self {
        let n = ENCODE_STEPS as f32;
        Encoder { table: (0..=ENCODE_STEPS).map(|i| (space.encode((i as f32 / n).powi(2)) * 65535.0).round() as u16).collect() }
    }

    #[inline]
    fn encode(&self, lin: f32) -> u16 {
        let t = lin.clamp(0.0, 1.0).sqrt() * ENCODE_STEPS as f32;
        // linear interpolation between the two nearest entries
        let i = (t as usize).min(ENCODE_STEPS - 1);
        let f = t - i as f32;
        let (a, b) = (self.table[i] as f32, self.table[i + 1] as f32);
        (a + (b - a) * f).round() as u16
    }
}

/// The image at twice the width and height (see the module). `space`: encoding of the 16-bit values.
pub fn double(img: &Rgb16, space: graineo_color::Space) -> Rgb16 {
    let (w, h) = (img.width, img.height);
    let (ow, oh) = (2 * w, 2 * h);
    if w == 0 || h == 0 || img.data.len() != w * h * 3 {
        return Rgb16 { width: ow, height: oh, data: vec![0; ow * oh * 3] };
    }
    let decode: Vec<f32> = (0..=65535u32).map(|v| space.decode(v as f32 / 65535.0)).collect();
    let enc = Encoder::new(space);
    let wts = phase_weights();
    let src = &img.data;
    let clamp_x = |x: isize| x.clamp(0, w as isize - 1) as usize;
    let clamp_y = |y: isize| y.clamp(0, h as isize - 1) as usize;
    let mut data = vec![0u16; ow * oh * 3];
    data.par_chunks_mut(ow * 3).enumerate().for_each(|(oy, out)| {
        let (y0, near_y) = taps_of(oy);
        let wy = &wts[oy % 2];
        // vertical pass for this output row: one linear row of the source width
        let mut col = vec![0f32; w * 3];
        for (j, &wt) in wy.iter().enumerate() {
            let row = &src[clamp_y(y0 + j as isize) * w * 3..][..w * 3];
            for (t, &v) in col.iter_mut().zip(row) {
                *t += decode[v as usize] * wt;
            }
        }
        let rows = near_y.map(|y| &src[clamp_y(y) * w * 3..][..w * 3]);
        for ox in 0..ow {
            let (x0, near_x) = taps_of(ox);
            let wx = &wts[ox % 2];
            let mut acc = [0f32; 3];
            for (i, &wt) in wx.iter().enumerate() {
                let p = &col[clamp_x(x0 + i as isize) * 3..][..3];
                acc[0] += p[0] * wt;
                acc[1] += p[1] * wt;
                acc[2] += p[2] * wt;
            }
            for c in 0..3 {
                // limit to the 2×2 source neighbourhood: no overshoot beyond what is there
                let (mut lo, mut hi) = (f32::MAX, f32::MIN);
                for r in rows {
                    for x in near_x {
                        let v = decode[r[clamp_x(x) * 3 + c] as usize];
                        lo = lo.min(v);
                        hi = hi.max(v);
                    }
                }
                out[ox * 3 + c] = enc.encode(acc[c].clamp(lo, hi));
            }
        }
    });
    Rgb16 { width: ow, height: oh, data }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graineo_color::Space;

    #[test]
    fn weights_sum_to_one_and_mirror() {
        let w = phase_weights();
        for p in w {
            assert!((p.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        }
        for i in 0..6 {
            assert!((w[0][i] - w[1][5 - i]).abs() < 1e-6, "{i}");
        }
    }

    #[test]
    fn flat_image_stays_flat_and_size_doubles() {
        let img = Rgb16 { width: 7, height: 5, data: vec![30000; 7 * 5 * 3] };
        let d = double(&img, Space::Srgb);
        assert_eq!((d.width, d.height), (14, 10));
        assert!(d.data.iter().all(|&v| v.abs_diff(30000) <= 1), "{:?}", &d.data[..6]);
    }

    /// A hard edge: Lanczos alone overshoots (a light rim beside the dark side, a dark one beside the light), the
    /// limit to the 2×2 source neighbourhood keeps every value between the two levels.
    #[test]
    fn hard_edge_has_no_overshoot() {
        let (w, h) = (16, 4);
        let data: Vec<u16> = (0..w * h).flat_map(|i| [if i % w < 8 { 8000u16 } else { 50000 }; 3]).collect();
        let d = double(&Rgb16 { width: w, height: h, data }, Space::Srgb);
        assert!(d.data.iter().all(|&v| (7999..=50001).contains(&v)), "min {:?} max {:?}", d.data.iter().min(), d.data.iter().max());
        // the edge stays sharp: right next to it the values are already close to the levels
        let row = &d.data[..d.width * 3];
        assert!(row[13 * 3] < 12000 && row[18 * 3] > 45000, "{} {}", row[13 * 3], row[18 * 3]);
    }

    #[test]
    fn encoder_round_trips() {
        for space in [Space::Srgb, Space::AdobeRgb] {
            let e = Encoder::new(space);
            for v in (0..=65535u32).step_by(97) {
                let lin = space.decode(v as f32 / 65535.0);
                assert!(e.encode(lin).abs_diff(v as u16) <= 1, "{space:?} {v}");
            }
        }
    }

    #[test]
    fn the_limit_takes_quattro_h_and_refuses_larger() {
        // sd Quattro H at full size (6192 × 4128) and a 50 MP photo fit, 56 MP does not
        assert!(fits(6192, 4128));
        assert!(fits(8660, 5773));
        assert!(!fits(9170, 6115));
    }
}
