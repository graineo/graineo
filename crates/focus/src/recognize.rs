//! Is this a focus stack? Told from a few small pictures of a series alone: in a stack the scene stands still and the
//! sharpness wanders through it, so that every place gets sharper towards one frame and softer after it, and different
//! places do so at different frames. A burst of a still scene is equally sharp all along, something that moves gets
//! sharp and soft without order, a camera that hunts for the focus sharpens the whole picture at the same frame.

/// Pictures it takes: more tell nothing new.
pub const LOOKED_AT: usize = 7;
/// Longest edge they need.
pub const EDGE: u32 = 512;
/// Pixels per side of a place.
const CELL: usize = 16;
/// Contrast (squared gradient against the brightness) of the grain of a small picture, and from which a place has
/// structure.
const GRAIN: f32 = 4.0;
const TELLS: f32 = 30.0;

/// Which of `n` frames to look at.
pub fn looked_at(n: usize) -> Vec<usize> {
    let k = n.min(LOOKED_AT);
    let mut v: Vec<usize> = (0..k).map(|i| if k > 1 { (i * (n - 1) + (k - 1) / 2) / (k - 1) } else { 0 }).collect();
    v.dedup();
    v
}

/// What the pictures show.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Signs {
    /// share of the places with structure that get sharper towards one frame and softer after it
    pub sweep: f32,
    /// share of these that are sharpest in the same frame
    pub together: f32,
    /// change of the brightness of a place from picture to picture (log2, median): how much the scene moves
    pub change: f32,
    /// how many places there are
    pub places: usize,
}

impl Signs {
    /// Nine real stacks have a sweep of 0.73 … 0.95, at most 0.48 of it together and a change of up to 0.09; series made
    /// of real frames: held by hand 0.07, something walks by 0.22, camera panned 0.35 … 0.58 with a change of 0.13 and
    /// more, focus hunting up to 0.79 with all of it together.
    pub fn stack(&self) -> bool {
        self.places >= 20 && self.sweep >= 0.5 && self.together <= 0.75 && self.change <= 0.11
    }
}

/// `frames`: brightness (0 … 255) of `w` × `h` pixels each, in the order they were taken.
pub fn signs(frames: &[Vec<f32>], w: usize, h: usize) -> Signs {
    let (cw, ch, n) = (w / CELL, h / CELL, frames.len());
    if n < 3 || cw < 3 || ch < 3 || frames.iter().any(|f| f.len() != w * h) {
        return Signs::default();
    }
    let measured: Vec<(Vec<f32>, Vec<f32>)> = frames.iter().map(|f| places(f, w, h, cw, ch)).collect();
    let (mut swept, mut told, mut sharpest) = (0usize, 0usize, vec![0usize; n]);
    for c in 0..cw * ch {
        let sharp: Vec<f32> = measured.iter().map(|m| (m.0[c] + GRAIN).log2()).collect();
        let (peak, high) = sharp.iter().copied().enumerate().fold((0, f32::MIN), |a, b| if b.1 > a.1 { b } else { a });
        if high <= TELLS.log2() {
            continue;
        }
        told += 1;
        let range = high - sharp.iter().copied().fold(f32::MAX, f32::min);
        let against: f32 = sharp.windows(2).enumerate().map(|(i, p)| if i < peak { p[0] - p[1] } else { p[1] - p[0] }.max(0.0)).sum();
        if range > 1.0 && against < 0.25 * range {
            swept += 1;
            sharpest[peak] += 1;
        }
    }
    let mut changes: Vec<f32> = Vec::with_capacity((n - 1) * cw * ch);
    let bright: Vec<Vec<f32>> = measured.iter().map(|m| {
        let mean = (m.1.iter().sum::<f32>() / m.1.len() as f32).max(1.0);
        m.1.iter().map(|v| v / mean + 0.02).collect()
    }).collect();
    bright.windows(2).for_each(|p| changes.extend(p[0].iter().zip(&p[1]).map(|(a, b)| (a / b).log2().abs())));
    Signs {
        sweep: swept as f32 / told.max(1) as f32,
        together: sharpest.iter().copied().max().unwrap_or(0) as f32 / swept.max(1) as f32,
        change: crate::unfit::median(&mut changes),
        places: swept,
    }
}

/// Contrast and brightness of every place.
fn places(f: &[f32], w: usize, h: usize, cw: usize, ch: usize) -> (Vec<f32>, Vec<f32>) {
    let (mut sharp, mut bright) = (Vec::with_capacity(cw * ch), Vec::with_capacity(cw * ch));
    for c in 0..cw * ch {
        let (mut e, mut m) = (0.0, 0.0);
        for y in (c / cw) * CELL..(c / cw + 1) * CELL {
            for x in (c % cw) * CELL..(c % cw + 1) * CELL {
                let k = y * w + x;
                let dx = if x > 0 && x + 1 < w { f[k + 1] - f[k - 1] } else { 0.0 };
                let dy = if y > 0 && y + 1 < h { f[k + w] - f[k - w] } else { 0.0 };
                (e, m) = (e + dx * dx + dy * dy, m + f[k]);
            }
        }
        let n = (CELL * CELL) as f32;
        bright.push(m / n);
        // (against the brightness: a flicker of the light is no focus)
        sharp.push(e / n / (m / n).max(4.0).powi(2) * 1e4);
    }
    (sharp, bright)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::Rng;

    const W: usize = 480;
    const H: usize = 320;

    /// Fine texture, the same for the same seed.
    fn texture(seed: u64) -> Vec<f32> {
        let mut rng = Rng(seed | 1);
        let v: Vec<f32> = (0..W * H).map(|_| rng.normal() as f32).collect();
        soft(&v, &|_| 1).iter().map(|v| (110.0 + 90.0 * v).clamp(0.0, 255.0)).collect()
    }

    /// Mean over (2 r + 1)² pixels, `r` by the column.
    fn soft(v: &[f32], r: &dyn Fn(usize) -> usize) -> Vec<f32> {
        (0..W * H)
            .map(|k| {
                let (x, y, r) = (k % W, k / W, r(k % W));
                let (mut s, mut n) = (0.0, 0.0);
                for y in y.saturating_sub(r)..(y + r + 1).min(H) {
                    for x in x.saturating_sub(r)..(x + r + 1).min(W) {
                        (s, n) = (s + v[y * W + x], n + 1.0);
                    }
                }
                s / n
            })
            .collect()
    }

    fn grain(v: &[f32], seed: u64) -> Vec<f32> {
        let mut rng = Rng(seed | 1);
        v.iter().map(|v| (v + 2.0 * rng.normal() as f32).clamp(0.0, 255.0)).collect()
    }

    fn series(of: impl Fn(usize) -> Vec<f32>) -> Signs {
        let s = signs(&(0..7).map(|i| grain(&of(i), 100 + i as u64)).collect::<Vec<_>>(), W, H);
        println!("{s:?}");
        s
    }

    /// The focus goes from left to right.
    #[test]
    fn a_wandering_focus_is_a_stack() {
        let t = texture(1);
        assert!(series(|i| soft(&t, &|x| (x as f32 / W as f32 * 6.0 - i as f32).abs().round() as usize)).stack());
        // under light that flickers as well
        assert!(series(|i| soft(&t, &|x| (x as f32 / W as f32 * 6.0 - i as f32).abs().round() as usize).iter().map(|v| v * [1.0, 0.8, 0.9][i % 3]).collect()).stack());
    }

    #[test]
    fn other_series_are_none() {
        let t = texture(2);
        let moved = |by: usize| (0..W * H).map(|k| t[k / W * W + (k % W + by) % W]).collect::<Vec<f32>>();
        assert!(!series(|_| t.clone()).stack(), "nothing changes");
        assert!(!series(|i| moved([0, 2, 1, 3, 0, 2, 4][i])).stack(), "held by hand");
        for by in [1, 3, 12, 40] {
            assert!(!series(|i| moved(by * i)).stack(), "panned by {by}");
        }
        assert!(!series(|i| soft(&t, &|_| [0, 1, 0, 3, 0, 1, 2][i])).stack(), "shaken now and then");
        assert!(!series(|i| soft(&t, &|_| 6 - i)).stack(), "the camera finds the focus");
        let other = texture(3);
        assert!(!series(|i| (0..W * H).map(|k| if (40 * i..40 * i + 140).contains(&(k % W)) { other[(k + W - 40 * i) % (W * H)] } else { t[k] }).collect()).stack(), "something walks by");
        assert!(!series(|_| vec![90.0; W * H]).stack(), "nothing to see");
    }

    #[test]
    fn the_frames_looked_at_reach_from_end_to_end() {
        assert_eq!(looked_at(3), [0, 1, 2]);
        assert_eq!(looked_at(7), [0, 1, 2, 3, 4, 5, 6]);
        let v = looked_at(80);
        assert!(v.len() == LOOKED_AT && v[0] == 0 && v[6] == 79 && v.windows(2).all(|p| p[1] - p[0] >= 13));
    }

    /// Folders with pictures in `GRAINEO_FOCUS_PICTURES` (`:` between them), each one stack (`--ignored --nocapture`).
    #[test]
    #[ignore]
    fn real_series() {
        for dir in std::env::var("GRAINEO_FOCUS_PICTURES").unwrap().split(':') {
            let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| image::ImageFormat::from_path(p).is_ok()).collect();
            files.sort();
            let small: Vec<_> = looked_at(files.len()).into_iter().map(|i| image::open(&files[i]).unwrap().thumbnail(EDGE, EDGE).to_luma8()).collect();
            let (w, h) = (small[0].width() as usize, small[0].height() as usize);
            let s = signs(&small.iter().map(|p| p.as_raw().iter().map(|v| *v as f32).collect()).collect::<Vec<_>>(), w, h);
            println!("{dir}, {} frames: {s:?}, stack {}", files.len(), s.stack());
        }
    }
}
