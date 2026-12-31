//! Classic chain on the graphics card: the two steps the processor computes on one thread, highlights
//! ([`super::dcraw::highlights_gray`]) and speckle removal ([`super::despeckle::run`]), as [`pools::GpuStage`]s on the
//! shared compute device (`chain_gpu.wgsl`). The codes go up once, both steps run on the card, and they come back once
//! for the reconstruction.
//!
//! The processor stays the reference and the fallback ([`run`] chooses once; `GRAINEO_CLASSIC_GPU=0` keeps the
//! processor, `check.sh` sets it). Speckle removal is integer work and gives the same codes; the highlight step weighs
//! in single instead of double precision, so a faded code can differ by one.
//!
//! On the card the codes are `i32` values in a [`GpuImage`] of format `F32` (the format only sets the size per value).

use pools::compute_path;
use pools::{GpuDevice, GpuError, GpuImage, GpuStage, HostImage};

use super::dcraw::{self, LightGray};
use super::despeckle::{self, Variant};

/// What the two steps do for one image (decided by the chain from the camera data).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Steps {
    /// the highlight step and its parameters (`None`: monochrome matrix)
    pub highlights: Option<LightGray>,
    /// the speckle removal and its way (`None`: switched off by the camera data)
    pub despeckle: Option<Variant>,
}

/// Is the card allowed for the chain (setting "use graphics card", way of computing, [`pools::exec`])?
pub fn enabled() -> bool {
    pools::gpu_allowed() && !SUSPENDED.load(std::sync::atomic::Ordering::Relaxed) && pools::exec::stage(pools::Stage::ClassicChain)
}

static SUSPENDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Switches the chain's card steps to the processor (`true`) or back, at run time (measurements, `graineo-dev
/// classic-gpu`).
pub fn suspend(on: bool) {
    SUSPENDED.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Runs both steps on `img` (`w × h`, three codes per pixel): on the card when allowed and possible, otherwise (or after
/// any GPU error) on the processor. Returns whether the card computed them.
pub fn run(img: &mut [i32], w: usize, h: usize, steps: Steps) -> bool {
    if steps.highlights.is_none() && steps.despeckle.is_none() {
        return false;
    }
    if enabled() && w >= 3 && h >= 3 {
        let done = compute_path::on_card(pools::Stage::ClassicChain, || match on_card(img, w, h, steps) {
            Ok(v) => Some(v),
            Err(GpuError::Unavailable | GpuError::TooLarge) => None,
            Err(e) => {
                eprintln!("Classic chain: GPU failed, the processor computes: {e:?}");
                None
            }
        });
        if let Some(v) = done {
            img.copy_from_slice(&v);
            return true;
        }
    }
    let _step = compute_path::on_processor(pools::Stage::ClassicChain, None);
    cpu(img, w, h, steps);
    false
}

/// The processor reference of both steps.
pub fn cpu(img: &mut [i32], w: usize, h: usize, steps: Steps) {
    if let Some(p) = steps.highlights {
        dcraw::highlights_gray(img, w, h, p);
    }
    if let Some(v) = steps.despeckle {
        despeckle::run(img, w, h, v);
    }
}

/// Upload, both steps on the card, one read back.
pub fn on_card(img: &[i32], w: usize, h: usize, steps: Steps) -> Result<Vec<i32>, GpuError> {
    let dev = pools::shared_gpu().map_err(|_| GpuError::Unavailable)?;
    let (wu, hu) = (w as u32, h as u32);
    let bytes = GpuImage::bytes_for(wu, hu, 3, pools::GpuFormat::F32);
    if !dev.fits(bytes * 2 + (w * h * 8) as u64 + 65536 * 12, bytes, w * h) {
        return Err(GpuError::TooLarge);
    }
    kernels()?;
    let _turn = pools::card::turn("classic chain").ok_or(GpuError::Unavailable)?;
    let _t = pools::gpu_timing::Span::start("classic chain");
    let mut cur = {
        let _t = pools::gpu_timing::Span::start("classic chain upload");
        let up = GpuImage::new(dev, wu, hu, 3, pools::GpuFormat::F32, 0)?;
        dev.queue.write_buffer(&up.buffer, 0, bytemuck::cast_slice(img));
        up
    };
    if let Some(p) = steps.highlights {
        // the clipping levels from the codes still on the processor (no read back in the middle)
        let limits = Some({
            let _t = pools::gpu_timing::Span::start("classic clipping levels");
            clip_limits(img)
        });
        cur = Highlights { params: p, limits }.run_gpu(dev, &cur)?;
    }
    if let Some(v) = steps.despeckle {
        cur = Despeckle(v).run_gpu(dev, &cur)?;
    }
    let _r = pools::gpu_timing::Span::start("classic chain read back");
    let out = cur.read_back(dev).wait(dev, pools::gpu_stage::PATIENCE)?;
    Ok(bytemuck::pod_collect_to_vec::<u8, i32>(&out[..w * h * 12]))
}

// ---- kernels ----

struct Kernels {
    layout: wgpu::BindGroupLayout,
    histogram: wgpu::ComputePipeline,
    weight: wgpu::ComputePipeline,
    spread_rows: wgpu::ComputePipeline,
    spread_columns: wgpu::ComputePipeline,
    fade: wgpu::ComputePipeline,
    despeckle: wgpu::ComputePipeline,
    /// bound where a kernel needs no buffer of its own
    dummy: wgpu::Buffer,
}

static KERNELS: pools::GpuPath<Kernels> = pools::GpuPath::new("Classic chain");

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub(crate) static WARM: pools::Warm = pools::Warm { label: "Classic chain", formats: &[pools::WarmFormat::Classic], run: || { let _ = kernels(); } };

fn setup(dev: &'static GpuDevice) -> Result<Kernels, pools::NoDevice> {
    pools::gpu_device::validated(&dev.device, || {
        let module = dev.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("classic chain"), source: wgpu::ShaderSource::Wgsl(include_str!("chain_gpu.wgsl").into()) });
        let entries: Vec<_> = (0..5u32)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: binding == 0 }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            })
            .collect();
        let layout = dev.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("classic chain"), entries: &entries });
        let pl = dev.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipe = |entry: &str| dev.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(entry), layout: Some(&pl), module: &module, entry_point: Some(entry), compilation_options: Default::default(), cache: pools::pipeline_cache() });
        let dummy = dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some("classic chain none"), size: 16, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false });
        Kernels {
            histogram: pipe("histogram"),
            weight: pipe("weight"),
            spread_rows: pipe("spread_rows"),
            spread_columns: pipe("spread_columns"),
            fade: pipe("fade"),
            despeckle: pipe("despeckle"),
            layout,
            dummy,
        }
    })
}

fn kernels() -> Result<&'static Kernels, GpuError> {
    KERNELS.get(setup).ok_or(GpuError::Unavailable)
}

fn job(dev: &GpuDevice, values: &[u32]) -> wgpu::Buffer {
    let mut v = values.to_vec();
    v.resize(v.len().max(8), 0);
    pools::buffer_init(&dev.device, Some("classic chain job"), bytemuck::cast_slice(&v), wgpu::BufferUsages::STORAGE)
}

fn bind(dev: &GpuDevice, k: &Kernels, b: [&wgpu::Buffer; 5]) -> wgpu::BindGroup {
    let entries: Vec<_> = b.iter().enumerate().map(|(i, buf)| wgpu::BindGroupEntry { binding: i as u32, resource: buf.as_entire_binding() }).collect();
    dev.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("classic chain"), layout: &k.layout, entries: &entries })
}

/// One thread per item, in rows of 65535 groups of 256.
fn groups(items: usize) -> (u32, u32) {
    let g = (items as u32).div_ceil(256);
    (g.min(65535), g.div_ceil(65535))
}

/// Submits `passes` (pipeline, bind group, groups) in one command buffer and checks for GPU errors.
fn submit(dev: &GpuDevice, passes: &[(&wgpu::ComputePipeline, &wgpu::BindGroup, (u32, u32))], copy: Option<(&wgpu::Buffer, &wgpu::Buffer, u64)>) -> Result<(), GpuError> {
    let errors_before = pools::gpu_errors();
    let mut enc = dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("classic chain") });
    if let Some((from, to, n)) = copy {
        enc.copy_buffer_to_buffer(from, 0, to, 0, n);
    }
    for (pipe, bind, (gx, gy)) in passes {
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("classic chain"), timestamp_writes: None });
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, *bind, &[]);
        pass.dispatch_workgroups(*gx, *gy, 1);
    }
    dev.queue.submit([enc.finish()]);
    if pools::gpu_errors() != errors_before {
        return Err(GpuError::Failed("GPU error".into()));
    }
    Ok(())
}

fn to_host(img: &[i32], w: usize, h: usize) -> HostImage {
    HostImage { width: w as u32, height: h as u32, channels: 3, data: img.iter().map(|&v| v as f32).collect() }
}

fn from_host(input: &HostImage) -> Vec<i32> {
    input.data.iter().map(|&v| v as i32).collect()
}

// ---- highlight step ----

/// [`dcraw::highlights_gray`] as a stage. The clipping levels come from a histogram counted on the card and evaluated
/// like [`dcraw::clip_limits`] ([`dcraw::clip_limits_from_histogram`]).
pub struct Highlights {
    pub params: LightGray,
    /// clipping levels counted beforehand ([`histogram`] on the processor); `None`: the card counts them
    pub limits: Option<[Option<f64>; 3]>,
}

/// Histogram of each layer over its 16-bit values (`[c][v + 32768]`), counted in parallel on the processor: the card's
/// atomic counting piles up on the many equal values (SD15: 65 ms against a few here) and needs a read back in the
/// middle of the chain.
pub fn histogram(img: &[i32]) -> Vec<u32> {
    use rayon::prelude::*;
    img.par_chunks(3 * 65536)
        .fold(|| vec![0u32; 3 * 65536], |mut h, part| {
            for (i, v) in part.iter().enumerate() {
                h[(i % 3) * 65536 + (*v as i16 as i32 + 32768) as usize] += 1;
            }
            h
        })
        .reduce(|| vec![0u32; 3 * 65536], |mut a, b| {
            a.iter_mut().zip(b).for_each(|(x, y)| *x += y);
            a
        })
}

/// [`dcraw::clip_limits`] from [`histogram`].
pub fn clip_limits(img: &[i32]) -> [Option<f64>; 3] {
    let h = histogram(img);
    dcraw::clip_limits_from_histogram(std::array::from_fn(|c| &h[c * 65536..(c + 1) * 65536]), img.len() / 3)
}

impl GpuStage for Highlights {
    fn name(&self) -> &'static str {
        "classic highlights"
    }
    fn footprint(&self, width: u32, height: u32, _channels: u32) -> u64 {
        u64::from(width) * u64::from(height) * 8 + 65536 * 12
    }
    fn run_cpu(&self, input: &HostImage) -> HostImage {
        let mut v = from_host(input);
        dcraw::highlights_gray(&mut v, input.width as usize, input.height as usize, self.params);
        to_host(&v, input.width as usize, input.height as usize)
    }
    fn run_gpu(&self, dev: &GpuDevice, input: &GpuImage) -> Result<GpuImage, GpuError> {
        let k = kernels()?;
        let limits = match self.limits {
            Some(l) => l,
            None => card_limits(dev, k, input)?,
        };
        if limits.iter().any(|g| g.is_some()) && self.params.start < 1.0 {
            self.weigh_and_fade(dev, k, input, limits.map(|g| g.map_or(0.0f32, |g| (1.0 / g) as f32)))?;
        }
        Ok(GpuImage { buffer: input.buffer.clone(), booking: input.booking.clone(), ..*input })
    }
}

impl Highlights {
    /// Weight, its spread to the neighbours and the fade, in place; `inv`: 1 / clipping level per layer (0 = not
    /// clipped).
    fn weigh_and_fade(&self, dev: &GpuDevice, k: &Kernels, input: &GpuImage, inv: [f32; 3]) -> Result<(), GpuError> {
        let (w, h) = (input.width, input.height);
        let n = (w * h) as usize;
        let p = self.params;
        let j = job(dev, &[w, h, inv[0].to_bits(), inv[1].to_bits(), inv[2].to_bits(), (p.start as f32).to_bits(), p.radius as u32, (p.to_max as f32).to_bits()]);
        let wt = dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some("classic weight"), size: (n as u64 * 4).max(16), usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false });
        let tmp = dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some("classic weight rows"), size: (n as u64 * 4).max(16), usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false });
        let b = bind(dev, k, [&j, &input.buffer, &k.dummy, &tmp, &wt]);
        let g = groups(n);
        let mut passes = vec![(&k.weight, &b, g)];
        if p.radius > 0 {
            passes.push((&k.spread_rows, &b, g));
            passes.push((&k.spread_columns, &b, g));
        }
        passes.push((&k.fade, &b, g));
        let _t = pools::gpu_timing::Span::start("classic highlights");
        submit(dev, &passes, None)
    }
}

/// Clipping levels from a histogram counted on the card (one small read back).
fn card_limits(dev: &GpuDevice, k: &Kernels, input: &GpuImage) -> Result<[Option<f64>; 3], GpuError> {
    let n = (input.width * input.height) as usize;
    let hist = dev.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("classic histogram"),
        size: 65536 * 12,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let j = job(dev, &[input.width, input.height]);
    let b = bind(dev, k, [&j, &input.buffer, &hist, &k.dummy, &k.dummy]);
    {
        let _t = pools::gpu_timing::Span::start("classic histogram");
        submit(dev, &[(&k.histogram, &b, groups(n * 3))], None)?;
    }
    let counts = {
        let _t = pools::gpu_timing::Span::start("classic histogram read back");
        pools::read_buffer(dev, &hist, 0, 65536 * 12, pools::GpuFormat::F32).wait(dev, pools::gpu_stage::PATIENCE)?
    };
    let counts: &[u32] = bytemuck::cast_slice(&counts[..65536 * 12]);
    Ok(dcraw::clip_limits_from_histogram(std::array::from_fn(|c| &counts[c * 65536..(c + 1) * 65536]), n))
}

// ---- speckle removal ----

/// [`despeckle::run`] as a stage.
pub struct Despeckle(pub Variant);

impl GpuStage for Despeckle {
    fn name(&self) -> &'static str {
        "classic despeckle"
    }
    fn footprint(&self, width: u32, height: u32, channels: u32) -> u64 {
        2 * GpuImage::bytes_for(width, height, channels, pools::GpuFormat::F32)
    }
    fn run_cpu(&self, input: &HostImage) -> HostImage {
        let mut v = from_host(input);
        despeckle::run(&mut v, input.width as usize, input.height as usize, self.0);
        to_host(&v, input.width as usize, input.height as usize)
    }
    fn run_gpu(&self, dev: &GpuDevice, input: &GpuImage) -> Result<GpuImage, GpuError> {
        let k = kernels()?;
        let (w, h) = (input.width, input.height);
        if w < 3 || h < 3 {
            return Ok(GpuImage { buffer: input.buffer.clone(), booking: input.booking.clone(), ..*input });
        }
        let _t = pools::gpu_timing::Span::start("classic despeckle");
        // two buffers in turn: the previous pass and this one; the first previous pass is the image itself
        let a = GpuImage::new(dev, w, h, 3, pools::GpuFormat::F32, input.key)?;
        let b = GpuImage::new(dev, w, h, 3, pools::GpuFormat::F32, input.key)?;
        let changed = dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some("classic despeckle changed"), size: 16, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let j = job(dev, &[w, h, u32::from(self.0 == Variant::Old)]);
        let into_b = bind(dev, k, [&j, &input.buffer, &changed, &b.buffer, &a.buffer]);
        let into_a = bind(dev, k, [&j, &input.buffer, &changed, &a.buffer, &b.buffer]);
        let g = groups((w * h) as usize);
        let mut passes = 0u32;
        let mut copied = false;
        loop {
            let errors_before = pools::gpu_errors();
            let mut enc = dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("classic despeckle") });
            if !copied {
                enc.copy_buffer_to_buffer(&input.buffer, 0, &a.buffer, 0, input.bytes());
                copied = true;
            }
            for n in 0..PASSES_PER_CHECK {
                if n + 1 == PASSES_PER_CHECK {
                    enc.clear_buffer(&changed, 0, None);
                }
                let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("classic despeckle"), timestamp_writes: None });
                pass.set_pipeline(&k.despeckle);
                pass.set_bind_group(0, if passes % 2 == 0 { &into_b } else { &into_a }, &[]);
                pass.dispatch_workgroups(g.0, g.1, 1);
                passes += 1;
            }
            dev.queue.submit([enc.finish()]);
            if pools::gpu_errors() != errors_before {
                return Err(GpuError::Failed("GPU error".into()));
            }
            let n = pools::read_buffer(dev, &changed, 0, 4, pools::GpuFormat::F32).wait(dev, pools::gpu_stage::PATIENCE)?;
            if bytemuck::pod_read_unaligned::<u32>(&n[..4]) == 0 {
                break;
            }
            if passes >= h + PASSES_PER_CHECK {
                return Err(GpuError::Failed("speckle removal did not settle".into()));
            }
            // a job of higher purpose waiting for the card goes first (the chain is not cancelled midway: its caller
            // expects the codes, and an abandoned photo stops after the chain)
            let _ = pools::card::between_slices();
        }
        // the last pass wrote into b after an odd number of passes, into a after an even one
        Ok(if passes % 2 == 1 { b } else { a })
    }
}

/// Passes of the speckle removal before the card reports whether the last one still changed something (speckles above
/// each other need one pass per row of the chain; at least two passes, the last one changes nothing).
const PASSES_PER_CHECK: u32 = 4;

#[cfg(test)]
mod tests {
    use super::*;

    /// A test image with speckles, a clipped area and noise (deterministic).
    fn image(w: usize, h: usize) -> Vec<i32> {
        let mut s = 0x1234_5678u32;
        let mut rnd = || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            s
        };
        let mut v = vec![0i32; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    let base = if (x / 16 + y / 16) % 3 == 0 { 7900 + c as i32 * 40 } else { 1200 + (x * 7 + y * 3) as i32 % 900 };
                    let mut val = base + (rnd() % 120) as i32 - 60;
                    if rnd() % 97 == 0 {
                        val = if rnd() % 2 == 0 { val * 3 } else { val / 4 };
                    }
                    v[(y * w + x) * 3 + c] = val.min(8000);
                }
            }
        }
        v
    }

    #[test]
    fn despeckle_on_the_card_equals_the_processor() {
        let Some(_) = KERNELS.for_test(setup) else { return };
        let (w, h) = (203, 1100);
        for way in [Variant::New, Variant::Old] {
            let img = image(w, h);
            let steps = Steps { highlights: None, despeckle: Some(way) };
            let mut cpu_v = img.clone();
            cpu(&mut cpu_v, w, h, steps);
            let card = on_card(&img, w, h, steps).expect("card");
            assert_eq!(card, cpu_v, "{way:?}");
            assert_ne!(cpu_v, img, "the test image has speckles");
        }
    }

    #[test]
    fn highlights_on_the_card_match_the_processor() {
        let Some(_) = KERNELS.for_test(setup) else { return };
        let (w, h) = (300, 200);
        let img = image(w, h);
        let steps = Steps { highlights: Some(dcraw::LIGHT_GRAY), despeckle: None };
        let mut cpu_v = img.clone();
        cpu(&mut cpu_v, w, h, steps);
        assert_ne!(cpu_v, img, "the test image has clipped areas");
        let card = on_card(&img, w, h, steps).expect("card");
        let max = card.iter().zip(&cpu_v).map(|(a, b)| (a - b).abs()).max().unwrap();
        let differ = card.iter().zip(&cpu_v).filter(|(a, b)| a != b).count();
        assert!(max <= 1 && differ * 1000 < card.len(), "max {max}, {differ} codes differ");
    }

    #[test]
    fn clip_limits_from_the_histogram_equal_the_reference() {
        for (w, h) in [(300, 200), (61, 47), (700, 400)] {
            let img = image(w, h);
            let mut hist = vec![vec![0u32; 65536]; 3];
            for (i, v) in img.iter().enumerate() {
                hist[i % 3][(*v as i16 as i32 + 32768) as usize] += 1;
            }
            let from_hist = dcraw::clip_limits_from_histogram([&hist[0], &hist[1], &hist[2]], w * h);
            assert_eq!(from_hist, dcraw::clip_limits(&img));
            assert_eq!(clip_limits(&img), from_hist);
        }
    }

    /// This shader and every kernel of the output stage translate for Metal, D3D12 (HLSL) and Vulkan (SPIR-V).
    #[test]
    fn shaders_validate_and_translate() {
        let kernels = crate::sigma_out_gpu::kernel_texts();
        let others = [("chain", include_str!("chain_gpu.wgsl")), ("reconstruction", include_str!("region_gpu.wgsl"))];
        for (m, src) in others.into_iter().chain(kernels.iter().map(|(m, t)| (m.as_str(), t.as_str()))) {
            let module = naga::front::wgsl::parse_str(src).unwrap_or_else(|e| panic!("{m}: {}", e.emit_to_string(src)));
            let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&module).unwrap_or_else(|e| panic!("{m}: {e:?}"));
            let mut hlsl = String::new();
            let opts = naga::back::hlsl::Options { shader_model: naga::back::hlsl::ShaderModel::V5_1, ..Default::default() };
            naga::back::hlsl::Writer::new(&mut hlsl, &opts, &Default::default()).write(&module, &info, None).unwrap_or_else(|e| panic!("{m} HLSL: {e:?}"));
            eprintln!("{m}: {} KB HLSL", hlsl.len() >> 10);
            naga::back::spv::write_vec(&module, &info, &Default::default(), None).unwrap_or_else(|e| panic!("{m} SPIR-V: {e:?}"));
            naga::back::msl::write_string(&module, &info, &Default::default(), &Default::default()).unwrap_or_else(|e| panic!("{m} MSL: {e:?}"));
        }
    }
}
