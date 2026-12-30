//! Highlights of a Sigma photo that lie above the output white, brought back into the visible range: measured ones and
//! rebuilt ones ([`crate::merrill_highlights`], [`crate::quattro_highlights`]). Most burnt areas of a photo are not clipped by
//! the sensor: only the tone curve puts them above white.
//!
//! - **How much** the photo itself decides ([`Evidence`], measured once per photo: [`find`]) or the slider ([`choice`]): a
//!   lot where certain drawing or colour lies above white, next to nothing where there is only an estimate or a surface that
//!   is meant to be white.
//! - **Brightness** ([`Shoulder`]): everything from a knee below white up to the top is pressed into the range below white;
//!   the top itself stays white. The top is a fixed brightness of the scene: with a lower exposure less has to be brought
//!   back, and nothing once the top lies below white. It decides by the edge-preserving mask of the tone equalizer with the
//!   detail limit of Shadows/Highlights ([`crate::sh_zones`]), so fine detail keeps its contrast and there is no halo.
//! - **Colour** ([`Shoulder::pixel`]): the hue seen today where one channel is burnt, the true hue where two are.
//! - Where the sensor clipped, the colour is a guess: drawing comes back there only in the tint visible today, and around a
//!   large burnt core the automatic fades out, so that skin keeps its soft run into white. The value it shows is what
//!   arrives of it ([`Evidence::share`]).
//! - A value of one's own holds nothing back: it opens evenly what the automatic leaves, up to everything the sensor
//!   measured at 100 ([`apply`]). It starts at the automatic picture, so nothing jumps.
//! - Under a film the automatic is off (the film rolls the highlights off itself). A value of one's own acts on the exposure
//!   of the film; white is where the film with its paper shows no more drawing ([`crate::film::white_level`]).
//!
//! The output stage applies it right before the gamut limit and the tone curve ([`Return`]), on the card and on the
//! processor. Without anything above white nothing changes, bit for bit.

mod apply;
mod choice;
mod found;
mod surroundings;
pub(crate) mod view;
pub(crate) use apply::Return;
pub use apply::{acts, asked, shown, Carried, Shown};
pub use choice::{carry, choice, is_auto, set_auto, set_own, HighlightReturn};
pub(crate) use found::{find, first, measure_first};
pub use found::{known, recall, Found};

use rayon::prelude::*;

/// Cameras with the return: not the older Foveon ones, whose output stage is their own and whose rebuild does not tell
/// where it guessed.
pub fn possible(cal: &crate::Calibration) -> bool {
    !cal.is_classic()
}

/// Smallest and largest top (EV above white) of the automatic; what lies higher stays white.
const TOP: (f32, f32) = (0.15, 1.5);
/// Highest top (EV above white) a value of one's own opens, and the share of everything measured that lies below it.
const PEAK: f32 = 4.0;
const PEAK_SHARE: f32 = 0.995;
/// Value of the slider that shows the full automatic: the rest of the way is left for what the automatic holds back.
const AUTO_FULL: f32 = 0.8;
/// Smallest strength at a place that shows; an automatic below it everywhere counts as doing nothing.
const SHOWS: f32 = 0.03;
/// Share of the evidence that lies below the top.
const TOP_SHARE: f32 = 0.95;
/// Edge length of a cell of the smooth fields (pixels).
const CELL: usize = 8;
/// Shares of the brightest output: visible white (8-bit 250) and where the curve ends.
const WHITE: f32 = 0.955;
const FULL: f32 = 0.99;

/// Count of a neutral pixel that the output curve `tone` of these settings renders at `share` of its brightest value.
fn output_level(cal: &crate::Calibration, s: &crate::Settings, tone: &[u16], share: f32) -> f32 {
    let end = if s.monochrome && !cal.is_prepared() { 32767.0 } else { cal.max_count() };
    let n = (end as usize + 1).min(tone.len());
    let level = share * f32::from(tone[..n].iter().copied().max().unwrap_or(u16::MAX));
    tone[..n].iter().position(|&t| f32::from(t) >= level).map_or(end, |i| i as f32).max(1.0)
}

/// Is any value above `white`?
fn anything_above(data: &[f32], white: f32) -> bool {
    data.par_iter().any(|v| *v > white * 0.9)
}

/// Mean over cells of `cell` pixels.
fn cells(v: &[f32], w: usize, h: usize, cell: usize) -> (Vec<f32>, usize, usize) {
    let (gw, gh) = (w.div_ceil(cell), h.div_ceil(cell));
    let mean = |i: usize| {
        let (x0, y0) = (i % gw * cell, i / gw * cell);
        let (x1, y1) = ((x0 + cell).min(w), (y0 + cell).min(h));
        (y0..y1).map(|y| v[y * w + x0..y * w + x1].iter().sum::<f32>()).sum::<f32>() / ((x1 - x0) * (y1 - y0)) as f32
    };
    ((0..gw * gh).into_par_iter().map(mean).collect(), gw, gh)
}

/// Bilinear value of a cell field at the cell position (u, v).
#[inline]
fn between(f: &[f32], gw: usize, gh: usize, u: f32, v: f32) -> f32 {
    let (u, v) = (u.clamp(0.0, (gw - 1) as f32), v.clamp(0.0, (gh - 1) as f32));
    let (x0, y0) = (u as usize, v as usize);
    let (x1, y1) = ((x0 + 1).min(gw - 1), (y0 + 1).min(gh - 1));
    let (a, b) = (u - x0 as f32, v - y0 as f32);
    let row = |y: usize| f[y * gw + x0] * (1.0 - a) + f[y * gw + x1] * a;
    row(y0) * (1.0 - b) + row(y1) * b
}

/// Three box means: a smooth bell without corners.
fn bell(v: &[f32], gw: usize, gh: usize, r: usize) -> Vec<f32> {
    (0..3).fold(v.to_vec(), |v, _| crate::quattro::box_blur(&v, gw, gh, r))
}

/// Knee of the new shoulder: fixed part and part of the top. As close to white as the steepest slope allows, so that a colour
/// below white hardly gets duller.
const START: (f32, f32) = (-0.3, -0.35);
/// Brightness of the second brightest channel (EV relative to white) from which the brightest takes the others along: a glow
/// has it 3 EV below white, a flame close to white. Narrower, a colour getting brighter would get darker for a stretch.
const TAKE_ALONG: (f32, f32) = (-2.2, 0.0);
/// Evident brightness above white (EV) from which the photo's own strength counts in full.
const REACHES: f32 = 0.5;
/// Width over which the shoulder of [`Shoulder`] sets in (EV).
const SOFT: f32 = 0.3;
/// Channel spread (EV) and structure above white (EV) that count as evidence: none below the first, full from the second.
const HUE: (f32, f32) = (0.3, 1.5);
const STRUCTURE: (f32, f32) = (0.04, 0.35);
/// Brightness above white (EV) that counts as evidence by itself: a sky a whole stop above white is overexposed, one just
/// above it is meant to be white. An even surface does no harm: the top lands on white again.
const HEIGHT: (f32, f32) = (0.4, 1.0);
/// The same as [`STRUCTURE`] for soft drawing over a wide reach (clouds), and what it can count at most.
const CLOUDS: (f32, f32, f32) = (0.05, 0.3, 0.35);
/// Evidence-weighted share of the photo from which the correction acts in full.
const SHARE: f32 = 0.001;

/// Brightness of a channel in EV relative to white → the same brought into the visible range: unchanged below the knee,
/// `top` lands on white, straight in between.
#[derive(Clone, Copy, Debug)]
struct Shoulder {
    knee: f32,
    top: f32,
    slope: f32,
}

impl Shoulder {
    fn new(top: f32) -> Self {
        // a high top (a photo brightened a lot) starts lower, so that the slope never exceeds the one of Shadows/Highlights
        let knee = (START.0 + START.1 * top).min(top * (1.0 - 1.0 / crate::sh_zones::SH_MAX_FALL) - SOFT * 0.5);
        // the soft start costs a quarter of its width; the straight part makes up for it
        Self { knee, top, slope: top / (top - knee - SOFT * 0.5) }
    }

    /// Correction in EV, 0 below the knee, never positive.
    fn ev(&self, z: f32) -> f32 {
        let t = (z.min(self.top) - self.knee).max(0.0);
        let t = if t < SOFT { t * t / (2.0 * SOFT) } else { t - SOFT * 0.5 };
        -self.slope * t
    }

    /// The pixel `p` brought back by `strength`; `level`: what turns the logarithm of a channel into the brightness of
    /// the surroundings in this pixel's colour. A channel in the visible range keeps its value as long as only one channel
    /// is burnt: that is the hue seen today (one factor for all turned an orange glow red). Where two are burnt, today's
    /// hue is wrong (fire turns yellow): there the brightest channel takes the others along and the true hue returns.
    fn pixel(&self, p: [f32; 3], level: f32, strength: f32) -> [f32; 3] {
        let z = p.map(|v| v.max(1.0).log2() + level);
        let ev = z.map(|z| self.ev(z));
        let most = ev[0].min(ev[1]).min(ev[2]);
        if most == 0.0 {
            return p;
        }
        let second = z[0].max(z[1]).min(z[0].max(z[2])).min(z[1].max(z[2]));
        let along = crate::look::smoothstep(TAKE_ALONG.0, TAKE_ALONG.1, second);
        std::array::from_fn(|c| p[c] * (strength * (ev[c] + along * (most - ev[c]))).exp2())
    }
}

/// What the photo itself says about its too bright places ([`Evidence::of`]).
#[derive(Clone, Copy, Debug)]
pub struct Evidence {
    /// 0 … 1: how much certain drawing or colour lies above white
    pub strength: f32,
    /// brightness above white (EV) below which nearly all of it lies; negative when nothing reaches white
    pub top: f32,
    /// the same for everything the sensor measured, evidence or not; at least `top`
    pub peak: f32,
    /// how much of the strength arrives at the evidence on average: less than 1 beside large guesses ([`apply::fade`])
    pub share: f32,
}

impl Evidence {
    /// Looks at every place above `white` in cells: evidence is a trusted cell whose channels differ (colour) or whose
    /// surroundings vary above white (drawing), or that lies far above white. An evenly bright wall or a sky a little above
    /// white has none of it, an estimate has no trust. Every step is a soft ramp, so a small change of exposure or white
    /// balance changes little. `scale`: every pixel is the mean of `scale × scale` pixels of the base.
    pub fn of(data: &[f32], w: usize, h: usize, white: f32, trust: Option<&[f32]>, scale: usize) -> Self {
        use crate::look::smoothstep;
        let cell = CELL.div_ceil(scale);
        let z = |v: f32| (v.max(1.0) / white).log2();
        let most = |p: &[f32]| p[0].max(p[1]).max(p[2]);
        let field = |f: &(dyn Fn(usize, &[f32]) -> f32 + Sync)| {
            let v: Vec<f32> = data.par_chunks(3).enumerate().map(|(i, p)| f(i, p)).collect();
            cells(&v, w, h, cell)
        };
        let (over, gw, gh) = field(&|_, p| smoothstep(-0.1, 0.15, z(most(p))));
        if over.iter().all(|v| *v <= 0.0) {
            let brightest = data.par_chunks(3).map(most).reduce(|| 1.0, f32::max);
            return Self { strength: 0.0, top: z(brightest), peak: z(brightest), share: 0.0 };
        }
        let above = field(&|_, p| z(most(p)).max(0.0)).0;
        let square: Vec<f32> = above.iter().map(|v| v * v).collect();
        let spread = |r: usize| -> Vec<f32> {
            let (mean, square) = (crate::quattro::box_blur(&above, gw, gh, r), crate::quattro::box_blur(&square, gw, gh, r));
            mean.iter().zip(&square).map(|(m, q)| (q - m * m).max(0.0).sqrt()).collect()
        };
        let (near, wide) = (spread(2), spread((gw.max(gh) / 24).max(3)));
        let hue = field(&|_, p| if z(most(p)) > -0.1 { z(most(p)) - z(p[0].min(p[1]).min(p[2])) } else { 0.0 }).0;
        let sure = trust.map(|t| cells(t, w, h, cell).0);
        let evidence: Vec<f32> = (0..gw * gh).map(|i| {
            let drawing = smoothstep(STRUCTURE.0, STRUCTURE.1, near[i]).max(CLOUDS.2 * smoothstep(CLOUDS.0, CLOUDS.1, wide[i]));
            let colour = smoothstep(HUE.0, HUE.1, hue[i]);
            over[i] * sure.as_ref().map_or(1.0, |s| s[i]) * (1.0 - (1.0 - drawing) * (1.0 - colour) * (1.0 - smoothstep(HEIGHT.0, HEIGHT.1, above[i])))
        }).collect();
        let below = |weight: &[f32], share: f32| {
            let mut order: Vec<usize> = (0..gw * gh).filter(|i| weight[*i] > 0.0).collect();
            order.sort_by(|a, b| above[*a].total_cmp(&above[*b]));
            let mut left = weight.iter().sum::<f32>() * share;
            order.iter().find(|i| { left -= weight[**i]; left <= 0.0 }).map_or(0.0, |i| above[*i])
        };
        let (all, sum) = (over.iter().sum::<f32>(), evidence.iter().sum::<f32>());
        // without any evidence the slider still needs a top: that of everything too bright
        let top = below(if sum > 0.0 { &evidence } else { &over }, TOP_SHARE);
        let measured: Vec<f32> = (0..gw * gh).map(|i| over[i] * sure.as_ref().map_or(1.0, |s| s[i])).collect();
        let peak = below(&measured, PEAK_SHARE);
        // the average counts double at the low end: half a sky of evidence is reason enough
        let mean = sum / all;
        let strength = (1.0 - (1.0 - mean) * (1.0 - mean)) * smoothstep(0.0, SHARE, sum / (gw * gh) as f32) * smoothstep(0.0, REACHES, top);
        let top = top.clamp(TOP.0, TOP.1);
        Self { strength, top, peak: peak.clamp(top, PEAK), share: Self::arrives(&evidence, gw, gh, strength, trust.and_then(|t| found::Trust::of(t, w, h, scale)), cell as f32 / found::TRUST_CELL.div_ceil(scale) as f32) }
    }

    /// [`Evidence::share`], `per`: size of a cell of the evidence in cells of the trust: a strength that shows at some place never reads as less than 1 %, one that shows nowhere is 0.
    fn arrives(evidence: &[f32], gw: usize, gh: usize, strength: f32, trust: Option<found::Trust>, per: f32) -> f32 {
        let sum = evidence.iter().sum::<f32>();
        if strength <= 0.0 || sum <= 0.0 {
            return 0.0;
        }
        let Some(t) = trust else { return 1.0 };
        let fade = apply::fade(&t.cells(), t.gw, t.gh);
        let at = |i: usize| between(&fade, t.gw, t.gh, ((i % gw) as f32 + 0.5) * per - 0.5, ((i / gw) as f32 + 0.5) * per - 0.5);
        let (mut mean, mut most) = (0.0, 0.0f32);
        for (i, e) in evidence.iter().enumerate().filter(|(_, e)| **e > 0.0) {
            mean += e * at(i) / sum;
            most = most.max(at(i) * e.min(1.0));
        }
        if strength * most < SHOWS { 0.0 } else { mean.max(0.01 / strength).min(1.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: f32 = 3600.0;
    const FULL: f32 = 4000.0;
    const SIDE: usize = 128;

    fn picture(f: impl Fn(usize, usize) -> [f32; 3]) -> crate::Linear {
        let data = (0..SIDE * SIDE).flat_map(|i| f(i % SIDE, i / SIDE)).collect();
        crate::Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: SIDE, height: SIDE, data, detail: None }
    }

    fn measured(lin: &crate::Linear, trust: Option<&[f32]>) -> Evidence {
        Evidence::of(&lin.data, SIDE, SIDE, WHITE, trust, 1)
    }

    /// The picture brought back by the strength of its own evidence or by `strength`; `None`: nothing to do.
    fn back(lin: &mut crate::Linear, trust: Option<&[f32]>, strength: Option<f32>) -> Option<Evidence> {
        let e = measured(lin, trust);
        let r = Return::for_test(lin, trust, &e, None, strength.map_or(HighlightReturn::Auto, HighlightReturn::Own), FULL, FULL * 1.1)?;
        for i in 0..SIDE * SIDE {
            let p = px(lin, i % SIDE, i / SIDE);
            lin.data[3 * i..3 * i + 3].copy_from_slice(&r.pixel(i % SIDE, i / SIDE, p, p));
        }
        Some(e)
    }

    fn px(lin: &crate::Linear, x: usize, y: usize) -> [f32; 3] {
        let i = 3 * (y * SIDE + x);
        [lin.data[i], lin.data[i + 1], lin.data[i + 2]]
    }

    /// Flames: bright stripes, strongly coloured.
    fn flames(x: usize, _: usize) -> [f32; 3] {
        let v = 9000.0 * (0.6 + 0.4 * (x as f32 / 9.0).sin());
        [v, v * 0.6, v * 0.05]
    }

    #[test]
    fn nothing_too_bright_stays_bit_for_bit() {
        let before = picture(|x, y| [(x * 20) as f32, (y * 20) as f32, 800.0]);
        let mut lin = picture(|x, y| [(x * 20) as f32, (y * 20) as f32, 800.0]);
        assert!(back(&mut lin, None, None).is_none());
        assert_eq!(lin.data, before.data);
    }

    #[test]
    fn an_even_white_wall_is_left_alone() {
        let mut lin = picture(|_, _| [4600.0, 4600.0, 4500.0]);
        assert!(back(&mut lin, None, None).is_none());
        assert_eq!(px(&lin, 60, 60), [4600.0, 4600.0, 4500.0]);
    }

    #[test]
    fn an_estimate_is_no_evidence_and_shows_no_colour() {
        let mut lin = picture(flames);
        let none = vec![0.0; SIDE * SIDE];
        assert!(back(&mut lin, Some(&none), None).is_none());
        let guessed = [4600.0, 6500.0, 5200.0];
        // a small one comes back, with less of its guessed colour than a measured one
        let spot = |x: usize, y: usize| x / 16 == 3 && y / 16 == 3;
        let tint = |trust: Option<&[f32]>| {
            let mut lin = picture(|x, y| if spot(x, y) { guessed } else { flames(x, y) });
            back(&mut lin, trust, Some(1.0));
            let p = px(&lin, 56, 56);
            assert!(p[1] < 6000.0, "{p:?}");
            p[1] / p[0]
        };
        let trust: Vec<f32> = (0..SIDE * SIDE).map(|i| if spot(i % SIDE, i / SIDE) { 0.0 } else { 1.0 }).collect();
        let (guess, measured) = (tint(Some(&trust)), tint(None));
        assert!(guess < measured - 0.01, "{guess} {measured}");
    }

    /// The slider next to large burnt areas: the automatic holds back there, a value of one's own acts all the same, more
    /// with every step, on everything measured (30.12.2026: at 100 nothing changed in a photo half burnt).
    #[test]
    fn the_slider_acts_beside_large_burnt_areas() {
        let scene = |x: usize, y: usize| if x < 100 { [14000.0, 14000.0, 14000.0] } else { flames(x, y).map(|v| v * 0.8) };
        let trust: Vec<f32> = (0..SIDE * SIDE).map(|i| if i % SIDE < 100 { 0.0 } else { 1.0 }).collect();
        let at = |choice: Option<f32>| {
            let mut lin = picture(scene);
            back(&mut lin, Some(&trust), choice);
            lin
        };
        let before = picture(scene);
        let e = measured(&before, Some(&trust));
        assert!(e.strength > 0.1 && e.share < 0.05, "{e:?}");
        assert!(e.peak >= e.top && e.peak < 1.6, "the guess sets no peak: {e:?}");
        let bright: Vec<usize> = (0..SIDE * SIDE).filter(|i| i % SIDE > 110 && before.data[3 * i] > FULL).collect();
        assert!(bright.len() > 100);
        let mut last = before.data.clone();
        for v in 1..=10 {
            let now = at(Some(v as f32 / 10.0)).data;
            assert!(bright.iter().all(|i| now[3 * i] < last[3 * i]), "{v}: every step brings more back");
            last = now;
        }
        // at 100 everything measured is below white, and the burnt area is as white as before
        assert!(bright.iter().all(|i| last[3 * i] <= FULL * 1.01));
        assert!((0..SIDE).all(|y| last[3 * (y * SIDE + 20)] >= FULL * 0.99), "{}", last[60]);
    }

    /// A burnt area whose guessed brightness lies below the brightest measured place stays white at 100 (no grey core),
    /// and what surrounds it gets brighter towards it without a dark rim.
    #[test]
    fn a_burnt_core_stays_white_at_100() {
        const N: usize = 1024;
        let level = |i: usize| {
            let r = ((i % N) as f32 - 512.0).hypot((i / N) as f32 - 512.0);
            FULL * (0.9 - r / 300.0).min(0.5).exp2()
        };
        let data: Vec<f32> = (0..N * N).flat_map(|i| [level(i); 3]).collect();
        let lin = crate::Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: N, height: N, data, detail: None };
        let trust: Vec<f32> = (0..N * N).map(|i| if level(i) >= FULL * 0.499f32.exp2() { 0.0 } else { 1.0 }).collect();
        let e = Evidence { strength: 0.0, top: 1.0, peak: 2.4, share: 0.0 };
        let shown = |core: Option<f32>| {
            let r = Return::for_test(&lin, Some(&trust), &e, core, HighlightReturn::Own(1.0), FULL, FULL * 1.1).unwrap();
            (512..N).map(|x| { let v = level(512 * N + x); r.pixel(x, 512, [v; 3], [v; 3])[1] }).collect::<Vec<f32>>()
        };
        assert!(shown(None)[10] < FULL * 0.7, "grey without the brightness of the guess");
        let v = shown(Some(0.5));
        assert!(v[10] > FULL * 0.98, "{}", v[10]);
        assert!(v.windows(2).all(|p| p[1] <= p[0] * 1.002), "no rim");
        assert!(v[400] < level(512 * N + 912) * 0.9999 || level(512 * N + 912) < FULL * 0.5, "the surroundings come back");
    }

    /// The automatic value set by hand is the automatic picture, and nothing jumps on either side of it.
    #[test]
    fn the_automatic_value_is_the_automatic_picture() {
        let spot = |x: usize, y: usize| x / 16 == 3 && y / 16 == 3;
        let trust: Vec<f32> = (0..SIDE * SIDE).map(|i| if spot(i % SIDE, i / SIDE) { 0.0 } else { 1.0 }).collect();
        let e = measured(&picture(flames), Some(&trust));
        let auto = AUTO_FULL * e.strength * e.share;
        assert!(auto > 0.1 && auto < 0.95 * e.strength, "{e:?}");
        let at = |choice: Option<f32>| {
            let mut lin = picture(flames);
            back(&mut lin, Some(&trust), choice);
            lin.data
        };
        let differs = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| (a / b).log2().abs()).fold(0.0, f32::max);
        let own = at(None);
        assert!(differs(&own, &at(Some(auto))) < 1e-3);
        for step in [-0.01, 0.01] {
            assert!(differs(&own, &at(Some(auto + step))) < 0.05, "{step}");
        }
    }

    #[test]
    fn a_glow_keeps_its_green_and_fire_its_true_hue() {
        // orange: only red is burnt
        let mut lin = picture(|x, _| if x < 64 { [6000.0, 900.0, 40.0] } else { flames(x, 0) });
        back(&mut lin, None, Some(1.0));
        let p = px(&lin, 30, 60);
        assert!(p[0] < 5000.0 && (p[1] - 900.0).abs() < 2.0 && (p[2] - 40.0).abs() < 0.1, "{p:?}");
        // fire: red and green far above white keep more of their true ratio than two separate curves would
        let shoulder = Shoulder::new(1.5);
        let p = shoulder.pixel([11000.0, 7000.0, 500.0], -FULL.log2(), 1.0);
        let apart = [11000.0, 7000.0].map(|v: f32| v * shoulder.ev((v / FULL).log2()).exp2());
        assert!(p[1] / p[0] < apart[1] / apart[0] - 0.05, "{p:?} {apart:?}");
    }

    #[test]
    fn brighter_stays_brighter() {
        for top in [0.02, 0.15, 0.5, 1.0, 1.5, 2.0, 3.0, 4.5] {
            let shoulder = Shoulder::new(top);
            for hue in [[1.0, 1.0, 1.0], [1.0, 0.6, 0.05], [1.0, 0.15, 0.02], [0.8, 1.0, 0.9], [0.3, 0.5, 1.0], [1.0, 0.42, 0.1]] {
                let mut last = 0.0;
                for i in 0..800 {
                    let v = 1000.0 * (i as f32 / 100.0).exp2();
                    let now = crate::tone_eq::brightness(shoulder.pixel(hue.map(|h| h * v), -FULL.log2(), 1.0));
                    assert!(now > last, "top {top}, {hue:?} at {v}: {now} after {last}");
                    last = now;
                }
            }
            assert!((shoulder.ev(top) + top).abs() < 1e-3, "the top lands on white");
            assert!(shoulder.slope <= crate::sh_zones::SH_MAX_FALL + 1e-3, "slope {}", shoulder.slope);
        }
    }

    #[test]
    fn a_guessed_core_is_no_darker_than_the_white_around_it() {
        let sun = |x: usize, y: usize| {
            let r = (x as f32 - 64.0).hypot(y as f32 - 64.0);
            [12000.0 * (-r / 60.0).exp2(); 3]
        };
        let trust: Vec<f32> = (0..SIDE * SIDE).map(|i| if (i % SIDE).abs_diff(64) < 30 && (i / SIDE).abs_diff(64) < 30 { 0.0 } else { 1.0 }).collect();
        let mut lin = picture(sun);
        back(&mut lin, Some(&trust), Some(0.3));
        let shown = |x: usize| px(&lin, x, 64)[1].min(FULL * 1.1);
        assert!((10..64).all(|x| shown(x + 1) >= shown(x) - 1.0), "{:?}", (10..65).map(shown).collect::<Vec<_>>());
    }

    /// Overexposed skin: balls whose core is burnt in all channels and guessed neutral. Brought back, none of them may run
    /// into white more steeply than without.
    #[test]
    fn a_burnt_cheek_keeps_its_soft_run_into_white() {
        const N: usize = 512;
        let burnt = |v: f32| crate::look::smoothstep(0.92, 1.0, v);
        // steepest change of the shown brightness between white and a little below it, away from the rim of the ball
        let steepest = |shown: &dyn Fn(usize, usize) -> f32| {
            let mut most = 0.0f32;
            for y in 1..N - 1 {
                for x in 1..N - 1 {
                    if (x as f32 - 256.0).hypot(y as f32 - 256.0) < 150.0 && shown(x, y) > 0.8 {
                        most = most.max((shown(x + 1, y) - shown(x - 1, y)).hypot(shown(x, y + 1) - shown(x, y - 1)));
                    }
                }
            }
            most
        };
        for tone in [[1.0, 0.66, 0.50], [1.0, 0.56, 0.36], [1.0, 0.50, 0.30f32]] {
            for light in [1.15, 1.3, 1.6f32] {
                let ball = |i: usize| {
                    let (x, y) = ((i % N) as f32 - 256.0, (i / N) as f32 - 256.0);
                    light * (1.0 - (x * x + y * y) / (230.0 * 230.0)).max(0.0).sqrt()
                };
                let data = (0..N * N).flat_map(|i| {
                    let (v, core) = (ball(i), burnt(ball(i)));
                    tone.map(|t| 900.0 + FULL * 2.2 * v * (t + (1.0 - t) * core))
                }).collect();
                let lin = crate::Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: N, height: N, data, detail: None };
                let trust: Vec<f32> = (0..N * N).map(|i| 1.0 - burnt(ball(i))).collect();
                let at = |x: usize, y: usize| -> [f32; 3] { std::array::from_fn(|c| lin.data[3 * (y * N + x) + c]) };
                let seen = |p: [f32; 3]| p.iter().map(|v| (v / FULL).min(1.0).powf(1.0 / 2.2)).sum::<f32>() / 3.0;
                let before = steepest(&|x, y| seen(at(x, y)));
                let e = Evidence { strength: 0.7, top: 1.1, peak: 1.3, share: 0.2 };
                let r = Return::for_test(&lin, Some(&trust), &e, None, HighlightReturn::Auto, FULL, FULL * 1.1).expect("something to do");
                let after = steepest(&|x, y| seen(r.pixel(x, y, at(x, y), at(x, y))));
                assert!(after <= before * 1.02, "{tone:?} at {light}: {after} instead of {before}");
            }
        }
    }

    #[test]
    fn small_changes_move_the_strength_little() {
        let at = |gain: f32| {
            let e = measured(&picture(|x, y| flames(x, y).map(|v| v * gain * 0.45)), None);
            e.strength * e.top
        };
        let mut last = at(0.8);
        for i in 1..60 {
            let now = at(0.8 * (i as f32 / 50.0).exp2());
            assert!((now - last).abs() < 0.05, "step {i}: {last} -> {now}");
            last = now;
        }
        assert!(last > 0.5, "fire counts: {last}");
    }

    #[test]
    fn the_slider_has_a_top_without_evidence() {
        let wall = measured(&picture(|_, _| [5200.0, 5200.0, 5200.0]), None);
        assert!(wall.strength < 0.3 && (wall.top - (5200.0 / WHITE).log2()).abs() < 0.02, "{wall:?}");
        let dark = measured(&picture(|_, _| [900.0, 450.0, 450.0]), None);
        assert!(dark.strength == 0.0 && (dark.top + 2.0).abs() < 0.01, "{dark:?}");
    }

    #[test]
    fn grey_goes_down_and_stays_in_order() {
        let mut last = 0.0;
        let shoulder = Shoulder::new(1.2);
        for i in 0..500 {
            let l = 1000.0 * (i as f32 / 100.0).exp2();
            let now = shoulder.pixel([l; 3], -FULL.log2(), 1.0)[0];
            assert!(now > last && now <= l);
            last = now;
        }
    }
}
