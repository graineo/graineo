//! The per-pixel loop of the look stage ([`crate::look::apply`]): tone curve, colour mixer of process 1, skin tones,
//! colour grading (process 2 and later) or the legacy toning, vignette, grain and matte, each pixel on its own.
//!
//! [`Plan`] holds everything the loop needs for one slider state; [`run`] computes it on the graphics card when allowed
//! and possible ([`LookPixel`], a [`pools::GpuStage`]: one kernel, the image goes up once and comes back once) and
//! otherwise on the processor ([`cpu`], the reference). With stages with neighbourhoods before the loop the whole look
//! stage runs resident on the card ([`crate::look_chain`], [`run_resident`]); on the processor path their results come
//! in as `pre` and `skin_w`.
//!
//! Exactness: the card computes the same formulas in the same order (same tables, same grain hash in 64-bit
//! arithmetic). Two steps differ by design and stay within rounding: the crop coordinates of the vignette come from a
//! grid every [`GRID_STEP`] output pixels (exact for crop and rotation, which are affine; perspective and wide-angle
//! corrections are smooth), and the transcendental functions of the skin step and of the grading formula (colours
//! outside the grading table, which both sides grade without the table) are the card's. `GRAINEO_LOOK_GPU=0` and [`crate::look_gpu::cpu_only`] keep the loop on the processor.

use pools::compute_path;
use rayon::prelude::*;

use crate::look::Geo;
use crate::{Rgb16, Settings};

/// Spacing of the vignette coordinate grid on the card, in output pixels.
pub const GRID_STEP: usize = 8;
/// Smaller images stay on the processor (thumbnails: setting up the job costs more than it saves).
pub const GPU_MIN_PIXELS: usize = 1 << 16;

/// The parameters of the loop for one slider state and one image part.
pub struct Plan<'a> {
    pub width: usize,
    pub height: usize,
    geo: Geo,
    /// colours after curve, colour mixer and harmony (3 per pixel), when a pass with neighbourhoods ran before
    pre: Option<&'a [f32]>,
    /// the colours before the loop stay on the card ([`crate::look_chain`]); `pre` is then `None`
    resident_pre: bool,
    curve: Option<crate::curve::CurveLut>,
    hsl: Option<([[f32; 3]; 8], [f32; 8])>,
    skin: Option<(f32, f32, &'a [f32])>,
    grade: Option<crate::color_balance::Grade>,
    legacy: Option<([[f32; 3]; 3], f32)>,
    frame: crate::geometry::Frame,
    vignette: Option<(f32, f32)>,
    /// cell, amplitude, roughness
    grain: Option<(f32, f32, f32)>,
    fade: f32,
}

/// Amount of the digital grain of the loop: only for the kind "Digital". The film grain is a pass of its own after
/// the loop ([`crate::free_grain`]); where it cannot be computed (no film data in this build, profile not readable)
/// the photo gets no grain – never the digital one in its place, which looks different and was not chosen.
pub(crate) fn digital_grain_amount(s: &Settings) -> f32 {
    if s.grain_kind == crate::settings::GrainKind::Digital { s.grain_amount.clamp(0.0, 1.0) } else { 0.0 }
}

/// Strength of the digital grain in a picture of `scale` full pixels per pixel, relative to full resolution: the loop
/// samples the noise at one point of the pixel, the export averaged down holds the mean over all its full pixels. The
/// factor is the ratio of the two standard deviations of the noise (two lattices, `cell` and half of it, the second
/// weighted by `rough`); 1 at full resolution and in enlarged crops.
fn averaged_grain(cell: f32, rough: f32, scale: f32) -> f32 {
    if scale <= 1.0 {
        return 1.0;
    }
    // autocorrelation of bilinear value noise along one axis at distance `d` cells (cubic B-spline)
    let spline = |d: f32| match d.abs() {
        d if d < 1.0 => 2.0 / 3.0 - d * d + 0.5 * d * d * d,
        d if d < 2.0 => (2.0 - d).powi(3) / 6.0,
        _ => 0.0,
    };
    let reach = scale.ceil() as i32;
    // variance of the mean of `scale` neighbouring full pixels, relative to one point; both axes alike
    let kept = |cell: f32| {
        let axis = (-reach..=reach).map(|j| (scale - j.abs() as f32).max(0.0) * spline(j as f32 / cell)).sum::<f32>() / (scale * scale * spline(0.0));
        axis * axis
    };
    let (coarse, fine) = ((1.0 - 0.5 * rough).powi(2), rough * rough);
    ((coarse * kept(cell) + fine * kept(cell * 0.5)) / (coarse + fine)).sqrt()
}

impl<'a> Plan<'a> {
    /// Does the loop draw the digital grain?
    #[cfg(test)]
    pub(crate) fn has_grain(&self) -> bool {
        self.grain.is_some()
    }

    /// `pre`: colours of a pass before the loop (they replace curve and colour mixer); `hsl_on`: the colour mixer of
    /// process 1 acts in the loop; `skin_w`: smoothed skin weights (empty when the skin step is off).
    pub fn new(s: &Settings, geo: Geo, width: usize, height: usize, pre: Option<&'a [f32]>, hsl_on: bool, skin_w: &'a [f32]) -> Self {
        let modern = crate::process::modern(s);
        let grade = if modern { crate::color_balance::Grade::new(s) } else { None };
        let grading = grade.is_none() && !modern && (s.grade_shadows[1] > 0.0 || s.grade_midtones[1] > 0.0 || s.grade_highlights[1] > 0.0);
        let grades = [s.grade_shadows, s.grade_midtones, s.grade_highlights].map(|[h, sat]| crate::look::hue_offset(h).map(|c| c * sat.clamp(0.0, 1.0) * 0.35));
        let pivot = (0.5 - 0.3 * s.grade_balance).clamp(0.15, 0.85);
        let vig = s.vignette.clamp(-1.0, 1.0);
        // Grain size relative to the image width (at 4704 px: size 1 ≈ 1.6 px)
        let cell = (s.grain_size.clamp(0.3, 4.0) * 1.6 * geo.full_w as f32 / 4704.0).max(0.6);
        // a smaller render shows the grain of the full resolution averaged down ([`averaged_grain`])
        // the film grain without a film is a pass of its own after the loop ([`crate::free_grain`])
        let amount = digital_grain_amount(s);
        let grain_amp = amount * 0.16 * averaged_grain(cell, s.grain_rough.clamp(0.0, 1.0), geo.scale);
        Plan {
            width,
            height,
            geo,
            pre,
            resident_pre: false,
            curve: if pre.is_none() { crate::curve::CurveLut::new(&s.tone_curve) } else { None },
            hsl: hsl_on.then_some((s.hsl, s.hsl_width)),
            skin: crate::skin::active(s).then_some((s.skin_hue, s.skin_sat, skin_w)),
            grade,
            legacy: grading.then_some((grades, pivot)),
            frame: crate::geometry::Frame::from_settings(s, geo.full_w, geo.full_h, geo.camera),
            vignette: (vig != 0.0).then_some((vig, s.vignette_mid.clamp(0.0, 1.0))),
            grain: (grain_amp > 0.0).then_some((cell, grain_amp, s.grain_rough.clamp(0.0, 1.0))),
            fade: s.fade.clamp(0.0, 0.4),
        }
    }
}

impl Plan<'static> {
    /// The loop inside the resident look stage ([`crate::look_chain`]): the colours before the loop (`pre_on`) and the
    /// skin weights come as resident buffers ([`run_resident`]); `hsl_on` as in [`Plan::new`].
    pub(crate) fn for_chain(s: &Settings, geo: Geo, width: usize, height: usize, pre_on: bool, hsl_on: bool) -> Self {
        let mut p = Plan::new(s, geo, width, height, None, hsl_on, &[]);
        if pre_on {
            p.resident_pre = true;
            p.curve = None;
        }
        p
    }

    /// Does the loop read skin weights?
    pub(crate) fn skin_on(&self) -> bool {
        self.skin.is_some()
    }
}

/// Processor time of the loop per pixel, roughly in nanoseconds on an M-class core with all cores busy (measured
/// December 2026 at 15 and 24 MP: curve ≈ 1.5, grading table ≈ 3, colour mixer 1 ≈ 12, grain/vignette ≈ 2–4).
fn cpu_cost(plan: &Plan) -> f32 {
    let mut c = 1.0;
    c += if plan.grade.is_some() { 3.0 } else { 0.0 };
    c += if plan.hsl.is_some() { 12.0 } else { 0.0 };
    c += if plan.skin.is_some() { 8.0 } else { 0.0 };
    c += if plan.grain.is_some() { 3.0 } else { 0.0 };
    c += if plan.vignette.is_some() { if plan.frame.has_perspective() { 4.0 } else { 2.0 } } else { 0.0 };
    c
}

/// Cost of the card per pixel in the same units when the loop is the only stage left (no stage with neighbourhoods, see
/// [`crate::look_chain`]): the image goes up and comes back for this loop alone (≈ 12 bytes per pixel, ≈ 2 ns at 24 MP
/// measured), the kernel itself is cheap. With any stage with neighbourhoods the loop runs inside the resident chain,
/// where the transfer is paid once for all stages and this threshold does not apply.
const CARD_COST: f32 = 8.0;

/// Runs the loop on `img`: on the card when allowed, possible, the image is large enough and the loop costly enough
/// to pay for the transfer, else on the processor.
pub fn run(img: &mut Rgb16, plan: &Plan) {
    let pays = img.width * img.height >= GPU_MIN_PIXELS && (cpu_cost(plan) >= CARD_COST || force_card());
    if pays && compute_path::on_card(pools::Stage::Look, || gpu(img, plan).then_some(())).is_some() {
        return;
    }
    let _step = compute_path::on_processor(pools::Stage::Look, (!pays).then_some(crate::look_chain::LOOP_ALONE));
    cpu(img, plan);
}

/// `GRAINEO_LOOK_PIXEL_GPU=1`: the card for every loop regardless of its cost (equivalence tests, measurements).
fn force_card() -> bool {
    static F: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    FORCE_CARD.load(std::sync::atomic::Ordering::Relaxed) || *F.get_or_init(|| std::env::var("GRAINEO_LOOK_PIXEL_GPU").as_deref() == Ok("1"))
}

/// Set by the equivalence tests: every loop on the card.
static FORCE_CARD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The reference on the processor.
pub fn cpu(img: &mut Rgb16, plan: &Plan) {
    let width = img.width;
    img.data.par_chunks_mut(width * 3).enumerate().for_each(|(y, line)| {
        for x in 0..width {
            let px = &mut line[x * 3..x * 3 + 3];
            let c = colour(plan, x, y, [px[0] as f32 / 65535.0, px[1] as f32 / 65535.0, px[2] as f32 / 65535.0]);
            for k in 0..3 {
                px[k] = (c[k].clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
            }
        }
    });
}

/// [`cpu`] on extended encoded floats (3 per pixel, wide-gamut display and export): the same loop, never clipped.
pub fn cpu_f32(data: &mut [f32], plan: &Plan) {
    let width = plan.width;
    data.par_chunks_mut(width * 3).enumerate().for_each(|(y, line)| {
        for x in 0..width {
            let px = &mut line[x * 3..x * 3 + 3];
            let c = colour(plan, x, y, [px[0], px[1], px[2]]);
            px.copy_from_slice(&c);
        }
    });
}

/// One pixel of the loop: the colour `c` at `x`, `y` (encoded, unclipped) after all steps, unclipped.
#[inline]
fn colour(plan: &Plan, x: usize, y: usize, mut c: [f32; 3]) -> [f32; 3] {
    let geo = plan.geo;
    let width = plan.width;
    let fy = geo.off_y as f32 + (y as f32 + 0.5) * geo.scale;
    let fx = geo.off_x as f32 + (x as f32 + 0.5) * geo.scale;
    if let Some(p) = plan.pre {
        let i = (y * width + x) * 3;
        c = [p[i], p[i + 1], p[i + 2]];
    } else if let Some(lut) = &plan.curve {
        c = lut.apply(c);
    }
    if let Some((hsl, w)) = &plan.hsl {
        c = crate::look::apply_hsl(c, hsl, w);
    }
    if let Some((hue, sat, w)) = plan.skin {
        c = crate::skin::apply_weighted(c, hue, sat, w[y * width + x]);
    }
    let l = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    if let Some(g) = &plan.grade {
        c = g.apply(c);
    }
    if let Some((grades, pivot)) = &plan.legacy {
        c = crate::look::legacy_grade(c, l, grades, *pivot);
    }
    if let Some((vig, vmid)) = plan.vignette {
        // "After crop": relative to the (rotated) crop
        let u = plan.frame.from_src([fx, fy]);
        let (dx, dy) = ((u[0] - 0.5) * 2.0, (u[1] - 0.5) * 2.0);
        let d = ((dx * dx + dy * dy) * 0.5).sqrt();
        let f = crate::look::smoothstep(vmid * 0.8, 1.05, d);
        for v in &mut c {
            *v = if vig < 0.0 { *v * (1.0 + vig * f) } else { *v + vig * f * (1.0 - *v) };
        }
    }
    if let Some((cell, amp, rough)) = plan.grain {
        let mut n = crate::look::value_noise(fx, fy, cell, 0x5157);
        if rough > 0.0 {
            n = n * (1.0 - 0.5 * rough) + rough * crate::look::value_noise(fx, fy, cell * 0.5, 0xA11CE);
        }
        // Grain is most visible in the midtones, hardly in deep black and white
        let m = (4.0 * l * (1.0 - l)).clamp(0.0, 1.0).sqrt() * 0.85 + 0.15;
        let g = n * amp * m;
        for v in &mut c {
            *v += g;
        }
    }
    if plan.fade > 0.0 {
        for v in &mut c {
            *v = plan.fade + *v * (1.0 - plan.fade);
        }
    }
    c
}

// ------------------------------------------------------------------------------------------------ on the card

use pools::{GpuDevice, GpuError, GpuFormat, GpuImage, HostImage};

pub const SHADER: &str = concat!(include_str!("look_gpu_pixel.wgsl"), include_str!("look_gpu_grade.wgsl"));

/// Bindings of the kernel: parameters, source, destination, pre, skin weights, tables.
const BINDINGS: u32 = 6;
/// Parameter words (see the shader).
const PARAM_WORDS: usize = 64;
/// Pairs of pixels per submit: a few milliseconds even on a slow card, far below the watchdog (TDR).
const PAIRS_PER_SUBMIT: u32 = 1 << 22;

struct Pipeline {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    /// the loop on extended floats (`main_f32`)
    pipeline_f32: wgpu::ComputePipeline,
    dummy: wgpu::Buffer,
}

static PATH: pools::GpuPath<Pipeline> = pools::GpuPath::new("look pixel stage");

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub(crate) static WARM: pools::Warm = pools::Warm { label: "look pixel stage", formats: &[pools::WarmFormat::Any], run: || { let _ = PATH.get(setup); } };

fn setup(dev: &'static GpuDevice) -> Result<Pipeline, pools::NoDevice> {
    if dev.limits.max_storage_buffers_per_shader_stage < BINDINGS {
        return Err(pools::NoDevice::NoCard);
    }
    pools::gpu_device::validated(&dev.device, || {
        let module = dev.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("look pixel"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let read_only = |b: u32| b != 2;
        let entries: Vec<_> = (0..BINDINGS)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: read_only(binding) }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            })
            .collect();
        let layout = dev.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("look pixel"), entries: &entries });
        let pl = dev.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipeline_for = |entry: &str| {
            dev.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("look pixel"),
                layout: Some(&pl),
                module: &module,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions { zero_initialize_workgroup_memory: false, ..Default::default() },
                cache: pools::pipeline_cache(),
            })
        };
        let (pipeline, pipeline_f32) = (pipeline_for("main"), pipeline_for("main_f32"));
        let dummy = dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some("look pixel dummy"), size: 16, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false });
        Pipeline { layout, pipeline, pipeline_f32, dummy }
    })
}

impl Plan<'_> {
    /// Tables of the card: curve (3 × 4096), grading table (65³ × 3) and block, vignette grid; with the offsets of
    /// the grading table, the grading block and the grid.
    fn tables(&self) -> (Vec<f32>, [u32; 2], u32, u32) {
        let mut t = Vec::new();
        if let Some(c) = &self.curve {
            for k in c.tables() {
                t.extend_from_slice(k);
            }
        }
        let grade_at = t.len() as u32;
        if let Some(g) = &self.grade {
            t.extend(g.table().1.iter().flatten());
        }
        let block_at = t.len() as u32;
        if let Some(g) = &self.grade {
            t.extend(g.gpu_block());
        }
        let grid_at = t.len() as u32;
        let mut grid_w = 0;
        if self.vignette.is_some() {
            // nodes every GRID_STEP pixels with one past the last pixel on each axis, so every pixel has four
            let (gw, gh) = ((self.width.max(1) - 1) / GRID_STEP + 2, (self.height.max(1) - 1) / GRID_STEP + 2);
            let geo = self.geo;
            let nodes: Vec<[f32; 2]> = (0..gw * gh)
                .into_par_iter()
                .map(|i| {
                    let (x, y) = ((i % gw) * GRID_STEP, (i / gw) * GRID_STEP);
                    self.frame.from_src([geo.off_x as f32 + (x as f32 + 0.5) * geo.scale, geo.off_y as f32 + (y as f32 + 0.5) * geo.scale])
                })
                .collect();
            t.extend(nodes.iter().flatten());
            grid_w = gw as u32;
        }
        if t.is_empty() {
            t.push(0.0);
        }
        (t, [grade_at, block_at], grid_at, grid_w)
    }

    fn params(&self, grade_at: [u32; 2], grid_at: u32, grid_w: u32) -> [u32; PARAM_WORDS] {
        let mut p = [0u32; PARAM_WORDS];
        let f = |v: f32| v.to_bits();
        p[0] = self.width as u32;
        p[1] = self.height as u32;
        p[2] = (self.width * self.height) as u32;
        let flags = [self.pre.is_some() || self.resident_pre, self.curve.is_some(), self.hsl.is_some(), self.skin.is_some(), self.grade.is_some(), self.legacy.is_some(), self.vignette.is_some(), self.grain.is_some()];
        p[4] = flags.iter().enumerate().map(|(i, on)| (*on as u32) << i).sum();
        p[5] = f(self.geo.off_x as f32);
        p[6] = f(self.geo.off_y as f32);
        p[7] = f(self.geo.scale);
        if let Some((hue, sat, _)) = self.skin {
            p[8] = f(hue);
            p[9] = f(sat);
        }
        if let Some((grades, pivot)) = &self.legacy {
            p[10] = f(*pivot);
            for (k, v) in grades.iter().flatten().enumerate() {
                p[22 + k] = f(*v);
            }
        }
        p[11] = f(self.fade);
        if let Some((vig, mid)) = self.vignette {
            p[12] = f(vig);
            p[13] = f(mid);
        }
        if let Some((cell, amp, rough)) = self.grain {
            p[14] = f(cell);
            p[15] = f(amp);
            p[16] = f(rough);
        }
        p[17] = grid_w;
        p[18] = GRID_STEP as u32;
        p[19] = grade_at[1];
        p[20] = grade_at[0];
        p[21] = grid_at;
        if let Some((hsl, width)) = &self.hsl {
            for (k, v) in hsl.iter().flatten().enumerate() {
                p[32 + k] = f(*v);
            }
            for (k, v) in width.iter().enumerate() {
                p[56 + k] = f(*v);
            }
        }
        p
    }
}

/// The loop as a GPU stage: input and output are resident 16-bit RGB images ([`GpuFormat::U16`]).
pub struct LookPixel<'p, 'a> {
    pub plan: &'p Plan<'a>,
}

impl pools::GpuStage for LookPixel<'_, '_> {
    fn name(&self) -> &'static str {
        "look pixel"
    }

    fn footprint(&self, width: u32, height: u32, _channels: u32) -> u64 {
        let px = width as u64 * height as u64;
        let tables = self.plan.curve.as_ref().map_or(0, |_| 3 * 4096 * 4) + self.plan.grade.as_ref().map_or(0, |_| (65 * 65 * 65 * 3 + crate::color_balance::GPU_BLOCK_LEN) as u64 * 4);
        let grid = self.plan.vignette.map_or(0, |_| ((width as u64 - 1) / GRID_STEP as u64 + 2) * ((height as u64 - 1) / GRID_STEP as u64 + 2) * 8);
        GpuImage::bytes_for(width, height, 3, GpuFormat::U16) + self.plan.pre.map_or(0, |_| px * 12) + self.plan.skin.map_or(0, |_| px * 4) + tables + grid
    }

    /// Values 0 … 1, three channels.
    fn run_cpu(&self, input: &HostImage) -> HostImage {
        let mut img = Rgb16 { width: input.width as usize, height: input.height as usize, data: input.data.iter().map(|v| (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).collect() };
        cpu(&mut img, self.plan);
        HostImage { data: img.data.iter().map(|&v| v as f32 / 65535.0).collect(), ..*input }
    }

    fn run_gpu(&self, dev: &GpuDevice, input: &GpuImage) -> Result<GpuImage, GpuError> {
        let storage = |label: &str, bytes: &[u8]| {
            let b = dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: (bytes.len() as u64).div_ceil(4) * 4, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            dev.queue.write_buffer(&b, 0, bytes);
            b
        };
        let pre = self.plan.pre.map(|d| storage("look pixel pre", bytemuck::cast_slice(d)));
        let skin = self.plan.skin.map(|(_, _, w)| storage("look pixel skin", bytemuck::cast_slice(w)));
        run_resident(self.plan, dev, input, pre.as_ref(), skin.as_ref())
    }
}

/// The loop on the resident image `input` (16-bit packed, or extended floats with [`GpuFormat::F32`]; the result has
/// the same format) with the colours before the loop (`pre`, 3 floats per pixel) and the
/// skin weights (`skin`) as resident buffers when the plan uses them; returns the new image without waiting for the card.
pub(crate) fn run_resident(plan: &Plan, dev: &GpuDevice, input: &GpuImage, pre: Option<&wgpu::Buffer>, skin: Option<&wgpu::Buffer>) -> Result<GpuImage, GpuError> {
    let float = input.format == GpuFormat::F32;
    if !(float || input.format == GpuFormat::U16) || input.channels != 3 || (input.width as usize, input.height as usize) != (plan.width, plan.height) {
        return Err(GpuError::Unavailable);
    }
    let p = PATH.get(setup).ok_or(GpuError::Unavailable)?;
    let out = GpuImage::new(dev, input.width, input.height, 3, input.format, input.key)?;
    let storage = |label: &str, bytes: &[u8]| {
        let b = dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: (bytes.len() as u64).div_ceil(4) * 4, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
        dev.queue.write_buffer(&b, 0, bytes);
        b
    };
    let (tables, grade_at, grid_at, grid_w) = plan.tables();
    let mut params = plan.params(grade_at, grid_at, grid_w);
    let param_buf = storage("look pixel params", bytemuck::cast_slice(&params));
    let tables = storage("look pixel tables", bytemuck::cast_slice(&tables));
    if (plan.pre.is_some() || plan.resident_pre) != pre.is_some() || plan.skin.is_some() != skin.is_some() {
        return Err(GpuError::Unavailable);
    }
    let bind = dev.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("look pixel"),
        layout: &p.layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: param_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: input.buffer.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: out.buffer.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: pre.unwrap_or(&p.dummy).as_entire_binding() },
            wgpu::BindGroupEntry { binding: 4, resource: skin.unwrap_or(&p.dummy).as_entire_binding() },
            wgpu::BindGroupEntry { binding: 5, resource: tables.as_entire_binding() },
        ],
    });
    let errors_before = pools::gpu_errors();
    let pairs = (input.pixels() as u32).div_ceil(2);
    let mut first = 0u32;
    while first < pairs {
        let n = PAIRS_PER_SUBMIT.min(pairs - first);
        params[3] = first;
        // the parameters are rewritten between the submits; wgpu applies each write before the next submit
        dev.queue.write_buffer(&param_buf, 0, bytemuck::cast_slice(&params[..4]));
        let mut enc = dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("look pixel") });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("look pixel"), timestamp_writes: None });
            pass.set_pipeline(if float { &p.pipeline_f32 } else { &p.pipeline });
            pass.set_bind_group(0, &bind, &[]);
            let groups = n.div_ceil(256);
            let gx = groups.min(65535);
            pass.dispatch_workgroups(gx, groups.div_ceil(gx), 1);
        }
        dev.queue.submit([enc.finish()]);
        first += n;
    }
    if pools::gpu_errors() != errors_before {
        return Err(GpuError::Failed("look pixel: GPU error".into()));
    }
    Ok(out)
}

/// Uploads `img`, runs [`LookPixel`] and reads the result back into it; `false` when the processor has to compute.
pub fn gpu(img: &mut Rgb16, plan: &Plan) -> bool {
    if !pools::gpu_allowed() || crate::look_gpu::cpu_disabled() {
        return false;
    }
    let Ok(dev) = pools::shared_gpu() else { return false };
    let stage = LookPixel { plan };
    let (w, h) = (img.width as u32, img.height as u32);
    let bytes = GpuImage::bytes_for(w, h, 3, GpuFormat::U16);
    if !dev.fits(bytes + pools::GpuStage::footprint(&stage, w, h, 3), bytes.max(plan.pre.map_or(0, |p| p.len() as u64 * 4)), img.width * img.height) {
        return false;
    }
    let run = || -> Result<Vec<u8>, GpuError> {
        let input = {
            let _t = pools::gpu_timing::Span::start("look pixel upload");
            let up = GpuImage::new(dev, w, h, 3, GpuFormat::U16, 0)?;
            let mut packed: &[u8] = bytemuck::cast_slice(&img.data);
            let padded;
            if packed.len() % 4 != 0 {
                padded = [packed, &[0, 0]].concat();
                packed = &padded;
            }
            dev.queue.write_buffer(&up.buffer, 0, packed);
            up
        };
        let out = {
            let _t = pools::gpu_timing::Span::start("look pixel");
            pools::GpuStage::run_gpu(&stage, dev, &input)?
        };
        let _t = pools::gpu_timing::Span::start("look pixel read back");
        out.read_back(dev).wait(dev, pools::gpu_stage::PATIENCE)
    };
    match run() {
        Ok(bytes) => {
            let n = img.data.len();
            img.data.copy_from_slice(&bytemuck::cast_slice::<u8, u16>(&bytes[..bytes.len() / 2 * 2])[..n]);
            true
        }
        Err(GpuError::Unavailable) | Err(GpuError::TooLarge) => false,
        Err(e) => {
            eprintln!("look pixel stage: GPU failed, the processor computes: {e:?}");
            false
        }
    }
}

#[cfg(test)]
#[path = "look_pixel_tests.rs"]
mod tests;
