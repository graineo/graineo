//! The look stage resident on the graphics card ([`crate::look::apply`] after the local adjustments): the removal of
//! colour fringes, clarity and texture of process 2, the luminance block of process 1 (clarity, removing lens blur and
//! the sharpening, also the halo-free sharpening at full size; the iterative stages in [`crate::look_detail_gpu`]), the glow,
//! the tone curve, the colour mixer of processes 2 and 3, the colour harmony, the smoothing of the skin weights and the
//! per-pixel loop ([`crate::look_pixel`]) run as one chain on the shared device: the 16-bit image goes up once, stays
//! on the card between the stages and comes back once.
//!
//! [`Chain::plan`] decides once per rendering what the chain covers; the processor paths stay the reference and the
//! fallback, chosen as a whole, never per `if` inside a stage:
//! - nothing of the chain runs for the ⌥ preview of the glow, for process 1's colour mixer together with harmony or
//!   skin tones (the loop would need its result twice), for small images ([`crate::look_pixel::GPU_MIN_PIXELS`]),
//!   without a card or when the card fails: [`Chain::run`] returns `false` and leaves the image as it was.
//!
//! Every stage follows its processor function step by step (named at each kernel in `look_gpu_chain.wgsl`); the
//! differences are rounding (sums in a different order, the card's `pow`/`atan2`) and stay below one 16-bit step
//! almost everywhere (see the equivalence tests). The statistics of the sharpening ([`crate::detail_stats`]) come from
//! the shared cache; only when they have to be measured is the luminance read back once. Removing lens blur measures
//! its statistics on the card and reads back only those (see [`crate::look_detail_gpu`]).

use pools::compute_path::Cause;
use crate::look::Geo;
use crate::look_gpu::{Params, Resident, F0, F1, F2, F3, F4, F5, F7, U0};
use crate::{Rgb16, Settings};

/// The image the chain works on, on the processor side: 16-bit packed sRGB (preview, export) or extended encoded
/// floats, 3 per pixel (wide-gamut display and export, HDR; never clipped). The card keeps the same format; only the
/// kernels that read or write the image differ (`*_u16` / `*_f32`), every other stage is shared.
enum Host<'a> {
    U16(&'a mut Rgb16),
    F32(&'a mut [f32]),
}

impl Host<'_> {
    fn float(&self) -> bool {
        matches!(self, Host::F32(_))
    }

    fn bytes(&self) -> &[u8] {
        match self {
            Host::U16(img) => bytemuck::cast_slice(&img.data),
            Host::F32(d) => bytemuck::cast_slice(d),
        }
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        match self {
            Host::U16(img) => bytemuck::cast_slice_mut(&mut img.data),
            Host::F32(d) => bytemuck::cast_slice_mut(d),
        }
    }

    fn reborrow(&mut self) -> Host<'_> {
        match self {
            Host::U16(img) => Host::U16(img),
            Host::F32(d) => Host::F32(d),
        }
    }
}

/// How [`Chain::run_with`] ended.
enum Finished {
    Failed,
    /// the result is in the caller's image
    InPlace,
    /// the result after the tail stage
    Tail(Rgb16),
}

/// What the chain computes for one rendering (decided before anything runs).
pub struct Chain<'s> {
    s: &'s Settings,
    geo: Geo,
    width: usize,
    height: usize,
    /// colour fringes, first on the image
    defringe: Option<crate::defringe::Plan>,
    /// clarity and texture of process 2
    contrast2: bool,
    clarity1: f32,
    deblur: crate::lens_deblur::Params,
    sharpen: crate::detail_sharpen::Params,
    glow: bool,
    /// process 2/3 colour mixer
    mixer: Option<crate::color_eq::ColorEq>,
    harmony: bool,
    /// process 1 colour mixer in the per-pixel loop
    hsl1: bool,
    skin: bool,
    /// film grain without a film, after the per-pixel loop
    grain: Option<crate::free_grain_gpu::Plan>,
}

/// Only the per-pixel loop of the stage is left, and the picture is not on the card: [`crate::look_pixel::run`] decides.
pub(crate) const LOOP_ALONE: Cause = Cause::Planned("per-pixel loop alone, cheaper than the way to the card");

impl<'s> Chain<'s> {
    /// The chain for these settings, or `None` when the processor path computes the whole stage.
    pub fn plan(s: &'s Settings, geo: Geo, width: usize, height: usize) -> Result<Self, Cause> {
        Self::plan_for(s, geo, width, height, false)
    }

    /// [`Self::plan`] for an image that is already on the card ([`Self::run_from`]): the chain then pays even with the
    /// per-pixel loop alone.
    pub fn plan_resident(s: &'s Settings, geo: Geo, width: usize, height: usize) -> Result<Self, Cause> {
        Self::plan_for(s, geo, width, height, true)
    }

    fn plan_for(s: &'s Settings, geo: Geo, width: usize, height: usize, resident: bool) -> Result<Self, Cause> {
        if width * height < crate::look_pixel::GPU_MIN_PIXELS || width < 4 || height < 4 {
            return Err(Cause::Planned("small picture"));
        }
        if !pools::gpu_allowed() {
            return Err(pools::compute_path::cause(pools::Stage::Look));
        }
        if crate::look_gpu::cpu_disabled() || off() {
            return Err(Cause::Planned("look stage switched off"));
        }
        // the film grain without a film is the last pass of the chain ([`crate::free_grain_gpu`]); kernels the card
        // cannot hold keep the stage on the processor
        let grain = crate::free_grain_gpu::Plan::new(s, geo);
        if crate::free_grain::active(s) && grain.is_none() {
            return Err(Cause::Planned("grain kernels too large for the card"));
        }
        // ⌥ on a slider: a grey picture of a step inside the stage, on the processor ([`crate::reveal`])
        if crate::reveal::in_look(s) {
            return Err(Cause::Planned("picture of a slider (option key)"));
        }
        let modern = crate::process::modern(s);
        let hsl_on = !s.monochrome && s.hsl.iter().flatten().any(|&v| v != 0.0);
        let harmony = crate::harmony::active(s);
        let skin = crate::skin::active(s);
        // process 1 colour mixer: in the loop; with harmony it is part of the colours before the loop, with skin tones
        // the weights need it too (rare legacy combinations: the processor path)
        let hsl1 = hsl_on && !modern;
        if hsl1 && (harmony || skin) {
            return Err(Cause::Planned("colour mixer of process 1 with harmony or skin tones"));
        }
        let mixer = (hsl_on && modern).then(|| crate::color_eq::ColorEq::new(&s.hsl, &s.hsl_width, crate::process::smooth_mixer(s))).flatten();
        let clarity1 = if modern { 0.0 } else { s.clarity };
        let sharpen = crate::detail_sharpen::Params::from_settings(s, geo.scale);
        let deblur = crate::lens_deblur::Params::from_settings(s, geo.scale);
        let chain = Chain {
            s,
            geo,
            width,
            height,
            defringe: crate::defringe::Plan::new(s, geo),
            contrast2: modern && crate::local_contrast::active(s.clarity, s.raw.texture),
            clarity1,
            deblur,
            sharpen,
            glow: crate::glow::active(s),
            mixer,
            harmony,
            hsl1,
            skin,
            grain,
        };
        // without a stage with neighbourhoods only the per-pixel loop is left: it decides on its own whether the card
        // pays for the transfer ([`crate::look_pixel::run`])
        let neighbourhood = chain.defringe.is_some() || chain.contrast2 || chain.clarity1 != 0.0 || chain.deblur.active() || chain.sharpen.active() || chain.glow || chain.mixer.is_some() || chain.harmony || chain.skin || chain.grain.is_some();
        if neighbourhood || resident { Ok(chain) } else { Err(LOOP_ALONE) }
    }

    fn pre_on(&self) -> bool {
        self.mixer.is_some() || self.harmony
    }

    /// Runs the chain on `img`; `false` (image unchanged) when the card cannot.
    pub fn run(&self, img: &mut Rgb16) -> bool {
        !matches!(self.run_with(Host::U16(img), None, None), Finished::Failed)
    }

    /// [`Self::run`] on extended encoded floats (3 per pixel, `width × height`), the wide-gamut look
    /// ([`crate::look::wide::apply`]); `false` (values unchanged) when the card cannot.
    pub fn run_f32(&self, data: &mut [f32]) -> bool {
        data.len() == self.width * self.height * 3 && !matches!(self.run_with(Host::F32(data), None, None), Finished::Failed)
    }

    /// [`Self::run_f32`] on the float image `source` that is already on the card (3 floats per pixel, e.g. the wide
    /// output of [`crate::sigma_out_gpu`]); `source` stays unchanged. `None` when the card cannot.
    pub fn run_from_f32(&self, source: &wgpu::Buffer) -> Option<Vec<f32>> {
        let mut data = vec![0f32; self.width * self.height * 3];
        (!matches!(self.run_with(Host::F32(&mut data), Some(source), None), Finished::Failed)).then_some(data)
    }

    /// Runs the chain on the 16-bit image `source` that is already on the card (packed as `Rgb16::data`, e.g. the
    /// output of [`crate::sigma_out_gpu`]): copied on the card instead of uploaded, `source` stays unchanged. The result
    /// is read back into `img` (allocated by the caller in the right size); `false` when the card cannot (`img` then
    /// holds no result).
    pub fn run_from(&self, source: &wgpu::Buffer, img: &mut Rgb16) -> bool {
        !matches!(self.run_with(Host::U16(img), Some(source), None), Finished::Failed)
    }

    /// [`Self::run_from`] followed on the card by `tail` (a stage on the packed 16-bit result, e.g. the crop of
    /// [`crate::geometry_gpu::Crop`]): the image comes back once, after the tail. `Some((image, true))` with the tail
    /// applied; `Some((image, false))` when the tail could not run on the card (the caller applies it on the
    /// processor); `None` when the chain failed.
    pub fn run_from_then(&self, source: &wgpu::Buffer, tail: Option<&dyn pools::GpuStage>) -> Option<(Rgb16, bool)> {
        let (w, h) = (self.width, self.height);
        let mut img = Rgb16 { width: w, height: h, data: vec![0; w * h * 3] };
        match self.run_with(Host::U16(&mut img), Some(source), tail) {
            Finished::Failed => None,
            Finished::InPlace => Some((img, false)),
            Finished::Tail(out) => Some((out, true)),
        }
    }

    fn run_with(&self, mut img: Host, source: Option<&wgpu::Buffer>, tail: Option<&dyn pools::GpuStage>) -> Finished {
        // the chain writes `img` only when it succeeded; when the card was lost meanwhile it runs once more on the new
        // device (same kernels, same result) – only from the processor's image: a source on the card was on the lost one
        let r = match source {
            None => pools::gpu_health::retry("look chain", || self.run_steps(img.reborrow(), None, tail)),
            Some(_) => self.run_steps(img, source, tail),
        };
        match r {
            Some(Some(out)) => Finished::Tail(out),
            Some(None) => Finished::InPlace,
            None => Finished::Failed,
        }
    }

    /// The chain; `Some(None)`: the result is in `img`; `Some(Some(_))`: the result after `tail`; `None`: failed.
    fn run_steps(&self, mut img: Host, source: Option<&wgpu::Buffer>, tail: Option<&dyn pools::GpuStage>) -> Option<Option<Rgb16>> {
        let in_place = |b: bool| b.then_some(None);
        let _t = pools::gpu_timing::Span::start("look chain");
        let (w, h) = (self.width, self.height);
        let float = img.float();
        let fits = match &img {
            Host::U16(i) => (i.width, i.height) == (w, h) && i.data.len() == w * h * 3,
            Host::F32(d) => d.len() == w * h * 3,
        };
        // the tail reads a 16-bit image
        if !fits || (float && tail.is_some()) {
            return None;
        }
        let n = w * h;
        let Some(mut res) = Resident::start(n, n as u64 * 12) else { return None };
        let image = match source {
            None => {
                let _t = pools::gpu_timing::Span::start("look chain upload");
                res.upload("look chain image", img.bytes())
            }
            Some(src) => {
                let bytes = if float { n as u64 * 12 } else { (n as u64 * 6).div_ceil(4) * 4 };
                let b = res.buffer("look chain image", bytes);
                let mut batch = res.batch();
                batch.copy(src, 0, &b, 0, bytes);
                batch.submit();
                Some(b)
            }
        };
        let Some(image) = image else { return None };
        if let Some(plan) = &self.defringe {
            crate::look_detail_gpu::defringe(&res, &image, w, h, plan, float);
        }
        let ok = self.luma_block(&mut res, &image, float) && (!self.glow || self.glow_stage(&res, &image, float));
        if !ok {
            return None;
        }
        let pre = if self.pre_on() { self.colours(&res, &image, float) } else { None };
        if self.pre_on() && pre.is_none() {
            return None;
        }
        let skin = if self.skin {
            let Some(w) = self.skin_weights(&res, &image, pre.as_ref(), float) else { return None };
            Some(w)
        } else {
            None
        };
        let Ok(dev) = pools::shared_gpu() else { return None };
        let plan = crate::look_pixel::Plan::for_chain(self.s, self.geo, w, h, self.pre_on(), self.hsl1);
        if plan.skin_on() != skin.is_some() {
            return None;
        }
        let format = if float { pools::GpuFormat::F32 } else { pools::GpuFormat::U16 };
        let input = pools::GpuImage { buffer: image.clone(), width: w as u32, height: h as u32, channels: 3, format, key: 0, booking: None };
        let out = {
            let _t = pools::gpu_timing::Span::start("look chain pixel");
            crate::look_pixel::run_resident(&plan, dev, &input, pre.as_ref(), skin.as_ref())
        };
        // colours outside the grading table are graded by the formula on the card as well: only a card failure falls back
        let Ok(out) = out else { return None };
        if let Some(grain) = &self.grain {
            let _t = pools::gpu_timing::Span::start("look chain grain");
            if !grain.record(&res, &out.buffer, w, h, float) {
                return None;
            }
        }
        // the tail on the card; when it cannot, the chain's own result comes back and the caller applies it
        if let Some(stage) = tail {
            let done = {
                let _t = pools::gpu_timing::Span::start("look chain tail");
                stage.run_gpu(dev, &out)
            };
            match done {
                Ok(t) => {
                    let _t = pools::gpu_timing::Span::start("look chain read back");
                    let mut img = Rgb16 { width: t.width as usize, height: t.height as usize, data: vec![0; t.pixels() * 3] };
                    return res.read(&t.buffer, bytemuck::cast_slice_mut(&mut img.data)).then_some(Some(img));
                }
                Err(pools::GpuError::Unavailable | pools::GpuError::TooLarge) => {}
                Err(e) => eprintln!("look chain: {} not on the card ({e:?}), the processor computes it", stage.name()),
            }
        }
        let _t = pools::gpu_timing::Span::start("look chain read back");
        in_place(res.read(&out.buffer, img.bytes_mut()))
    }

    /// Clarity/texture of process 2, then clarity 1, removing lens blur and the sharpening on the luminance, applied to
    /// the colours.
    fn luma_block(&self, res: &mut Resident, image: &wgpu::Buffer, float: bool) -> bool {
        let (w, h, geo, s) = (self.width, self.height, self.geo, self.s);
        let n = w * h;
        let contrast = if float { Resident::contrast_f32 } else { Resident::contrast_u16 };
        if self.contrast2 && !contrast(res, image, w, h, s.clarity, s.raw.texture, geo.full_w.max(geo.full_h) as f32, geo.scale, crate::process::mid_texture(s), geo.origin()) {
            return false;
        }
        let sharpen = self.sharpen.active();
        let deblur = self.deblur.active();
        if self.clarity1 == 0.0 && !sharpen && !deblur {
            return true;
        }
        let luma = res.buffer("chain luma", n as u64 * 4);
        let peak = res.buffer("chain peak", n as u64 * 4);
        let mut target = res.buffer("chain target", n as u64 * 4);
        let mut base = res.buffer("chain base", n as u64 * 4);
        let mut tmp = res.buffer("chain tmp", n as u64 * 4);
        let mut b = res.batch();
        if float {
            b.run("ch_luma_f32", Params::new().u(0, n), n, &[(F7, image), (F1, &luma), (F5, &peak)]);
        } else {
            b.run("ch_luma_u16", Params::new().u(0, n), n, &[(U0, image), (F1, &luma), (F5, &peak)]);
        }
        if self.clarity1 != 0.0 {
            // as `look::local_contrast`: radius ≈ 0.8 % of the image width
            let r = ((geo.full_w as f32 * 0.008) / geo.scale.max(1.0) / 1.7).round().max(1.0) as usize;
            b.copy(&luma, 0, &base, 0, n as u64 * 4);
            for _ in 0..3 {
                boxes(&mut b, &mut base, &mut tmp, w, h, 1, r, 0.0);
            }
            b.run("ch_clarity", Params::new().u(0, n).f(1, self.clarity1.clamp(-1.0, 1.0) * 0.8), n, &[(F1, &luma), (F2, &base), (F3, &target)]);
        } else {
            b.copy(&luma, 0, &target, 0, n as u64 * 4);
        }
        if deblur {
            // before the sharpening, as `look::local_contrast`
            b.submit();
            if !crate::look_detail_gpu::deblur(res, &target, w, h, self.deblur) {
                return false;
            }
            b = res.batch();
        }
        if sharpen {
            let p = self.sharpen;
            let k = kernel(&p);
            b.submit();
            let mut read_failed = false;
            let stats = p.uses_stats().then(|| {
                crate::detail_stats::resolve_lazy(w, h, s, p.scale, geo.detail, || {
                    // the luminance in front of the sharpening, read back only when it has to be measured
                    let mut t = vec![0f32; n];
                    read_failed = !res.read(&target, bytemuck::cast_slice_mut(&mut t));
                    std::borrow::Cow::Owned(t)
                })
            });
            if read_failed {
                return false;
            }
            let noise = stats.filter(|_| p.noise > 0.0).map(|st| crate::detail_sharpen::NoiseLevel::from_model(st.noise_at(p.scale), &k, p.noise).model());
            let mask = p.mask.clamp(0.0, 1.0);
            let halo_free = !p.method.is_classic();
            b = res.batch();
            if let (true, crate::detail_sharpen::Kernel::Whole(r, _)) = (halo_free, k) {
                // full size: the reversed diffusion of `detail_sharpen::halo_free`
                let kappa = stats.map_or(0.01, |st| st.kappa_at(p.scale));
                b.submit();
                crate::look_detail_gpu::halo_free(res, &target, w, h, r, p.amount.clamp(0.0, 2.0) * 1.2, kappa, (mask > 0.0).then_some(mask * 0.08), noise);
                b = res.batch();
            } else {
                let (taps, edge) = match k {
                    crate::detail_sharpen::Kernel::Whole(r, _) => (r, 0.0),
                    crate::detail_sharpen::Kernel::Fraction(r) => {
                        let (t, a) = crate::detail_sharpen::fractional_taps(r);
                        (t as usize, a as f32)
                    }
                };
                b.copy(&target, 0, &base, 0, n as u64 * 4);
                for _ in 0..3 {
                    boxes(&mut b, &mut base, &mut tmp, w, h, 1, taps, edge);
                }
                self.sharpen_step(&mut b, &base, &mut target, &mut tmp, noise, halo_free);
            }
        }
        if float {
            b.run("ch_luma_apply_f32", Params::new().u(0, n * 3), n * 3, &[(F7, image), (F1, &luma), (F4, &target), (F5, &peak)]);
        } else {
            b.run("ch_luma_apply_u16", Params::new().u(0, n * 3), (n * 3).div_ceil(2), &[(U0, image), (F1, &luma), (F4, &target), (F5, &peak)]);
        }
        b.submit();
        true
    }

    /// The one-step sharpening (`ch_sharpen`: classic, and halo-free in a reduced preview) of `target` against its
    /// detail blur `base`; the result is in `target` afterwards (`tmp` swapped with it).
    #[allow(clippy::too_many_arguments)]
    fn sharpen_step(&self, b: &mut crate::look_gpu::Batch, base: &wgpu::Buffer, target: &mut wgpu::Buffer, tmp: &mut wgpu::Buffer, noise: Option<[f32; 4]>, halo_free: bool) {
        let (w, h, p) = (self.width, self.height, self.sharpen);
        let n = w * h;
        let mask = p.mask.clamp(0.0, 1.0);
        let [a, bb, resp, factor] = noise.unwrap_or([0.0; 4]);
        let params = Params::new()
            .u(0, w)
            .u(1, h)
            .f(2, p.amount.clamp(0.0, 2.0) * 1.2)
            .f(3, if mask > 0.0 { mask * 0.08 } else { 0.0 })
            .u(4, noise.is_some() as usize)
            .f(5, a)
            .f(6, bb)
            .f(7, resp)
            .f(8, factor)
            .u(9, halo_free as usize);
        b.run("ch_sharpen", params, n, &[(F2, base), (F3, target), (F4, tmp)]);
        std::mem::swap(target, tmp);
    }

    /// The glow ([`crate::glow::apply_encoded`]) on the resident image.
    fn glow_stage(&self, res: &Resident, image: &wgpu::Buffer, float: bool) -> bool {
        let (w, h, geo) = (self.width, self.height, self.geo);
        let n = w * h;
        let g = self.s.glow;
        let t = g.threshold.clamp(0.0, 1.0);
        let dec = graineo_color::srgb_decode;
        let k0 = dec((t - 0.12).max(0.0));
        let k1 = dec((t + 0.08).min(1.0)).max(k0 + 1e-4);
        let r = crate::glow::radius_full(&g, geo.full_w, geo.full_h) / geo.scale.max(1.0);
        let cell = ((r / 4.0).floor() as usize).max(1);
        if cell > 4096 {
            return false;
        }
        let [px, py] = crate::local_contrast::phase(geo.origin(), cell);
        let (sw, sh) = ((w + px).div_ceil(cell), (h + py).div_ceil(cell));
        let bright = res.buffer("glow bright", n as u64 * 12);
        let small = res.buffer("glow small", (sw * sh * 3) as u64 * 4);
        let mut work = res.buffer("glow work", (sw * sh * 3) as u64 * 4);
        let mut tmp = res.buffer("glow tmp", (sw * sh * 3) as u64 * 4);
        let sum = res.buffer("glow sum", (sw * sh * 3) as u64 * 4);
        let mut b = res.batch();
        if float {
            b.run("ch_glow_knee_f32", Params::new().u(0, n).f(1, k0).f(2, k1), n, &[(F7, image), (F1, &bright)]);
        } else {
            b.run("ch_glow_knee", Params::new().u(0, n).f(1, k0).f(2, k1), n, &[(U0, image), (F1, &bright)]);
        }
        let grid = Params::new().u(0, w).u(1, h).u(2, cell).u(3, px).u(4, py).u(5, sw).u(6, sh);
        b.run("ch_glow_down", grid, sw * sh, &[(F1, &bright), (F2, &small)]);
        b.clear(&sum);
        let rs = r / cell as f32;
        for f in [0.5f32, 1.0, 2.0] {
            let rad = ((rs * f) / 1.7).round().max(1.0) as usize;
            b.copy(&small, 0, &work, 0, (sw * sh * 3) as u64 * 4);
            for _ in 0..3 {
                boxes(&mut b, &mut work, &mut tmp, sw, sh, 3, rad, 0.0);
            }
            b.run("ch_glow_add", Params::new().u(0, sw * sh * 3), sw * sh * 3, &[(F0, &work), (F3, &sum)]);
        }
        let a = g.amount.clamp(0.0, 1.0) * crate::glow::GAIN;
        let p = Params::new().u(0, n * 3).u(1, w).u(2, h).u(3, cell).u(4, px).u(5, py).u(6, sw).u(7, sh).f(8, a);
        if float {
            b.run("ch_glow_apply_f32", p, n * 3, &[(F7, image), (F3, &sum)]);
        } else {
            b.run("ch_glow_apply_u16", p, (n * 3).div_ceil(2), &[(U0, image), (F3, &sum)]);
        }
        b.submit();
        true
    }

    /// The colours before the per-pixel loop: tone curve, colour mixer of process 2/3, harmony (3 floats per pixel).
    fn colours(&self, res: &Resident, image: &wgpu::Buffer, float: bool) -> Option<wgpu::Buffer> {
        let (w, h, s) = (self.width, self.height, self.s);
        let n = w * h;
        let mut pre = res.buffer("chain colours", n as u64 * 12);
        let curve = crate::curve::CurveLut::new(&s.tone_curve);
        let table = match &curve {
            Some(c) => res.upload("chain curve", bytemuck::cast_slice(&c.tables().concat()))?,
            None => res.buffer("chain curve", 16),
        };
        let mut b = res.batch();
        pre_kernel(&mut b, image, float, n, curve.is_some(), &table, &pre);
        b.submit();
        if let Some(eq) = &self.mixer {
            let out = res.buffer("chain mixed", n as u64 * 12);
            let roi = (1.0 / self.geo.scale.max(1e-3)).min(1.0);
            if !res.color_eq(eq, &pre, &out, w, h, roi) {
                return None;
            }
            pre = out;
        }
        if self.harmony {
            let hm = &s.harmony;
            let curve = crate::harmony::HueCurve::new(hm);
            let (shift, chroma) = curve.tables();
            let t = res.upload("chain harmony", bytemuck::cast_slice(&[shift, chroma].concat()))?;
            let hold = if hm.protect_skin { Some(self.weights(res, &pre)?) } else { None };
            let [grey, full] = crate::harmony::CHROMA_RAMP;
            let p = Params::new().u(0, n).u(1, shift.len()).u(2, hold.is_some() as usize).f(3, grey).f(4, full);
            let mut b = res.batch();
            match &hold {
                Some(hb) => b.run("ch_harmony", p, n, &[(F0, &t), (F1, &pre), (F2, hb)]),
                None => b.run("ch_harmony", p, n, &[(F0, &t), (F1, &pre)]),
            }
            b.submit();
        }
        Some(pre)
    }

    /// Smoothed skin weights of the colours the loop starts from (`pre`, or the curve applied to the image).
    fn skin_weights(&self, res: &Resident, image: &wgpu::Buffer, pre: Option<&wgpu::Buffer>, float: bool) -> Option<wgpu::Buffer> {
        if let Some(p) = pre {
            return self.weights(res, p);
        }
        let n = self.width * self.height;
        let colours = res.buffer("chain skin colours", n as u64 * 12);
        let curve = crate::curve::CurveLut::new(&self.s.tone_curve);
        let table = match &curve {
            Some(c) => res.upload("chain curve", bytemuck::cast_slice(&c.tables().concat()))?,
            None => res.buffer("chain curve", 16),
        };
        let mut b = res.batch();
        pre_kernel(&mut b, image, float, n, curve.is_some(), &table, &colours);
        b.submit();
        self.weights(res, &colours)
    }

    /// [`crate::skin::weight_map`] of resident colours: weight and guide per pixel, then the guided filter of
    /// `masks::refine::guided` (box means of radius [`crate::skin::smooth_radius`]).
    fn weights(&self, res: &Resident, colours: &wgpu::Buffer) -> Option<wgpu::Buffer> {
        let (w, h, geo) = (self.width, self.height, self.geo);
        let n = w * h;
        let r = crate::skin::smooth_radius(geo.full_w, geo.full_h, geo.scale);
        let bytes = n as u64 * 4;
        let [wt, guide, ip, ii, mi, mp, mut tmp, out] = ["skin weight", "skin guide", "skin ip", "skin ii", "skin mean i", "skin mean p", "skin tmp", "skin out"].map(|l| res.buffer(l, bytes));
        let mut p = Params::new().u(0, n);
        for (k, v) in crate::skin::REGION.iter().enumerate() {
            p = p.f(2 + k, *v);
        }
        let mut b = res.batch();
        b.run("ch_skin_weight", p, n, &[(F1, colours), (F2, &wt), (F3, &guide)]);
        b.run("ch_gf_prep", Params::new().u(0, n), n, &[(F2, &wt), (F3, &guide), (F4, &ip), (F5, &ii)]);
        let mut mean = |b: &mut crate::look_gpu::Batch, src: &wgpu::Buffer, dst: &wgpu::Buffer| {
            let mut d = dst.clone();
            b.copy(src, 0, &d, 0, bytes);
            boxes(b, &mut d, &mut tmp, w, h, 1, r, 0.0);
        };
        mean(&mut b, &guide, &mi);
        mean(&mut b, &wt, &mp);
        // in place: the means of I·p and I·I
        let (mut ip_m, mut ii_m) = (ip.clone(), ii.clone());
        boxes(&mut b, &mut ip_m, &mut tmp, w, h, 1, r, 0.0);
        boxes(&mut b, &mut ii_m, &mut tmp, w, h, 1, r, 0.0);
        b.run("ch_gf_ab", Params::new().u(0, n).f(1, masks::refine::GUIDED_EPS), n, &[(F0, &mi), (F1, &mp), (F2, &ip_m), (F3, &ii_m)]);
        boxes(&mut b, &mut ip_m, &mut tmp, w, h, 1, r, 0.0);
        boxes(&mut b, &mut ii_m, &mut tmp, w, h, 1, r, 0.0);
        b.run("ch_gf_out", Params::new().u(0, n), n, &[(F0, &ip_m), (F1, &ii_m), (F2, &mp), (F3, &guide), (F4, &wt), (F5, &out)]);
        b.submit();
        Some(out)
    }
}

/// The image through the tone curve (`table`, when `curve`) into the floats `out` (`ch_pre` / `ch_pre_f32`).
fn pre_kernel(b: &mut crate::look_gpu::Batch, image: &wgpu::Buffer, float: bool, n: usize, curve: bool, table: &wgpu::Buffer, out: &wgpu::Buffer) {
    let p = Params::new().u(0, n).u(1, curve as usize);
    if float {
        b.run("ch_pre_f32", p, n, &[(F7, image), (F0, table), (F1, out)]);
    } else {
        b.run("ch_pre", p, n, &[(U0, image), (F0, table), (F1, out)]);
    }
}

/// One separable box pass (horizontal into `tmp`, vertical back into `buf`) with fractional radius `n + a` over
/// interleaved `ch` channels.
#[allow(clippy::too_many_arguments)]
pub(crate) fn boxes(b: &mut crate::look_gpu::Batch, buf: &mut wgpu::Buffer, tmp: &mut wgpu::Buffer, w: usize, h: usize, ch: usize, n: usize, a: f32) {
    let p = Params::new().u(0, w).u(1, h).u(2, ch).u(3, n).f(4, a);
    b.run_2d("ch_box_h", p, w, h, &[(F0, buf), (F1, tmp)]);
    b.run_2d("ch_box_v", p, w, h, &[(F0, tmp), (F1, buf)]);
}

/// The detail blur of the sharpening as the processor chooses it.
fn kernel(p: &crate::detail_sharpen::Params) -> crate::detail_sharpen::Kernel {
    crate::detail_sharpen::Kernel::new(p.radius, crate::look::blur)
}

/// `GRAINEO_LOOK_CHAIN=0`: the resident chain off (the look stage as before 1.9: processor with GPU islands).
fn off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var("GRAINEO_LOOK_CHAIN").as_deref() == Ok("0"))
}

#[cfg(test)]
#[path = "look_chain_tests.rs"]
mod tests;

/// The local adjustments on the card inside this chain (tests of `local::on_card`).
#[cfg(test)]
#[path = "local_card_tests.rs"]
mod local_card_tests;
