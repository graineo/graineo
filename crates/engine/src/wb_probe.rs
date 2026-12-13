//! The white balance picker's measurement (W, `app/src/wb_picker.rs`): a robust mean of a square of the sensor preview
//! around the pointer, computed in the engine on the photo's own preview (`Job::WbProbe`) – the interface only shows
//! the loupe and applies what a click sets.

use develop::Settings;

/// Share of the white level at and above which a channel counts as blown.
pub const CLIP: f32 = 0.95;
/// Share of the white level below which a pixel counts as too dark (≈ −8 EV: mostly noise).
pub const DARK: f32 = 0.004;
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

/// Robust mean of the `side` × `side` square around (`cx`, `cy`) of an image `w` × `h` (`px` reads a pixel).
pub fn sample(px: &dyn Fn(usize, usize) -> [f32; 3], w: usize, h: usize, cx: usize, cy: usize, side: usize, lv: &Levels) -> Sample {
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
            } else if rel.iter().copied().fold(0.0, f32::max) < DARK || p.iter().any(|v| *v <= 0.0) {
                dark += 1;
            } else {
                good.push((p, (p[0] / p[1]).ln(), (p[2] / p[1]).ln()));
            }
        }
    }
    let reject = good.len() * 2 < total || good.is_empty();
    let (mean, trimmed) = trimmed_mean(&good);
    let verdict = match (reject, clipped >= dark) {
        (false, _) => Verdict::Good,
        (true, true) => Verdict::Clipped,
        (true, false) => Verdict::Dark,
    };
    let kept = if reject { 0 } else { trimmed };
    Sample { mean, kept, total, verdict }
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
/// robust standard deviations (1.4826 · MAD), at least ±0.03 (3 %).
fn trimmed_mean(good: &[([f32; 3], f32, f32)]) -> ([f64; 3], usize) {
    if good.is_empty() {
        return ([0.0; 3], 0);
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
    (s.map(|v| v / n.max(1.0)), n as usize)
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
    let sample = sample(&|x, y| lin.pixel(x, y), lin.width, lin.height, r.at[0], r.at[1], r.side, &r.levels);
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
