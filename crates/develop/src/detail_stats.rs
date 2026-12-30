//! Image statistics of the sharpening ([`crate::detail_sharpen`]) measured once per photo and settings state on the
//! whole image, shared by the preview, crops at full resolution and the export.
//!
//! The halo-free method needs the scale of its conductance (median gradient) and the noise threshold needs the noise
//! model `var = a·Y + b` of the photo. Measured on the image being sharpened, both depended on what was rendered: the
//! downscaled preview has less noise than the full image, a crop only sees its own content, so preview, zoom and export
//! looked different and moving the crop changed the effect.
//!
//! Here the values are measured once on the whole photo at one fixed size (the canonical preview, longer edge about
//! [`MEASURE_EDGE`]), together with the same values on that image halved. The ratio between the two sizes gives the
//! scale law of this photo; [`DetailStats::noise_at`] and [`DetailStats::kappa_at`] carry the values to any other
//! output scale (export and crops: full resolution, smaller preview steps: coarser). At the measuring scale the values
//! are exactly the ones the old in-place measurement of the canonical preview gave.
//!
//! The values live in a small process-wide cache ([`store`], [`lookup`]) keyed by the photo (and the path of its
//! base, see [`source_id`]) and by every setting in front of the sharpening ([`settings_key`]); moving a sharpening
//! slider or one of the look steps after it keeps them. Renderers say through [`crate::look::Geo::detail`] which
//! photo they show and whether they are the canonical whole-image rendering that measures; all other renderings make
//! sure the values exist first (`ensure` in the session and the RAW document) and only read them.

use std::hash::{Hash, Hasher};
use std::sync::Mutex;

use crate::Settings;

/// Longer edge of the canonical preview the statistics are measured on (the app's preview size).
pub const MEASURE_EDGE: usize = 2400;

/// Entries kept in the cache (photos × settings states; one entry is a few numbers).
const CACHE_ENTRIES: usize = 64;

/// Which photo a rendering shows and whether it measures (canonical whole-image preview) or only reads.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetailRef {
    pub source: u64,
    pub canonical: bool,
}

impl DetailRef {
    pub fn read(source: u64) -> Option<Self> {
        (source != 0).then_some(Self { source, canonical: false })
    }

    pub fn measure(source: u64) -> Option<Self> {
        (source != 0).then_some(Self { source, canonical: true })
    }
}

/// Identity of a photo and the path its pixels come from (`variant`: e.g. Sigma's exact base vs. the own pipeline,
/// whose images differ slightly). 0 is reserved for "unknown".
pub fn source_id(path: &std::path::Path, variant: u8) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    variant.hash(&mut h);
    h.finish().max(1)
}

/// Do these settings use the statistics? (Sharpening on with the halo-free method or a noise threshold, in the
/// developed view where the look stage runs, see [`crate::look::active`].)
pub fn needed(s: &Settings) -> bool {
    s.sharpen > 0.0 && s.view == crate::View::Developed && !crate::reveal::past_look(s) && (!s.sharpen_method.is_classic() || s.sharpen_noise > 0.0)
}

/// Hash of every setting that can change the image in front of the sharpening: the settings with the sharpening
/// itself, the look steps after it and the noise brake (switched off in downscaled previews by design, so preview and
/// full resolution see different values of it) set to their defaults.
pub fn settings_key(s: &Settings) -> u64 {
    let d = Settings::default();
    let mut k = s.clone();
    k.sharpen = d.sharpen;
    k.sharpen_radius = d.sharpen_radius;
    k.sharpen_mask = d.sharpen_mask;
    k.sharpen_method = d.sharpen_method;
    k.sharpen_noise = d.sharpen_noise;
    k.noise_brake = d.noise_brake;
    // look steps after the sharpening (`look::apply`)
    k.glow = d.glow.clone();
    k.tone_curve = d.tone_curve.clone();
    k.hsl = d.hsl;
    k.hsl_width = d.hsl_width;
    k.harmony = d.harmony.clone();
    k.skin_hue = d.skin_hue;
    k.skin_sat = d.skin_sat;
    k.grade_shadows = d.grade_shadows;
    k.grade_midtones = d.grade_midtones;
    k.grade_highlights = d.grade_highlights;
    k.grade_global = d.grade_global;
    k.grade_balance = d.grade_balance;
    k.grade_fine = d.grade_fine.clone();
    k.fade = d.fade;
    k.vignette = d.vignette;
    k.vignette_mid = d.vignette_mid;
    k.grain_amount = d.grain_amount;
    k.grain_size = d.grain_size;
    k.grain_rough = d.grain_rough;
    k.grain_kind = d.grain_kind;
    k.grain_model_free = d.grain_model_free.clone();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(&k).unwrap_or_default().hash(&mut h);
    // fields left out of the stored JSON that still change the rendered image
    format!("{:?}", k.view).hash(&mut h);
    h.finish()
}

/// Statistics of one photo at one settings state (see the module text).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DetailStats {
    /// Full image pixels per pixel of the measured image.
    pub scale: f32,
    /// Noise model `var = a·Y + b` at `scale`.
    pub a: f32,
    pub b: f32,
    /// Noise variance on the image halved against the measured one (at a mid brightness): the per-octave factor.
    pub var_step: f32,
    /// Conductance scale of the halo-free method (median gradient × 4) at `scale`.
    pub kappa: f32,
    /// Conductance scale on the halved image against the measured one: the per-octave factor.
    pub kappa_step: f32,
}

/// Brightness at which the two noise models are compared.
const Y_REF: f32 = 0.35;

impl DetailStats {
    /// Measures luminance `t` (0 … 1, `w` × `h`) of the whole image at `scale` full pixels per pixel.
    pub fn measure(t: &[f32], w: usize, h: usize, scale: f32) -> Self {
        let (a, b) = noise_model(t, w, h);
        let kappa = crate::detail_sharpen::gradient_scale(t, w, h);
        let (half, hw, hh) = halve(t, w, h);
        let (a2, b2) = noise_model(&half, hw, hh);
        let kappa2 = crate::detail_sharpen::gradient_scale(&half, hw, hh);
        let v1 = a * Y_REF + b;
        let v2 = a2 * Y_REF + b2;
        // white noise: a quarter per octave; fully correlated noise: unchanged
        let var_step = if v1 > 0.0 && v2 > 0.0 { (v2 / v1).clamp(0.2, 1.0) } else { 0.25 };
        let kappa_step = (kappa2 / kappa.max(1e-6)).clamp(0.25, 2.0);
        DetailStats { scale: scale.max(1e-3), a, b, var_step, kappa, kappa_step }
    }

    /// Octaves from the measured scale to `scale` (negative = finer, e.g. full resolution from a preview).
    fn octaves(&self, scale: f32) -> f32 {
        let o = (scale.max(1e-3) / self.scale).log2();
        if o.abs() < 1e-3 {
            0.0
        } else {
            o
        }
    }

    /// Noise model `(a, b)` for an image at `scale` full pixels per pixel.
    pub fn noise_at(&self, scale: f32) -> (f32, f32) {
        let o = self.octaves(scale);
        if o == 0.0 {
            return (self.a, self.b);
        }
        let f = self.var_step.powf(o);
        (self.a * f, self.b * f)
    }

    /// Conductance scale for an image at `scale` full pixels per pixel (at least 0.01, as measured).
    pub fn kappa_at(&self, scale: f32) -> f32 {
        let o = self.octaves(scale);
        if o == 0.0 {
            return self.kappa;
        }
        (self.kappa * self.kappa_step.powf(o)).max(0.01)
    }
}

/// [`crate::lift::noise_model`] with its "no model" answer (tiny image) turned into "no noise".
fn noise_model(t: &[f32], w: usize, h: usize) -> (f32, f32) {
    let (a, b) = crate::lift::noise_model(t, w, h);
    if a == 0.0 && b == 1.0 {
        (0.0, 0.0)
    } else {
        (a, b)
    }
}

/// Mean of 2 × 2 blocks.
fn halve(t: &[f32], w: usize, h: usize) -> (Vec<f32>, usize, usize) {
    let (hw, hh) = (w / 2, h / 2);
    let mut out = vec![0f32; hw * hh];
    for y in 0..hh {
        for x in 0..hw {
            let i = 2 * y * w + 2 * x;
            out[y * hw + x] = 0.25 * (t[i] + t[i + 1] + t[i + w] + t[i + w + 1]);
        }
    }
    (out, hw, hh)
}

type Entry = ((u64, u64), DetailStats);

static CACHE: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

/// Stored statistics of photo `source` at settings `s`.
pub fn lookup(source: u64, s: &Settings) -> Option<DetailStats> {
    lookup_key(source, settings_key(s))
}

fn lookup_key(source: u64, key: u64) -> Option<DetailStats> {
    let c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    c.iter().find(|(k, _)| *k == (source, key)).map(|(_, v)| *v)
}

/// Is there a stored value for photo `source` at settings `s`, or are none needed?
pub fn ready(source: u64, s: &Settings) -> bool {
    source == 0 || !needed(s) || lookup(source, s).is_some()
}

/// Stores the statistics of photo `source` at settings `s` (most recent first).
pub fn store(source: u64, s: &Settings, v: DetailStats) {
    let key = (source, settings_key(s));
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    c.retain(|(k, _)| *k != key);
    c.insert(0, (key, v));
    c.truncate(CACHE_ENTRIES);
    drop(c);
    finish(key);
}

/// Canonical renderings that have started but not stored their value yet: (source, settings key) with start time.
static PENDING: Mutex<Vec<((u64, u64), sysdirs::clock::Instant)>> = Mutex::new(Vec::new());
static PENDING_CV: std::sync::Condvar = std::sync::Condvar::new();
/// A canonical rendering that did not finish within this time (aborted, panicked) no longer counts as running.
const PENDING_STALE: std::time::Duration = std::time::Duration::from_secs(20);

/// A canonical rendering of photo `source` at settings `s` starts: other renderings can wait for its value
/// ([`wait_ready`]) instead of rendering the canonical preview a second time.
pub fn begin(source: u64, s: &Settings) {
    if source == 0 || !needed(s) || local_only() {
        return;
    }
    let key = (source, settings_key(s));
    let mut p = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    p.retain(|(k, t)| *k != key && t.elapsed() < PENDING_STALE);
    p.push((key, sysdirs::clock::Instant::now()));
}

fn finish(key: (u64, u64)) {
    let mut p = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let n = p.len();
    p.retain(|(k, _)| *k != key);
    if p.len() != n {
        PENDING_CV.notify_all();
    }
}

fn pending(key: (u64, u64), p: &[((u64, u64), sysdirs::clock::Instant)]) -> bool {
    p.iter().any(|(k, t)| *k == key && t.elapsed() < PENDING_STALE)
}

/// Is a value for photo `source` at settings `s` there (or not needed)? If a canonical rendering of exactly this
/// state is running, waits for it (at most `max`). `false`: neither stored nor running – the caller decides whether
/// to render the canonical preview itself.
pub fn wait_ready(source: u64, s: &Settings, max: std::time::Duration) -> bool {
    if ready(source, s) {
        return true;
    }
    let key = (source, settings_key(s));
    let end = sysdirs::clock::Instant::now() + max;
    let mut p = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if lookup_key(key.0, key.1).is_some() {
            return true;
        }
        let now = sysdirs::clock::Instant::now();
        if !pending(key, &p) || now >= end {
            return false;
        }
        p = PENDING_CV.wait_timeout(p, end - now).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// Statistics a rendering of luminance `t` (the input of the sharpening) uses: measured and stored by the canonical
/// rendering, read by all others; without a photo or stored value measured on `t` itself (the behaviour before, for
/// tools, tests and photos opened without a source).
pub fn resolve(t: &[f32], w: usize, h: usize, s: &Settings, scale: f32, at: Option<DetailRef>) -> DetailStats {
    resolve_lazy(w, h, s, scale, at, || std::borrow::Cow::Borrowed(t))
}

/// [`resolve`] with the image fetched only when it has to be measured (the resident look stage reads it back from the
/// card then).
pub fn resolve_lazy<'t>(w: usize, h: usize, s: &Settings, scale: f32, at: Option<DetailRef>, t: impl FnOnce() -> std::borrow::Cow<'t, [f32]>) -> DetailStats {
    let at = if local_only() { None } else { at };
    match at {
        Some(r) if r.canonical => {
            // the same photo and state measured before (a repeated preview): the value is the same, skip measuring
            if let Some(v) = lookup(r.source, s) {
                finish((r.source, settings_key(s)));
                return v;
            }
            let v = DetailStats::measure(&t(), w, h, scale);
            store(r.source, s, v);
            v
        }
        Some(r) => lookup(r.source, s).unwrap_or_else(|| {
            log_miss();
            DetailStats::measure(&t(), w, h, scale)
        }),
        None => DetailStats::measure(&t(), w, h, scale),
    }
}

/// 0: not decided yet, 1: shared statistics, 2: every rendering measures on itself.
static MODE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Every rendering measures on itself, as before the shared statistics (`GRAINEO_DETAIL_LOCAL=1`, or
/// [`force_local`]): for comparisons only.
fn local_only() -> bool {
    use std::sync::atomic::Ordering;
    match MODE.load(Ordering::Relaxed) {
        0 => {
            let local = std::env::var("GRAINEO_DETAIL_LOCAL").as_deref() == Ok("1");
            MODE.store(if local { 2 } else { 1 }, Ordering::Relaxed);
            local
        }
        m => m == 2,
    }
}

/// Switches the in-place measurement of [`local_only`] on or off (measuring tools comparing before/after).
pub fn force_local(on: bool) {
    MODE.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}

/// A rendering found no stored value although it named its photo (a smaller preview step before the canonical
/// preview, or a renderer without `ensure`): measured on the rendered image itself, as before.
fn log_miss() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| eprintln!("detail stats: no stored value for this rendering, measured on the rendered image"));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pseudo-random white noise (σ = 1).
    fn noise(n: usize, seed: u32) -> Vec<f32> {
        let mut state = seed.max(1);
        (0..n)
            .map(|_| {
                let mut s = 0f32;
                for _ in 0..4 {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    s += state as f32 / u32::MAX as f32 - 0.5;
                }
                s * 3f32.sqrt()
            })
            .collect()
    }

    /// Soft texture plus noise of σ at full size; `shrink` = mean of f × f blocks (as a downscaled render).
    fn photo(w: usize, h: usize, sigma: f32) -> Vec<f32> {
        let n = noise(w * h, 7);
        (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                0.45 + 0.1 * (x * 0.013).sin() * (y * 0.017).cos() + if x > w as f32 * 0.6 { 0.15 } else { 0.0 } + sigma * n[i]
            })
            .collect()
    }

    fn shrink(t: &[f32], w: usize, h: usize, f: usize) -> (Vec<f32>, usize, usize) {
        let (sw, sh) = (w / f, h / f);
        let v = (0..sw * sh)
            .map(|i| {
                let (x, y) = (i % sw * f, i / sw * f);
                (0..f * f).map(|k| t[(y + k / f) * w + x + k % f]).sum::<f32>() / (f * f) as f32
            })
            .collect();
        (v, sw, sh)
    }

    /// Scale conversion: the noise model measured on a 2× reduced image, carried to full resolution, comes close to
    /// the one measured at full resolution (white noise), and the values at the measuring scale are exact.
    #[test]
    fn scale_conversion_reaches_full_resolution() {
        let (w, h) = (1024, 768);
        // reduced by 2 as the canonical preview of a Merrill (4704 px → 2352 px)
        let full = photo(w, h, 0.03);
        let (small, sw, sh) = shrink(&full, w, h, 2);
        let st = DetailStats::measure(&small, sw, sh, 2.0);
        assert_eq!(st.noise_at(2.0), (st.a, st.b));
        assert_eq!(st.kappa_at(2.0), st.kappa);
        let (a, b) = st.noise_at(1.0);
        let (fa, fb) = noise_model(&full, w, h);
        let (got, want) = ((a * Y_REF + b).sqrt(), (fa * Y_REF + fb).sqrt());
        assert!((got / want - 1.0).abs() < 0.2, "σ at full size: converted {got:.5}, measured {want:.5}");
        let kf = crate::detail_sharpen::gradient_scale(&full, w, h);
        let k = st.kappa_at(1.0);
        assert!((k / kf - 1.0).abs() < 0.35, "κ at full size: converted {k:.5}, measured {kf:.5}");
        // coarser than measured: less noise
        assert!(st.noise_at(8.0).1 < st.b);
    }

    /// The settings key ignores the sharpening and the look steps after it, but not what comes before.
    #[test]
    fn settings_key_follows_the_steps_in_front() {
        let s = Settings { sharpen: 0.5, ..Settings::default() };
        let k = settings_key(&s);
        let after = Settings { sharpen: 1.2, sharpen_noise: 2.0, sharpen_method: crate::detail_sharpen::Method::HaloFree, vignette: -0.3, grain_amount: 0.4, fade: 0.1, ..s.clone() };
        assert_eq!(settings_key(&after), k);
        let before = Settings { exposure: s.exposure + 0.3, ..s.clone() };
        assert_ne!(settings_key(&before), k);
        let clarity = Settings { clarity: 0.4, ..s.clone() };
        assert_ne!(settings_key(&clarity), k);
        let nr = Settings { nr_luma: s.nr_luma + 1.0, ..s.clone() };
        assert_ne!(settings_key(&nr), k);
    }

    /// A crop asked for while the canonical preview of the same state runs waits for its value (no second preview);
    /// without a running one it returns at once. A repeated canonical rendering reads the stored value.
    #[test]
    fn a_crop_waits_for_the_running_canonical_preview() {
        let src = source_id(std::path::Path::new("/test/detail-stats-wait.x3f"), 0);
        let s = Settings { sharpen: 1.0, sharpen_method: crate::detail_sharpen::Method::HaloFree, exposure: 0.21, ..Settings::default() };
        let t = sysdirs::clock::Instant::now();
        assert!(!wait_ready(src, &s, std::time::Duration::from_secs(5)));
        assert!(t.elapsed() < std::time::Duration::from_secs(1), "nothing running: no wait");
        begin(src, &s);
        let (w, h) = (256, 192);
        let img = photo(w, h, 0.01);
        let s2 = s.clone();
        let canonical = sysdirs::thread::spawn(move || {
            sysdirs::thread::sleep(std::time::Duration::from_millis(150));
            resolve(&img, w, h, &s2, 2.0, DetailRef::measure(src))
        });
        assert!(wait_ready(src, &s, std::time::Duration::from_secs(5)));
        let v = canonical.join().unwrap();
        assert_eq!(lookup(src, &s), Some(v));
        // the same state again: the stored value, even for other pixels
        let other = photo(w, h, 0.05);
        assert_eq!(resolve(&other, w, h, &s, 2.0, DetailRef::measure(src)), v);
    }

    /// Cache: the canonical rendering stores, the others read; another settings state in front of the sharpening
    /// does not see the old value; without a source nothing is stored.
    #[test]
    fn cache_is_invalidated_by_settings_in_front() {
        let src = source_id(std::path::Path::new("/test/detail-stats-cache.x3f"), 0);
        let s = Settings { sharpen: 1.0, sharpen_method: crate::detail_sharpen::Method::HaloFree, ..Settings::default() };
        assert!(needed(&s) && !ready(src, &s));
        let (w, h) = (256, 192);
        let img = photo(w, h, 0.01);
        let v = resolve(&img, w, h, &s, 2.0, DetailRef::measure(src));
        assert!(ready(src, &s));
        // a crop reads the stored value, not its own content
        let crop: Vec<f32> = (0..64 * 64).map(|i| img[(i / 64 + 10) * w + i % 64 + 20]).collect();
        assert_eq!(resolve(&crop, 64, 64, &s, 1.0, DetailRef::read(src)), v);
        // sharpening slider: same value
        let s2 = Settings { sharpen: 0.4, sharpen_noise: 2.5, ..s.clone() };
        assert_eq!(lookup(src, &s2), Some(v));
        // exposure: stale value gone
        let s3 = Settings { exposure: 0.7, ..s.clone() };
        assert!(lookup(src, &s3).is_none() && !ready(src, &s3));
        // other photo
        let other = source_id(std::path::Path::new("/test/other.x3f"), 0);
        assert!(lookup(other, &s).is_none());
        assert_ne!(source_id(std::path::Path::new("/test/detail-stats-cache.x3f"), 1), src);
        assert_eq!(DetailRef::read(0), None);
    }

    /// Crops at full resolution read the statistics of the whole photo: two crops at different places give the same
    /// pixels as the export in their inner part (outside the reach of the filters at the crop edge), for the
    /// halo-free method and the classic one with the noise threshold. Measured on each crop (the behaviour before)
    /// they differ.
    #[test]
    fn crops_match_the_export() {
        let (w, h, f) = (480, 360, 3);
        let lum = photo(w, h, 0.03);
        // dark left part, bright texture right: crops see different content
        let rgb: Vec<u16> = lum.iter().enumerate().flat_map(|(i, &v)| {
            let v = if i % w < w / 3 { v * 0.4 } else { v };
            let q = (v.clamp(0.0, 1.0) * 65535.0) as u16;
            [q, q, q]
        }).collect();
        let full = crate::Rgb16 { width: w, height: h, data: rgb };
        let small = {
            let (sw, sh) = (w / f, h / f);
            let mut d = vec![0u16; sw * sh * 3];
            for y in 0..sh {
                for x in 0..sw {
                    for c in 0..3 {
                        let s: u32 = (0..f * f).map(|k| full.data[((y * f + k / f) * w + x * f + k % f) * 3 + c] as u32).sum();
                        d[(y * sw + x) * 3 + c] = (s / (f * f) as u32) as u16;
                    }
                }
            }
            crate::Rgb16 { width: sw, height: sh, data: d }
        };
        let cut = |img: &crate::Rgb16, [x, y, cw, ch]: [usize; 4]| -> Vec<u16> {
            (y..y + ch).flat_map(|yy| img.data[(yy * img.width + x) * 3..(yy * img.width + x + cw) * 3].to_vec()).collect()
        };
        for (i, method) in [crate::detail_sharpen::Method::HaloFree, crate::detail_sharpen::Method::Classic].into_iter().enumerate() {
            let s = Settings { sharpen: 1.0, sharpen_method: method, sharpen_noise: 1.0, ..Settings::default() };
            let src = source_id(std::path::Path::new(&format!("/test/crops-match-{i}")), 0);
            let geo = |scale: f32, ox: usize, oy: usize, detail: Option<DetailRef>| crate::look::Geo { full_w: w, full_h: h, off_x: ox, off_y: oy, scale, camera: 0, detail };
            // canonical preview measures
            let mut prev = crate::Rgb16 { width: small.width, height: small.height, data: small.data.clone() };
            crate::look::apply(&mut prev, &s, geo(f as f32, 0, 0, DetailRef::measure(src)));
            assert!(ready(src, &s));
            let mut export = crate::Rgb16 { width: w, height: h, data: full.data.clone() };
            crate::look::apply(&mut export, &s, geo(1.0, 0, 0, DetailRef::read(src)));
            const B: usize = 40;
            let mut local_differs = false;
            for r in [[20, 30, 140, 120], [300, 200, 150, 140]] {
                let render = |detail| {
                    let mut c = crate::Rgb16 { width: r[2], height: r[3], data: cut(&full, r) };
                    crate::look::apply(&mut c, &s, geo(1.0, r[0], r[1], detail));
                    c
                };
                let inner = |img: &crate::Rgb16, ox: usize, oy: usize| cut(img, [ox + B, oy + B, r[2] - 2 * B, r[3] - 2 * B]);
                let want = inner(&export, r[0], r[1]);
                let shared = render(DetailRef::read(src));
                let d = inner(&shared, 0, 0).iter().zip(&want).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap();
                assert!(d <= 1, "{method:?} crop {r:?}: max difference {d} against the export");
                let own = render(None);
                local_differs |= inner(&own, 0, 0) != want;
            }
            assert!(local_differs, "{method:?}: measured on the crops the result should depend on the crop");
        }
    }
}
