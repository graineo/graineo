//! The white balance picker's measurement (W, `app/src/wb_picker.rs`): a robust mean of a square of the sensor preview
//! around the pointer, computed in the engine on the photo's own preview (`Job::WbProbe`) – the interface only shows
//! the loupe and applies what a click sets.

use develop::Settings;

/// Share of the white level at and above which a channel counts as blown.
pub const CLIP: f32 = 0.95;
/// Share of the white level below which a pixel counts as too dark (≈ −8 EV: mostly noise).
pub const DARK: f32 = 0.004;
/// Sigma: share of the sensor's saturation below which the mean of a layer counts as too dark at base ISO.
pub const LAYER_DARK: f64 = 0.002;
/// Sigma above base ISO: largest standard error of the measured layer ratios (natural log, ≈ share) of a spot that
/// only passes because of the ISO. The colour matrix multiplies such an error, so a noisier spot sets a random cast.
pub const NOISE_MAX: f32 = 0.05;
/// How usable a sample is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Verdict {
    Good,
    /// more than half of the square has a blown channel: rejected
    Clipped,
    /// more than half of the square is too dark: rejected
    Dark,
}

impl Verdict {
    pub fn usable(self) -> bool {
        self == Verdict::Good
    }
}

/// Result of [`sample`].
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Sample {
    /// linear mean of the pixels kept
    pub mean: [f64; 3],
    pub kept: usize,
    pub total: usize,
    pub verdict: Verdict,
}

/// Levels of the sample image: `white` per channel (a blown channel reaches [`CLIP`] of it).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Levels {
    pub white: [f32; 3],
}

/// Measure a spot of a Sigma photo taken at `iso_gain` times the sensor's base ISO. These sensors do not amplify: at a
/// high ISO a white sheet lies as low in the raw data as a dark shadow at base ISO, so the darkness limits follow the
/// exposure (÷ `iso_gain`). A spot below the limits of base ISO must in addition be measurable: its colour may scatter
/// by at most [`NOISE_MAX`] (a larger square averages more). At base ISO the limits are the fixed ones.
#[allow(clippy::too_many_arguments)]
pub fn sample_sigma(px: &dyn Fn(usize, usize) -> [f32; 3], w: usize, h: usize, cx: usize, cy: usize, side: usize, lv: &Levels, iso_gain: f64) -> Sample {
    let gain = if iso_gain.is_finite() { iso_gain.max(1.0) } else { 1.0 };
    let (mut s, error) = measure(px, w, h, cx, cy, side, lv, DARK / gain as f32);
    if s.verdict == Verdict::Good {
        let lowest = s.mean.iter().copied().fold(f64::INFINITY, f64::min);
        let brightest = (0..3).map(|c| s.mean[c] / f64::from(lv.white[c].max(1e-9))).fold(0.0, f64::max);
        let below_base = lowest < LAYER_DARK || brightest < f64::from(DARK);
        if lowest < LAYER_DARK / gain || (below_base && error > NOISE_MAX) {
            s.verdict = Verdict::Dark;
            s.kept = 0;
        }
    }
    s
}

/// Robust mean of the `side` × `side` square around (`cx`, `cy`) of an image `w` × `h` (`px` reads a pixel).
pub fn sample(px: &dyn Fn(usize, usize) -> [f32; 3], w: usize, h: usize, cx: usize, cy: usize, side: usize, lv: &Levels) -> Sample {
    measure(px, w, h, cx, cy, side, lv, DARK).0
}

/// [`sample`] with the darkness limit `dark` (share of the white level); also the standard error of the measured colour
/// (log ratios, from the median absolute deviation).
#[allow(clippy::too_many_arguments)]
fn measure(px: &dyn Fn(usize, usize) -> [f32; 3], w: usize, h: usize, cx: usize, cy: usize, side: usize, lv: &Levels, dark_below: f32) -> (Sample, f32) {
    let r = side / 2;
    let (x0, x1) = (cx.saturating_sub(r), (cx + r + 1).min(w));
    let (y0, y1) = (cy.saturating_sub(r), (cy + r + 1).min(h));
    let (mut total, mut clipped, mut dark) = (0usize, 0usize, 0usize);
    let mut good: Vec<([f32; 3], f32, f32)> = Vec::with_capacity(side * side);
    for y in y0..y1 {
        for x in x0..x1 {
            let p = px(x, y);
            total += 1;
            let rel: [f32; 3] = std::array::from_fn(|c| p[c] / lv.white[c].max(1e-9));
            if rel.iter().any(|v| !v.is_finite() || *v >= CLIP) {
                clipped += 1;
            } else if rel.iter().copied().fold(0.0, f32::max) < dark_below || p.iter().any(|v| *v <= 0.0) {
                dark += 1;
            } else {
                good.push((p, (p[0] / p[1]).ln(), (p[2] / p[1]).ln()));
            }
        }
    }
    let reject = good.len() * 2 < total || good.is_empty();
    let (mean, trimmed, error) = trimmed_mean(&good);
    let verdict = match (reject, clipped >= dark) {
        (false, _) => Verdict::Good,
        (true, true) => Verdict::Clipped,
        (true, false) => Verdict::Dark,
    };
    let kept = if reject { 0 } else { trimmed };
    (Sample { mean, kept, total, verdict }, error)
}

fn median(v: &mut [f32]) -> f32 {
    v.sort_by(f32::total_cmp);
    let n = v.len();
    if n == 0 {
        0.0
    } else if n % 2 == 1 {
        v[n / 2]
    } else {
        0.5 * (v[n / 2 - 1] + v[n / 2])
    }
}

/// Linear mean of the pixels whose colour (log red/green, log blue/green) lies near the median colour: within three
/// robust standard deviations (1.4826 · MAD), at least ±0.03 (3 %); their number and the standard error of the mean colour.
fn trimmed_mean(good: &[([f32; 3], f32, f32)]) -> ([f64; 3], usize, f32) {
    if good.is_empty() {
        return ([0.0; 3], 0, f32::INFINITY);
    }
    let ma = median(&mut good.iter().map(|g| g.1).collect::<Vec<_>>());
    let mb = median(&mut good.iter().map(|g| g.2).collect::<Vec<_>>());
    let dev = |g: &([f32; 3], f32, f32)| (g.1 - ma).abs().max((g.2 - mb).abs());
    let mad = median(&mut good.iter().map(dev).collect::<Vec<_>>());
    let limit = (3.0 * 1.4826 * mad).max(0.03);
    let mut s = [0.0f64; 3];
    let mut n = 0.0f64;
    for g in good.iter().filter(|g| dev(g) <= limit) {
        for c in 0..3 {
            s[c] += g.0[c] as f64;
        }
        n += 1.0;
    }
    (s.map(|v| v / n.max(1.0)), n as usize, 1.4826 * mad / (n as f32).max(1.0).sqrt())
}

/// Mean colour of several samples (⇧-click): geometric mean of red/green and blue/green, at the green level of the last.
pub fn combine(samples: &[[f64; 3]]) -> Option<[f64; 3]> {
    let last = samples.last()?;
    let n = samples.len() as f64;
    let (mut a, mut b) = (0.0, 0.0);
    for s in samples {
        a += (s[0] / s[1]).ln();
        b += (s[2] / s[1]).ln();
    }
    let g = last[1];
    Some([g * (a / n).exp(), g, g * (b / n).exp()])
}


/// What the interface asks for one spot of the open photo (`Job::WbProbe`).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Request {
    /// pixel of the sensor preview under the pointer
    pub at: [usize; 2],
    /// side of the sampled square (preview pixels)
    pub side: usize,
    pub levels: Levels,
    /// samples taken before with ⇧-click (combined with this one when `shift`)
    pub taken: Vec<[f64; 3]>,
    pub shift: bool,
    /// the photo's white balance preset and colour mode (Sigma's channel gains are relative to them)
    pub white_balance: Option<String>,
    pub color_mode: Option<String>,
}

/// The measurement for a [`Request`].
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Answer {
    pub sample: Sample,
    /// the sample combined with the earlier ones (⇧) – what a click sets the white balance from
    pub mean: [f64; 3],
    /// number of samples in `mean`
    pub samples: usize,
    /// Sigma: the channel gains that make the spot neutral (`None` also when not usable); other cameras compute their
    /// light from `mean` themselves (`RawFacts::wb_pick`)
    pub gains: Option<[f32; 3]>,
}

/// Measure `r` on the sensor preview of `previews` (Sigma: with its calibration `cal`).
pub fn probe(previews: &crate::docs::Previews, cal: &develop::Calibration, r: &Request) -> Answer {
    let lin = &previews.sensor.lin;
    let px = |x: usize, y: usize| lin.pixel(x, y);
    let sample = match previews.foreign {
        None => sample_sigma(&px, lin.width, lin.height, r.at[0], r.at[1], r.side, &r.levels, cal.iso_gain),
        Some(_) => sample(&px, lin.width, lin.height, r.at[0], r.at[1], r.side, &r.levels),
    };
    let mut all = if r.shift { r.taken.clone() } else { Vec::new() };
    all.push(sample.mean);
    let mean = combine(&all).unwrap_or(sample.mean);
    let gains = (previews.foreign.is_none() && sample.verdict.usable())
        .then(|| {
            let s = Settings { white_balance: r.white_balance.clone(), color_mode: r.color_mode.clone(), ..Settings::default() };
            develop::pick_white_balance(cal, &s, mean)
        })
        .flatten();
    Answer { sample, mean, samples: all.len(), gains }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LV: Levels = Levels { white: [1.0; 3] };

    /// A flat patch `v` with read noise `sigma` per layer (deterministic, triangular).
    fn patch(v: [f32; 3], sigma: f32) -> impl Fn(usize, usize) -> [f32; 3] {
        move |x, y| {
            std::array::from_fn(|c| {
                let mut h = (x as u32).wrapping_mul(73_856_093) ^ (y as u32).wrapping_mul(19_349_663) ^ (c as u32 + 1).wrapping_mul(83_492_791);
                h ^= h >> 13;
                h = h.wrapping_mul(0x5bd1_e995);
                h ^= h >> 15;
                v[c] + ((h & 0xffff) as f32 / 65535.0 + (h >> 16) as f32 / 65535.0 - 1.0) * 2.45 * sigma
            })
        }
    }

    fn sigma(v: [f32; 3], noise: f32, side: usize, iso_gain: f64) -> Sample {
        sample_sigma(&patch(v, noise), 200, 200, 100, 100, side, &LV, iso_gain)
    }

    /// White paper at ISO 6400 as a DP2 Merrill records it (layers 0.0010 / 0.0025 / 0.0051 of saturation, preview noise
    /// ≈ 0.0002): usable, near the true colour. The same raw values at base ISO are a deep shadow: too dark.
    #[test]
    fn bright_at_high_iso_is_usable() {
        let paper = [0.0010, 0.0025, 0.0051];
        let s = sigma(paper, 0.0002, 9, 64.0);
        assert_eq!(s.verdict, Verdict::Good);
        assert!((s.mean[0] / s.mean[1] / 0.4 - 1.0).abs() < 0.06, "{s:?}");
        assert_eq!(sigma(paper, 0.0002, 9, 1.0).verdict, Verdict::Dark);
    }

    /// Black at ISO 6400 drowns in the noise: too dark, also with a large square; a grey that is too noisy for the
    /// small square is usable with a larger one.
    #[test]
    fn dark_at_high_iso_is_rejected() {
        for side in [3, 9, 33] {
            assert_eq!(sigma([0.00002, 0.00004, 0.00008], 0.0002, side, 64.0).verdict, Verdict::Dark, "side {side}");
        }
        let grey = [0.0004, 0.0008, 0.0014];
        assert_eq!(sigma(grey, 0.0002, 5, 64.0).verdict, Verdict::Dark);
        assert_eq!(sigma(grey, 0.0002, 33, 64.0).verdict, Verdict::Good);
    }

    /// At base ISO the limits are the fixed ones, and a spot above them is measured the same at every ISO, however
    /// noisy.
    #[test]
    fn base_iso_is_unchanged() {
        for v in [[0.0021f32, 0.004, 0.0045], [0.0019, 0.01, 0.02], [0.003, 0.0035, 0.0038], [0.2, 0.3, 0.4], [0.97, 0.98, 0.99]] {
            let old = sample(&patch(v, 0.0), 200, 200, 100, 100, 9, &LV);
            let usable = old.verdict.usable() && old.mean.iter().all(|m| *m >= LAYER_DARK);
            let new = sigma(v, 0.0, 9, 1.0);
            assert_eq!(new.verdict.usable(), usable, "{v:?}");
            if usable {
                assert_eq!(new, old);
            }
        }
        let noisy = patch([0.02, 0.03, 0.04], 0.008);
        assert_eq!(sigma([0.02, 0.03, 0.04], 0.008, 3, 64.0), sample(&noisy, 200, 200, 100, 100, 3, &LV));
    }
}
