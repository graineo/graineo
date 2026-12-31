//! An open image with cached processing stages.
//!
//! Only the raw data is kept (planar, u16, defective pixels already replaced,
//! ≈ 96 MB). The full floating-point image (≈ 177 MB) is only created on demand
//! (for export and the 1:1 view); the preview is computed directly from the raw data.

use std::path::{Path, PathBuf};

use x3f::{PropList, RawImage, X3fFile};

use crate::denoise::{self, DenoiseSliders};
use crate::sigma_out_gpu::{settled, OnCard};
use pools::compute_path::{on_processor, Cause};
use crate::{defects, linearize, linearize_scaled, render, Calibration, Linear, Rgb16, Settings, View};

pub struct Session {
    pub path: PathBuf,
    /// Shared so that preview rendering works without the session lock
    pub cal: std::sync::Arc<Calibration>,
    pub props: PropList,
    /// For Quattro the synthetic raw image from [`crate::quattro`] (shared with the cache)
    raw: std::sync::Arc<RawImage>,
    /// Full linear image without noise reduction (only for sensor views at 1:1)
    base: Option<Linear>,
    /// Full linear image according to the noise settings and the lens profile correction
    current: Option<(crate::OwnKey, Linear)>,
    fill_map: Option<Vec<f32>>,
    /// SPP working image (counts before the tone curve) per colour mode and noise sliders, shared: the lock is held
    /// only to swap the `Arc`, rendering takes a snapshot and runs without any session lock
    /// ([`Session::spp_snapshot`], [`render_from_spp`])
    spp: std::sync::Mutex<Option<std::sync::Arc<SppBase>>>,
    /// [`spp_key_hash`] of the installed base (0 = none), readable without the lock ([`Session::has_spp_for`])
    spp_key: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// Parts of the base computed on their own (weak computers zoomed in, [`crate::spp::window_key`]) for the key of
    /// the base the view wants, newest last; they serve crops inside them until the whole base is installed
    windows: std::sync::Mutex<Vec<std::sync::Arc<SppBase>>>,
    /// the Fill Light map of the whole image from the preview, for those parts ([`Self::view_fill`])
    view_fill: std::sync::OnceLock<std::sync::Arc<ViewFill>>,
    /// Damaged file: what was rescued and how the rest was filled (see [`crate::damaged`]); `None` when intact
    pub damage: Option<(x3f::Rescue, crate::damaged::Damage)>,
    /// Quattro: the photo's reconstructed clipped highlights ([`Self::with_highlights`])
    rescue: Option<std::sync::Arc<crate::quattro_highlights::Rescue>>,
    /// what they change in the preview, with its factor ([`Self::with_highlights`])
    lights: std::sync::Mutex<Option<(usize, crate::highlight_preview::Lights)>>,
}

/// Sigma's exact base: preprocessing + noise reduction + colour matrix + ColorDQ. Shared between threads; its
/// Fill Light map and dehaze analysis are computed once on first use and never change.
pub struct SppBase {
    /// Colour mode and noise sliders the base was computed with
    pub key: crate::SppKey,
    pub counts: Linear,
    /// The photo the base belongs to: [`Self::fits`] resolves its default lens rule like [`Settings::spp_key`]
    path: PathBuf,
    /// Fill Light map, dehaze and tone equalizer analyses of the whole base
    pub(crate) companions: crate::companions::Companions,
    /// `None`: the whole base. Otherwise only a part of it ([`crate::spp::window_key`]): `counts` is the rectangle at
    /// this position (x, y) of the whole base, bit-identical to the same part of the whole base.
    window: Option<[usize; 2]>,
    /// a part: the Fill Light map of the whole image from the preview ([`Session::view_fill`]), and its piece for this
    /// part, resampled on first use – the part's whole-image companion for the view of weak computers
    view_fill: Option<std::sync::Arc<ViewFill>>,
    window_fill: std::sync::OnceLock<Vec<f32>>,
}

/// The Fill Light map of the whole image computed from the preview (the own pipeline's linear image at preview size,
/// [`crate::companions::fill_map_own`] – its formula maps the own values to Sigma's counts): what a part of the base
/// uses instead of the map of the whole base, which it does not have. A view stage only: the whole base, the export and
/// strong computers keep the map of the whole base.
pub struct ViewFill {
    map: Vec<f32>,
    /// size of the preview map and of the whole image it covers
    w: usize,
    h: usize,
    full: [usize; 2],
}

impl ViewFill {
    /// The map for the rectangle `[x, y, w, h]` of the whole image (bilinear; the map is smooth).
    fn resample(&self, r: [usize; 4]) -> Vec<f32> {
        let (sx, sy) = (self.w as f32 / self.full[0].max(1) as f32, self.h as f32 / self.full[1].max(1) as f32);
        let mut out = Vec::with_capacity(r[2] * r[3]);
        for y in r[1]..r[1] + r[3] {
            let fy = ((y as f32 + 0.5) * sy - 0.5).clamp(0.0, (self.h - 1) as f32);
            let (y0, ty) = (fy as usize, fy.fract());
            let y1 = (y0 + 1).min(self.h - 1);
            for x in r[0]..r[0] + r[2] {
                let fx = ((x as f32 + 0.5) * sx - 0.5).clamp(0.0, (self.w - 1) as f32);
                let (x0, tx) = (fx as usize, fx.fract());
                let x1 = (x0 + 1).min(self.w - 1);
                let v = |xx: usize, yy: usize| self.map[yy * self.w + xx];
                let a = v(x0, y0) + tx * (v(x1, y0) - v(x0, y0));
                let b = v(x0, y1) + tx * (v(x1, y1) - v(x0, y1));
                out.push(a + ty * (b - a));
            }
        }
        out
    }
}

impl SppBase {
    pub fn new(key: crate::SppKey, counts: Linear, path: &Path) -> std::sync::Arc<Self> {
        // the whole base carries the slot of its fog field; crops and previews of it share it
        let mut counts = counts;
        if counts.fog.is_none() {
            counts.fog = Some(crate::fog::FogRef::whole(counts.width, counts.height));
        }
        std::sync::Arc::new_cyclic(|base| {
            counts.highlights = Some(crate::highlight_return::Carried::of_base(path, key.lens.clone(), [counts.width, counts.height], base.clone()));
            Self { key, counts, path: path.to_path_buf(), companions: crate::companions::Companions::new(), window: None, view_fill: None, window_fill: std::sync::OnceLock::new() }
        })
    }

    /// A part with the Fill Light map of the whole image from the preview ([`ViewFill`]): it serves crops with Fill
    /// Light as well (a view stage).
    pub fn with_view_fill(self, fill: std::sync::Arc<ViewFill>) -> Self {
        Self { view_fill: Some(fill), ..self }
    }

    /// A part of the whole base: `counts` is the part at `origin` (x, y). It serves crops inside it whose settings need
    /// nothing of the whole image ([`Self::serves`]).
    pub fn window_of(key: crate::SppKey, counts: Linear, path: &Path, origin: [usize; 2]) -> Self {
        // a part has no fog slot: it knows nothing of the whole picture (the fog needs the whole base, [`needs_whole_base_for_parts`])
        Self { key, counts, path: path.to_path_buf(), companions: crate::companions::Companions::new(), window: Some(origin), view_fill: None, window_fill: std::sync::OnceLock::new() }
    }

    /// Is this the whole base (not a part of it)?
    pub fn is_whole(&self) -> bool {
        self.window.is_none()
    }

    /// The rectangle (x, y, width, height) of the whole base this base holds.
    pub fn extent(&self) -> [usize; 4] {
        let [x, y] = self.window.unwrap_or([0, 0]);
        [x, y, self.counts.width, self.counts.height]
    }

    /// `region` (x, y, width, height of the whole base) in the coordinates of `counts` (callers check first that it
    /// lies inside, [`Self::serves`]).
    fn local(&self, region: [usize; 4]) -> [usize; 4] {
        let [x, y] = self.window.unwrap_or([0, 0]);
        [region[0] - x, region[1] - y, region[2], region[3]]
    }

    /// Can a rendering with these (effective) settings that reads `need` of the base (x, y, width, height; `None`: the
    /// whole base) come from this base? The whole base: when it fits the settings ([`Self::fits`]). A part: when it
    /// fits, holds `need` and the settings need nothing computed from the whole image ([`needs_whole_base`]).
    pub fn serves(&self, s: &Settings, need: Option<[usize; 4]>) -> bool {
        if !self.fits(s) {
            return false;
        }
        match (self.window, need) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(_), Some(r)) => !needs_whole_base_for_parts(s, &self.path) && (s.fill_light == 0.0 || self.view_fill.is_some()) && crate::region::contains(self.extent(), r),
        }
    }

    /// Tone equalizer mask of the whole base (computed once per mask setting; crops take their part of it). `None`
    /// when the settings do not need it.
    pub fn toneq(&self, cal: &Calibration, s: &Settings) -> Option<crate::tone_eq::Mask> {
        if !crate::tone_eq::wanted(s) {
            return None;
        }
        debug_assert!(self.is_whole(), "tone equalizer mask from a part of the base");
        let grid = self.companions.toneq(crate::companions::Picture::of(&self.counts), cal.max_count(), &s.tone_eq);
        Some(crate::tone_eq::Mask::full(grid))
    }

    /// Fill Light map of the whole base (computed once).
    /// A part: its piece of the map of the whole image from the preview ([`ViewFill`]).
    pub fn fill_map(&self) -> &[f32] {
        if let Some(v) = self.view_fill.as_ref().filter(|_| !self.is_whole()) {
            return self.window_fill.get_or_init(|| v.resample(self.extent()));
        }
        debug_assert!(self.is_whole(), "Fill Light map from a part of the base");
        self.companions.fill_map(|| crate::companions::fill_map_counts(&self.counts))
    }

    /// Make the fog field of the whole base now (so that crops rendered next find it); nothing when the fog is off or
    /// this is a part.
    pub fn ensure_fog(&self, s: &Settings) {
        if self.is_whole() {
            crate::fog_counts::CountsFog::ensure(&self.counts, s);
        }
    }

    /// Dehaze analysis of the whole base (computed once; crops take their part of it).
    pub fn haze(&self) -> &std::sync::Arc<crate::dehaze::HazeField> {
        debug_assert!(self.is_whole(), "dehaze analysis from a part of the base");
        self.companions.haze(|| crate::companions::Picture::of(&self.counts))
    }

    /// Colour matrix the base was created with.
    pub fn matrix(&self, cal: &Calibration) -> crate::matrix::Mat3 {
        cal.mode(self.key.mode.as_deref()).cam_to_srgb
    }

    /// Does this base fit the settings (same colour mode, noise sliders and lens correction)? Compared with the key
    /// the base is built with ([`Settings::spp_key`], default lens rules of the photo resolved).
    pub fn fits(&self, s: &Settings) -> bool {
        self.key == s.spp_key_at(&self.path, self.key.prepared)
    }
}

/// Does a part of the base of `key` held at `extent` (x, y, width, height of the whole base of `size`) serve a crop
/// `region` with settings `s` (the rule of [`SppBase::serves`] for a part, for those who only know where the part is:
/// the interface, which learns of it from the computing core)?
pub fn window_serves(key: &crate::SppKey, extent: [usize; 4], path: &Path, s: &Settings, size: [usize; 2], region: [usize; 4]) -> bool {
    let e = s.effective();
    *key == e.spp_key_at(path, key.prepared) && !needs_whole_base_for_parts(&e, path) && crate::region::contains(extent, region_input(&e, size, region))
}

/// Do these (effective) settings need something computed from the whole of Sigma's base – the Fill Light map, the
/// dehaze analysis, the tone equalizer mask, the sharpening statistics – or a rendering a part of the base does not
/// cover (film, local adjustments, another view)? Then a crop waits for the whole base.
pub fn needs_whole_base(s: &Settings, path: &Path) -> bool {
    s.fill_light != 0.0 || needs_whole_base_for_parts(s, path)
}

/// [`needs_whole_base`] for a part of the base that carries the Fill Light map of the whole image from the preview
/// ([`SppBase::with_view_fill`], the view of weak computers): everything but Fill Light. Dehaze and the tone equalizer
/// stay with the whole base: their analyses work in the values of Sigma's counts (haze colour, zone luminances), which
/// the own preview does not have (another colour space and scale), so they are not taken from it. So does the return of too
/// bright highlights, unless the photo at `path` is known to have none.
pub fn needs_whole_base_for_parts(s: &Settings, path: &Path) -> bool {
    s.dehaze != 0.0
        || crate::highlight_return::acts(s, path)
        || crate::atmosphere::active(s)
        || crate::tone_eq::wanted(s)
        || crate::detail_stats::needed(s)
        || s.film.is_active()
        || crate::local::active(s)
        || s.view != View::Developed
}

/// The rectangle (x, y, width, height) of the base a crop `region` of an image of `size` reads: the crop plus the
/// reach of every stage with a neighbourhood ([`crate::region::margin`]), as the crop renderers compute it.
pub fn region_input(s: &Settings, size: [usize; 2], region: [usize; 4]) -> [usize; 4] {
    crate::local::expand(region, crate::region::margin(s, size), size)
}

/// FNV-1a over the text form of a base key (never 0), for the lock-free check [`Session::has_spp_for`].
pub fn spp_key_hash(k: &crate::SppKey) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in format!("{k:?}").bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h.max(1)
}

/// Tell the X3F entropy decoder (x3f-entropy) what a decode is for, from the pool and intent of the calling thread:
/// a worker of the background pool or work with intent `Idle` → background (2 threads), intent `Soon` (preloading,
/// slide show) → half of the performance cores, everything else (the photo on screen) → all performance cores.
pub(crate) fn install_decode_purpose() {
    fn purpose() -> x3f_entropy::Purpose {
        use x3f_entropy::Purpose;
        if pools::current() == pools::Thread::Worker(pools::Pool::Background) {
            return Purpose::Background;
        }
        match pools::intent() {
            pools::Intent::Visible => Purpose::Foreground,
            pools::Intent::Soon => Purpose::Prefetch,
            pools::Intent::Idle => Purpose::Background,
        }
    }
    x3f_entropy::set_purpose_hook(purpose);
}

/// The photo is closed: the copy of its Merrill preparation on the graphics card goes at once (the preparation itself
/// stays in [`crate::merrill_source`] for a quick return; a later noise reduction uploads the copy again).
impl Drop for Session {
    fn drop(&mut self) {
        crate::merrill_source::release_card_of(&self.raw);
    }
}

impl Session {
    pub fn open(path: impl AsRef<Path>) -> x3f::Result<Self> {
        Self::open_binned(path, crate::Binning::Auto, crate::RenderVariant::Standard)
    }

    /// Open for the settings of the photo: binning (Quattro at high ISO, see
    /// [`crate::quattro::binning_factor`]). A binned session has the small size throughout (raw data, calibration,
    /// [`Self::size`], Sigma's base); another binning needs another session ([`Self::fits_binning`]).
    pub fn open_for(path: impl AsRef<Path>, s: &Settings) -> x3f::Result<Self> {
        Self::open_binned(path, s.binning, s.variant)
    }

    /// Does this session have the binning these settings call for? Otherwise reopen with [`Self::open_for`].
    pub fn fits_binning(&self, s: &Settings) -> bool {
        self.cal.binning == crate::quattro::binning_for(&self.cal, s)
    }

    fn open_binned(path: impl AsRef<Path>, binning: crate::Binning, variant: crate::RenderVariant) -> x3f::Result<Self> {
        install_decode_purpose();
        if crate::quattro::is_prepared(path.as_ref()) {
            // Quattro: decoding, preprocessing and upsampling via x3fuse-core. The own pipeline (first picture,
            // previews, sensor views) does not wait for Sigma's first noise reduction stage of the colour grid: it
            // opens with the layers before the stage; the Sigma base computes the stage in the background (on the same
            // x3fuse-core result) and replaces the picture when it is ready (`GRAINEO_QUATTRO_OPEN_STAGE1=1`: wait
            // for it as before)
            let q = if std::env::var("GRAINEO_QUATTRO_OPEN_STAGE1").is_ok_and(|x| x == "1") {
                crate::quattro::prepared_for(path.as_ref(), crate::spp::preferred_engine(), variant)
            } else {
                crate::quattro::prepared_quick_for(path.as_ref(), variant)
            }
            .map_err(x3f::Error::Unsupported)?;
            let n = crate::quattro::binning_factor(&q.cal, binning);
            let (cal, raw) = if n > 1 {
                let raw = crate::quattro::bin_raw(&q.raw, n);
                (std::sync::Arc::new(q.cal.binned(n, raw.columns, raw.rows)), std::sync::Arc::new(raw))
            } else {
                (q.cal.clone(), q.raw.clone())
            };
            return Ok(Self {
                path: path.as_ref().to_path_buf(),
                cal,
                props: q.props.clone(),
                raw,
                base: None,
                current: None,
                fill_map: None,
                spp: std::sync::Mutex::new(None),
                spp_key: Default::default(),
                windows: std::sync::Mutex::new(Vec::new()),
                view_fill: std::sync::OnceLock::new(),
                damage: None,
                rescue: q.rescue.clone().filter(|_| q.classic.is_none()),
                lights: Default::default(),
            });
        }
        let (mut raw, cal, props, rescue) = {
            let file = X3fFile::open(path.as_ref())?;
            // damaged files (e.g. faulty memory card): rescue as much as possible instead of refusing
            let (raw, rescue) = file.decode_raw_rescue()?;
            let cal = Calibration::read(&file, &raw)?;
            (raw, cal, file.properties()?, rescue)
        };
        let damage = rescue.is_damaged().then(|| {
            let d = crate::damaged::fill(&mut raw, &rescue, &cal);
            (rescue, d)
        });
        let mut before = Vec::new();
        defects::replace_bad_pixels_raw_noting(&mut raw, &cal, &mut before);
        let raw = std::sync::Arc::new(raw);
        // Merrill: Sigma's base prepares from these planes instead of decoding the file again (one decoder per photo);
        // a damaged file's filled planes are not the decoder's
        if damage.is_none() {
            crate::merrill_source::offer_raw(path.as_ref(), &raw, before);
        }
        Ok(Self { path: path.as_ref().to_path_buf(), cal: std::sync::Arc::new(cal), props, raw, base: None, current: None, fill_map: None, spp: std::sync::Mutex::new(None), spp_key: Default::default(), windows: std::sync::Mutex::new(Vec::new()), view_fill: std::sync::OnceLock::new(), damage, rescue: None, lights: Default::default() })
    }

    /// Discard large intermediate results (full resolution), keep raw data and calibration;
    /// for images that only remain in the cache.
    /// Raw data (defective pixels already replaced).
    pub fn raw(&self) -> &RawImage {
        &self.raw
    }

    /// Raw data shared (without copying), e.g. for the pipeline inspection without the session lock.
    pub fn raw_shared(&self) -> std::sync::Arc<RawImage> {
        self.raw.clone()
    }

    pub fn release_heavy(&mut self) {
        self.base = None;
        self.current = None;
        self.fill_map = None;
        *self.spp.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.spp_key.store(0, std::sync::atomic::Ordering::Release);
        *self.lights.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.windows.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// Size of the image area in pixels.
    pub fn size(&self) -> [usize; 2] {
        let [x0, y0, x1, y1] = self.cal.active;
        [x1 - x0 + 1, y1 - y0 + 1]
    }

    /// Damaged file: plane states per row of a preview made with `factor` and `height` rows (see [`Self::preview_linear`]).
    pub fn rescue_rows(&self, factor: usize, height: usize) -> Option<Vec<[u8; 3]>> {
        let (rescue, damage) = self.damage.as_ref()?;
        Some(damage.row_states(rescue, self.cal.active[1], factor, height))
    }

    /// Linear image at preview size (longer edge ≤ `max_edge`) and the downscale factor.
    /// The Fill Light map of the whole image from the preview (computed once per photo; parts of the base carry it,
    /// [`SppBase::with_view_fill`]).
    pub fn view_fill(&self) -> std::sync::Arc<ViewFill> {
        self.view_fill
            .get_or_init(|| {
                let (lin, factor) = self.preview_linear(crate::detail_stats::MEASURE_EDGE);
                let lin = self.with_highlights(lin, factor);
                let map = crate::companions::fill_map_own(&lin, &self.cal);
                std::sync::Arc::new(ViewFill { map, w: lin.width, h: lin.height, full: self.size() })
            })
            .clone()
    }

    pub fn preview_linear(&self, max_edge: usize) -> (Linear, usize) {
        let [w, h] = self.size();
        let factor = w.max(h).div_ceil(max_edge).max(1);
        (linearize_scaled(&self.raw, &self.cal, factor), factor)
    }

    /// The layers `lin` of this photo, reduced by `factor` ([`Self::preview_linear`]), with the reconstructed highlights of
    /// the exact development ([`crate::highlight_preview`]) for a developed picture; the sensor views keep what was
    /// measured. Unchanged when nothing is clipped.
    pub fn with_highlights(&self, mut lin: Linear, factor: usize) -> Linear {
        // the older cameras have theirs from the preparation
        if self.damage.is_some() || self.cal.is_classic() {
            return lin;
        }
        let of = |lin: &Linear| crate::highlight_preview::Lights::of(lin, &self.path, &self.raw, &self.cal, factor, self.rescue.as_deref());
        // the full picture is kept as a whole ([`Self::linear`])
        if factor <= 1 {
            of(&lin).put(&mut lin, &self.path);
            return lin;
        }
        let mut kept = self.lights.lock().unwrap_or_else(|e| e.into_inner());
        if kept.as_ref().is_none_or(|(f, _)| *f != factor) {
            *kept = Some((factor, of(&lin)));
        }
        if let Some((_, l)) = &*kept {
            l.put(&mut lin, &self.path);
        }
        lin
    }

    /// Full linear image without noise reduction.
    pub fn base(&mut self) -> &Linear {
        self.base.get_or_insert_with(|| linearize(&self.raw, &self.cal))
    }

    /// Full linear image matching the noise settings and the lens profile correction (computed on demand, ≈1 s).
    /// The lens profile (distortion, vignetting) acts here as on Sigma's base ([`crate::lens::correct_base`]), so the
    /// own pipeline (Foveon detail off, previews, export) has the same geometry.
    pub fn linear(&mut self, s: &Settings) -> &Linear {
        let key = s.own_key(&self.path);
        if self.current.as_ref().map(|c| &c.0) != Some(&key) {
            self.current = None;
            self.fill_map = None;
            let mut lin = self.with_highlights(linearize(&self.raw, &self.cal), 1);
            let first = lin.highlights.take();
            if s.denoise {
                denoise::denoise(&mut lin, &self.cal, DenoiseSliders::new(s.nr_luma, s.nr_chroma));
            }
            if let Some(g) = &key.lens {
                lin = crate::lens::correct_base(&self.path, g, lin);
            }
            lin.highlights = Some(crate::highlight_return::Carried::of_own(&self.path, key.lens.clone(), [lin.width, lin.height], !s.denoise).made_of(first));
            self.current = Some((key, lin));
        }
        &self.current.as_ref().unwrap().1
    }

    /// Fill Light map of the current linear image.
    pub fn fill_map(&mut self, s: &Settings) -> &[f32] {
        self.linear(s);
        if self.fill_map.is_none() {
            let lin = &self.current.as_ref().unwrap().1;
            self.fill_map = Some(crate::companions::fill_map_own(lin, &self.cal));
        }
        self.fill_map.as_deref().unwrap()
    }

    /// Does this setting use the SPP base? (Sigma's noise reduction; the noise sliders
    /// act via the base as in SPP. Without noise reduction (which SPP does not offer) and in
    /// the sensor views, our own pipeline.)
    pub fn uses_spp(s: &Settings) -> bool {
        // The pipeline inspection shows the stages of the SPP base, so it needs it just the same
        (s.view == View::Developed || s.view.is_stage()) && s.denoise
    }

    /// Ensure the SPP base for the colour mode and noise sliders of the settings (≈ 3 s). The computation runs
    /// without the base lock; the finished base is then installed.
    pub fn ensure_spp(&self, s: &Settings) -> Result<std::sync::Arc<SppBase>, String> {
        self.ensure_spp_until(s, &std::sync::atomic::AtomicBool::new(false))
    }

    /// [`Self::ensure_spp`] that gives up when `cancel` is set.
    pub fn ensure_spp_until(&self, s: &Settings, cancel: &std::sync::atomic::AtomicBool) -> Result<std::sync::Arc<SppBase>, String> {
        let key = s.spp_key(&self.path);
        if let Some(b) = self.spp_snapshot().filter(|b| b.key == key) {
            return Ok(b);
        }
        // the way of computing of the key (graphics card where usable for the fast way)
        let counts = crate::diskcache::working_key(&self.path, &key, cancel)?;
        let base = SppBase::new(key, counts, &self.path);
        self.install_spp_base(base.clone());
        Ok(base)
    }

    /// Insert a fully computed SPP base (computed outside any lock via
    /// [`crate::diskcache::working_key`]).
    pub fn install_spp(&self, key: crate::SppKey, counts: Linear) {
        self.install_spp_base(SppBase::new(key, counts, &self.path));
    }

    /// Insert a shared base (lock held only for the swap; the key hash follows after the base is in place).
    pub fn install_spp_base(&self, base: std::sync::Arc<SppBase>) {
        // a base of another binning (computed for settings from before a switch) does not fit this session's size
        if self.cal.is_prepared() && [base.counts.width, base.counts.height] != self.size() {
            eprintln!("Foveon base {} × {} does not match the session {:?} (binning), discarded", base.counts.width, base.counts.height, self.size());
            return;
        }
        let hash = spp_key_hash(&base.key);
        // the whole base replaces the parts of its key
        self.windows.lock().unwrap_or_else(|e| e.into_inner()).retain(|w| w.key != base.key);
        *self.spp.lock().unwrap_or_else(|e| e.into_inner()) = Some(base);
        self.spp_key.store(hash, std::sync::atomic::Ordering::Release);
    }

    /// Parts of the base held at most ([`Self::add_window`]).
    pub const WINDOWS: usize = 4;

    /// Keep a part of the base computed on its own ([`crate::spp::window_key`]): it serves crops inside it until the
    /// whole base of its key is installed. Parts of other keys go (a slider moved); at most [`Self::WINDOWS`], the
    /// oldest go first.
    pub fn add_window(&self, window: std::sync::Arc<SppBase>) {
        if window.is_whole() {
            return self.install_spp_base(window);
        }
        let mut w = self.windows.lock().unwrap_or_else(|e| e.into_inner());
        w.retain(|o| o.key == window.key && !crate::region::contains(window.extent(), o.extent()));
        w.push(window);
        while w.len() > Self::WINDOWS {
            w.remove(0);
        }
    }

    /// The parts of the base held now (x, y, width, height of the whole base) for these settings.
    pub fn windows_for(&self, s: &Settings) -> Vec<[usize; 4]> {
        let e = s.effective();
        self.windows.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|w| w.fits(&e)).map(|w| w.extent()).collect()
    }

    /// The base a crop `region` (x, y, width, height) with settings `s` is rendered from: the installed whole base when
    /// it fits the settings, else a part of the base that serves the crop ([`SppBase::serves`]), else the installed
    /// base (the renderers then fall back as before).
    pub fn spp_for_region(&self, s: &Settings, region: [usize; 4]) -> Option<std::sync::Arc<SppBase>> {
        let whole = self.spp_snapshot();
        let e = s.effective();
        if whole.as_ref().is_some_and(|b| b.fits(&e)) {
            return whole;
        }
        self.serving_window(&e, region).or(whole)
    }

    /// Is a crop `region` with settings `s` ready to render at full resolution: the whole base is in place
    /// ([`Self::has_spp_for`]) or a part of the base serves it?
    pub fn spp_ready_for(&self, s: &Settings, region: [usize; 4]) -> bool {
        self.has_spp_for(s) || self.serving_window(&s.effective(), region).is_some()
    }

    /// The newest part of the base that serves `region` with the effective settings `e`.
    fn serving_window(&self, e: &Settings, region: [usize; 4]) -> Option<std::sync::Arc<SppBase>> {
        let need = region_input(e, self.size(), region);
        self.windows.lock().unwrap_or_else(|e| e.into_inner()).iter().rev().find(|w| w.serves(e, Some(need))).cloned()
    }

    /// The installed base, shared (lock held only to clone the `Arc`); rendering from it needs no session lock.
    pub fn spp_snapshot(&self) -> Option<std::sync::Arc<SppBase>> {
        self.spp.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Is Sigma's base in place for these settings (full-resolution crops then come from it without
    /// recomputation)? Reads only the key hash, no lock.
    /// Handle of [`spp_key_hash`] of the installed base (0 = none), kept by the interface next to its previews: it
    /// reads whether the base fits without reaching into the session.
    pub fn installed_base(&self) -> std::sync::Arc<std::sync::atomic::AtomicU64> {
        self.spp_key.clone()
    }

    pub fn has_spp_for(&self, s: &Settings) -> bool {
        let h = self.spp_key.load(std::sync::atomic::Ordering::Acquire);
        h != 0 && h == spp_key_hash(&s.spp_key(&self.path))
    }

    pub fn spp_base(&self) -> Option<std::sync::Arc<SppBase>> {
        self.spp_snapshot()
    }

    /// Colour matrix the SPP base was created with.
    pub fn spp_matrix(&self) -> Option<crate::matrix::Mat3> {
        self.spp_snapshot().map(|b| b.matrix(&self.cal))
    }

    /// The installed base if the settings use it and it fits them.
    fn fitting_base(&self, s: &Settings) -> Option<std::sync::Arc<SppBase>> {
        if !Self::uses_spp(s) || s.view != View::Developed {
            return None;
        }
        self.spp_snapshot().filter(|b| b.fits(s))
    }

    /// The exact base a rendering with these (effective) settings starts from. `None`: its picture is the own pipeline's
    /// (noise reduction off, an inspection view, a damaged file whose rescued part has no base). A base that is missing
    /// is an error, never a reason for the quick development. `make`: it is computed (seconds); a crop does not.
    fn base_for(&self, s: &Settings, make: bool) -> Result<Option<std::sync::Arc<SppBase>>, String> {
        if !Self::uses_spp(s) || s.view != View::Developed {
            return Ok(None);
        }
        let base = if make { self.ensure_spp(s) } else { self.fitting_base(s).ok_or_else(|| BASE_MISSING.to_string()) };
        match base {
            Ok(b) => Ok(Some(b)),
            Err(_) if self.damage.is_some() => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Develop at full resolution, with Sigma's exact base if the settings allow it (Sigma's integer tone and gamma
    /// tables, as the reference output). An error when that base cannot be made.
    pub fn render_full(&mut self, s: &Settings) -> Result<Rgb16, String> {
        self.render_full_with(s, false)
    }

    /// Like [`Self::render_full`], but with true 16-bit gradations on either pipeline (tone curve interpolated between
    /// its table entries, see [`crate::render_fine`]); for 16-bit exports. Differs from the table output by at most
    /// about 0.2 of an 8-bit step.
    pub fn render_full_fine(&mut self, s: &Settings) -> Result<Rgb16, String> {
        self.render_full_with(s, true)
    }

    /// [`Self::render_full`] with crop, rotation and perspective applied ([`crate::geometry::apply`]), as exports and
    /// large previews need it. From Sigma's base on the card the whole chain base → output → look → geometry runs there
    /// with one read back.
    pub fn render_full_cropped(&mut self, s: &Settings) -> Result<Rgb16, String> {
        self.render_full_cropped_with(s, false)
    }

    /// [`Self::render_full_fine`] with the geometry applied (see [`Self::render_full_cropped`]).
    pub fn render_full_fine_cropped(&mut self, s: &Settings) -> Result<Rgb16, String> {
        self.render_full_cropped_with(s, true)
    }

    fn render_full_cropped_with(&mut self, s: &Settings, fine: bool) -> Result<Rgb16, String> {
        let [w, h] = self.size();
        let frame = crate::geometry::Frame::from_settings(s, w, h, self.cal.orientation);
        if frame.is_identity() {
            return self.render_full_with(s, fine);
        }
        let crop = crate::geometry_gpu::Crop { frame };
        let (img, cropped) = self.render_full_then(s, fine, Some(&crop))?;
        Ok(if cropped { img } else { crate::geometry::apply(img, s, self.cal.orientation) })
    }

    fn render_full_with(&mut self, s: &Settings, fine: bool) -> Result<Rgb16, String> {
        self.render_full_then(s, fine, None).map(|(img, _)| img)
    }

    /// The whole image, followed by `tail` on the card when the image is there anyway; the flag says whether `tail`
    /// was applied.
    fn render_full_then(&mut self, s: &Settings, fine: bool, tail: Option<&dyn pools::GpuStage>) -> Result<(Rgb16, bool), String> {
        let s = &*s.effective();
        let [w, h] = self.size();
        if let Some(b) = &self.base_for(s, true)? {
            let geo = crate::look::Geo { camera: self.cal.orientation, detail: detail_spp(&self.cal, b, s), ..crate::look::Geo::full(w, h) };
            return Ok(spp_with_look_then(&self.cal, b, s, None, fine, geo, tail));
        }
        Ok(self.own_with_look(s, None, fine, tail))
    }

    /// Sharpening statistics of this photo for a rendering with the own pipeline ([`crate::detail_stats`]): measured
    /// once on the canonical preview (as the app builds it, [`Preview::developed_at`]) if not stored yet.
    fn detail_own(&self, s: &Settings) -> Option<crate::detail_stats::DetailRef> {
        let src = crate::detail_stats::source_id(&self.path, DETAIL_OWN);
        if !crate::detail_stats::wait_ready(src, s, std::time::Duration::from_secs(10)) {
            let (lin, factor) = self.preview_linear(crate::detail_stats::MEASURE_EDGE);
            drop(Preview::developed_at(self.with_highlights(lin, factor), factor, &self.cal, s, &self.path).render(&self.cal, s));
        }
        crate::detail_stats::DetailRef::read(src)
    }

    /// Output stage on the layers of the own pipeline plus the look stage, for the whole image or a crop, on the card when it
    /// can (as [`spp_with_look_then`] on Sigma's base).
    fn own_with_look(&mut self, s: &Settings, region: Option<[usize; 4]>, fine: bool, tail: Option<&dyn pools::GpuStage>) -> (Rgb16, bool) {
        let geo = self.own_geo(s, region);
        let cal = self.cal.clone();
        let card = || one_rendering(&cal, s).and_then(|()| {
            let (lin, map) = self.own_layers(s);
            let out = crate::own_output(lin, region, &cal, s, map, fine)?;
            crate::look::apply_resident_then(&out, s, geo, tail).ok_or(NOT_READ)
        });
        let step = match settled(card) {
            Ok(done) => return done,
            Err(step) => step,
        };
        let mut img = match region {
            None => self.render_full_own_base(s, fine),
            Some(r) => {
                let n = crate::profile::neutral(&self.cal, s);
                crate::profile::mix(s, n.as_ref(), |t| self.render_region_own(t, r))
            }
        };
        drop(step);
        crate::look::apply(&mut img, s, geo);
        (img, false)
    }

    /// [`Self::own_with_look`] with the wide-gamut output.
    fn own_wide_with_look(&mut self, s: &Settings, region: Option<[usize; 4]>, fine: bool) -> Result<Linear, String> {
        let geo = self.own_geo(s, region);
        let cal = self.cal.clone();
        let card = || one_rendering(&cal, s).and_then(|()| {
            let (lin, map) = self.own_layers(s);
            wide_look(&crate::own_output_wide(lin, region, &cal, s, map, fine)?, s, geo)
        });
        let step = match settled(card) {
            Ok(img) => return Ok(img),
            Err(step) => step,
        };
        let n = crate::profile::neutral(&cal, s);
        let mut img = crate::profile::mix_f32(s, n.as_ref(), |t| {
            let (lin, map) = self.own_layers(t);
            match region {
                None => crate::render_wide(lin, &cal, t, map, fine),
                Some(r) => {
                    let (crop, map) = crop_with_map(lin, map, r);
                    crate::render_wide(&crop, &cal, t, map.as_deref(), fine)
                }
            }
        });
        drop(step);
        crate::look::wide::apply(&mut img.data, img.width, img.height, s, geo)?;
        Ok(img)
    }

    /// Where a picture of the own pipeline lies in the whole one, with its sharpening statistics.
    fn own_geo(&self, s: &Settings, region: Option<[usize; 4]>) -> crate::look::Geo {
        let [w, h] = self.size();
        let [x, y, ..] = region.unwrap_or_default();
        crate::look::Geo { full_w: w, full_h: h, off_x: x, off_y: y, scale: 1.0, camera: self.cal.orientation, detail: self.detail_own(s) }
    }

    /// The layers of the own pipeline for `s` with the analyses it needs, and their Fill Light map.
    fn own_layers(&mut self, s: &Settings) -> (&Linear, Option<&[f32]>) {
        if s.fill_light != 0.0 {
            self.fill_map(s);
        } else {
            self.linear(s);
        }
        let lin = &mut self.current.as_mut().unwrap().1;
        attach_haze(lin, s);
        attach_toneq(lin, s);
        (lin, self.fill_map.as_deref())
    }

    /// Full resolution with our own (fast) pipeline.
    pub fn render_full_own(&mut self, s: &Settings) -> Rgb16 {
        let s = &*s.effective();
        self.own_with_look(s, None, false, None).0
    }

    /// Like [`Self::render_full_own`], but with true 16-bit gradations (see [`crate::render_fine`]);
    /// for TIFF/PNG export. The film simulation keeps its own output.
    pub fn render_full_own_fine(&mut self, s: &Settings) -> Rgb16 {
        let s = &*s.effective();
        self.own_with_look(s, None, true, None).0
    }

    /// Wide-gamut export: the whole image as extended sRGB-encoded floats (colours outside sRGB
    /// kept as values below 0 or above 1) including the look stage, from Sigma's base when `spp`
    /// and the settings use it, else from the own pipeline with interpolated tone curve.
    /// `None` for the film simulation and Classic cameras (their output is defined in sRGB).
    pub fn render_full_wide(&mut self, s: &Settings, spp: bool) -> Result<Option<Linear>, String> {
        let s = &*s.effective();
        if s.view != View::Developed || s.film.is_active() || self.cal.is_classic() {
            return Ok(None);
        }
        let Some(base) = (if spp { self.base_for(s, true)? } else { None }) else {
            return self.own_wide_with_look(s, None, true).map(Some);
        };
        let cal = self.cal.clone();
        let [w, h] = size_of(&cal);
        let geo = crate::look::Geo { camera: cal.orientation, detail: detail_spp(&cal, &base, s), ..crate::look::Geo::full(w, h) };
        let step = match settled(|| wide_on_card(&cal, &base, s, None, true, geo)) {
            Ok(img) => return Ok(Some(img)),
            Err(step) => step,
        };
        let m = base.matrix(&cal);
        let fill = (s.fill_light != 0.0).then(|| base.fill_map());
        base.ensure_fog(s);
        let haze = (s.dehaze != 0.0).then(|| base.haze());
        let toneq = base.toneq(&cal, s);
        let n = crate::profile::neutral(&cal, s);
        let mut img = crate::profile::mix_f32(s, n.as_ref(), |t| crate::render_counts_wide_fine_with_haze(&base.counts, &cal, t, &m, fill, haze.map(|h| &**h), toneq.as_ref()));
        drop(step);
        // whole image: its own size (a binned base is smaller than the image area)
        let (w, h) = (img.width, img.height);
        crate::look::wide::apply(&mut img.data, w, h, s, crate::look::Geo { full_w: w, full_h: h, ..geo })?;
        Ok(Some(img))
    }

    /// Wide-gamut display: a crop at full resolution (x, y, w, h in image pixels) like [`Self::render_region`],
    /// as extended sRGB-encoded floats (see [`Self::render_full_wide`]); an error while Sigma's base is
    /// missing (as for crops). `None` where there is no wide output (film, monochrome, Classic, local adjustments: those
    /// need the whole image).
    pub fn render_region_wide(&mut self, s: &Settings, region: [usize; 4]) -> Result<Option<Linear>, String> {
        if crate::local::active(s) {
            return Ok(None);
        }
        // the crop plus the reach of every stage with a neighbourhood ([`crate::region::margin`]), cut off afterwards
        let size = self.size();
        let r = crate::local::expand(region, crate::region::margin(s, size), size);
        Ok(self.render_region_wide_plain(s, r)?.map(|img| crop_margin(img, r, region)))
    }

    fn render_region_wide_plain(&mut self, s: &Settings, region: [usize; 4]) -> Result<Option<Linear>, String> {
        let s = &*s.effective();
        if !wide_display_possible(&self.cal, s) {
            return Ok(None);
        }
        if let Some(base) = self.base_for(s, false)? {
            return Ok(wide_from_base(&self.cal, &base, s, Some(region)));
        }
        self.own_wide_with_look(s, Some(region), false).map(Some)
    }

    /// The shooting data for the header of a file.
    pub fn shot_info(&self) -> crate::dng::ShotInfo {
        crate::dng::ShotInfo::from_props(&self.props, &self.cal.camera)
    }

    /// Scene-linear image for floating-point exports: linear sRGB primaries, middle grey 0.184,
    /// unclipped (before Sigma's tone curve; the look stage and film simulation are display-referred
    /// and not part of it). From Sigma's base when `spp` and the settings use it.
    pub fn render_full_scene(&mut self, s: &Settings, spp: bool) -> Result<Linear, String> {
        let _step = on_processor(pools::Stage::SigmaOut, Some(Cause::Planned("linear picture of the scene (gain map, float files)")));
        let s = &*s.effective();
        if let Some(base) = if spp { self.base_for(s, true)? } else { None } {
            let cal = self.cal.clone();
            let m = base.matrix(&cal);
            let fill = (s.fill_light != 0.0).then(|| base.fill_map());
            base.ensure_fog(s);
            let haze = (s.dehaze != 0.0).then(|| base.haze());
            let toneq = base.toneq(&cal, s);
            return Ok(crate::render_counts_scene_with_haze(&base.counts, &cal, s, &m, fill, haze.map(|h| &**h), toneq.as_ref()));
        }
        if s.fill_light != 0.0 {
            self.fill_map(s);
        } else {
            self.linear(s);
        }
        attach_haze(&mut self.current.as_mut().unwrap().1, s);
        attach_toneq(&mut self.current.as_mut().unwrap().1, s);
        let lin = &self.current.as_ref().unwrap().1;
        Ok(crate::render_scene(lin, &self.cal, s, self.fill_map.as_deref()))
    }

    fn render_full_own_base(&mut self, s: &Settings, fine: bool) -> Rgb16 {
        let n = crate::profile::neutral(&self.cal, s);
        crate::profile::mix(s, n.as_ref(), |t| self.render_full_own_core(t, fine))
    }

    fn render_full_own_core(&mut self, s: &Settings, fine: bool) -> Rgb16 {
        if s.view != View::Developed {
            self.base();
            return render(self.base.as_ref().unwrap(), &self.cal, s, None);
        }
        if s.fill_light != 0.0 {
            self.fill_map(s);
        } else {
            self.linear(s);
        }
        attach_haze(&mut self.current.as_mut().unwrap().1, s);
        attach_toneq(&mut self.current.as_mut().unwrap().1, s);
        let lin = &self.current.as_ref().unwrap().1;
        if s.film.is_active() {
            let (cal, map) = (&self.cal, self.fill_map.as_deref());
            let film = film_region(cal, lin.width, lin.height, cal.orientation, s, None, |r| {
                let (crop, map) = crop_with_map(lin, map, r);
                crate::render_scene(&crop, cal, s, map.as_deref())
            });
            if let Some(img) = film {
                return img;
            }
        }
        if fine {
            return crate::render_fine(lin, &self.cal, s, self.fill_map.as_deref());
        }
        render(lin, &self.cal, s, self.fill_map.as_deref())
    }

    /// Grain loupe: upscale before the film computation; 100 % keeps the existing path.
    pub fn render_grain_region(&mut self, s: &Settings, region: [usize;4], factor: usize) -> Result<Rgb16,String> {
        if factor<=1 || !s.film.is_active() || crate::local::active(s) {return self.render_region(s,region);}
        let s=&*s.effective();let [fw,fh]=self.size();
        let [x,y,w,h]=region;let x=x.min(fw-1);let y=y.min(fh-1);let w=w.max(1).min(fw-x);let h=h.max(1).min(fh-y);
        let m=crate::film::margin(&s.film,fw,fh);let ex=x.saturating_sub(m);let ey=y.saturating_sub(m);let ew=(x+w+m).min(fw)-ex;let eh=(y+h+m).min(fh)-ey;
        let r=[ex,ey,ew,eh];
        if let Some(b) = self.base_for(s, false)? {
            return grain_region_from_base(&self.cal, &b, s, region, factor);
        }
        let _step = on_processor(pools::Stage::SigmaOut, Some(GRAIN_LOUPE));
        let scene={
            if s.fill_light!=0.0{self.fill_map(s);}else{self.linear(s);}
            attach_haze(&mut self.current.as_mut().unwrap().1, s);
            attach_toneq(&mut self.current.as_mut().unwrap().1, s);
            let lin=&self.current.as_ref().unwrap().1;let (crop,map)=crop_with_map(lin,self.fill_map.as_deref(),r);
            crate::render_scene(&crop,&self.cal,s,map.as_deref())
        };
        let scene=crate::grain_detail::upscale(&scene,factor)?;
        let geo=crate::look::Geo{detail:self.detail_own(s),..crate::grain_detail::geometry([fw,fh],[ex,ey],self.cal.orientation,factor)};
        let mut img=crate::film::develop(&scene,&crate::analog::film_settings(&self.cal,s),geo)?;
        if s.profile_amount<1.0 {
            let mut n=s.clone();n.film.active=false;n.profile_amount=1.0;
            let neutral=crate::profile::neutral(&self.cal,&n);
            let base=crate::profile::mix(&n,neutral.as_ref(),|t|self.render_region_own(t,r));
            let linear=Linear{ mono: false, haze: None, toneq: None, fog: None, highlights: None,width:base.width,height:base.height,data:base.data.iter().map(|&v|v as f32).collect(),detail:None};
            let up=crate::grain_detail::upscale(&linear,factor)?;
            let base=Rgb16{width:up.width,height:up.height,data:up.data.iter().map(|&v|v.round() as u16).collect()};
            crate::profile::blend(&mut img,&base,s.profile_amount.clamp(0.0,1.0));
        }
        crate::look::apply(&mut img,s,geo);
        Ok(crate::film::crop_rgb16(&img,(x-ex)*factor,(y-ey)*factor,w*factor,h*factor))
    }

    /// Develop a crop at full resolution (x, y, width, height in image pixels).
    /// Fill Light uses the map of the whole image so that the crop matches the full view. A crop never computes Sigma's
    /// base (that takes seconds): while it is missing this is an error, not the picture of the quick development.
    pub fn render_region(&mut self, s: &Settings, region: [usize; 4]) -> Result<Rgb16, String> {
        // retouching: its sources can lie anywhere, the whole image
        if crate::local::active(s) && !crate::local::region_possible(s) {
            let full = self.render_full(s)?;
            return Ok(crate::local::crop(&full, region));
        }
        // the crop plus the reach of every stage with a neighbourhood ([`crate::region::margin`]), cut off afterwards
        let size = self.size();
        let m = crate::region::margin(s, size);
        if m == 0 {
            return self.render_region_plain(s, region);
        }
        let r = crate::local::expand(region, m, size);
        let img = self.render_region_plain(s, r)?;
        Ok(crate::local::crop(&img, [region[0] - r[0], region[1] - r[1], region[2], region[3]]))
    }

    fn render_region_plain(&mut self, s: &Settings, region: [usize; 4]) -> Result<Rgb16, String> {
        let s = &*s.effective();
        let [w, h] = self.size();
        let geo = crate::look::Geo { full_w: w, full_h: h, off_x: region[0], off_y: region[1], scale: 1.0, camera: self.cal.orientation, detail: None };
        if let Some(b) = self.base_for(s, false)? {
            return Ok(spp_with_look(&self.cal, &b, s, Some(region), false, crate::look::Geo { detail: detail_spp(&self.cal, &b, s), ..geo }));
        }
        Ok(self.own_with_look(s, Some(region), false, None).0)
    }

    /// Crop with our own pipeline (without profile amount).
    fn render_region_own(&mut self, s: &Settings, region: [usize; 4]) -> Rgb16 {
        let sensor_view = s.view != View::Developed;
        if sensor_view {
            self.base();
        } else if s.fill_light != 0.0 {
            self.fill_map(s);
        } else {
            self.linear(s);
        }
        if !sensor_view {
            attach_haze(&mut self.current.as_mut().unwrap().1, s);
            attach_toneq(&mut self.current.as_mut().unwrap().1, s);
        }
        let lin = if sensor_view { self.base.as_ref().unwrap() } else { &self.current.as_ref().unwrap().1 };
        if !sensor_view && s.film.is_active() {
            let (cal, map) = (&self.cal, self.fill_map.as_deref());
            let film = film_region(cal, lin.width, lin.height, cal.orientation, s, Some(region), |r| {
                let (crop, map) = crop_with_map(lin, map, r);
                crate::render_scene(&crop, cal, s, map.as_deref())
            });
            if let Some(img) = film {
                return img;
            }
        }
        let [x, y, w, h] = region;
        let (x, y) = (x.min(lin.width - 1), y.min(lin.height - 1));
        let (w, h) = (w.min(lin.width - x).max(1), h.min(lin.height - y).max(1));
        let crop = lin.crop(x, y, w, h);
        let map: Option<Vec<f32>> = self.fill_map.as_ref().filter(|_| !sensor_view).map(|m| {
            (y..y + h).flat_map(|yy| m[yy * lin.width + x..yy * lin.width + x + w].iter().copied()).collect()
        });
        render(&crop, &self.cal, s, map.as_deref())
    }
}

/// Crop or whole image (`region = None`) from a shared Sigma base, without any session lock: Fill Light map and
/// dehaze analysis come from the base (computed once), the output stage is [`spp_output`]. Settings must be
/// effective (see [`Settings::effective`]) and use the base.
/// Statistics variants of [`crate::detail_stats::source_id`]: the own pipeline and Sigma's exact base give slightly
/// different images of the same photo.
const DETAIL_OWN: u8 = 0;
const DETAIL_SPP: u8 = 1;

/// Sharpening statistics of the photo for a rendering from Sigma's exact base ([`crate::detail_stats`]): measured once
/// on the canonical preview of the base ([`Preview::from_spp`]) if not stored yet. `s`: effective settings.
pub fn detail_spp(cal: &Calibration, base: &SppBase, s: &Settings) -> Option<crate::detail_stats::DetailRef> {
    let src = crate::detail_stats::source_id(&base.path, DETAIL_SPP);
    if !crate::detail_stats::wait_ready(src, s, std::time::Duration::from_secs(10)) {
        drop(Preview::from_spp(base, base.matrix(cal), crate::detail_stats::MEASURE_EDGE).render(cal, s));
    }
    crate::detail_stats::DetailRef::read(src)
}

pub fn render_from_spp(cal: &Calibration, base: &SppBase, s: &Settings, region: Option<[usize; 4]>) -> Rgb16 {
    render_from_spp_with(cal, base, s, region, false)
}

/// [`render_from_spp`] with the choice of output gradations: `fine` interpolates the tone curve (16-bit export),
/// otherwise Sigma's integer tables (display, 8-bit export, reference checks).
fn render_from_spp_with(cal: &Calibration, base: &SppBase, s: &Settings, region: Option<[usize; 4]>, fine: bool) -> Rgb16 {
    // a part of the base holds the region at its own position
    let region = region.map(|r| base.local(r));
    let m = base.matrix(cal);
    let fill = (s.fill_light != 0.0).then(|| base.fill_map());
    base.ensure_fog(s);
    let haze = (s.dehaze != 0.0).then(|| base.haze());
    let toneq = base.toneq(cal, s);
    // Profile amount: the neutral reference (different colour mode) comes from the same
    // base, converted linearly as when switching colour modes (see [`crate::profile`]).
    let n = crate::profile::neutral(cal, s);
    crate::profile::mix(s, n.as_ref(), |t| spp_output(cal, &base.counts, fill, haze, toneq.as_ref(), &m, t, region, fine))
}

/// Size of the image area of a calibration (as [`Session::size`]).
fn size_of(cal: &Calibration) -> [usize; 2] {
    let [x0, y0, x1, y1] = cal.active;
    [x1 - x0 + 1, y1 - y0 + 1]
}

/// Whole image at full resolution from a shared base (like [`Session::render_full`], but without the session and
/// without computing a missing base): `None` when the settings do not use the base or it does not fit them.
pub fn full_from_base(cal: &Calibration, base: &SppBase, s: &Settings) -> Option<Rgb16> {
    let s = &*s.effective();
    if !Session::uses_spp(s) || s.view != View::Developed || !base.serves(s, None) {
        return None;
    }
    let [w, h] = size_of(cal);
    let detail = detail_spp(cal, base, s);
    Some(spp_with_look(cal, base, s, None, false, crate::look::Geo { camera: cal.orientation, detail, ..crate::look::Geo::full(w, h) }))
}

/// Crop at full resolution from a shared base (like [`Session::render_region`]); `None` as in [`full_from_base`].
pub fn region_from_base(cal: &Calibration, base: &SppBase, s: &Settings, region: [usize; 4]) -> Option<Rgb16> {
    if crate::local::active(s) && !crate::local::region_possible(s) {
        let full = full_from_base(cal, base, s)?;
        return Some(crate::local::crop(&full, region));
    }
    // the crop plus the reach of every stage with a neighbourhood ([`crate::region::margin`])
    let size = size_of(cal);
    let m = crate::region::margin(s, size);
    if m == 0 {
        return region_plain_from_base(cal, base, s, region);
    }
    let r = crate::local::expand(region, m, size);
    let img = region_plain_from_base(cal, base, s, r)?;
    Some(crate::local::crop(&img, [region[0] - r[0], region[1] - r[1], region[2], region[3]]))
}

fn region_plain_from_base(cal: &Calibration, base: &SppBase, s: &Settings, region: [usize; 4]) -> Option<Rgb16> {
    let s = &*s.effective();
    if !Session::uses_spp(s) || s.view != View::Developed || !base.serves(s, Some(region)) {
        return None;
    }
    let [w, h] = size_of(cal);
    let geo = crate::look::Geo { full_w: w, full_h: h, off_x: region[0], off_y: region[1], scale: 1.0, camera: cal.orientation, detail: detail_spp(cal, base, s) };
    Some(spp_with_look(cal, base, s, Some(region), false, geo))
}

/// A crop whose exact base is not there.
pub const BASE_MISSING: &str = "exact base missing";

/// The film on an enlarged crop: exposed on the processor.
const GRAIN_LOUPE: Cause = Cause::Planned("grain loupe");

/// The picture was computed on the card but did not come back.
const NOT_READ: Cause = Cause::Evaded("read back failed");

/// Is the picture one rendering of the output stage? Not under a film (it is exposed on the processor), not in the
/// inspection views, not where the profile amount mixes two renderings.
fn one_rendering(cal: &Calibration, s: &Settings) -> OnCard<()> {
    if s.film.is_active() {
        return Err(Cause::Planned("film"));
    }
    if s.view != View::Developed {
        return Err(Cause::Planned("view"));
    }
    if crate::profile::neutral(cal, s).is_some() { Err(Cause::Planned("profile amount")) } else { Ok(()) }
}

/// What keeps the output stage and its look on the processor with these (effective) settings, known before anything is
/// computed (`None`: the card takes it, unless the picture itself speaks against it). `grey`: from a black and white base
/// ([`crate::SppKey::mono`]).
pub fn output_on_processor(cal: &Calibration, s: &Settings, grey: bool) -> Option<&'static str> {
    one_rendering(cal, s).err().map(Cause::text).or(grey.then_some("grey base")).or_else(|| crate::settings_on_processor(s, s.fill_light != 0.0))
}

/// What keeps these (effective) settings from a wide-gamut output ([`wide_display_possible`]).
pub fn no_wide_display(cal: &impl crate::calib::CameraClass, s: &Settings) -> Option<&'static str> {
    if s.view != View::Developed {
        Some("view")
    } else if s.film.is_active() {
        Some("film")
    } else if s.monochrome {
        Some("black and white")
    } else if cal.model() == crate::calib::Model::Classic {
        Some("older Sigma camera")
    } else {
        None
    }
}

/// The wide output `out` through the look stage and back from the card.
fn wide_look(out: &crate::sigma_out_gpu::Output, s: &Settings, geo: crate::look::Geo) -> OnCard<Linear> {
    let (width, height) = (out.width(), out.height());
    let data = crate::look::wide::apply_resident(out, s, geo).ok_or(NOT_READ)?;
    Ok(Linear { width, height, data, detail: None, haze: None, toneq: None, fog: None, highlights: None, mono: false })
}

/// Output stage on Sigma's base plus the look stage, for the whole image or a crop (`fine` as in
/// [`render_from_spp_with`]). On the graphics card when it can: the base stays resident there, the output goes into the
/// look chain on the card and comes back once ([`crate::counts_output`], [`crate::look::apply_resident`]); otherwise the
/// processor path. Film and the profile amount always take the processor path.
fn spp_with_look(cal: &Calibration, base: &SppBase, s: &Settings, region: Option<[usize; 4]>, fine: bool, geo: crate::look::Geo) -> Rgb16 {
    spp_with_look_then(cal, base, s, region, fine, geo, None).0
}

/// [`spp_with_look`] followed by `tail` (the crop) on the card before the single read back; the flag says whether
/// `tail` was applied (otherwise the caller applies it on the processor).
fn spp_with_look_then(cal: &Calibration, base: &SppBase, s: &Settings, region: Option<[usize; 4]>, fine: bool, geo: crate::look::Geo, tail: Option<&dyn pools::GpuStage>) -> (Rgb16, bool) {
    let card = || one_rendering(cal, s).and_then(|()| {
        let fill = (s.fill_light != 0.0).then(|| base.fill_map());
        // a part of the base is not kept on the card (the whole base follows or another part replaces it)
        let out = crate::counts_output(&base.counts, region.map(|r| base.local(r)), cal, s, &base.matrix(cal), fill, fine, base.is_whole())?;
        crate::look::apply_resident_then(&out, s, geo, tail).ok_or(NOT_READ)
    });
    let step = match settled(card) {
        Ok(done) => return done,
        Err(step) => step,
    };
    let mut img = render_from_spp_with(cal, base, s, region, fine);
    drop(step);
    crate::look::apply(&mut img, s, geo);
    (img, false)
}

/// Is there a wide-gamut output for these (effective) settings? Not for film (its output is defined in sRGB),
/// monochrome, Classic cameras and the sensor/pipeline views.
pub fn wide_display_possible(cal: &impl crate::calib::CameraClass, s: &Settings) -> bool {
    no_wide_display(cal, s).is_none()
}

/// Wide-gamut display from a shared base, without any session lock: the whole image (`region = None`) or a crop
/// as extended sRGB-encoded floats including the look stage, as [`Session::render_full_wide`] computes it from
/// the base. `None` when the settings do not use the base, it does not fit them, there is no wide output (see
/// [`wide_display_possible`]) or a crop has local adjustments (they need the whole image).
pub fn wide_from_base(cal: &Calibration, base: &SppBase, s: &Settings, region: Option<[usize; 4]>) -> Option<Linear> {
    if region.is_some() && crate::local::active(s) {
        return None;
    }
    let s = &*s.effective();
    let [w, h] = size_of(cal);
    // a crop: plus the reach of every stage with a neighbourhood ([`crate::region::margin`]), cut off afterwards
    let outer = region.map(|r| region_input(s, [w, h], r));
    if !Session::uses_spp(s) || !base.serves(s, outer) || !wide_display_possible(cal, s) {
        return None;
    }
    let m = base.matrix(cal);
    let fill = (s.fill_light != 0.0).then(|| base.fill_map());
    base.ensure_fog(s);
    let haze = (s.dehaze != 0.0).then(|| base.haze());
    let toneq = base.toneq(cal, s);
    let n = crate::profile::neutral(cal, s);
    let (ox, oy) = outer.map_or((0, 0), |r| (r[0], r[1]));
    let geo = crate::look::Geo { full_w: w, full_h: h, off_x: ox, off_y: oy, scale: 1.0, camera: cal.orientation, detail: detail_spp(cal, base, s) };
    let crop = |img: Linear| match (outer, region) {
        (Some(o), Some(r)) => crop_margin(img, o, r),
        _ => img,
    };
    let step = match settled(|| wide_on_card(cal, base, s, outer, false, geo)) {
        Ok(img) => return Some(crop(img)),
        Err(step) => step,
    };
    let mut img = crate::profile::mix_f32(s, n.as_ref(), |t| match outer {
        None => crate::render_counts_wide_with_haze(&base.counts, cal, t, &m, fill, haze.map(|h| &**h), toneq.as_ref()),
        Some(r) => {
            let (counts, map, haze, toneq) = crop_with_map_haze(&base.counts, fill, haze, toneq.as_ref(), base.local(r));
            crate::render_counts_wide_with_haze(&counts, cal, t, &m, map.as_deref(), haze.as_deref(), toneq.as_ref())
        }
    });
    drop(step);
    crate::look::wide::apply(&mut img.data, img.width, img.height, s, geo).ok()?;
    Some(crop(img))
}

/// The wide-gamut output on Sigma's base plus the look stage on the card, for the whole image or `region`
/// ([`crate::counts_output_wide`], [`crate::look::wide::apply_resident`]): the base stays resident, the output goes into the
/// look chain on the card and comes back once. An error when the card cannot (the processor path then computes it).
fn wide_on_card(cal: &Calibration, base: &SppBase, s: &Settings, region: Option<[usize; 4]>, fine: bool, geo: crate::look::Geo) -> OnCard<Linear> {
    one_rendering(cal, s)?;
    let fill = (s.fill_light != 0.0).then(|| base.fill_map());
    base.ensure_fog(s);
    let haze = (s.dehaze != 0.0).then(|| base.haze());
    let toneq = base.toneq(cal, s);
    let out = crate::counts_output_wide(&base.counts, region.map(|r| base.local(r)), cal, s, &base.matrix(cal), fill, haze.map(|h| &**h), toneq.as_ref(), fine, base.is_whole())?;
    wide_look(&out, s, geo)
}

/// The crop `region` of an image computed for the larger crop `outer` (`region` plus its margin, see
/// [`crate::region::margin`]).
fn crop_margin(img: Linear, outer: [usize; 4], region: [usize; 4]) -> Linear {
    let (x, y) = (region[0] - outer[0], region[1] - outer[1]);
    let (w, h) = (region[2].min(img.width - x), region[3].min(img.height - y));
    if (x, y, w, h) == (0, 0, img.width, img.height) {
        return img;
    }
    img.crop(x, y, w, h)
}

/// Grain loupe from a shared base (like [`Session::render_grain_region`]; 100 % keeps [`region_from_base`]).
/// `Err`: the base does not fit the settings (the session path is needed) or the film computation failed.
pub fn grain_region_from_base(cal: &Calibration, base: &SppBase, s: &Settings, region: [usize; 4], factor: usize) -> Result<Rgb16, String> {
    if factor <= 1 || !s.film.is_active() || crate::local::active(s) {
        return region_from_base(cal, base, s, region).ok_or_else(|| "Basis passt nicht zu den Einstellungen".to_string());
    }
    let s = &*s.effective();
    if !Session::uses_spp(s) || s.view != View::Developed || !base.serves(s, None) {
        return Err("Basis passt nicht zu den Einstellungen".into());
    }
    let _step = on_processor(pools::Stage::SigmaOut, Some(GRAIN_LOUPE));
    let [fw, fh] = size_of(cal);
    let [x, y, w, h] = region;
    let x = x.min(fw - 1);
    let y = y.min(fh - 1);
    let w = w.max(1).min(fw - x);
    let h = h.max(1).min(fh - y);
    let m = crate::film::margin(&s.film, fw, fh);
    let ex = x.saturating_sub(m);
    let ey = y.saturating_sub(m);
    let ew = (x + w + m).min(fw) - ex;
    let eh = (y + h + m).min(fh) - ey;
    let r = [ex, ey, ew, eh];
    let matrix = base.matrix(cal);
    let fill = (s.fill_light != 0.0).then(|| base.fill_map());
    base.ensure_fog(s);
    let haze = (s.dehaze != 0.0).then(|| base.haze());
    let toneq = base.toneq(cal, s);
    let (counts, map, haze, toneq) = crop_with_map_haze(&base.counts, fill, haze, toneq.as_ref(), r);
    let scene = crate::render_counts_scene_with_haze(&counts, cal, s, &matrix, map.as_deref(), haze.as_deref(), toneq.as_ref());
    let scene = crate::grain_detail::upscale(&scene, factor)?;
    let geo = crate::look::Geo { detail: detail_spp(cal, base, s), ..crate::grain_detail::geometry([fw, fh], [ex, ey], cal.orientation, factor) };
    let mut img = crate::film::develop(&scene, &crate::analog::film_settings(cal, s), geo)?;
    if s.profile_amount < 1.0 {
        let mut n = s.clone();
        n.film.active = false;
        n.profile_amount = 1.0;
        let plain = render_from_spp(cal, base, &n, Some(r));
        let linear = Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: plain.width, height: plain.height, data: plain.data.iter().map(|&v| v as f32).collect(), detail: None };
        let up = crate::grain_detail::upscale(&linear, factor)?;
        let plain = Rgb16 { width: up.width, height: up.height, data: up.data.iter().map(|&v| v.round() as u16).collect() };
        crate::profile::blend(&mut img, &plain, s.profile_amount.clamp(0.0, 1.0));
    }
    crate::look::apply(&mut img, s, geo);
    Ok(crate::film::crop_rgb16(&img, (x - ex) * factor, (y - ey) * factor, w * factor, h * factor))
}

/// Tone equalizer analysis of the whole image, computed once per mask setting and kept with the image (crops take their
/// part of it). The own pipeline's data are normalised to sensor saturation (white = 1). The same for the surroundings the
/// return of too bright highlights decides by.
fn attach_toneq(lin: &mut Linear, s: &Settings) {
    if let Some(c) = lin.highlights.as_ref().filter(|_| crate::highlight_return::asked(s).is_some()) {
        c.analyse(lin, 1.0);
    }
    if crate::tone_eq::wanted(s) && !lin.toneq.as_ref().is_some_and(|m| m.grid().fits(&s.tone_eq) && (m.width, m.height) == (lin.width, lin.height)) {
        let grid = crate::companions::toneq(crate::companions::Picture::of(lin), 1.0, &s.tone_eq);
        lin.toneq = Some(crate::tone_eq::Mask::full(std::sync::Arc::new(grid)));
    }
}

/// Dehaze analysis of the whole image, computed once and kept with the image (crops take their part of it).
fn attach_haze(lin: &mut Linear, s: &Settings) {
    if s.dehaze != 0.0 && lin.haze.is_none() {
        lin.haze = Some(std::sync::Arc::new(crate::companions::haze(crate::companions::Picture::of(lin))));
    }
}

/// Output stage on the SPP base `lin` (full image or crop): film or Sigma's tone curve. `haze`: the dehaze analysis
/// of the whole base (crops take their part of it). `fine`: interpolated tone curve instead of Sigma's tables.
#[allow(clippy::too_many_arguments)]
fn spp_output(cal: &Calibration, lin: &Linear, fill_map: Option<&[f32]>, haze: Option<&std::sync::Arc<crate::dehaze::HazeField>>, toneq: Option<&crate::tone_eq::Mask>, m: &crate::matrix::Mat3, s: &Settings, region: Option<[usize; 4]>, fine: bool) -> Rgb16 {
    if s.film.is_active() {
        // Film simulation instead of Sigma's tone curve; crops with margin (halation, DIR)
        let film = film_region(cal, lin.width, lin.height, cal.orientation, s, region, |r| {
            let (counts, map, haze, toneq) = crop_with_map_haze(lin, fill_map, haze, toneq, r);
            crate::render_counts_scene_with_haze(&counts, cal, s, m, map.as_deref(), haze.as_deref(), toneq.as_ref())
        });
        if let Some(img) = film {
            return img;
        }
    }
    let output = if fine { crate::render_counts_fine_with_haze } else { crate::render_counts_with_haze };
    match region {
        None => output(lin, cal, s, m, fill_map, haze.map(|h| &**h), toneq),
        Some(r) => {
            let (counts, map, haze, toneq) = crop_with_map_haze(lin, fill_map, haze, toneq, r);
            output(&counts, cal, s, m, map.as_deref(), haze.as_deref(), toneq.as_ref())
        }
    }
}

/// [`crop_with_map`] plus the matching part of the dehaze analysis (the whole image keeps it as is, a crop takes
/// its part, as [`Linear::crop`] does with an attached analysis).
#[allow(clippy::type_complexity)]
fn crop_with_map_haze<'a>(
    lin: &'a Linear,
    map: Option<&[f32]>,
    haze: Option<&std::sync::Arc<crate::dehaze::HazeField>>,
    toneq: Option<&crate::tone_eq::Mask>,
    region: [usize; 4],
) -> (std::borrow::Cow<'a, Linear>, Option<Vec<f32>>, Option<std::sync::Arc<crate::dehaze::HazeField>>, Option<crate::tone_eq::Mask>) {
    let [x, y, w, h] = region;
    let (x, y) = (x.min(lin.width - 1), y.min(lin.height - 1));
    let (w, h) = (w.min(lin.width - x).max(1), h.min(lin.height - y).max(1));
    let (crop, map) = crop_with_map(lin, map, region);
    let haze = haze.map(|f| if (x, y, w, h) == (0, 0, lin.width, lin.height) { f.clone() } else { std::sync::Arc::new(f.crop(x, y, w, h)) });
    let toneq = toneq.map(|m| m.crop(x, y, w, h));
    (crop, map, haze, toneq)
}

/// Crop `[x, y, w, h]` (clipped to the image) together with the matching part of the Fill Light map.
fn crop_with_map<'a>(lin: &'a Linear, map: Option<&[f32]>, region: [usize; 4]) -> (std::borrow::Cow<'a, Linear>, Option<Vec<f32>>) {
    let [x, y, w, h] = region;
    let (x, y) = (x.min(lin.width - 1), y.min(lin.height - 1));
    let (w, h) = (w.min(lin.width - x).max(1), h.min(lin.height - y).max(1));
    if (x, y, w, h) == (0, 0, lin.width, lin.height) {
        return (std::borrow::Cow::Borrowed(lin), map.map(<[f32]>::to_vec));
    }
    let map = map.map(|m| (y..y + h).flat_map(|yy| m[yy * lin.width + x..yy * lin.width + x + w].iter().copied()).collect());
    (std::borrow::Cow::Owned(lin.crop(x, y, w, h)), map)
}

/// Film simulation for the full image (`region = None`) or a crop at full
/// resolution: `scene` returns the scene-linear image of a rectangle; crops are computed with
/// a margin ([`crate::film::margin`]) and then cropped so that halation, DIR couplers
/// and grain sit as in the full image. `None` on errors (missing data) → Sigma's tone curve.
fn film_region(
    cal: &Calibration,
    full_w: usize,
    full_h: usize,
    camera: u8,
    s: &Settings,
    region: Option<[usize; 4]>,
    scene: impl FnOnce([usize; 4]) -> Linear,
) -> Option<Rgb16> {
    let [x, y, w, h] = region.unwrap_or([0, 0, full_w, full_h]);
    let (x, y) = (x.min(full_w - 1), y.min(full_h - 1));
    let (w, h) = (w.min(full_w - x).max(1), h.min(full_h - y).max(1));
    let m = if region.is_some() { crate::film::margin(&s.film, full_w, full_h) } else { 0 };
    let (ex, ey) = (x.saturating_sub(m), y.saturating_sub(m));
    let (ew, eh) = ((x + w + m).min(full_w) - ex, (y + h + m).min(full_h) - ey);
    let lin = scene([ex, ey, ew, eh]);
    let geo = crate::look::Geo { full_w, full_h, off_x: ex, off_y: ey, scale: 1.0, camera, detail: None };
    let img = crate::film::develop(&lin, &crate::analog::film_settings(cal, s), geo).map_err(film_error).ok()?;
    Some(if (ex, ey, ew, eh) == (x, y, w, h) { img } else { crate::film::crop_rgb16(&img, x - ex, y - ey, w, h) })
}

fn film_error(e: String) {
    eprintln!("film simulation: {e}");
}

/// Fill Light map of a preview: computed on first use (the Fill Light slider away from 0; the output ignores the map
/// otherwise) or ahead of it in the background ([`Preview::compute_fill_map`], scheduled by the app once the preview is
/// shown). Nobody ever waits for another caller's computation: a caller that finds no map computes it itself and the
/// first one to finish is kept. The slider thus never waits behind a slow background run (at worst the map is computed
/// twice, with the same function, so the result is the same either way).
#[derive(serde::Serialize, serde::Deserialize)]
pub struct FillMap {
    kind: FillKind,
    /// computed when first needed (not sent: the receiver computes it again)
    #[serde(skip)]
    map: std::sync::OnceLock<Vec<f32>>,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum FillKind {
    /// sensor preview: no map
    None,
    /// own pipeline ([`filllight::log_gain_map`])
    Own,
    /// counts of Sigma's base ([`filllight::log_gain_map_counts`])
    Counts,
}

impl FillMap {
    fn new(kind: FillKind) -> Self {
        Self { kind, map: std::sync::OnceLock::new() }
    }

    /// The map of `lin` for the settings: `None` when they do not use it (Fill Light 0) or there is none.
    fn for_settings(&self, lin: &Linear, cal: &Calibration, s: &Settings) -> Option<&[f32]> {
        if s.fill_light == 0.0 {
            return None;
        }
        self.get(lin, cal)
    }

    /// The map of `lin` (computed now if needed, without waiting for a computation already running elsewhere); `None`
    /// for a sensor preview.
    pub fn get(&self, lin: &Linear, cal: &Calibration) -> Option<&[f32]> {
        if self.kind == FillKind::None {
            return None;
        }
        Some(self.get_or_compute(|| match self.kind {
            FillKind::Own => crate::companions::fill_map_own(lin, cal),
            _ => crate::companions::fill_map_counts(lin),
        }))
    }

    /// The stored map, or `compute` run here; a computation that finished meanwhile wins and ours (identical) is
    /// dropped. Never waits for another caller.
    fn get_or_compute(&self, compute: impl FnOnce() -> Vec<f32>) -> &[f32] {
        if let Some(m) = self.map.get() {
            return m;
        }
        let _ = self.map.set(compute());
        self.map.get().expect("set above")
    }

    /// Does this preview have a Fill Light map at all (not a sensor preview)?
    pub fn applies(&self) -> bool {
        self.kind != FillKind::None
    }

    /// Has the map been computed?
    pub fn is_computed(&self) -> bool {
        self.map.get().is_some()
    }
}

/// Preview data: downscaled linear image plus its own Fill Light map.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Preview {
    pub lin: Linear,
    pub fill_map: FillMap,
    pub factor: usize,
    /// Set if `lin` contains SPP counts: base key (colour mode, noise sliders)
    /// and matrix of the computation
    pub spp: Option<(crate::SppKey, crate::matrix::Mat3)>,
    /// Damaged Sigma file: state of each plane per row of `lin` (see [`crate::damaged::Damage::row_states`]),
    /// for the "rescued areas" marking of the sensor views
    pub rescue_rows: Option<std::sync::Arc<Vec<[u8; 3]>>>,
    /// The photo whose sharpening statistics this preview measures (canonical preview) or reads (smaller steps), see
    /// [`crate::detail_stats`]; `None` without a known photo (measured on the preview itself).
    pub detail: Option<crate::detail_stats::DetailRef>,
}

/// Detail for the sharpness slider in a downscaled preview: SPP's way gets its own detail image; the Classic
/// output step only a marker with the scale `√(1/factor)` (empty high-pass) – the render builds the preview's
/// high-pass from the linear codes it computes anyway (`classic_new::detail::preview_high_pass`).
fn preview_sharp_detail(lin: &Linear, d: &crate::sharpness::SharpDetail, factor: usize) -> crate::sharpness::SharpDetail {
    if d.is_classic_high_pass() {
        crate::sharpness::SharpDetail { l: Vec::new(), base: crate::sharpness::CLASSIC_HIGH_PASS, scale: (1.0 / factor.max(1) as f64).sqrt() as f32 }
    } else {
        crate::sharpness::preview_detail(lin, d.base, factor)
    }
}

impl Preview {
    /// Develop preview: noise reduction directly at preview size
    /// (radii and noise model scaled by the factor) plus Fill Light map.
    pub fn developed(mut lin: Linear, factor: usize, cal: &Calibration, s: &Settings) -> Self {
        if s.denoise {
            crate::denoise_gpu::denoise_scaled(&mut lin, cal, DenoiseSliders::new(s.nr_luma, s.nr_chroma), factor);
        }
        Self { lin, fill_map: FillMap::new(FillKind::Own), factor, spp: None, rescue_rows: None, detail: None }
    }

    /// [`Self::developed`] for the photo at `path` with the settings in effect, including the lens profile correction
    /// of Sigma's base ([`Settings::own_key`]): the fast preview, grid previews and the exact base then have the same
    /// geometry (crop, masks and focus frame do not move when the base arrives).
    pub fn developed_at(mut lin: Linear, factor: usize, cal: &Calibration, s: &Settings, path: &Path) -> Self {
        let s = &*s.effective();
        let first = lin.highlights.take();
        if s.denoise {
            crate::denoise_gpu::denoise_scaled(&mut lin, cal, DenoiseSliders::new(s.nr_luma, s.nr_chroma), factor);
        }
        let lens = s.lens_geo_key_at(path);
        if let Some(g) = &lens {
            lin = crate::lens::correct_base(path, g, lin);
        }
        lin.highlights = Some(crate::highlight_return::Carried::of_own(path, lens, [lin.width, lin.height], false).made_of(first));
        let detail = crate::detail_stats::DetailRef::measure(crate::detail_stats::source_id(path, DETAIL_OWN));
        Self { lin, fill_map: FillMap::new(FillKind::Own), factor, spp: None, rescue_rows: None, detail }
    }

    /// Sensor preview without processing.
    pub fn plain(lin: Linear, factor: usize) -> Self {
        Self { lin, fill_map: FillMap::new(FillKind::None), factor, spp: None, rescue_rows: None, detail: None }
    }

    /// Preview from the SPP base (counts), downscaled.
    pub fn from_spp(base: &SppBase, matrix: crate::matrix::Mat3, max_edge: usize) -> Self {
        let factor = base.counts.width.max(base.counts.height).div_ceil(max_edge).max(1);
        let mut lin = base.counts.downsample(factor);
        // Sharpness slider in the preview: own detail image of the downscaled counts
        // (approximation, as SPP does for downscaled images; 1:1 is exact)
        if factor > 1 {
            if let Some(d) = base.counts.detail.as_ref() {
                lin.detail = Some(std::sync::Arc::new(preview_sharp_detail(&lin, d, factor)));
            }
        }
        let detail = crate::detail_stats::DetailRef::measure(crate::detail_stats::source_id(&base.path, DETAIL_SPP));
        Self { lin, fill_map: FillMap::new(FillKind::Counts), factor, spp: Some((base.key.clone(), matrix)), rescue_rows: None, detail }
    }

    /// Smaller scale step of this preview (longer edge about `max_edge`, whole divisor of the size).
    /// `None`: the image is already small enough, use the original.
    pub fn scaled(&self, _cal: &Calibration, max_edge: usize) -> Option<Preview> {
        let k = self.lin.width.max(self.lin.height).div_ceil(max_edge.max(1));
        if k <= 1 {
            return None;
        }
        let mut lin = self.lin.downsample(k);
        if let Some(d) = self.lin.detail.as_ref() {
            lin.detail = Some(std::sync::Arc::new(preview_sharp_detail(&lin, d, self.factor * k)));
        }
        let fill_map = FillMap::new(self.fill_map.kind);
        // a smaller step reads the statistics of the canonical preview
        let detail = self.detail.map(|r| crate::detail_stats::DetailRef { canonical: false, ..r });
        Some(Self { lin, fill_map, factor: self.factor * k, spp: self.spp.clone(), rescue_rows: None, detail })
    }

    /// Compute the Fill Light map now unless it is there or this is a sensor preview (the app runs this in the
    /// background once the preview is shown, so that the first move of the slider finds it ready).
    pub fn compute_fill_map(&self, cal: &Calibration) {
        if self.fill_map.applies() && !self.fill_map.is_computed() {
            self.fill_map.get(&self.lin, cal);
        }
    }

    pub fn render(&self, cal: &Calibration, s: &Settings) -> Rgb16 {
        let s = &*s.effective();
        // canonical preview: crops of the same state wait for its sharpening statistics (`detail_stats::wait_ready`)
        if let Some(r) = self.detail.filter(|r| r.canonical) {
            crate::detail_stats::begin(r.source, s);
        }
        let step = match settled(|| self.render_resident(cal, s)) {
            Ok(img) => return img,
            Err(step) => step,
        };
        let mut img = self.render_base_effective(cal, s);
        drop(step);
        if let (true, Some(rows)) = (s.view_rescue && s.view != View::Developed && !s.view.is_stage(), &self.rescue_rows) {
            crate::damaged::mark_rows(&mut img, rows, s.view);
        }
        let f = self.factor;
        let geo = crate::look::Geo { full_w: self.lin.width * f, full_h: self.lin.height * f, off_x: 0, off_y: 0, scale: f as f32, camera: cal.orientation, detail: self.detail };
        crate::look::apply(&mut img, s, geo);
        img
    }

    /// [`Self::render`] on the graphics card, exact and fast preview alike: the preview's counts (layers) stay on the card, a
    /// slider move uploads only the parameters and the tone table, output and look chain run there and the image comes
    /// back once ([`crate::counts_output`]). `None`: the processor path (film, profile amount, a step the card does not
    /// have).
    fn render_resident(&self, cal: &Calibration, s: &Settings) -> OnCard<Rgb16> {
        one_rendering(cal, s)?;
        // noise brake only at full resolution, as in [`Self::render_base_core`]
        let no_brake;
        let s = if self.factor > 1 && s.noise_brake != crate::NoiseBrake::Off {
            no_brake = Settings { noise_brake: crate::NoiseBrake::Off, ..s.clone() };
            &no_brake
        } else {
            s
        };
        let map = self.fill_map.for_settings(&self.lin, cal, s);
        let out = match &self.spp {
            Some((_, matrix)) => crate::counts_output(&self.lin, None, cal, s, matrix, map, false, true),
            None => crate::own_output(&self.lin, None, cal, s, map, false),
        }?;
        crate::look::apply_resident(&out, s, self.geo(cal)).ok_or(NOT_READ)
    }

    /// Like [`Self::render`], but as extended (unclipped) sRGB-encoded floats for a wide-gamut display:
    /// colours outside sRGB stay as values below 0 or above 1 (output stage as in the wide-gamut export,
    /// Sigma's tone table unchanged inside its range, then the look stage in floating point). `None` where
    /// the output is defined in sRGB or holds no colour beyond it: film simulation, Classic cameras,
    /// monochrome, sensor and pipeline views.
    pub fn render_wide(&self, cal: &Calibration, s: &Settings) -> Result<Option<Linear>, String> {
        let s = &*s.effective();
        if s.view != View::Developed || s.film.is_active() || s.monochrome || cal.is_classic() {
            return Ok(None);
        }
        let step = match settled(|| self.render_wide_resident(cal, s)) {
            Ok(img) => return Ok(Some(img)),
            Err(step) => step,
        };
        let n = crate::profile::neutral(cal, s);
        let mut img = crate::profile::mix_f32(s, n.as_ref(), |t| self.render_wide_core(cal, t));
        drop(step);
        crate::look::wide::apply(&mut img.data, img.width, img.height, s, self.geo(cal))?;
        Ok(Some(img))
    }

    /// [`Self::render_wide`] on the graphics card as [`Self::render_resident`]: the wide output of the preview's counts
    /// ([`crate::counts_output_wide`]) goes into the look chain on floats and comes back once. `None`: the processor path.
    fn render_wide_resident(&self, cal: &Calibration, s: &Settings) -> OnCard<Linear> {
        one_rendering(cal, s)?;
        let no_brake;
        let s = if self.factor > 1 && s.noise_brake != crate::NoiseBrake::Off {
            no_brake = Settings { noise_brake: crate::NoiseBrake::Off, ..s.clone() };
            &no_brake
        } else {
            s
        };
        let map = self.fill_map.for_settings(&self.lin, cal, s);
        let out = match &self.spp {
            Some((_, matrix)) => crate::counts_output_wide(&self.lin, None, cal, s, matrix, map, None, None, false, true),
            None => crate::own_output_wide(&self.lin, None, cal, s, map, false),
        }?;
        wide_look(&out, s, self.geo(cal))
    }

    fn render_wide_core(&self, cal: &Calibration, s: &Settings) -> Linear {
        // noise brake only at full resolution, as in [`Self::render_base_core`]
        let no_brake;
        let s = if self.factor > 1 && s.noise_brake != crate::NoiseBrake::Off {
            no_brake = Settings { noise_brake: crate::NoiseBrake::Off, ..s.clone() };
            &no_brake
        } else {
            s
        };
        let map = self.fill_map.for_settings(&self.lin, cal, s);
        match &self.spp {
            Some((_, matrix)) => crate::render_counts_wide_with_haze(&self.lin, cal, s, matrix, map, None, None),
            None => crate::render_wide(&self.lin, cal, s, map, false),
        }
    }

    /// Position of the preview in the full image (for grain, vignette).
    fn geo(&self, cal: &Calibration) -> crate::look::Geo {
        let f = self.factor;
        crate::look::Geo { full_w: self.lin.width * f, full_h: self.lin.height * f, off_x: 0, off_y: 0, scale: f as f32, camera: cal.orientation, detail: self.detail }
    }

    /// Scene-linear image (input of the film simulation) of this preview.
    fn scene(&self, cal: &Calibration, s: &Settings, map: Option<&[f32]>) -> Linear {
        match &self.spp {
            Some((_, matrix)) => crate::render_counts_scene(&self.lin, cal, s, matrix, map),
            None => crate::render_scene(&self.lin, cal, s, map),
        }
    }

    /// Small scene-linear image (longer edge ≤ `max_edge`) with its position in the full image, for
    /// [`crate::film::thumbnails`] (image grid of all films).
    pub fn film_scene(&self, cal: &Calibration, s: &Settings, max_edge: usize) -> (Linear, crate::look::Geo) {
        let s = &*s.effective();
        let k = self.lin.width.max(self.lin.height).div_ceil(max_edge.max(1)).max(1);
        let small = self.lin.downsample(k);
        let full = self.fill_map.for_settings(&self.lin, cal, s);
        let map: Option<Vec<f32>> = full.map(|m| {
            if k > 1 {
                (0..small.height)
                    .flat_map(|y| (0..small.width).map(move |x| (y, x)))
                    .map(|(y, x)| m[(y * k) * self.lin.width + x * k])
                    .collect()
            } else {
                m.to_vec()
            }
        });
        let scene = match &self.spp {
            Some((_, matrix)) => crate::render_counts_scene(&small, cal, s, matrix, map.as_deref()),
            None => crate::render_scene(&small, cal, s, map.as_deref()),
        };
        let f = self.factor * k;
        let geo = crate::look::Geo { full_w: small.width * f, full_h: small.height * f, off_x: 0, off_y: 0, scale: f as f32, camera: cal.orientation, detail: None };
        (scene, geo)
    }

    /// Like [`Self::render`], but without the look stage (Sigma tone curve, finished without look).
    pub fn render_base(&self, cal: &Calibration, s: &Settings) -> Rgb16 {
        self.render_base_effective(cal, &s.effective())
    }

    fn render_base_effective(&self, cal: &Calibration, s: &Settings) -> Rgb16 {
        let n = crate::profile::neutral(cal, s);
        crate::profile::mix(s, n.as_ref(), |t| self.render_base_core(cal, t))
    }

    fn render_base_core(&self, cal: &Calibration, s: &Settings) -> Rgb16 {
        // The noise brake acts on fine colour noise that the downscaled preview averages out anyway: only at
        // full resolution (100 % view, export), so Fill Light stays fast in the fitted view.
        let no_brake;
        let s = if self.factor > 1 && s.noise_brake != crate::NoiseBrake::Off {
            no_brake = Settings { noise_brake: crate::NoiseBrake::Off, ..s.clone() };
            &no_brake
        } else {
            s
        };
        let map = self.fill_map.for_settings(&self.lin, cal, s);
        if s.film.is_active() && s.view == View::Developed {
            if let Some(img) = crate::film::develop(&self.scene(cal, s, map), &crate::analog::film_settings(cal, s), self.geo(cal)).map_err(film_error).ok() {
                return img;
            }
        }
        match &self.spp {
            // Different colour mode/white balance than computed: render_counts converts linearly.
            Some((_, matrix)) => crate::render_counts(&self.lin, cal, s, matrix, map),
            None => render(&self.lin, cal, s, map),
        }
    }
}

#[cfg(test)]
mod fill_map_tests {
    use super::*;
    use std::sync::{mpsc, Arc};

    /// A caller never waits for a computation running elsewhere (e.g. the background run): it computes itself, and the
    /// first result stored is the one everybody gets.
    #[test]
    fn caller_does_not_wait_for_running_computation() {
        let map = Arc::new(FillMap::new(FillKind::Counts));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let slow = {
            let map = map.clone();
            sysdirs::thread::spawn(move || {
                map.get_or_compute(|| {
                    started_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    vec![2.0; 4]
                })
                .to_vec()
            })
        };
        started_rx.recv().unwrap();
        // the slow computation is blocked until released: this call must return on its own
        assert_eq!(map.get_or_compute(|| vec![1.0; 4]), &[1.0; 4]);
        assert!(map.is_computed());
        release_tx.send(()).unwrap();
        // the slow one finished later and gets the stored (first) value
        assert_eq!(slow.join().unwrap(), vec![1.0; 4]);
    }

    /// A stored map is returned as it is, without computing again.
    #[test]
    fn stored_map_is_reused() {
        let map = FillMap::new(FillKind::Own);
        assert!(!map.is_computed());
        map.get_or_compute(|| vec![0.5; 3]);
        assert_eq!(map.get_or_compute(|| unreachable!("computed twice")), &[0.5; 3]);
    }

    /// The map computed ahead ([`Preview::compute_fill_map`]) is bit-identical to the one computed on demand, for the
    /// own pipeline and for Sigma's base. Needs a Merrill file without people: `GRAINEO_TEST_FILL_PHOTO`.
    #[test]
    fn ahead_equals_on_demand() {
        let Some(path) = std::env::var_os("GRAINEO_TEST_FILL_PHOTO").map(PathBuf::from) else { return };
        let session = Session::open(&path).unwrap();
        let s = Settings::default();
        let (small, factor) = session.preview_linear(2400);
        let own = Preview::developed_at(small, factor, &session.cal, &s, &path);
        own.compute_fill_map(&session.cal);
        assert!(own.fill_map.is_computed());
        assert!(own.fill_map.get(&own.lin, &session.cal).unwrap() == crate::filllight::log_gain_map(&own.lin, &session.cal).as_slice());
        let base = session.ensure_spp(&s).unwrap();
        let spp = Preview::from_spp(&base, base.matrix(&session.cal), 2400);
        spp.compute_fill_map(&session.cal);
        assert!(spp.fill_map.get(&spp.lin, &session.cal).unwrap() == crate::filllight::log_gain_map_counts(&spp.lin).as_slice());
        // the render with Fill Light is the same whether the map was there before or not
        let mut lit = s.clone();
        lit.fill_light = 0.5;
        let fresh = Preview::from_spp(&base, base.matrix(&session.cal), 2400);
        assert!(spp.render(&session.cal, &lit).data == fresh.render(&session.cal, &lit).data);
        // a sensor preview has none
        let plain = Preview::plain(own.lin.clone(), factor);
        plain.compute_fill_map(&session.cal);
        assert!(!plain.fill_map.is_computed());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fnv(data: &[u16]) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for v in data {
            for b in v.to_le_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
        h
    }

    fn test_files() -> Vec<PathBuf> {
        let Some(dir) = std::env::var_os("GRAINEO_TEST_MERRILL_DIR").map(PathBuf::from) else { return Vec::new() };
        ["DP2M5418.X3F", "DP2M5412.X3F"].iter().map(|n| dir.join(n)).filter(|p| p.is_file()).collect()
    }

    /// Reference hashes of crops and whole images with Fill Light, Dehaze and film, from the Sigma base (run
    /// before and after a change of the session, the lines must not change). `cargo test --release -p
    /// develop reference_hashes -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn reference_hashes() {
        for path in test_files() {
            let mut session = Session::open(&path).unwrap();
            for film in [false, true] {
                let mut s = Settings::default();
                s.dehaze = 0.3;
                s.fill_light = 0.5;
                if film {
                    s.film.active = true;
                    s.film.stock = "kodak_trix_400".into();
                }
                let full = session.render_full(&s).unwrap();
                let region = session.render_region(&s, [400, 300, 800, 600]).unwrap();
                println!("ref {} film={film}: full {:016x} region {:016x}", path.file_name().unwrap().to_string_lossy(), fnv(&full.data), fnv(&region.data));
            }
        }
    }
}

/// 16-bit export from a Merrill base: true 16-bit gradations instead of Sigma's tables (at most 4096 levels per
/// channel), deviating from the table output by a fraction of an 8-bit step. Photo: `GRAINEO_TEST_MERRILL_PHOTO`
/// (a Merrill X3F, e.g. a still life); skipped without it.
#[cfg(test)]
mod fine_output_tests {
    use super::*;

    fn levels(img: &Rgb16, c: usize) -> usize {
        let mut seen = vec![false; 65536];
        img.data.iter().skip(c).step_by(3).for_each(|&v| seen[v as usize] = true);
        seen.iter().filter(|&&b| b).count()
    }

    #[test]
    fn fine_against_tables() {
        let Some(path) = std::env::var_os("GRAINEO_TEST_MERRILL_PHOTO").map(PathBuf::from).filter(|p| p.is_file()) else { return };
        let s = Settings::default();
        let mut session = Session::open(&path).unwrap();
        let base = session.ensure_spp(&s).unwrap();
        let cal = session.cal.clone();
        let tables = render_from_spp(&cal, &base, &s, None);
        let fine = render_from_spp_with(&cal, &base, &s, None, true);
        assert_eq!(tables.data, render_from_spp(&cal, &base, &s, None).data, "table output stays as it was");
        assert_eq!(tables.data.len(), fine.data.len());
        let (mut sum, mut max) = (0u64, 0u16);
        for (&a, &b) in tables.data.iter().zip(&fine.data) {
            let d = a.abs_diff(b);
            sum += d as u64;
            max = max.max(d);
        }
        let mean = sum as f64 / tables.data.len() as f64;
        let lv: Vec<(usize, usize)> = (0..3).map(|c| (levels(&tables, c), levels(&fine, c))).collect();
        eprintln!("fine against tables: mean {mean:.2}, max {max} of 65535, levels (tables, fine) {lv:?}");
        assert!(mean < 257.0 * 0.1 && max <= 64, "mean {mean}, max {max}");
        assert!(lv.iter().all(|&(_, f)| f > 30_000), "levels {lv:?}");
    }
}

/// The Sigma base is shared: rendering from it needs no session lock.
#[cfg(test)]
mod session_shared_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn test_file() -> Option<PathBuf> {
        let dir = std::env::var_os("GRAINEO_TEST_MERRILL_DIR").map(PathBuf::from)?;
        Some(dir.join("DP2M5418.X3F")).filter(|p| p.is_file())
    }

    fn settings() -> Settings {
        let mut s = Settings::default();
        s.dehaze = 0.3;
        s.fill_light = 0.5;
        s
    }

    /// `has_spp_for` reads only the key hash: true after install, false for another key and after `release_heavy`.
    #[test]
    fn has_spp_for_without_lock() {
        let Some(path) = test_file() else { return };
        let mut session = Session::open(&path).unwrap();
        let s = Settings::default();
        assert!(!session.has_spp_for(&s));
        let counts = crate::diskcache::working_key(&path, &s.spp_key(&path), &std::sync::atomic::AtomicBool::new(false)).unwrap();
        session.install_spp(s.spp_key(&path), counts);
        assert!(session.has_spp_for(&s));
        let mut other = s.clone();
        other.nr_luma = 1.0;
        assert!(!session.has_spp_for(&other));
        session.release_heavy();
        assert!(!session.has_spp_for(&s));
        assert!(session.spp_snapshot().is_none());
    }

    /// A default lens rule for the camera (no own assignment): the installed base fits the settings it
    /// was built for, and only those (the check resolves the rule with the photo's path like `spp_key`).
    #[test]
    fn base_fits_with_default_lens_rule() {
        use lensprof::assign::Rule;
        let path = Path::new("/nowhere/audit17-rule.X3F");
        let model = "SIGMA AUDIT17 TESTCAM";
        crate::lens::seed_foveon_lens(path, Some(crate::lens::FoveonLens { model: model.into(), lens: None, focal: None, aperture: None }));
        let rule = Rule::CameraWithoutLens { maker: "SIGMA".into(), model: model.into(), profile: "lensfun:Audit17".into() };
        lensprof::assign::set_rule(rule).unwrap();
        let s = Settings::default();
        let key = s.spp_key(path);
        assert_eq!(key.lens.as_ref().and_then(|g| g.pin.as_deref()), Some("lensfun:Audit17"), "rule resolved");
        let counts = Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: 8, height: 8, data: vec![0.5; 8 * 8 * 3], detail: None };
        let base = SppBase::new(key, counts, path);
        assert!(base.fits(&s), "base built for the rule fits");
        let mut off = s.clone();
        off.raw.lens_image = Some(false);
        assert!(!base.fits(&off), "profile switched off: another base");
        let mut own = s.clone();
        own.raw.lens_profile = Some("lensfun:Other".into());
        assert!(!base.fits(&own), "own assignment wins over the rule");
        let _ = lensprof::assign::remove_rule(&Rule::CameraWithoutLens { maker: "SIGMA".into(), model: model.into(), profile: String::new() });
    }

    /// Fill Light map and dehaze analysis of a base are computed once (same address on the second call).
    #[test]
    fn fill_map_and_haze_computed_once() {
        let counts = Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: 8, height: 8, data: vec![0.5; 8 * 8 * 3], detail: None };
        let base = SppBase::new(Settings::default().spp_key_class(false), counts, Path::new("/test.X3F"));
        assert_eq!(base.fill_map().as_ptr(), base.fill_map().as_ptr());
        assert!(Arc::ptr_eq(base.haze(), base.haze()));
    }

    /// Crop and whole image are rendered from the shared base on two threads at once, while the test holds the
    /// session lock the whole time (proof that the rendering does not need it); results equal the sequential ones.
    #[test]
    fn region_and_full_concurrently_equal_sequential() {
        let Some(path) = test_file() else { return };
        let session = Arc::new(Mutex::new(Session::open(&path).unwrap()));
        let s = settings();
        let (cal, base) = {
            let g = session.lock().unwrap();
            let base = g.ensure_spp(&s).unwrap();
            (g.cal.clone(), base)
        };
        let region = [400, 300, 800, 600];
        let seq_region = region_from_base(&cal, &base, &s, region).unwrap();
        let seq_full = full_from_base(&cal, &base, &s).unwrap();
        let held = session.lock().unwrap();
        let (c2, b2, s2) = (cal.clone(), base.clone(), s.clone());
        let a = sysdirs::thread::spawn(move || region_from_base(&c2, &b2, &s2, region).unwrap());
        let (c3, b3, s3) = (cal.clone(), base.clone(), s.clone());
        let b = sysdirs::thread::spawn(move || full_from_base(&c3, &b3, &s3).unwrap());
        let (par_region, par_full) = (a.join().unwrap(), b.join().unwrap());
        drop(held);
        assert_eq!(seq_region.data, par_region.data);
        assert_eq!(seq_full.data, par_full.data);
    }

    /// The wide-gamut preview (display) equals the sRGB preview wherever the colour lies inside sRGB, from the
    /// Sigma base and from the own pipeline; film and monochrome have no wide version.
    #[test]
    fn wide_preview_equals_srgb_inside_gamut() {
        let Some(path) = test_file() else { return };
        let session = Session::open(&path).unwrap();
        let s = settings();
        let base = session.ensure_spp(&s).unwrap();
        let cal = session.cal.clone();
        let spp = Preview::from_spp(&base, base.matrix(&cal), 1200);
        let (lin, factor) = session.preview_linear(1200);
        let own = Preview::developed(lin, factor, &cal, &s);
        for (name, p) in [("spp", &spp), ("own", &own)] {
            let sdr = p.render(&cal, &s);
            let wide = p.render_wide(&cal, &s).unwrap().expect("wide version");
            assert_eq!((wide.width, wide.height), (sdr.width, sdr.height));
            let (mut inside, mut off1, mut max) = (0usize, 0usize, 0i32);
            let mut outside = 0usize;
            for (a, b) in sdr.data.chunks_exact(3).zip(wide.data.chunks_exact(3)) {
                if !b.iter().all(|v| (0.002..=0.998).contains(v)) {
                    outside += b.iter().any(|v| *v < -0.002 || *v > 1.002) as usize;
                    continue;
                }
                inside += 1;
                let d = (0..3).map(|c| ((a[c] / 257) as i32 - (b[c] * 255.0).round() as i32).abs()).max().unwrap();
                off1 += (d > 1) as usize;
                max = max.max(d);
            }
            println!("{name}: {inside} inside, {:.3} % differ by more than 1/255, max {max}; outside sRGB {:.2} %", off1 as f64 * 100.0 / inside as f64, outside as f64 * 100.0 / (sdr.width * sdr.height) as f64);
            assert!(inside > 0 && off1 == 0 && max <= 1, "{name}: {off1} of {inside} pixels differ, max {max}");
        }
        let mut film = s.clone();
        film.film.active = true;
        film.film.stock = "kodak_trix_400".into();
        assert!(spp.render_wide(&cal, &film).unwrap().is_none());
        let mut mono = s.clone();
        mono.monochrome = true;
        assert!(spp.render_wide(&cal, &mono).unwrap().is_none());
    }
}
