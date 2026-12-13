//! Noise profiles per camera and ISO: the single-photo noise estimates ([`crate::noise::estimate_detailed`]) of every
//! photo of one camera and ISO, collected and averaged robustly.
//!
//! One photo's estimate rests on its flattest blocks. On a photo full of fine texture (foliage, fabric, gravel) even
//! those carry detail, the estimate comes out too high and the noise reduction too strong; photos of one series then
//! get different amounts of noise reduction. The noise of a sensor at a given ISO does not depend on the motif, so the
//! estimates of many photos average into a stable profile, which replaces the photo's own estimate where that one is
//! unsure ([`resolve`]).
//!
//! **Storage:** one small JSON file `noise-profiles.json` in the data folder (`GRAINEO_DATA_DIR` in test runs, a temp
//! folder for cargo test programs), not the library: profiles belong to a camera, not a photo; they are needed for
//! photos opened from a folder outside the library and in the `raw` crate, which has no library; they are learned
//! again by themselves if lost, so they need neither the library's backup nor its schema migrations. The browser
//! version keeps them in memory only.
//!
//! **Kinds:** a profile is a list of positive parameters of one kind ([`Kind`]). Bayer/X-Trans store the
//! Poisson-Gaussian line `var = gain·x + read` in raw units (before white balance). Averaging and the ISO
//! interpolation work on every parameter alike (in logarithms), so further kinds – e.g. per-layer parameters of
//! Foveon sensors – only add a variant and their own meaning of the values; file and functions stay as they are.
//! Entries of kinds this version does not know are kept untouched.

use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::noise::{Estimate, NoiseModel};

/// Format of `noise-profiles.json`; a newer file is read but never overwritten.
pub const FORMAT: u32 = 1;
/// File name inside the data folder.
pub const FILE: &str = "noise-profiles.json";
/// Samples kept per camera, kind and ISO (the newest).
const MAX_SAMPLES: usize = 64;
/// A profile is used from this many photos on (and this total confidence).
const MIN_SAMPLES: usize = 3;
const MIN_WEIGHT: f32 = 1.5;
/// Below this confidence the photo's own estimate gives way to the profile.
pub const TRUST: f32 = 0.5;
/// Samples further than this many robust standard deviations (in logarithms) from the median are left out.
const OUTLIER_SIGMAS: f32 = 3.0;

/// What a profile's values mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// Bayer/X-Trans mosaic: `[gain, read]` of `var = gain·x + read` in normalised raw units before white balance.
    Mosaic,
}

/// The camera a profile belongs to: maker, model and the raw mode (e.g. sRAW, Fujifilm DR), which change the
/// normalised units.
pub fn camera_key(info: &crate::Info) -> String {
    let mut k = format!("{} {}", info.maker.trim(), info.model.trim());
    if !info.mode.trim().is_empty() {
        k.push_str(" / ");
        k.push_str(info.mode.trim());
    }
    k
}

/// One photo's contribution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    pub values: Vec<f32>,
    /// confidence of the estimate (0 … 1), its weight in the average
    pub weight: f32,
}

/// All samples of one camera, kind and ISO.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub camera: String,
    /// `Kind` as text, so entries of unknown kinds survive a round trip
    pub kind: String,
    pub iso: u32,
    pub samples: Vec<Sample>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Store {
    pub format: u32,
    pub entries: Vec<Entry>,
}

impl Default for Store {
    fn default() -> Self {
        Self { format: FORMAT, entries: Vec::new() }
    }
}

/// An averaged profile at one ISO.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub values: Vec<f32>,
    /// photos it rests on (after leaving out outliers); for interpolated ISOs the smaller of the two neighbours
    pub samples: usize,
    /// relative spread of the samples (robust, per value the largest), e.g. 0.1 = ±10 %
    pub spread: f32,
}

/// The mosaic profile as a noise model for a white balance (same convention as [`crate::noise::estimate`]).
pub fn mosaic_model(p: &Profile, wb: [f32; 3]) -> Option<NoiseModel> {
    let (g, r) = (*p.values.first()?, *p.values.get(1)?);
    Some(NoiseModel { a: std::array::from_fn(|c| wb[c] * g), b: std::array::from_fn(|c| wb[c] * wb[c] * r) })
}

fn kind_name(k: Kind) -> String {
    serde_json::to_value(k).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

impl Store {
    /// Adds a photo's sample. The same photo gives bit-identical values every time it is opened: then nothing changes
    /// (returns false).
    pub fn record(&mut self, camera: &str, kind: Kind, iso: u32, values: Vec<f32>, weight: f32) -> bool {
        if values.iter().any(|v| !v.is_finite() || *v <= 0.0) || !(weight > 0.0) {
            return false;
        }
        let kind = kind_name(kind);
        let i = match self.entries.iter().position(|e| e.camera == camera && e.kind == kind && e.iso == iso) {
            Some(i) => i,
            None => {
                self.entries.push(Entry { camera: camera.to_string(), kind, iso, samples: Vec::new() });
                self.entries.len() - 1
            }
        };
        let e = &mut self.entries[i];
        if e.samples.iter().any(|s| s.values == values) {
            return false;
        }
        e.samples.push(Sample { values, weight: weight.min(1.0) });
        if e.samples.len() > MAX_SAMPLES {
            e.samples.remove(0);
        }
        true
    }

    /// The robust average at exactly this ISO.
    pub fn at(&self, camera: &str, kind: Kind, iso: u32) -> Option<Profile> {
        let kind = kind_name(kind);
        let e = self.entries.iter().find(|e| e.camera == camera && e.kind == kind && e.iso == iso)?;
        average(&e.samples)
    }

    /// The profile of a camera at an ISO: the average there, or between the nearest measured ISOs below and above,
    /// interpolated in log–log (noise parameters follow powers of the gain: Poisson gain ∝ ISO, read noise in output
    /// units up to ∝ ISO²). Never extrapolated beyond the measured ISOs.
    pub fn lookup(&self, camera: &str, kind: Kind, iso: u32) -> Option<Profile> {
        if let Some(p) = self.at(camera, kind, iso) {
            return Some(p);
        }
        let kn = kind_name(kind);
        let mut isos: Vec<u32> = self.entries.iter().filter(|e| e.camera == camera && e.kind == kn).map(|e| e.iso).filter(|&i| self.at(camera, kind, i).is_some()).collect();
        isos.sort_unstable();
        let lo = isos.iter().rev().find(|&&i| i < iso).copied()?;
        let hi = isos.iter().find(|&&i| i > iso).copied()?;
        let (pl, ph) = (self.at(camera, kind, lo)?, self.at(camera, kind, hi)?);
        if pl.values.len() != ph.values.len() {
            return None;
        }
        let t = ((iso as f32).ln() - (lo as f32).ln()) / ((hi as f32).ln() - (lo as f32).ln());
        let values = pl.values.iter().zip(&ph.values).map(|(a, b)| (a.ln() * (1.0 - t) + b.ln() * t).exp()).collect();
        Some(Profile { values, samples: pl.samples.min(ph.samples), spread: pl.spread.max(ph.spread) })
    }
}

/// Weighted median per value in logarithms; samples further than [`OUTLIER_SIGMAS`] robust deviations away in any
/// value are left out, the rest averaged with their weights. `None` below [`MIN_SAMPLES`]/[`MIN_WEIGHT`].
fn average(samples: &[Sample]) -> Option<Profile> {
    let n = samples.first()?.values.len();
    let s: Vec<&Sample> = samples.iter().filter(|s| s.values.len() == n).collect();
    if s.len() < MIN_SAMPLES {
        return None;
    }
    let logs = |k: usize| -> Vec<(f32, f32)> { s.iter().map(|x| (x.values[k].ln(), x.weight)).collect() };
    let mut keep = vec![true; s.len()];
    let mut scale = vec![0.0f32; n];
    for k in 0..n {
        let l = logs(k);
        let med = weighted_median(&l);
        let mad = weighted_median(&l.iter().map(|(v, w)| ((v - med).abs(), *w)).collect::<Vec<_>>());
        // 1.4826·MAD ≈ σ for a normal distribution; a floor so identical samples do not throw out a 1 % deviation
        let sigma = (1.4826 * mad).max(0.02);
        scale[k] = sigma;
        for (i, (v, _)) in l.iter().enumerate() {
            if (v - med).abs() > OUTLIER_SIGMAS * sigma {
                keep[i] = false;
            }
        }
    }
    let kept: Vec<usize> = (0..s.len()).filter(|&i| keep[i]).collect();
    let weight: f32 = kept.iter().map(|&i| s[i].weight).sum();
    if kept.len() < MIN_SAMPLES || weight < MIN_WEIGHT {
        return None;
    }
    let values = (0..n).map(|k| (kept.iter().map(|&i| s[i].values[k].ln() * s[i].weight).sum::<f32>() / weight).exp()).collect();
    let spread = scale.iter().map(|x| x.exp() - 1.0).fold(0.0, f32::max);
    Some(Profile { values, samples: kept.len(), spread })
}

fn weighted_median(v: &[(f32, f32)]) -> f32 {
    let mut v = v.to_vec();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let half = v.iter().map(|p| p.1).sum::<f32>() / 2.0;
    let mut acc = 0.0;
    for p in &v {
        acc += p.1;
        if acc >= half {
            return p.0;
        }
    }
    v.last().map_or(0.0, |p| p.0)
}

// ---------------------------------------------------------------------------------------------
// The process-wide store and its file

/// Where the profiles are kept: `<app data>/graineo/noise-profiles.json`; test runs `GRAINEO_DATA_DIR/…`, a cargo
/// test program its own temp folder. `None` in the browser (memory only).
pub fn file_path() -> Option<PathBuf> {
    if cfg!(all(target_arch = "wasm32", target_os = "unknown")) {
        return None;
    }
    if let Some(d) = std::env::var_os("GRAINEO_DATA_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(d).join(FILE));
    }
    if let Some(d) = sysdirs::test_program_dir() {
        return Some(d.join(FILE));
    }
    sysdirs::app_data_dir().map(|d| d.join(sysdirs::APP).join(FILE))
}

/// Reads a store file. A damaged file counts as empty (profiles are learned again); `writable` is false for a file
/// of a newer format, which this version must not overwrite.
pub fn load(path: &std::path::Path) -> (Store, bool) {
    let Ok(text) = sysdirs::vfs::read_to_string(path) else {
        return (Store::default(), true);
    };
    match serde_json::from_str::<Store>(&text) {
        Ok(s) if s.format > FORMAT => (s, false),
        Ok(mut s) => {
            s.format = FORMAT;
            (s, true)
        }
        Err(_) => (Store::default(), true),
    }
}

/// Writes a store file atomically (temp file, then rename).
pub fn save(path: &std::path::Path, s: &Store) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        sysdirs::vfs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("json.tmp");
    sysdirs::vfs::write(&tmp, serde_json::to_vec_pretty(s).map_err(std::io::Error::other)?)?;
    sysdirs::vfs::rename(&tmp, path)
}

struct Shared {
    store: Store,
    path: Option<PathBuf>,
    writable: bool,
}

static SHARED: Mutex<Option<Shared>> = Mutex::new(None);

fn with_shared<T>(f: impl FnOnce(&mut Shared) -> T) -> T {
    let mut g = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    let sh = g.get_or_insert_with(|| {
        let path = file_path();
        let (store, writable) = path.as_deref().map_or((Store::default(), true), load);
        Shared { store, path, writable }
    });
    f(sh)
}

/// The profile of a camera at an ISO (see [`Store::lookup`]).
pub fn lookup(camera: &str, kind: Kind, iso: u32) -> Option<Profile> {
    with_shared(|s| s.store.lookup(camera, kind, iso))
}

/// Records a sample and writes the file when it changed.
pub fn record(camera: &str, kind: Kind, iso: u32, values: Vec<f32>, weight: f32) {
    with_shared(|s| {
        if s.store.record(camera, kind, iso, values, weight) && s.writable {
            if let Some(p) = &s.path {
                let _ = save(p, &s.store);
            }
        }
    });
}

/// `GRAINEO_NOISE_PROFILE=0`: neither record nor use profiles (comparisons); `GRAINEO_NOISE_PROFILE_TRACE=1`: one
/// line per photo on stderr (estimate, confidence, profile, choice).
fn enabled() -> bool {
    std::env::var("GRAINEO_NOISE_PROFILE").as_deref() != Ok("0")
}

/// The noise model a Bayer/X-Trans photo uses: its own estimate where it is trustworthy, else the profile of its
/// camera and ISO (also when the photo gives no estimate at all). Records the estimate, weighted by its confidence.
pub fn resolve(info: &crate::Info, est: Option<Estimate>, wb: [f32; 3]) -> Option<NoiseModel> {
    let (Some(iso), true) = (info.exif.iso.filter(|&i| i > 0), enabled()) else {
        return est.map(|e| e.model);
    };
    let camera = camera_key(info);
    if let Some(e) = est {
        record(&camera, Kind::Mosaic, iso, vec![e.gain, e.read], e.confidence);
    }
    let profile = lookup(&camera, Kind::Mosaic, iso);
    let use_profile = profile.is_some() && est.is_none_or(|e| e.confidence < TRUST);
    let chosen = if use_profile { profile.as_ref().and_then(|p| mosaic_model(p, wb)) } else { est.map(|e| e.model) };
    if std::env::var("GRAINEO_NOISE_PROFILE_TRACE").as_deref() == Ok("1") {
        let own = est.map_or("none".to_string(), |e| format!("gain {:.4e} read {:.4e} conf {:.2}", e.gain, e.read, e.confidence));
        let prof = profile.as_ref().map_or("none".to_string(), |p| format!("gain {:.4e} read {:.4e} n {} spread {:.2}", p.values[0], p.values[1], p.samples, p.spread));
        eprintln!("noise-profile {camera} ISO {iso}: own {own}; profile {prof}; uses {}", if use_profile { "profile" } else { "own" });
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_with(iso: u32, gains: &[f32], read: f32) -> Store {
        let mut s = Store::default();
        for (i, g) in gains.iter().enumerate() {
            s.record("Cam X", Kind::Mosaic, iso, vec![*g, read * (1.0 + i as f32 * 1e-4)], 1.0);
        }
        s
    }

    #[test]
    fn average_ignores_outliers() {
        let s = store_with(800, &[1.0e-4, 1.02e-4, 0.98e-4, 1.01e-4, 3.0e-4], 2e-6);
        let p = s.at("Cam X", Kind::Mosaic, 800).unwrap();
        assert_eq!(p.samples, 4, "texture-rich outlier left out");
        assert!((p.values[0] / 1.0e-4 - 1.0).abs() < 0.02, "{:?}", p.values);
    }

    #[test]
    fn low_confidence_weighs_less() {
        let mut s = Store::default();
        for g in [1.0e-4, 1.0e-4 * 1.01, 1.0e-4 * 0.99] {
            s.record("Cam X", Kind::Mosaic, 400, vec![g, 1e-6], 1.0);
        }
        // within the spread band but weakly trusted: hardly moves the mean
        s.record("Cam X", Kind::Mosaic, 400, vec![1.04e-4, 1e-6 * 1.001], 0.05);
        let p = s.at("Cam X", Kind::Mosaic, 400).unwrap();
        assert!((p.values[0] / 1.0e-4 - 1.0).abs() < 0.005, "{:?}", p.values);
    }

    #[test]
    fn needs_enough_photos() {
        let s = store_with(100, &[1e-4, 1e-4 * 1.01], 1e-6);
        assert!(s.at("Cam X", Kind::Mosaic, 100).is_none());
        let mut s = Store::default();
        for g in [1e-4, 1.01e-4, 0.99e-4] {
            s.record("Cam X", Kind::Mosaic, 100, vec![g, 1e-6], 0.3);
        }
        assert!(s.at("Cam X", Kind::Mosaic, 100).is_none(), "total confidence too small");
    }

    #[test]
    fn same_photo_counts_once() {
        let mut s = Store::default();
        assert!(s.record("Cam X", Kind::Mosaic, 100, vec![1e-4, 1e-6], 1.0));
        assert!(!s.record("Cam X", Kind::Mosaic, 100, vec![1e-4, 1e-6], 1.0));
        assert_eq!(s.entries[0].samples.len(), 1);
        assert!(!s.record("Cam X", Kind::Mosaic, 100, vec![0.0, 1e-6], 1.0), "invalid values refused");
    }

    #[test]
    fn interpolates_log_log_between_isos() {
        let mut s = store_with(100, &[1e-4, 1e-4, 1e-4], 1e-6);
        for e in store_with(400, &[4e-4, 4e-4, 4e-4], 16e-6).entries {
            s.entries.push(e);
        }
        let p = s.lookup("Cam X", Kind::Mosaic, 200).unwrap();
        assert!((p.values[0] / 2e-4 - 1.0).abs() < 1e-3, "gain ∝ ISO: {:?}", p.values);
        assert!((p.values[1] / 4e-6 - 1.0).abs() < 1e-2, "read ∝ ISO²: {:?}", p.values);
        assert!(s.lookup("Cam X", Kind::Mosaic, 800).is_none(), "no extrapolation");
        assert!(s.lookup("Cam X", Kind::Mosaic, 50).is_none());
        assert!(s.lookup("Cam Y", Kind::Mosaic, 200).is_none());
    }

    #[test]
    fn keeps_newest_samples() {
        let mut s = Store::default();
        for i in 0..(MAX_SAMPLES + 10) {
            s.record("Cam X", Kind::Mosaic, 100, vec![1e-4 * (1.0 + i as f32 * 1e-5), 1e-6], 1.0);
        }
        assert_eq!(s.entries[0].samples.len(), MAX_SAMPLES);
    }

    #[test]
    fn file_round_trip_and_formats() {
        let dir = std::env::temp_dir().join(format!("graineo-noise-profile-test-{}", std::process::id()));
        let path = dir.join(FILE);
        let s = store_with(800, &[1e-4, 1.01e-4, 0.99e-4], 1e-6);
        save(&path, &s).unwrap();
        let (back, writable) = load(&path);
        assert!(writable);
        assert_eq!(back, s);

        // entries of a kind this version does not know (e.g. per-layer Foveon profiles) survive
        let mut other = back.clone();
        other.entries.push(Entry { camera: "SIGMA dp2 Quattro".into(), kind: "foveon-layers".into(), iso: 400, samples: vec![Sample { values: vec![1.0; 6], weight: 1.0 }] });
        save(&path, &other).unwrap();
        let (back, _) = load(&path);
        assert_eq!(back.entries.len(), 2);
        assert!(back.at("Cam X", Kind::Mosaic, 800).is_some());

        // a newer format is read but not written over
        let mut newer = other.clone();
        newer.format = FORMAT + 1;
        save(&path, &newer).unwrap();
        assert!(!load(&path).1);

        // damaged file: empty, writable (learned again)
        sysdirs::vfs::write(&path, b"{ not json").unwrap();
        let (empty, writable) = load(&path);
        assert!(empty.entries.is_empty() && writable);

        // format 0 / missing fields are not accepted silently: a file without `format` counts as damaged
        sysdirs::vfs::write(&path, br#"{"entries": []}"#).unwrap();
        assert!(load(&path).0.entries.is_empty());
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }

    #[test]
    fn mosaic_model_applies_white_balance() {
        let p = Profile { values: vec![1e-4, 1e-6], samples: 3, spread: 0.0 };
        let m = mosaic_model(&p, [2.0, 1.0, 1.5]).unwrap();
        assert!(m.a.iter().zip([2e-4, 1e-4, 1.5e-4]).all(|(x, y)| (x - y).abs() < 1e-10), "{:?}", m.a);
        assert!((m.b[0] - 4e-6).abs() < 1e-12);
    }
}
