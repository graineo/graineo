//! Input frames: the normalised mosaic of each RAW (black level per pattern position subtracted, divided by white),
//! saturation per channel from the data, and a half-resolution luma proxy for alignment and exposure measurement.

use crate::img::Img;
use crate::Error;
use raw::{RawFile, Sensor};
use rayon::prelude::*;
use std::path::{Path, PathBuf};

/// One loaded frame of the bracket.
#[derive(Clone)]
pub struct Frame {
    pub path: PathBuf,
    pub info: raw::Info,
    /// normalised mosaic (full sensor, `info.width × info.height`); taken while merging at full resolution
    pub mosaic: Vec<f32>,
    /// 6×6 colour pattern relative to the sensor origin
    pub pattern: [[u8; 6]; 6],
    pub w: usize,
    pub h: usize,
    /// exposure from EXIF, `t · ISO/100 / N²` (relative units)
    pub exif: Option<f64>,
    /// proxy block size (Bayer 2, X-Trans 3)
    pub pf: usize,
    /// mean green per proxy block (normalised units, before white balance)
    pub g: Img,
    /// per proxy block: maximum over the block of value / clip of its channel
    pub mx: Img,
    /// clip level per channel (normalised units)
    pub clip: [f32; 3],
    /// Foveon (three stacked layers, no mosaic): the linear value of every layer at every pixel (black subtracted,
    /// normalised to the saturation count). Then `mosaic` holds the mean of the three layers (for the noise model) and
    /// the pattern is "all green"; the merge uses these planes instead of a demosaic.
    pub planar: Option<Vec<[f32; 3]>>,
}

impl Frame {
    #[inline]
    pub fn color_at(&self, x: usize, y: usize) -> usize {
        self.pattern[y % 6][x % 6] as usize
    }
}

/// Relative exposure from EXIF: `t · ISO/100 / N²`; a missing aperture (manual lenses) counts as f/1. That is only
/// comparable within a bracket whose frames all have or all lack the aperture: see [`harmonize_exif`].
pub fn exif_exposure(i: &raw::Info) -> Option<f64> {
    exif_exposure_with(i, true)
}

/// [`exif_exposure`]; without `use_aperture` the aperture is left out (`t · ISO/100`).
pub fn exif_exposure_with(i: &raw::Info, use_aperture: bool) -> Option<f64> {
    let t = i.exif.exposure_time.filter(|t| *t > 0.0)? as f64;
    let iso = i.exif.iso.filter(|v| *v > 0).unwrap_or(100) as f64;
    let n = if use_aperture { known_aperture(i).unwrap_or(1.0) } else { 1.0 };
    Some(t * iso / 100.0 / (n * n))
}

fn known_aperture(i: &raw::Info) -> Option<f64> {
    i.exif.aperture.map(|a| a as f64).filter(|a| *a > 0.0)
}

/// Make the EXIF exposures of one bracket comparable: when only some of its frames carry an aperture (a contact
/// that failed for single shots, an adapter), the others would count as f/1 and be off by N². Then the aperture is
/// left out for all frames, as for a manual lens. Returns whether that happened.
pub fn harmonize_exif(frames: &mut [Frame]) -> bool {
    let with = frames.iter().filter(|f| known_aperture(&f.info).is_some()).count();
    if with == 0 || with == frames.len() {
        return false;
    }
    for f in frames {
        f.exif = exif_exposure_with(&f.info, false);
    }
    true
}

/// Share of the white from which a sample counts as clipped.
const NOMINAL: f32 = 0.97;

/// Clip level per channel: the per-channel maximum of the mosaic counts as saturation when at least 1/10 000 of that
/// channel's samples lie within 1 % below it (a pile-up at the top, idea from HDRMerge), ×0.97; otherwise the nominal
/// white (0.97).
pub fn clip_levels(norm: &[f32], w: usize, color_at: &(dyn Fn(usize, usize) -> usize + Sync)) -> [f32; 3] {
    let tops: [f32; 3] = norm
        .par_chunks(w)
        .enumerate()
        .map(|(y, row)| {
            let mut t = [0f32; 3];
            for (x, v) in row.iter().enumerate() {
                let c = color_at(x, y);
                t[c] = t[c].max(*v);
            }
            t
        })
        .reduce(|| [0.0; 3], |a, b| [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])]);
    let cnt: [usize; 6] = norm
        .par_chunks(w)
        .enumerate()
        .map(|(y, row)| {
            let mut n = [0usize; 6];
            for (x, v) in row.iter().enumerate() {
                let c = color_at(x, y);
                n[c + 3] += 1;
                if *v >= 0.99 * tops[c] {
                    n[c] += 1;
                }
            }
            n
        })
        .reduce(|| [0; 6], |a, b| std::array::from_fn(|i| a[i] + b[i]));
    std::array::from_fn(|c| if cnt[c] * 10000 >= cnt[c + 3] && tops[c] > 0.3 { NOMINAL * tops[c].min(1.0) } else { NOMINAL })
}

/// The frame with the clip levels that a pile-up proves: [`clip_levels`] also takes the top of a bright, even area out of
/// focus for one, whose green is then lifted as if it were blown. Here the samples within 1 % below the maximum have to
/// lie [`PILE_JUMP`] times closer together than those in the 2 % below, otherwise the nominal white counts. (Exposure
/// brackets keep the plain rule: their results stay the same to the bit.)
pub fn proven_clip(f: Frame) -> Frame {
    if f.planar.is_some() || f.clip == [NOMINAL; 3] {
        return f;
    }
    let near = f
        .mosaic
        .par_chunks(f.w)
        .enumerate()
        .map(|(y, row)| {
            let mut n = [[0usize; 2]; 3];
            for (x, v) in row.iter().enumerate() {
                let c = f.color_at(x, y);
                let top = f.clip[c] / NOMINAL;
                if *v >= 0.97 * top {
                    n[c][(*v >= 0.99 * top) as usize] += 1;
                }
            }
            n
        })
        .reduce(|| [[0; 2]; 3], |a, b| std::array::from_fn(|c| std::array::from_fn(|k| a[c][k] + b[c][k])));
    let clip = std::array::from_fn(|c| if near[c][1] as f32 >= PILE_JUMP * near[c][0] as f32 / 2.0 { f.clip[c] } else { NOMINAL });
    if clip == f.clip { f } else { with_clip(f.path, f.info, f.mosaic, f.pattern, clip) }
}

/// Load one RAW frame. Only mosaic sensors (Bayer, X-Trans) are supported; other files fail with a clear error.
pub fn load(path: &Path) -> Result<Frame, Error> {
    of_file(path, &open(path)?)
}

/// The file `path`, decoded, when it has a mosaic.
pub fn open(path: &Path) -> Result<RawFile, Error> {
    let f = RawFile::open(path).map_err(|e| match e {
        raw::Error::Unsupported(why) => Error::Unsupported { path: path.to_path_buf(), why },
        e => Error::Read { path: path.to_path_buf(), why: e.to_string() },
    })?;
    if f.info.fuji_rotated || !matches!(f.info.sensor, Sensor::Bayer | Sensor::XTrans) {
        return Err(Error::Unsupported { path: path.to_path_buf(), why: "no Bayer or X-Trans mosaic".into() });
    }
    Ok(f)
}

/// The frame of a decoded file.
pub fn of_file(path: &Path, f: &RawFile) -> Result<Frame, Error> {
    let (norm, pattern) = f.mosaic_normalized().map_err(|e| Error::Read { path: path.to_path_buf(), why: e.to_string() })?;
    Ok(from_mosaic(path.to_path_buf(), f.info.clone(), norm, pattern))
}

/// Build a frame from an already normalised mosaic (tests, synthetic brackets).
pub fn from_mosaic(path: PathBuf, info: raw::Info, norm: Vec<f32>, pattern: [[u8; 6]; 6]) -> Frame {
    let clip = clip_levels(&norm, info.width, &|x, y| pattern[y % 6][x % 6] as usize);
    with_clip(path, info, norm, pattern, clip)
}

fn with_clip(path: PathBuf, info: raw::Info, norm: Vec<f32>, pattern: [[u8; 6]; 6], clip: [f32; 3]) -> Frame {
    let (w, h) = (info.width, info.height);
    let pf = if info.sensor == Sensor::XTrans { 3 } else { 2 };
    let col = |x: usize, y: usize| pattern[y % 6][x % 6] as usize;
    let (pw, ph) = (w / pf, h / pf);
    let mut g = vec![0f32; pw * ph];
    let mut mx = vec![0f32; pw * ph];
    g.par_chunks_mut(pw.max(1)).zip(mx.par_chunks_mut(pw.max(1))).enumerate().for_each(|(y, (gr, mr))| {
        for x in 0..pw {
            let (mut s, mut n, mut m) = (0f32, 0f32, 0f32);
            for dy in 0..pf {
                for dx in 0..pf {
                    let (xx, yy) = (pf * x + dx, pf * y + dy);
                    let v = norm[yy * w + xx];
                    let c = col(xx, yy);
                    m = m.max(v / clip[c]);
                    if c == 1 {
                        s += v;
                        n += 1.0;
                    }
                }
            }
            gr[x] = s / n.max(1.0);
            mr[x] = m;
        }
    });
    let exif = exif_exposure(&info);
    Frame { path, info, mosaic: norm, pattern, w, h, exif, pf, g: Img { w: pw, h: ph, p: g }, mx: Img { w: pw, h: ph, p: mx }, clip, planar: None }
}

/// Lower edge of the top band of [`planar_clip`] (up to the top itself), relative to the top: the pile-up of a clipped
/// layer lies within it (Merrill: about 0.3 % wide).
pub const PILE_BAND: f32 = 0.995;
/// Lower edge of the reference band below the top band, relative to the top.
pub const PILE_BELOW: f32 = 0.975;
/// Smallest ratio of the sample density (per unit of value) of the top band to the one of the reference band that
/// counts as a pile-up. A distribution that does not clip thins out towards its 99.99 % value or at most stays flat
/// (a brightness ramp): measured 0.02 to 1.3 on the smooth tails of the Merrill brackets DP2M5547–5558, the Quattro,
/// Merrill and DP1s test files; the clipped layers of the same files measure 4 to several thousand.
pub const PILE_JUMP: f32 = 2.0;
/// Smallest share of a frame's samples in the top band that counts as a pile-up (0.02 %, twice the share above the
/// candidate itself).
pub const PILE_SHARE: f32 = 1.0 / 5000.0;

/// What [`planar_clip`] measured for one layer: the 99.99 % value of the brightest frame (`top`) and, of the frame
/// with the clearest pile-up, the share of its samples in the top band and the density ratio top band / reference
/// band (`jump`). `level` is the clip level that follows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipProbe {
    pub top: f32,
    pub share: f32,
    pub jump: f32,
    pub level: f32,
}

/// Clip level per layer of a Foveon bracket, shared by all its frames: [`planar_clip_probe`] without the details.
pub fn planar_clip(planes: &[&[[f32; 3]]]) -> [f32; 3] {
    planar_clip_probe(planes).map(|p| p.level)
}

/// Clip level per layer of a Foveon bracket, shared by all its frames: a layer can saturate below the nominal count
/// (a ceiling of the raw data, e.g. a soft pile-up near 0.99 in the lower Merrill layers), the same in every frame.
/// The candidate is the 99.99 % value of the brightest frames (any frame that clips shows it). It counts as clip only
/// when a frame piles up there: at least [`PILE_SHARE`] of its samples lie in the top band (from [`PILE_BAND`] of the
/// candidate up to the candidate) and their density per unit of value is at least [`PILE_JUMP`] times the one in the band below it
/// (from [`PILE_BELOW`] up) – a step in the histogram, not the smooth thinning-out of every distribution that does not
/// clip. Then the clip is 0.97 of the candidate; otherwise the nominal 0.97.
pub fn planar_clip_probe(planes: &[&[[f32; 3]]]) -> [ClipProbe; 3] {
    std::array::from_fn(|c| {
        let sorted: Vec<Vec<f32>> = planes
            .iter()
            .filter(|pl| !pl.is_empty())
            .map(|pl| {
                let mut v: Vec<f32> = pl.iter().step_by(7).map(|p| p[c]).collect();
                v.sort_by(|a, b| a.total_cmp(b));
                v
            })
            .collect();
        let top = sorted.iter().map(|v| v[((v.len() - 1) as f64 * 0.9999) as usize]).fold(0f32, f32::max);
        let mut probe = ClipProbe { top, share: 0.0, jump: 0.0, level: 0.97 };
        if !(top > 0.0 && top.is_finite()) {
            return probe;
        }
        for v in &sorted {
            let n = v.len() as f32;
            let (lo, mid, hi) = (v.partition_point(|x| *x < PILE_BELOW * top), v.partition_point(|x| *x < PILE_BAND * top), v.partition_point(|x| *x <= top));
            let (upper, below) = ((hi - mid) as f32 / n, (mid - lo) as f32 / n);
            let jump = (upper / (1.0 - PILE_BAND)) / (below / (PILE_BAND - PILE_BELOW)).max(1e-9);
            if upper >= PILE_SHARE && jump > probe.jump || probe.share < PILE_SHARE && upper > probe.share {
                (probe.share, probe.jump) = (upper, jump);
            }
        }
        if top > 0.3 && probe.share >= PILE_SHARE && probe.jump >= PILE_JUMP {
            probe.level = 0.97 * top;
        }
        probe
    })
}

/// Build a frame from three full-resolution layers (Foveon): `rgb` is `w × h` pixels of linear layer values (black
/// subtracted, 1.0 = nominal saturation count); `clip` the clip level per layer ([`planar_clip`] of the bracket).
/// The proxies use the mean of the layers.
pub fn from_planar(path: PathBuf, info: raw::Info, rgb: Vec<[f32; 3]>, w: usize, h: usize, clip: [f32; 3]) -> Frame {
    let pattern = [[1u8; 6]; 6];
    let mean: Vec<f32> = rgb.par_iter().map(|p| (p[0] + p[1] + p[2]) / 3.0).collect();
    let pf = 2;
    let (pw, ph) = (w / pf, h / pf);
    let mut g = vec![0f32; pw * ph];
    let mut mx = vec![0f32; pw * ph];
    g.par_chunks_mut(pw.max(1)).zip(mx.par_chunks_mut(pw.max(1))).enumerate().for_each(|(y, (gr, mr))| {
        for x in 0..pw {
            let (mut s, mut m) = (0f32, 0f32);
            for dy in 0..pf {
                for dx in 0..pf {
                    let i = (pf * y + dy) * w + pf * x + dx;
                    s += mean[i];
                    let p = rgb[i];
                    m = m.max((p[0] / clip[0]).max(p[1] / clip[1]).max(p[2] / clip[2]));
                }
            }
            gr[x] = s / (pf * pf) as f32;
            mr[x] = m;
        }
    });
    let exif = exif_exposure(&info);
    Frame { path, info, mosaic: mean, pattern, w, h, exif, pf, g: Img { w: pw, h: ph, p: g }, mx: Img { w: pw, h: ph, p: mx }, clip, planar: Some(rgb) }
}

/// Check that the frames belong together (same camera, same sensor size and pattern).
pub fn check_compatible(frames: &[Frame]) -> Result<(), Error> {
    let Some(a) = frames.first() else { return Err(Error::TooFewFrames { n: 0, min: 1 }) };
    for f in &frames[1..] {
        if f.info.sensor != a.info.sensor || (f.w, f.h) != (a.w, a.h) || f.pattern != a.pattern || f.info.model != a.info.model {
            return Err(Error::Mismatch { path: f.path.clone() });
        }
    }
    Ok(())
}
