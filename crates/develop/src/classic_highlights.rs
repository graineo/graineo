//! Older Foveon cameras ("Classic"): reconstruction of clipped highlights, on the layers after the sensor correction, in
//! which grey has three equal values. The three layers have the same resolution; which one clips first depends on the
//! light alone.
//!
//! 1. **Marks** ([`Clipped::find`]), from the stored codes: a layer clips at a level of its own that belongs to the camera
//!    model and varies a little from photo to photo, so it is read from the pile-up in the photo where there is one
//!    ([`pile_up`]). Shortly below that level the sensors of some models no longer answer in proportion to the light
//!    ([`Model::onset`]); such samples count as clipped, too.
//! 2. **Estimate**: that of [`crate::quattro_highlights`] with the clip level of every pixel, since the correction of the
//!    vignetting raises the layers differently towards the corners.
//!    One clipped layer stays near its own reading where that is still below the clip level ([`at_most`]), an entirely
//!    clipped area keeps the brightness its lowest layer still tells, and the blur at borders loses its false colour
//!    ([`calm_edges`]).
//! 3. The later steps of the chain work with limited codes: light beyond the clip level is drawn together
//!    ([`within_range`]).
//!
//! Where this runs, the fade into grey ([`crate::classic_new::dcraw::highlights_gray`]) does not. Measured samples stay
//! as they are.

use crate::classic_new::Meta;
use crate::classic_new::calibration::{Camera, model};
use crate::classic_new::correction::Scale;
use crate::quattro_highlights::{Doubt, Least, between, estimate, softened, without_specks};
use rayon::prelude::*;

/// Counted up when the same photo gives another reconstruction (part of the key of the disk cache).
pub(crate) const REVISION: u32 = 3;

/// What is known of the sensor of a camera model.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Model {
    /// stored codes at which the layers clip (bottom, middle, top)
    clip: [f32; 3],
    /// share of the clip level up to which each layer answers in proportion to the light
    onset: [f32; 3],
    /// highest share of [`Self::clip`] at which a layer can clip: more where the dark signal of a long exposure counts
    highest: f32,
    /// the middle layer clips clearly below the two others in a warm light, which makes the estimate pink ([`warm_middle`])
    warm: bool,
}

/// Sensitivity from which on the later steps work differently ([`crate::classic_new::chain`]); not checked there.
const BELOW_ISO: f64 = 400.0;
/// Share of the clip level up to which a sensor answers in proportion where it is the photodiode that is full, not the
/// range of the stored codes.
const FULL_WELL: f32 = 0.86;
/// Share of [`Model::clip`] below which a pile-up is another level: the sensor was read with less gain, and the
/// photodiodes are full before the codes end.
const LOWER: f32 = 0.95;
/// Range (share of [`Model::clip`]) in which a pile-up is looked for: the lowest, the highest, and the highest for a sensor
/// whose dark signal adds a lot to the levels in exposures of many seconds.
const LOWEST: f32 = 0.7;
const HIGHEST: f32 = 1.1;
const HIGHEST_DARK: f32 = 1.55;
/// Least share of the way (logarithm) from the top layer to the bottom one at which the middle layer lies in a warm light.
const WARM: f32 = 0.6;
/// Distance of these two layers (logarithm) from which on that share counts fully; less for paler light.
const WARM_FROM: f32 = 0.15;
/// Fewest samples of a pile-up, and how far it must exceed the levels below it.
const PILE: usize = 60;
const PILE_OVER: f32 = 3.0;
/// Fewest clipped pixels worth a reconstruction.
const FEWEST: usize = 12;
/// A corrected sample below this share of its clip level was replaced as defective: no mark.
const REPLACED: f32 = 0.85;
/// Brightness (share of the clip level) from which single pixels of another colour are taken out.
const SPECKS: f32 = 0.6;
/// Half the width (pixels) up to which a structure before a clipped area is thin ([`calm_edges`]), and the difference
/// (logarithm) to the colour of that area up to which it has none of its own, and from which on it does.
const THIN: usize = 2;
const OWN: (f32, f32) = (0.3, 0.6);
/// Reach (pixels) of the rim of clipped areas, the brightness (share of the clip level) from which it counts and at which
/// it counts fully, and the share of its brightness of something much darker beside it (fully up to, not at all from).
const FRINGE: usize = 3;
const RIM_FROM: (f32, f32) = (0.1, 0.3);
const DARKER: (f32, f32) = (0.15, 0.35);
/// For the limit of the light that a reading allows ([`at_most`]).
const EARLIER: f32 = 0.1;
const ERROR: f32 = 1.05;
const SATURATED: f32 = 0.97;
/// Highest code the later steps keep, and the least room above the clip level.
const CEILING: f32 = 23000.0;
const LEAST_ROOM: f32 = 1.08;

/// Are the highlights of this camera (name as in the file or in the library) reconstructed at this sensitivity?
pub(crate) fn released(name: &str, iso: f64) -> bool {
    iso < BELOW_ISO && sensor(name).is_some()
}

/// The sensor of the camera, if its highlights are reconstructed: those whose clip levels are known and whose photos were
/// checked. Left out: DP1x and DP2s (no photos), SD10 (rims of lamps and windows get a tint).
fn sensor(name: &str) -> Option<Model> {
    let m = model(name)?;
    let exactly = |n: &str| name.trim().to_ascii_uppercase().ends_with(n);
    match m.class {
        Camera::Dp2 if m.is_dp2 => Some(Model {
            clip: [2282.0, 2316.0, 2380.0],
            onset: [0.82; 3],
            highest: HIGHEST,
            warm: false,
        }),
        Camera::Dp2 if exactly("DP2X") => Some(Model {
            clip: [3565.0, 3558.0, 3562.0],
            onset: [0.85; 3],
            highest: HIGHEST,
            warm: false,
        }),
        Camera::Sd15 => Some(Model {
            clip: [3567.0, 3558.0, 3561.0],
            onset: [0.93; 3],
            highest: HIGHEST,
            warm: false,
        }),
        Camera::Dp1 if exactly("DP1S") => Some(Model {
            clip: [2230.0, 2140.0, 2150.0],
            onset: [FULL_WELL; 3],
            highest: HIGHEST,
            warm: false,
        }),
        Camera::Dp1 if exactly("DP1") => Some(Model {
            clip: [2180.0, 2100.0, 2105.0],
            onset: [FULL_WELL; 3],
            highest: HIGHEST,
            warm: false,
        }),
        // a layer that is full alone reads less than one with full neighbours, the top one most of all
        Camera::Sd14 => Some(Model {
            clip: [7110.0, 7160.0, 7160.0],
            onset: [0.84, 0.86, 0.80],
            highest: HIGHEST_DARK,
            warm: true,
        }),
        Camera::Sd9 => Some(Model {
            clip: [10800.0, 10600.0, 10050.0],
            onset: [0.75, 0.75, 0.65],
            highest: HIGHEST,
            warm: true,
        }),
        _ => None,
    }
}

/// The clipped samples of a photo.
pub(crate) struct Clipped {
    marks: Vec<u8>,
    /// codes from which the layers count as clipped, before the correction
    from: [i32; 3],
    /// the same after it, per pixel
    least: Vec<[f32; 3]>,
    /// `from` as a share of the clip level
    onset: [f32; 3],
    /// [`Model::warm`]
    warm: bool,
}

impl Clipped {
    /// Marks the clipped samples of the codes `img` before the sensor correction (`scale`: how they follow from the stored
    /// ones). `None`: the highlights of this photo are not reconstructed.
    pub(crate) fn find(img: &[i32], w: usize, h: usize, m: &Meta, scale: Scale, iso: f64) -> Option<Clipped> {
        let name = m.props.get("CAMMODEL")?;
        if !crate::highlight_rebuild::enabled_classic() || !released(name, iso) {
            return None;
        }
        let sensor = sensor(name)?;
        let expected: [f32; 3] = std::array::from_fn(|c| ((f64::from(sensor.clip[c]) - f64::from(scale.dark[c])) * scale.factor) as f32);
        let levels: [Option<f32>; 3] = std::array::from_fn(|c| pile_up(img, c, expected[c], sensor.highest));
        // the gain is the same for the three layers: a lower level seen in one holds for those that show none
        let share = (0..3).filter_map(|c| levels[c].map(|l| l / expected[c])).fold(1.0, f32::min);
        let onset = if share < LOWER { [FULL_WELL; 3] } else { sensor.onset };
        let from: [i32; 3] = std::array::from_fn(|c| (onset[c] * levels[c].unwrap_or(expected[c] * if share < LOWER { share } else { 1.0 })) as i32);
        if crate::highlight_rebuild::debug() {
            eprintln!("Classic highlights: layers clip at {levels:.0?} (expected {expected:.0?}), onset {onset:?}");
        }
        let marks: Vec<u8> = img.par_chunks(3).map(|p| (0..3).map(|c| u8::from(p[c] as i16 as i32 >= from[c]) << c).sum()).collect();
        let some = w >= 8 && h >= 8 && marks.par_iter().filter(|m| **m != 0).count() >= FEWEST;
        Some(Clipped {
            marks: if some { marks } else { Vec::new() },
            from,
            least: Vec::new(),
            onset,
            warm: sensor.warm,
        })
    }

    /// The codes whose value after the correction is asked for ([`Self::corrected`]).
    pub(crate) fn levels(&self) -> Option<[i32; 3]> {
        (!self.marks.is_empty()).then_some(self.from)
    }

    /// Takes over what flat areas of [`Self::levels`] become at every pixel.
    pub(crate) fn corrected(&mut self, least: Vec<[f32; 3]>) {
        self.least = least;
    }

    /// Reconstructs the clipped samples of the corrected layers `img`.
    pub(crate) fn reconstruct(mut self, img: &mut [i32], w: usize, h: usize) {
        if self.marks.is_empty() {
            return;
        }
        let start = sysdirs::clock::Instant::now();
        let _running = crate::highlight_rebuild::Running::start();
        let layers: Vec<[f32; 3]> = img.par_chunks(3).map(|p| [0, 1, 2].map(|c| f32::from(p[c] as i16))).collect();
        self.marks.par_iter_mut().zip(&layers).zip(&self.least).for_each(|((m, p), l)| {
            for c in 0..3 {
                if p[c] < REPLACED * l[c] {
                    *m &= !(1 << c);
                }
            }
        });
        let (marks, least) = (&self.marks, Least::Each(&self.least));
        let (mut out, sure) = estimate(&layers, w, h, marks, least, Doubt::Measured);
        // a single clipped layer must not leave its own reading far behind (with more, the limits would tint the rims)
        let onset = self.onset;
        out.par_iter_mut()
            .zip(&layers)
            .zip(marks)
            .zip(&self.least)
            .filter(|((_, m), _)| m.count_ones() == 1)
            .for_each(|(((p, q), m), l)| {
                let c = m.trailing_zeros() as usize;
                p[c] = p[c].min(q[c] * at_most(q[c] / l[c] * onset[c], onset[c]));
            });
        out.par_iter_mut()
            .zip(marks)
            .zip(&sure)
            .filter(|((_, m), s)| **m != 0 && !**s)
            .for_each(|((p, m), _)| p[1] *= not_magenta(p, *m));
        if self.warm {
            out.par_iter_mut().zip(marks).filter(|(_, m)| **m & 2 != 0 && m.count_ones() >= 2).for_each(|(p, _)| p[1] = p[1].max(warm_middle(p)));
        }
        let white = self.least[h / 2 * w + w / 2];
        let calm = without_specks(&out, w, h, SPECKS * white[0].min(white[1]).min(white[2]));
        out.par_iter_mut().zip(&calm).zip(marks).filter(|(_, m)| **m != 0).for_each(|((p, q), _)| *p = *q);
        drop(calm);
        out = softened(&out, marks, w, h, least);
        // between the onset and the clip level the layers still answer, if less than the light: the lowest one tells the
        // brightness that is left of the drawing in an entirely clipped area
        out.par_iter_mut().zip(&layers).zip(marks).zip(&self.least).filter(|((_, m), _)| **m == 7).for_each(|(((p, q), _), l)| {
            let above = (0..3).map(|c| q[c] / l[c]).fold(f32::MAX, f32::min).max(1.0);
            *p = p.map(|v| v * above);
        });
        let touched = calm_edges(&mut out, marks, least, w, h);
        img.par_chunks_mut(3)
            .zip(&out)
            .zip(marks)
            .zip(&self.least)
            .zip(&touched)
            .filter(|(((_, m), _), t)| **m != 0 || **t)
            .for_each(|((((o, p), _), l), _)| {
                let v = within_range(*p, l[0].max(l[1]).max(l[2]));
                for c in 0..3 {
                    o[c] = v[c].round().clamp(0.0, 32000.0) as i32;
                }
            });
        if crate::highlight_rebuild::debug() {
            let count = |n: u32| marks.par_iter().filter(|m| m.count_ones() == n).count();
            eprintln!(
                "Classic highlights: {} / {} / {} px with one, two, three clipped layers, {:.2?}",
                count(1),
                count(2),
                count(3),
                start.elapsed()
            );
        }
    }
}

/// Level at which layer `c` of the codes piles up, looked for around `expected`; `None` without a pile-up.
fn pile_up(img: &[i32], c: usize, expected: f32, highest: f32) -> Option<f32> {
    let (low, high) = (LOWEST * expected, highest * expected);
    const BINS: usize = 160;
    let step = (high - low) / BINS as f32;
    let count = img
        .par_chunks(3 * 65536)
        .fold(
            || vec![0usize; BINS],
            |mut n, part| {
                for p in part.chunks_exact(3) {
                    let v = f32::from(p[c] as i16);
                    if v >= low && v < high {
                        n[(((v - low) / step) as usize).min(BINS - 1)] += 1;
                    }
                }
                n
            },
        )
        .reduce(|| vec![0; BINS], |a, b| a.iter().zip(&b).map(|(a, b)| a + b).collect());
    // five bins (1¼ % of the level) against as many a little below, and hardly anything above
    let sum = |a: usize, b: usize| count[a.min(BINS)..b.min(BINS)].iter().sum::<usize>();
    let at = (8..BINS - 2).max_by_key(|i| sum(i - 2, i + 3))?;
    let pile = sum(at - 2, at + 3);
    let below = if at >= 17 { sum(at - 17, at - 12) } else { sum(0, 5) };
    let above = sum(at + 9, BINS);
    (pile >= PILE && pile as f32 >= PILE_OVER * below as f32 && above * 20 < pile).then_some(low + (at as f32 + 0.5) * step)
}

/// How many times its reading the light on a layer can be at most that reads the share `read` of the clip level: a
/// sensor that answers less and less from [`EARLIER`] before `onset` on, with [`ERROR`] to spare. No limit close to the
/// clip level.
fn at_most(read: f32, onset: f32) -> f32 {
    if read >= SATURATED {
        return f32::MAX;
    }
    let knee = onset - EARLIER;
    let light = if read <= knee { read } else { knee - (1.0 - knee) * ((1.0 - read) / (1.0 - knee)).ln() };
    ERROR * light / read
}

/// [`between`], but not for magenta, the colour of flowers: the bottom layer highest and the middle one lowest. Violet
/// (the top layer highest) and a warm light with too little of the middle layer come from small errors of the estimate.
fn not_magenta(p: &[f32; 3], mark: u8) -> f32 {
    let [b, m, t] = p.map(|v| v.max(1.0).ln());
    let blue = ((t - b) / 0.1 + 1.0).clamp(0.0, 1.0);
    let warm = ((m - t) / 0.05 + 1.0).clamp(0.0, 1.0);
    between(p, mark).powf(blue.max(warm))
}

/// The least the middle layer of a cell can be that has it and another one clipped, where the bottom layer is higher than
/// the top one: red, orange and yellow light reaches the middle layer clearly more than the top one. With the middle
/// layer clipping first the estimate stays too close to its clip level, and gold and lamps turn pink.
fn warm_middle(p: &[f32; 3]) -> f32 {
    let [b, _, t] = p.map(|v| v.max(1.0).ln());
    if b > t { (t + WARM * ((b - t) / WARM_FROM).min(1.0) * (b - t)).exp() } else { 0.0 }
}

/// Colour from the blur of the lens and of the layers, which is not the same in the three, in two places; it gives way to
/// the colour of the clipped area beside it:
/// - thin structures before a clipped area (wires, the bars of a glass roof), unless they have a clear colour of their own,
/// - the rim of a clipped area before something much darker: its light is that of the area.
///
/// Returns the cells changed.
fn calm_edges(cells: &mut [[f32; 3]], marks: &[u8], least: Least<'_>, w: usize, h: usize) -> Vec<bool> {
    let full: Vec<f32> = marks.par_iter().map(|m| f32::from(u8::from(*m == 7))).collect();
    let near = crate::quattro::max_filter(&full, w, h, FRINGE);
    let wide: Vec<f32> = crate::quattro::max_filter(&full, w, h, THIN).into_iter().map(|v| 1.0 - v).collect();
    let open = crate::quattro::max_filter(&wide, w, h, THIN);
    let logs = |p: &[f32; 3]| p.map(|v| v.max(1.0).ln());
    let part = |v: f32, (from, to): (f32, f32)| ((v - from) / (to - from)).clamp(0.0, 1.0);
    let new: Vec<Option<[f32; 3]>> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            if full[i] > 0.0 || near[i] == 0.0 {
                return None;
            }
            let (q, l) = (logs(&cells[i]), least.at(i));
            let most = |p: &[f32; 3]| p[0].max(p[1]).max(p[2]).max(1.0);
            let (x, y) = (i % w, i / w);
            let mut darkest = f32::MAX;
            for yy in y.saturating_sub(2)..(y + 3).min(h) {
                darkest = cells[yy * w + x.saturating_sub(2)..yy * w + (x + 3).min(w)].iter().map(most).fold(darkest, f32::min);
            }
            let own = most(&cells[i]);
            let rim = part(own / l[0].max(l[1]).max(l[2]), RIM_FROM) * (1.0 - part(darkest / own, DARKER));
            let thin = open[i] == 0.0;
            if !thin && rim == 0.0 {
                return None;
            }
            let (mut sum, mut n) = ([0f32; 3], 0f32);
            for yy in y.saturating_sub(FRINGE)..(y + FRINGE + 1).min(h) {
                for xx in x.saturating_sub(FRINGE)..(x + FRINGE + 1).min(w) {
                    let j = yy * w + xx;
                    if full[j] > 0.0 {
                        let q = logs(&cells[j]);
                        let mean = (q[0] + q[1] + q[2]) / 3.0;
                        sum.iter_mut().zip(q).for_each(|(s, v)| *s += v - mean);
                        n += 1.0;
                    }
                }
            }
            let mean = (q[0] + q[1] + q[2]) / 3.0;
            let to = sum.map(|s| mean + s / n.max(1.0));
            let apart = (0..3).map(|c| (q[c] - to[c]).abs()).fold(0.0, f32::max);
            let k = rim.max(if thin { 1.0 - part(apart, OWN) } else { 0.0 });
            (k > 0.0 && n > 0.0).then(|| std::array::from_fn(|c| (q[c] + k * (to[c] - q[c])).exp()))
        })
        .collect();
    cells.par_iter_mut().zip(&new).for_each(|(p, v)| {
        if let Some(v) = v {
            *p = *v
        }
    });
    new.into_par_iter().map(|v| v.is_some()).collect()
}

/// Draws light above the clip level `white` together, so that it stays within the range of the later steps; the colour
/// stays.
fn within_range(p: [f32; 3], white: f32) -> [f32; 3] {
    let most = p[0].max(p[1]).max(p[2]);
    let room = (CEILING / white).max(LEAST_ROOM) - 1.0;
    let over = most / white - 1.0;
    if over <= 0.0 {
        return p;
    }
    let k = (1.0 + room * (1.0 - (-over / room).exp())) / (1.0 + over);
    p.map(|v| v * k)
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 96;
    const H: usize = 80;

    /// Reconstructs the light `f` (codes; grey = equal layers) that clips at `clip`, times a gain per pixel.
    fn rescued(f: impl Fn(usize, usize) -> [f32; 3], clip: [f32; 3], gain: impl Fn(usize, usize) -> [f32; 3]) -> Vec<i32> {
        let at = |i: usize| (i % W, i / W);
        let raw: Vec<[f32; 3]> = (0..W * H)
            .map(|i| {
                let v = f(at(i).0, at(i).1);
                [0, 1, 2].map(|c| v[c].min(clip[c]))
            })
            .collect();
        let g: Vec<[f32; 3]> = (0..W * H).map(|i| gain(at(i).0, at(i).1)).collect();
        let from = clip.map(|v| 0.95 * v);
        let marks = raw.iter().map(|p| (0..3).map(|c| u8::from(p[c] >= from[c]) << c).sum()).collect();
        let mut img: Vec<i32> = raw.iter().zip(&g).flat_map(|(p, g)| [0, 1, 2].map(|c| (p[c] * g[c]) as i32)).collect();
        let least = g.iter().map(|g| [0, 1, 2].map(|c| from[c] * g[c])).collect();
        Clipped {
            marks,
            from: from.map(|v| v as i32),
            least,
            onset: [0.95; 3],
            warm: false,
        }
        .reconstruct(&mut img, W, H);
        img
    }

    #[test]
    fn one_clipped_layer_follows_the_colour_around_it() {
        let f = |x: usize, _: usize| [1.5, 1.0, 0.6].map(|v| v * (3000.0 + 60.0 * x as f32));
        let img = rescued(f, [9000.0; 3], |_, _| [1.0; 3]);
        for x in [50, 60, 70] {
            let want = f(x, 40);
            for c in 0..3 {
                assert!((img[3 * (40 * W + x) + c] as f32 / want[c]).ln().abs() < 0.12, "{x}: {:?} {want:?}", &img[3 * (40 * W + x)..][..3]);
            }
        }
    }

    #[test]
    fn clipped_white_stays_white_where_the_correction_raises_the_layers_differently() {
        let gain = |x: usize, _: usize| {
            let t = x as f32 / W as f32;
            [1.0 + 0.22 * t, 1.0 + 0.09 * t, 1.0 + 0.03 * t]
        };
        // light that gets grey through the correction, beyond the clip level everywhere
        let f = |x: usize, y: usize| gain(x, y).map(|g| 14000.0 / g);
        let img = rescued(f, [9000.0, 8900.0, 9100.0], gain);
        for (x, y) in [(5, 40), (48, 10), (90, 70)] {
            let p = &img[3 * (y * W + x)..][..3];
            assert!(p.iter().all(|v| (*v as f32 / p[1] as f32).ln().abs() < 0.02), "{x}, {y}: {p:?}");
        }
    }

    #[test]
    fn measured_samples_stay() {
        let f = |x: usize, y: usize| if x < 40 { [20000.0; 3] } else { [5000.0 + 9.0 * y as f32, 4000.0 + 5.0 * x as f32, 4500.0] };
        let img = rescued(f, [9000.0; 3], |_, _| [1.0; 3]);
        for y in 0..H {
            for x in 40..W {
                assert_eq!(img[3 * (y * W + x)..][..3], f(x, y).map(|v| v as i32), "{x}, {y}");
            }
        }
    }

    #[test]
    fn pile_up_is_told_from_a_bright_surface() {
        let noise = |i: usize| ((i * 7919 % 200) as f32 - 100.0) / 100.0;
        // clipped at 3560 with little scatter over a rising brightness
        let clipped: Vec<i32> = (0..60000).flat_map(|i| [((i as f32 / 12.0).min(3560.0) + 8.0 * noise(i)) as i32; 3]).collect();
        let level = pile_up(&clipped, 0, 3400.0, HIGHEST).unwrap();
        assert!((level - 3560.0).abs() < 25.0, "{level}");
        // brightness that ends below the level without piling up
        let rising: Vec<i32> = (0..60000).flat_map(|i| [(i as f32 / 18.0) as i32; 3]).collect();
        assert_eq!(pile_up(&rising, 0, 3400.0, HIGHEST), None);
    }

    #[test]
    fn a_reading_short_of_the_clip_level_limits_the_light() {
        assert!((at_most(0.72, 0.82) - ERROR).abs() < 1e-3);
        let (a, b) = (at_most(0.85, 0.86), at_most(0.95, 0.86));
        assert!(a > ERROR && b > a && b < 1.5, "{a} {b}");
        assert_eq!(at_most(0.98, 0.86), f32::MAX);
    }

    #[test]
    fn drawing_in_an_almost_clipped_area_stays() {
        // all three layers beyond the onset (0.95 of the clip level), a fainter line in it
        let f = |x: usize, _: usize| if (46..50).contains(&x) { [8650.0; 3] } else { [20000.0; 3] };
        let img = rescued(f, [9000.0; 3], |_, _| [1.0; 3]);
        let at = |x: usize| img[3 * (40 * W + x) + 1] as f32;
        assert!(at(48) < 0.98 * at(30), "{} {}", at(48), at(30));
    }

    #[test]
    fn colour_of_dark_things_does_not_run_into_a_white_wall() {
        // a brown window in a clipped white wall
        let f = |x: usize, y: usize| if (40..56).contains(&x) && (30..50).contains(&y) { [4500.0, 2500.0, 1200.0] } else { [16000.0; 3] };
        let img = rescued(f, [9000.0; 3], |_, _| [1.0; 3]);
        for x in [20, 34, 62, 80] {
            let p = &img[3 * (40 * W + x)..][..3];
            assert!((p[0] as f32 / p[2] as f32).ln().abs() < 0.03, "{x}: {p:?}");
        }
    }

    #[test]
    fn white_that_just_clips_does_not_take_a_thin_blue_line_for_its_colour() {
        let f = |x: usize, _: usize| if (48..51).contains(&x) { [2000.0, 3500.0, 8000.0] } else { [8500.0, 8800.0, 8800.0] };
        let img = rescued(f, [9000.0; 3], |_, _| [1.0; 3]);
        for x in [30, 44, 47] {
            let p = &img[3 * (40 * W + x)..][..3];
            assert!((p[2] as f32 / p[0] as f32).ln().abs() < 0.1, "{x}: {p:?}");
        }
    }

    #[test]
    fn only_checked_cameras_below_iso_400() {
        for n in ["SIGMA DP2", "SIGMA DP2X", "SIGMA DP1", "SIGMA DP1S", "SIGMA SD9", "SIGMA SD14", "SIGMA SD15"] {
            assert!(released(n, 100.0) && !released(n, 400.0), "{n}");
        }
        for n in ["SIGMA DP1X", "SIGMA DP2S", "SIGMA SD10", "SIGMA DP1 Merrill", "SIGMA DP2 Merrill", "SIGMA dp2 Quattro"] {
            assert!(!released(n, 100.0), "{n}");
        }
    }

    #[test]
    fn warm_light_reaches_the_middle_layer_more_than_the_top_one() {
        // gold in warm light, estimated with the middle layer at its clip level: pink
        let low = warm_middle(&[4500.0, 3795.0, 3815.0]);
        assert!(low > 4150.0 && low < 4300.0, "{low}");
        // light that is not warm is left alone
        assert_eq!(warm_middle(&[3000.0, 3500.0, 4500.0]), 0.0);
    }

    #[test]
    fn a_long_exposure_raises_the_clip_level() {
        // the top layer of a sensor that clips at 7160, with the dark signal of six seconds
        let img: Vec<i32> = (0..40000).flat_map(|i| [(i as f32 / 4.0).min(8240.0) as i32; 3]).collect();
        // (the bins are half a per cent of the level wide, the pile-up is found within five of them)
        assert!((pile_up(&img, 2, 7160.0, HIGHEST_DARK).unwrap() / 8240.0 - 1.0).abs() < 0.015);
        assert_eq!(pile_up(&img, 2, 7160.0, HIGHEST), None);
    }

    #[test]
    fn light_beyond_the_range_keeps_its_colour() {
        let p = within_range([60000.0, 30000.0, 15000.0], 9000.0);
        assert!(p[0] <= CEILING && (p[0] / p[1] - 2.0).abs() < 1e-3 && (p[1] / p[2] - 2.0).abs() < 1e-3, "{p:?}");
        assert_eq!(within_range([8000.0, 9000.0, 1.0], 9000.0), [8000.0, 9000.0, 1.0]);
    }
}
