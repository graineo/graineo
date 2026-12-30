//! The reconstructed highlights in a picture of the own pipeline ([`Lights`]): the fast preview, and the full picture where
//! Sigma's base is not used. There is no second reconstruction: Merrill calls the one of the exact base on the reduced layers
//! ([`crate::merrill_highlights::rebuild`], with their scale), Quattro takes the finished one of the photo
//! ([`crate::quattro_highlights::Rescue`]) at the picture's scale. Only what goes in and out differs: the own pipeline
//! holds layers before the white balance, relative to the sensor's saturation, the exact one white-balanced counts.

use rayon::prelude::*;
use std::path::Path;

use crate::highlight_return::{measure_first, Carried};
use crate::{Calibration, Linear, RawImage};

/// Layer values of the own pipeline → white-balanced counts of the exact one, as shot.
fn counts_per_unit(cal: &Calibration) -> [f32; 3] {
    std::array::from_fn(|c| (cal.count_scale * cal.wb_gain[c] * cal.saturation) as f32)
}

/// Per pixel of the picture `each` of the clipped layers (bit c = layer c) of its `factor × factor` sensor pixels, read from
/// the full sensor values; `None`: nothing clipped by the calibration.
fn blocks(raw: &RawImage, cal: &Calibration, factor: usize, each: impl Fn(&mut u8, u8) + Sync) -> Option<Vec<u8>> {
    let clip = crate::raw_clip(cal)?.map(|c| c.ceil() as u16);
    let [x0, y0, x1, y1] = cal.active;
    let (w, h) = ((x1 - x0 + 1) / factor, (y1 - y0 + 1) / factor);
    let mut out = vec![0u8; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for sy in y0 + y * factor..y0 + (y + 1) * factor {
            let line: [&[u16]; 3] = std::array::from_fn(|c| &raw.planes[c][sy * raw.columns + x0..][..w * factor]);
            for (x, o) in row.iter_mut().enumerate() {
                for i in x * factor..(x + 1) * factor {
                    each(o, (0..3).fold(0, |m, c| m | u8::from(line[c][i] >= clip[c]) << c));
                }
            }
        }
    });
    Some(out)
}

/// Marks of the layers of the picture whose pixels hold a clipped sample; `None`: nothing clipped.
fn marks(raw: &RawImage, cal: &Calibration, factor: usize) -> Option<Vec<u8>> {
    blocks(raw, cal, factor, |o, m| *o |= m).filter(|m| m.par_iter().any(|m| *m != 0))
}

/// Trust in the colour for [`crate::highlight_return`]: the share of a pixel of the picture the sensor measured.
fn trust(raw: &RawImage, cal: &Calibration, factor: usize, marks: &[u8]) -> Option<Vec<f32>> {
    let clipped = blocks(raw, cal, factor, |o, m| *o = o.saturating_add(u8::from(m != 0)))?;
    let all = ((factor * factor) as f32).min(255.0);
    Some(clipped.iter().zip(marks).map(|(n, m)| if *m == 0 { 1.0 } else { 1.0 - f32::from(*n) / all }).collect())
}

fn times(m: &[f32; 9], v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|r| m[3 * r] * v[0] + m[3 * r + 1] * v[1] + m[3 * r + 2] * v[2])
}

/// What the reconstruction changes in the picture of a photo reduced by some factor, computed once: the picture is prepared
/// again for every step of the noise sliders.
pub(crate) struct Lights {
    size: [usize; 2],
    /// pixels that differ from the measured layers, and their values
    changed: Vec<(u32, [f32; 3])>,
}

impl Lights {
    /// For the layers `lin` of the photo at `path`, reduced by `factor`. `rescue`: the finished reconstruction of a Quattro.
    /// Measures the photo for the return of too bright highlights on the way, if nobody has yet.
    pub(crate) fn of(lin: &Linear, path: &Path, raw: &RawImage, cal: &Calibration, factor: usize, rescue: Option<&crate::quattro_highlights::Rescue>) -> Self {
        let changed = if cal.is_quattro() { quattro(lin, path, cal, factor, rescue) } else { merrill(lin, path, raw, cal, factor) };
        Self { size: [lin.width, lin.height], changed }
    }

    /// Puts them into `lin`, the picture they were computed for.
    pub(crate) fn put(&self, lin: &mut Linear, path: &Path) {
        if self.changed.is_empty() || self.size != [lin.width, lin.height] {
            return;
        }
        for (i, v) in &self.changed {
            lin.data[3 * *i as usize..][..3].copy_from_slice(v);
        }
        lin.highlights = Some(Carried::of_own(path, None, self.size, false).rescued());
    }
}

/// The pixels of `lin` for which `now(i, layers)` gives other values.
fn changes(lin: &Linear, now: impl Fn(usize, [f32; 3]) -> Option<[f32; 3]> + Sync) -> Vec<(u32, [f32; 3])> {
    lin.data.par_chunks_exact(3).enumerate().filter_map(|(i, p)| Some((i as u32, now(i, [p[0], p[1], p[2]])?))).collect()
}

fn merrill(lin: &Linear, path: &Path, raw: &RawImage, cal: &Calibration, factor: usize) -> Vec<(u32, [f32; 3])> {
    let per_unit = counts_per_unit(cal);
    let marks = marks(raw, cal, factor).filter(|_| crate::highlight_rebuild::enabled_merrill());
    let to_counts = |mut l: Linear| {
        l.data.par_chunks_mut(3).for_each(|p| (0..3).for_each(|c| p[c] *= per_unit[c]));
        l
    };
    let mut clock = crate::quattro_hi::Clock::start();
    let rebuilt = marks.and_then(|marks| {
        // the layers as measured, not lifted to saturation
        let mut counts = to_counts(crate::linearize_measured(raw, cal, factor));
        let (w, h) = (counts.width, counts.height);
        let marks = crate::merrill_highlights::rebuild(&mut counts.data, [3 * w, 0], [w, h], factor, marks, 0.0, |_, _| false)?;
        Some((counts, marks))
    });
    let changed = rebuilt.as_ref().map_or_else(Vec::new, |(counts, _)| {
        changes(lin, |i, was| {
            let v: [f32; 3] = std::array::from_fn(|c| counts.data[3 * i + c] / per_unit[c]);
            // back from counts, an untouched value differs in its last digit
            (0..3).any(|c| (v[c] - was[c]).abs() > 1e-5 * was[c].abs().max(1e-3)).then_some(v)
        })
    });
    clock.lap("preview highlights: rebuilt");
    let m = cal.cam_to_srgb(None, None).to_f32();
    measure_first(path, cal, factor, || {
        let (mut counts, marks) = match rebuilt {
            Some((c, m)) => (c, Some(m)),
            None => (to_counts(lin.clone()), None),
        };
        counts.data.par_chunks_mut(3).for_each(|p| p.copy_from_slice(&times(&m, [p[0], p[1], p[2]])));
        (counts, marks.and_then(|m| trust(raw, cal, factor, &m)))
    });
    clock.lap("preview highlights: measured");
    changed
}

fn quattro(lin: &Linear, path: &Path, cal: &Calibration, factor: usize, rescue: Option<&crate::quattro_highlights::Rescue>) -> Vec<(u32, [f32; 3])> {
    let to_rgb = cal.cam_to_srgb(None, None);
    let Some(back) = to_rgb.inverse() else { return Vec::new() };
    let (m, back) = (to_rgb.to_f32(), back.to_f32());
    let per_unit = counts_per_unit(cal);
    let bin = cal.binning * factor;
    let count = |p: [f32; 3]| times(&m, std::array::from_fn(|c| p[c] * per_unit[c]));
    let counts = || {
        let mut l = lin.clone();
        l.data.par_chunks_mut(3).for_each(|p| p.copy_from_slice(&count([p[0], p[1], p[2]])));
        if let Some(r) = rescue {
            r.apply(&mut l.data, l.width, l.height, bin, crate::quattro::finished_colour(cal, None, false));
        }
        l
    };
    let mut clock = crate::quattro_hi::Clock::start();
    let done = rescue.map(|_| counts());
    let changed = done.as_ref().map_or_else(Vec::new, |l| {
        changes(lin, |i, was| {
            let v = [l.data[3 * i], l.data[3 * i + 1], l.data[3 * i + 2]];
            (v != count(was)).then(|| {
                let v = times(&back, v);
                std::array::from_fn(|c| v[c] / per_unit[c])
            })
        })
    });
    clock.lap("preview highlights: reconstructed");
    measure_first(path, cal, factor, || (done.unwrap_or_else(counts), rescue.map(|r| r.trust(lin.width, lin.height, bin))));
    clock.lap("preview highlights: measured");
    changed
}
