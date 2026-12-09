//! Geometry of Foveon images on the GPU, as two [`pools::GpuStage`]s on the shared compute device:
//!
//! - [`Crop`]: crop, fine angle, quarter turns, perspective, guided perspective and wide-angle correction of a finished
//!   image (`geometry_gpu.wgsl`, `crop_resample`). Reference: [`crate::geometry::apply_f32`] (and, rounded to 16 bit,
//!   [`crate::geometry::apply`]). Source pixel and Lanczos phase of every output pixel come from the processor
//!   ([`crate::geometry::tap`], [`Crop::map`]): a position interpolated on the card differs in the last bits and would
//!   flip phases on hard edges (ΔE00 up to 3 in the equivalence test); with the map the card only sums.
//! - [`Lens`]: distortion, lateral CA and vignetting of the base from a lens profile, with the kernels the Bayer/X-Trans
//!   path uses (`raw::lens::GRID_WGSL`). Reference: [`raw::lens::Correction::apply`].
//!
//! The processor stays the reference and the fallback (`check.sh` only checks it); see `pools::gpu_stage` for the
//! choice. The stages return a resident [`GpuImage`], so they chain with the stages after them on the card.

use pools::{GpuDevice, GpuError, GpuImage, GpuStage, HostImage};

use crate::geometry::Frame;

/// Output pixels per submit of [`Crop`] (Windows watchdog, see `pools::gpu_budget`).
const BAND_PIXELS: usize = 4_000_000;

struct Pipes {
    layout: wgpu::BindGroupLayout,
    crop: wgpu::ComputePipeline,
    crop_u16: wgpu::ComputePipeline,
    vignette: wgpu::ComputePipeline,
    geometry: wgpu::ComputePipeline,
}

static PIPES: pools::GpuPath<Pipes> = pools::GpuPath::new("Foveon geometry");

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub(crate) static WARM: pools::Warm = pools::Warm { label: "Foveon geometry", formats: &[pools::WarmFormat::Sigma], run: || { let _ = pipes(); } };

/// Part `name` of `geometry_gpu.wgsl` (text from its `//!part name` line to the next one).
fn part(name: &str) -> &'static str {
    let src = include_str!("geometry_gpu.wgsl");
    let start = src.find(&format!("//!part {name}\n")).map(|i| i + name.len() + 9).expect("shader part");
    let end = src[start..].find("//!part ").map_or(src.len(), |i| start + i);
    &src[start..end]
}

impl Pipes {
    fn new(dev: &'static GpuDevice) -> Result<Pipes, pools::NoDevice> {
        let crop = |bindings: &str, kernel: &str| format!("{}\n{}\n{}", part(bindings), part("crop"), part(kernel));
        let sources = [
            ("geometry crop", crop("bindings-crop-f32", "crop-f32")),
            ("geometry crop 16 bit", crop("bindings-crop-u16", "crop-u16")),
            ("geometry lens", format!("{}\n{}", part("bindings-lens"), raw::lens::GRID_WGSL)),
        ];
        pools::gpu_device::validated(&dev.device, || {
            // SAFETY (loops of `geometry_gpu.wgsl` and `lens_grid.wgsl`): constant bounds `< 6` and `< 3`, step 1.
            let modules: Vec<_> = sources.iter().map(|(label, src)| unsafe { pools::trusted_shader(&dev.device, label, src) }).collect();
            let entries: Vec<_> = (0..5u32)
                .map(|binding| wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: binding == 0 }, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                })
                .collect();
            let layout = dev.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("geometry"), entries: &entries });
            let pl = dev.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
            let pipe = |m: usize, entry: &str| dev.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(entry), layout: Some(&pl), module: &modules[m], entry_point: Some(entry), compilation_options: Default::default(), cache: pools::pipeline_cache() });
            Pipes { crop: pipe(0, "crop_resample"), crop_u16: pipe(1, "crop_resample_u16"), vignette: pipe(2, "vignette"), geometry: pipe(2, "geometrie"), layout }
        })
    }
}

/// The pipelines; `Unavailable` also when the way of computing keeps the stage on the processor ([`pools::exec`]).
fn pipes() -> Result<&'static Pipes, GpuError> {
    if !pools::exec::stage(pools::Stage::Geometry) {
        return Err(GpuError::Unavailable);
    }
    PIPES.get(Pipes::new).ok_or(GpuError::Unavailable)
}

fn storage(dev: &GpuDevice, label: &str, data: &[f32]) -> wgpu::Buffer {
    pools::buffer_init(&dev.device, Some(label), bytemuck::cast_slice(data), wgpu::BufferUsages::STORAGE)
}

/// Runs `pipeline` once over `groups` with the five bindings.
fn dispatch(dev: &GpuDevice, p: &Pipes, pipeline: &wgpu::ComputePipeline, bufs: [&wgpu::Buffer; 5], groups: (u32, u32)) {
    let bind = dev.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &p.layout,
        entries: &bufs.iter().enumerate().map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() }).collect::<Vec<_>>(),
    });
    let mut enc = dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("geometry") });
    {
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("geometry"), timestamp_writes: None });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(groups.0, groups.1, 1);
    }
    dev.queue.submit([enc.finish()]);
}

fn rgb_f32(input: &GpuImage) -> Result<(), GpuError> {
    if input.format != pools::GpuFormat::F32 || input.channels != 3 {
        return Err(GpuError::Unavailable);
    }
    Ok(())
}

/// Crop, angle, perspective and wide angle of a finished image (see the module head).
pub struct Crop {
    pub frame: Frame,
}

/// Marks an output pixel outside the source image in [`Crop::map`].
const OUTSIDE: u32 = 0x4000_0000;

impl Crop {
    /// Per output pixel the taps of [`crate::geometry::tap`], two words: x0 · 64 + phase x, y0 · 64 + phase y
    /// ([`OUTSIDE`] twice outside the image). Computed by the processor with the very function its own path uses, so
    /// the card reads the same pixels with the same weights; only the summation order may differ.
    fn map(&self, w: usize, h: usize) -> Vec<u32> {
        use rayon::prelude::*;
        let (ow, oh) = crate::geometry::output_size(&self.frame);
        let mut m = vec![0u32; ow * oh * 2];
        m.par_chunks_mut(ow * 2).enumerate().for_each(|(y, line)| {
            for x in 0..ow {
                let v = match crate::geometry::tap(&self.frame, x, y, ow, oh, w, h) {
                    Some((x0, y0, kx, ky)) => [(x0 as u32) << 6 | kx as u32, (y0 as u32) << 6 | ky as u32],
                    None => [OUTSIDE; 2],
                };
                line[x * 2..x * 2 + 2].copy_from_slice(&v);
            }
        });
        m
    }
}

impl GpuStage for Crop {
    fn name(&self) -> &'static str {
        "geometry"
    }
    fn footprint(&self, _width: u32, _height: u32, channels: u32) -> u64 {
        let (ow, oh) = crate::geometry::output_size(&self.frame);
        GpuImage::bytes_for(ow as u32, oh as u32, channels, pools::GpuFormat::F32) + (ow * oh * 8) as u64
    }
    fn run_cpu(&self, input: &HostImage) -> HostImage {
        let (ow, oh, data) = crate::geometry::resample_f32(&self.frame, &input.data, input.width as usize, input.height as usize);
        HostImage { width: ow as u32, height: oh as u32, channels: 3, data }
    }
    /// Works on f32 images ([`crate::geometry::apply_f32`]) and on packed 16-bit images ([`crate::geometry::apply`],
    /// rounded like it); the output has the format of the input.
    fn run_gpu(&self, dev: &GpuDevice, input: &GpuImage) -> Result<GpuImage, GpuError> {
        // the frame was made for an image of this size (a chained caller computes it before the image exists)
        if input.channels != 3 || (input.width, input.height) != (self.frame.sw as u32, self.frame.sh as u32) {
            return Err(GpuError::Unavailable);
        }
        let p = pipes()?;
        let (ow, oh) = crate::geometry::output_size(&self.frame);
        let in_bytes = input.bytes();
        if !dev.fits(in_bytes + self.footprint(input.width, input.height, 3), in_bytes, input.pixels()) {
            return Err(GpuError::TooLarge);
        }
        let out = GpuImage::new(dev, ow as u32, oh as u32, 3, input.format, input.key)?;
        let map = {
            let _t = pools::gpu_timing::Span::start("geometry map");
            self.map(input.width as usize, input.height as usize)
        };
        let map = pools::buffer_init(&dev.device, Some("geometry map"), bytemuck::cast_slice(&map), wgpu::BufferUsages::STORAGE);
        let table: Vec<f32> = crate::geometry::lanczos_table().into_iter().flatten().collect();
        let table = storage(dev, "geometry weights", &table);
        let errors_before = pools::gpu_errors();
        let params = |first: usize, outside: f32| storage(dev, "geometry parameters", &[ow as f32, oh as f32, input.width as f32, input.height as f32, 0.0, 0.0, 0.0, outside, first as f32]);
        match input.format {
            pools::GpuFormat::F32 => {
                let rows = (BAND_PIXELS / ow).clamp(16, oh);
                for y0 in (0..oh).step_by(rows) {
                    let pb = params(y0, crate::geometry::OUTSIDE_F32);
                    dispatch(dev, p, &p.crop, [&pb, &input.buffer, &map, &out.buffer, &table], (ow.div_ceil(16) as u32, rows.min(oh - y0).div_ceil(16) as u32));
                }
            }
            pools::GpuFormat::U16 => {
                let pairs = (ow * oh).div_ceil(2);
                let band = BAND_PIXELS / 2;
                for first in (0..pairs).step_by(band) {
                    let pb = params(first, f32::from(crate::geometry::OUTSIDE_U16));
                    dispatch(dev, p, &p.crop_u16, [&pb, &input.buffer, &map, &out.buffer, &table], (band.min(pairs - first).div_ceil(256) as u32, 1));
                }
            }
        }
        if pools::gpu_errors() != errors_before {
            return Err(GpuError::Failed("geometry: GPU error".into()));
        }
        Ok(out)
    }
}

/// [`crate::geometry::apply`] on the card: the packed 16-bit image up, [`Crop`], back.
/// `None`: not allowed, no card, too large or failed – the processor computes.
pub(crate) fn crop_u16(f: &Frame, img: &crate::Rgb16) -> Option<crate::Rgb16> {
    if !pools::gpu_allowed() || pipes().is_err() || img.data.len() != img.width * img.height * 3 {
        return None;
    }
    let dev = pools::shared_gpu().ok()?;
    let stage = Crop { frame: *f };
    let (w, h) = (img.width as u32, img.height as u32);
    let in_bytes = GpuImage::bytes_for(w, h, 3, pools::GpuFormat::U16);
    if !dev.fits(in_bytes + stage.footprint(w, h, 3), in_bytes, img.width * img.height) {
        return None;
    }
    let _turn = pools::card::turn("geometry")?;
    let run = || -> Result<crate::Rgb16, GpuError> {
        let up = GpuImage::new(dev, w, h, 3, pools::GpuFormat::U16, 0)?;
        {
            let _t = pools::gpu_timing::Span::start("upload");
            let bytes: &[u8] = bytemuck::cast_slice(&img.data);
            let whole = bytes.len() / 4 * 4;
            dev.queue.write_buffer(&up.buffer, 0, &bytes[..whole]);
            if whole < bytes.len() {
                dev.queue.write_buffer(&up.buffer, whole as u64, &[bytes[whole], bytes[whole + 1], 0, 0]);
            }
        }
        let out = {
            let _t = pools::gpu_timing::Span::start("geometry");
            stage.run_gpu(dev, &up)?
        };
        let bytes = {
            let _t = pools::gpu_timing::Span::start("read back");
            out.read_back(dev).wait(dev, pools::gpu_stage::PATIENCE)?
        };
        let n = out.pixels() * 3;
        let data = bytemuck::pod_collect_to_vec::<u8, u16>(&bytes[..n * 2]);
        Ok(crate::Rgb16 { width: out.width as usize, height: out.height as usize, data })
    };
    match run() {
        Ok(o) => Some(o),
        Err(GpuError::Unavailable | GpuError::TooLarge) => None,
        Err(e) => {
            eprintln!("geometry: GPU failed, the processor computes: {e:?}");
            None
        }
    }
}

/// Lens correction of the base (see the module head); `grid` from `correction.grid(…)`.
pub struct Lens<'a> {
    pub correction: &'a raw::lens::Correction,
    pub grid: raw::lens::Grid,
}

/// Grid step of [`Lens`] in pixels. Finer than the Bayer/X-Trans path (8): the source points of a radial model bend
/// within a cell, and on hard 1-pixel edges step 8 reached ΔE00 6.6 (p99 0.11) against the processor, step 4 5.2,
/// step 2 0.47 (p99 0.01), step 1 0.003 (test `lens_gpu_matches_cpu`). Step 2 costs 7 bytes per pixel on the card.
pub const LENS_GRID_STEP: usize = 2;

impl GpuStage for Lens<'_> {
    fn name(&self) -> &'static str {
        "lens"
    }
    fn footprint(&self, width: u32, height: u32, channels: u32) -> u64 {
        GpuImage::bytes_for(width, height, channels, pools::GpuFormat::F32) + (self.grid.gw * self.grid.gh * 28) as u64
    }
    fn run_cpu(&self, input: &HostImage) -> HostImage {
        let mut data = input.data.clone();
        self.correction.apply(bytemuck::cast_slice_mut::<f32, [f32; 3]>(&mut data), input.width as usize, input.height as usize);
        HostImage { data, ..*input }
    }
    fn run_gpu(&self, dev: &GpuDevice, input: &GpuImage) -> Result<GpuImage, GpuError> {
        rgb_f32(input)?;
        let p = pipes()?;
        let gi = &self.grid;
        let (w, h) = (input.width as usize, input.height as usize);
        let params = [w as f32, h as f32, 0.0, gi.advance as f32, gi.gw as f32, gi.gh as f32, gi.split[0].0 as f32, gi.split[0].1 as f32, gi.split[1].0 as f32, gi.split[1].1 as f32];
        let pb = storage(dev, "lens parameters", &params);
        let groups = (w.div_ceil(16) as u32, h.div_ceil(16) as u32);
        let errors_before = pools::gpu_errors();
        // vignetting in place on a copy (the input stays as it is for the caller)
        let work = GpuImage::new(dev, input.width, input.height, 3, pools::GpuFormat::F32, input.key)?;
        let mut enc = dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("lens copy") });
        enc.copy_buffer_to_buffer(&input.buffer, 0, &work.buffer, 0, input.bytes());
        dev.queue.submit([enc.finish()]);
        if let Some(fk) = &gi.factor {
            let fb = storage(dev, "lens vignetting", fk);
            let (u1, u2) = (storage(dev, "lens unused", &[0.0]), storage(dev, "lens unused", &[0.0]));
            dispatch(dev, p, &p.vignette, [&pb, &work.buffer, &fb, &u1, &u2], groups);
        }
        let out = match &gi.source {
            Some(q) => {
                let qf: Vec<f32> = q.iter().flatten().copied().collect();
                let qb = storage(dev, "lens source points", &qf);
                let lz: Vec<f32> = raw::lens::lanczos_weights().into_iter().flatten().collect();
                let lb = storage(dev, "lens weights", &lz);
                let dest = GpuImage::new(dev, input.width, input.height, 3, pools::GpuFormat::F32, input.key)?;
                dispatch(dev, p, &p.geometry, [&pb, &work.buffer, &qb, &dest.buffer, &lb], groups);
                dest
            }
            None => work,
        };
        if pools::gpu_errors() != errors_before {
            return Err(GpuError::Failed("lens: GPU error".into()));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Settings;

    /// A test image with fine detail: a sharp checkerboard of 1-pixel lines, thin diagonal lines and a smooth
    /// gradient, so resampling errors show at edges and in flat areas alike.
    fn test_image(w: usize, h: usize) -> Vec<f32> {
        let mut v = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let check = if (x / 3 + y / 3) % 2 == 0 { 0.9 } else { 0.05 };
                let line = if (x + 2 * y) % 17 == 0 { 1.0 } else { 0.0 };
                let grad = x as f32 / w as f32;
                v.extend_from_slice(&[check, (0.2 + 0.6 * grad).max(line), 0.5 * grad + 0.3 * check]);
            }
        }
        v
    }

    /// p99 and max of ΔE00 between two images, their values read as display-encoded sRGB 0 … 1.
    fn delta_e(a: &[f32], b: &[f32]) -> (f64, f64) {
        let q = |c: &[f32]| -> [u16; 3] { std::array::from_fn(|i| (c[i].clamp(0.0, 1.0) * 65535.0 + 0.5) as u16) };
        let mut d: Vec<f64> = a.chunks(3).zip(b.chunks(3)).map(|(x, y)| crate::visual_equivalence::de00_srgb16(&q(x), &q(y))).collect();
        d.sort_by(f64::total_cmp);
        (d[(d.len() - 1) * 99 / 100], d[d.len() - 1])
    }

    /// Crop stage on the card against the processor: straightened crop, quarter turns, whole-pixel crop, perspective,
    /// strong perspective with area outside the image.
    #[test]
    fn crop_gpu_matches_cpu() {
        let (w, h) = (1200usize, 800usize);
        let host = HostImage { width: w as u32, height: h as u32, channels: 3, data: test_image(w, h) };
        let cases: [(&str, [f32; 4], f32, f32, f32, u8); 6] = [
            ("angle", [0.5, 0.5, 0.8, 0.85], 1.7, 0.0, 0.0, 0),
            ("quarter", [0.5, 0.5, 0.8, 0.85], 0.0, 0.0, 0.0, 1),
            ("half", [0.5, 0.5, 0.6, 0.5], 0.0, 0.0, 0.0, 2),
            ("perspective", [0.5, 0.5, 0.8, 0.8], -2.0, 0.4, -0.2, 0),
            ("strong", [0.5, 0.5, 1.0, 1.0], 0.0, -1.0, 0.6, 3),
            ("small angle", [0.4, 0.6, 0.5, 0.5], -0.3, 0.0, 0.0, 0),
        ];
        let mut ran = false;
        for (name, crop, angle, pv, ph, camera) in cases {
            let s = Settings { crop, crop_angle: angle, perspective_v: pv, perspective_h: ph, ..Settings::default() };
            let f = Frame::from_settings(&s, w, h, camera);
            let stage = Crop { frame: f };
            let cpu = stage.run_cpu(&host);
            let gpu = match pools::gpu_stage::run_on_card(&stage, &host) {
                Ok(g) => g,
                Err(GpuError::Unavailable) => {
                    eprintln!("no GPU, test skipped");
                    return;
                }
                Err(e) => panic!("{name}: {e:?}"),
            };
            ran = true;
            let diff = pools::gpu_stage::compare(&cpu, &gpu).expect("same size");
            let (p99, max) = delta_e(&cpu.data, &gpu.data);
            eprintln!("{name}: {}×{} values max {:.2e} mean {:.2e} differing {}; ΔE00 p99 {p99:.4} max {max:.4}", gpu.width, gpu.height, diff.max, diff.mean, diff.differing);
            assert!(p99 < 0.1 && max < 1.0, "{name}: ΔE00 p99 {p99} max {max}");
        }
        assert!(ran);
    }

    /// The 16-bit path against the processor: at most 1 in 65535 (rounding of a float sum in another order), including
    /// the outside fill of a guided perspective and an odd number of output pixels (last word half used).
    #[test]
    fn crop_u16_matches_cpu() {
        let (w, h) = (641usize, 481usize); // odd: the last word of the image is half used
        let data: Vec<u16> = (0..w * h * 3).map(|i| ((i * 7919) % 65536) as u16).collect();
        let img = crate::Rgb16 { width: w, height: h, data };
        use crate::guides::{Guides, Line, Role};
        // strong guided perspective shown whole: corners outside the photo get the fill
        let mut guided = Settings { crop: [0.5, 0.5, 1.2, 1.2], ..Settings::default() };
        guided.perspective_guides = Guides {
            lines: vec![Line { p0: [0.2, 0.95], p1: [0.35, 0.08], role: Role::Vertical }, Line { p0: [0.8, 0.93], p1: [0.66, 0.06], role: Role::Vertical }],
            ..Default::default()
        };
        let cases = [
            ("plain crop", Settings { crop: [0.5, 0.5, 0.5, 0.5], ..Settings::default() }, 1u8, 1u16),
            ("angle", Settings { crop: [0.5, 0.5, 0.8, 0.85], crop_angle: 1.7, ..Settings::default() }, 0, 1),
            ("perspective", Settings { crop: [0.5, 0.5, 0.8, 0.8], crop_angle: -2.0, perspective_v: 0.4, ..Settings::default() }, 2, 1),
            ("guided", guided, 0, 1),
        ];
        for (name, s, camera, tolerance) in cases {
            let f = Frame::from_settings(&s, w, h, camera);
            let Some(gpu) = crop_u16(&f, &img) else { return };
            let cpu = crate::geometry::crop_cpu(&f, &img);
            assert_eq!((gpu.width, gpu.height), (cpu.width, cpu.height), "{name}");
            let worst = gpu.data.iter().zip(&cpu.data).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
            let differing = gpu.data.iter().zip(&cpu.data).filter(|(a, b)| a != b).count();

            eprintln!("{name} (guided: {}): {}×{}, {differing} values differ, at most by {worst}", f.hom.is_some(), gpu.width, gpu.height);
            assert!(worst <= tolerance, "{name}: {worst}");
        }
    }

    /// Lens stage on the card against `Correction::apply`: distortion, lateral CA and vignetting of a lensfun profile
    /// (fine lines bent near the edges, borders clamped).
    #[test]
    fn lens_gpu_matches_cpu() {
        let (w, h) = (1500usize, 1000usize);
        let o = raw::lens::LensOptions { pinned: Some(format!("{}Canon EF 50mm f/1.4 USM", raw::lens::PIN_LENSFUN)), ..Default::default() };
        let (c, _) = raw::lens::lensfun_img("SONY", "ILCE-7M4", None, Some(50.0), Some(1.4), w, h, &o).expect("lensfun profile");
        assert!(c.geometry.is_some() && c.vignette.is_some());
        let host = HostImage { width: w as u32, height: h as u32, channels: 3, data: test_image(w, h) };
        let stage = Lens { correction: &c, grid: c.grid(LENS_GRID_STEP) };
        let cpu = stage.run_cpu(&host);
        let gpu = match pools::gpu_stage::run_on_card(&stage, &host) {
            Ok(g) => g,
            Err(GpuError::Unavailable) => return,
            Err(e) => panic!("{e:?}"),
        };
        let diff = pools::gpu_stage::compare(&cpu, &gpu).expect("same size");
        let (p99, max) = delta_e(&cpu.data, &gpu.data);
        eprintln!("lens: values max {:.2e} mean {:.2e}; ΔE00 p99 {p99:.4} max {max:.4}", diff.max, diff.mean);
        assert!(p99 < 0.1 && max < 1.0, "lens: ΔE00 p99 {p99} max {max}");
    }

    /// Time of [`crate::geometry::apply`] on a Quattro-sized 16-bit image, processor against card, median of 5
    /// (`cargo test -p develop --release --lib crop_timing -- --ignored --nocapture`, real release profile).
    #[test]
    #[ignore]
    fn crop_timing() {
        let (w, h) = (5424usize, 3616usize);
        let data: Vec<u16> = (0..w * h * 3).map(|i| ((i * 7919) % 65536) as u16).collect();
        let img = crate::Rgb16 { width: w, height: h, data };
        let s = Settings { crop: [0.5, 0.5, 0.9, 0.9], crop_angle: 1.7, ..Settings::default() };
        let f = Frame::from_settings(&s, w, h, 0);
        let median = |run: &dyn Fn()| {
            let mut t: Vec<f64> = (0..5)
                .map(|_| {
                    let t0 = std::time::Instant::now();
                    run();
                    t0.elapsed().as_secs_f64() * 1e3
                })
                .collect();
            t.sort_by(f64::total_cmp);
            t[2]
        };
        let cpu = median(&|| drop(crate::geometry::crop_cpu(&f, &img)));
        let Some(_) = crop_u16(&f, &img) else { return };
        let gpu = median(&|| drop(crop_u16(&f, &img)));
        eprintln!("geometry {w}×{h}: processor {cpu:.0} ms, card {gpu:.0} ms");
    }
}
