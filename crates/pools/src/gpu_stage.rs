//! One building block per image stage, two implementations: the processor reference and the GPU version.
//!
//! Pattern of `x3f-spp/src/render/stages.rs` (`TileDenoiser`): the choice is made once by [`run`] (switch, card,
//! budget, error → processor), never by `if gpu` inside a stage. The processor implementation is the existing
//! function, unchanged; the GPU version works on a resident [`GpuImage`] and returns one, so stages chain on the card.
//! [`compare`] measures a GPU result against the reference (equivalence tests of every GPU stage).

use crate::compute_path;
use crate::gpu_device::GpuDevice;
use crate::gpu_image::{GpuError, GpuImage};

/// An image in memory: `width × height × channels` f32 values, interleaved.
#[derive(Clone, Debug, PartialEq)]
pub struct HostImage {
    pub width: u32,
    pub height: u32,
    pub channels: u32,
    pub data: Vec<f32>,
}

/// An image stage with a processor reference and a GPU version that must give the same picture (within the stage's
/// tolerance, see [`compare`]).
pub trait GpuStage {
    /// Name for timing (`GRAINEO_GPU_TIMING=1`) and messages.
    fn name(&self) -> &'static str;
    /// Card memory the GPU version needs for an image of this size on top of its input (output and work buffers).
    fn footprint(&self, width: u32, height: u32, channels: u32) -> u64;
    /// The reference.
    fn run_cpu(&self, input: &HostImage) -> HostImage;
    /// The GPU version on a resident image. Long work is cut into submits of about
    /// [`crate::gpu_budget::SLICE`] so no job outlasts the Windows watchdog (TDR, 2 s).
    fn run_gpu(&self, dev: &GpuDevice, input: &GpuImage) -> Result<GpuImage, GpuError>;
}

/// Runs `stage` on the card when allowed and possible, otherwise (or after any GPU error) on the processor; when the
/// card was lost during the job, once more on the new device first ([`crate::gpu_health::retry`]).
/// Returns the result and whether the card computed it. `step`: its place in the list of computing steps.
pub fn run(step: crate::Stage, stage: &dyn GpuStage, input: &HostImage) -> (HostImage, bool) {
    let mut failed = GpuError::Unavailable;
    let on_card = compute_path::on_card(step, || crate::gpu_health::retry(stage.name(), || run_on_card(stage, input).map_err(|e| failed = e).ok()));
    let _step = on_card.is_none().then(|| compute_path::on_processor(step, None));
    match (on_card, failed) {
        (Some(out), _) => (out, true),
        (None, GpuError::Unavailable) => (stage.run_cpu(input), false),
        (None, e) => {
            if !matches!(e, GpuError::TooLarge) {
                eprintln!("{}: GPU failed, the processor computes: {e:?}", stage.name());
            }
            (stage.run_cpu(input), false)
        }
    }
}

/// The GPU version with upload and (blocking, worker threads only) read back, with the card's turn
/// ([`crate::card`]); for [`run`] and equivalence tests.
pub fn run_on_card(stage: &dyn GpuStage, input: &HostImage) -> Result<HostImage, GpuError> {
    if !crate::gpu_allowed() {
        return Err(GpuError::Unavailable);
    }
    let dev = crate::gpu_device::shared().map_err(|_| GpuError::Unavailable)?;
    let input_bytes = GpuImage::bytes_for(input.width, input.height, input.channels, crate::gpu_image::Format::F32);
    if !dev.fits(input_bytes + stage.footprint(input.width, input.height, input.channels), input_bytes, (input.width * input.height) as usize) {
        return Err(GpuError::TooLarge);
    }
    let _turn = crate::card::turn(stage.name()).ok_or(GpuError::Unavailable)?;
    let up = GpuImage::upload_f32(dev, input.width, input.height, input.channels, &input.data, 0)?;
    let out = {
        let _t = crate::gpu_timing::Span::start(stage.name());
        stage.run_gpu(dev, &up)?
    };
    let data = {
        let _t = crate::gpu_timing::Span::start("read back");
        out.read_back(dev).wait_f32(dev, PATIENCE)?
    };
    Ok(HostImage { width: out.width, height: out.height, channels: out.channels, data })
}

/// Longest wait for the card before a job counts as failed (driver hang).
pub const PATIENCE: std::time::Duration = std::time::Duration::from_secs(20);

/// Difference of a GPU result to the reference.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Difference {
    pub mean: f64,
    pub p99: f64,
    pub max: f64,
    /// values that differ at all
    pub differing: usize,
}

impl Difference {
    /// Is the difference within the tolerance (`max` abs; `mean` abs)?
    pub fn within(&self, max: f64, mean: f64) -> bool {
        self.max <= max && self.mean <= mean
    }
}

/// Absolute difference per value of two images of the same size (`None` if the sizes differ). For colour images of
/// the look stages use `develop::visual_equivalence` (ΔE00) on top; this is the stage-level check.
pub fn compare(reference: &HostImage, gpu: &HostImage) -> Option<Difference> {
    if (reference.width, reference.height, reference.channels) != (gpu.width, gpu.height, gpu.channels) || reference.data.len() != gpu.data.len() {
        return None;
    }
    let mut d: Vec<f64> = reference.data.iter().zip(&gpu.data).map(|(a, b)| (*a as f64 - *b as f64).abs()).collect();
    if d.is_empty() {
        return Some(Difference::default());
    }
    let differing = d.iter().filter(|v| **v > 0.0).count();
    let mean = d.iter().sum::<f64>() / d.len() as f64;
    d.sort_by(f64::total_cmp);
    let p99 = d[(d.len() - 1) * 99 / 100];
    Some(Difference { mean, p99, max: d[d.len() - 1], differing })
}

/// A minimal stage: every channel times its gain. Reference implementation of the trait (pattern for new stages) and
/// test of the foundation (resident image, sliced submits, asynchronous read back).
pub mod gain {
    use super::*;

    pub struct Gain {
        pub gains: [f32; 4],
    }

    struct Pipeline {
        layout: wgpu::BindGroupLayout,
        pipeline: wgpu::ComputePipeline,
    }

    pub(crate) static PATH: crate::gpu_device::GpuPath<()> = crate::gpu_device::GpuPath::new("gain stage");
    static PIPE: std::sync::OnceLock<Pipeline> = std::sync::OnceLock::new();

    pub const SHADER: &str = r#"
struct Job { gains: vec4<f32>, count: u32, channels: u32, first: u32, _pad: u32 }
@group(0) @binding(0) var<uniform> job: Job;
@group(0) @binding(1) var<storage, read> src: array<f32>;
@group(0) @binding(2) var<storage, read_write> dst: array<f32>;
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = job.first + id.x;
    if (i >= job.count) { return; }
    dst[i] = src[i] * job.gains[i % job.channels];
}
"#;

    /// Builds the pipeline once on the shared device; `Err` on a broken shader (test failure, not a skip).
    pub fn setup(dev: &'static GpuDevice) -> Result<(), crate::NoDevice> {
        let built = crate::gpu_device::validated(&dev.device, || {
            let module = dev.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("gain"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
            let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None }, count: None };
            let layout = dev.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("gain"),
                entries: &[entry(0, wgpu::BufferBindingType::Uniform), entry(1, wgpu::BufferBindingType::Storage { read_only: true }), entry(2, wgpu::BufferBindingType::Storage { read_only: false })],
            });
            let pl = dev.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
            let pipeline = dev.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some("gain"), layout: Some(&pl), module: &module, entry_point: Some("main"), compilation_options: Default::default(), cache: crate::pipeline_cache() });
            Pipeline { layout, pipeline }
        })?;
        let _ = PIPE.set(built);
        Ok(())
    }

    /// Values per submit: about one slice of card time for a trivial kernel, far below the watchdog.
    const VALUES_PER_SUBMIT: u32 = 1 << 24;

    impl GpuStage for Gain {
        fn name(&self) -> &'static str {
            "gain"
        }
        fn footprint(&self, width: u32, height: u32, channels: u32) -> u64 {
            GpuImage::bytes_for(width, height, channels, crate::gpu_image::Format::F32)
        }
        fn run_cpu(&self, input: &HostImage) -> HostImage {
            let c = input.channels.max(1) as usize;
            let data = input.data.iter().enumerate().map(|(i, v)| v * self.gains[i % c]).collect();
            HostImage { data, ..*input }
        }
        fn run_gpu(&self, dev: &GpuDevice, input: &GpuImage) -> Result<GpuImage, GpuError> {
            if input.format != crate::gpu_image::Format::F32 || input.channels == 0 || input.channels > 4 {
                return Err(GpuError::Unavailable);
            }
            PATH.get(setup).ok_or(GpuError::Unavailable)?;
            let p = PIPE.get().ok_or(GpuError::Unavailable)?;
            let out = GpuImage::new(dev, input.width, input.height, input.channels, input.format, input.key)?;
            let count = input.width * input.height * input.channels;
            let uniform = dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some("gain job"), size: 32, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            let bind = dev.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &p.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: input.buffer.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: out.buffer.as_entire_binding() },
                ],
            });
            let errors_before = crate::gpu_errors();
            let mut first = 0u32;
            while first < count {
                let n = VALUES_PER_SUBMIT.min(count - first);
                let mut job = [0u8; 32];
                job[..16].copy_from_slice(bytemuck::cast_slice(&self.gains));
                job[16..32].copy_from_slice(bytemuck::cast_slice(&[count, input.channels, first, 0u32]));
                dev.queue.write_buffer(&uniform, 0, &job);
                let mut enc = dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("gain") });
                {
                    let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("gain"), timestamp_writes: None });
                    pass.set_pipeline(&p.pipeline);
                    pass.set_bind_group(0, &bind, &[]);
                    let groups = n.div_ceil(256);
                    pass.dispatch_workgroups(groups.min(65535), groups.div_ceil(65535), 1);
                }
                // one submit per band (TDR); the uniform is rewritten after the submit, wgpu orders the writes
                dev.queue.submit([enc.finish()]);
                first += n;
            }
            if crate::gpu_errors() != errors_before {
                return Err(GpuError::Failed("gain: GPU error".into()));
            }
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::gain::Gain;
    use super::*;

    fn image() -> HostImage {
        let (w, h, c) = (67u32, 31u32, 3u32);
        HostImage { width: w, height: h, channels: c, data: (0..w * h * c).map(|i| (i % 97) as f32 / 97.0).collect() }
    }

    #[test]
    fn compare_measures_differences() {
        let a = image();
        let mut b = a.clone();
        b.data[5] += 0.5;
        let d = compare(&a, &b).unwrap();
        assert_eq!(d.differing, 1);
        assert!((d.max - 0.5).abs() < 1e-6);
        assert!(!d.within(0.1, 1.0));
        assert!(compare(&a, &HostImage { width: 1, ..a.clone() }).is_none());
    }

    /// Without a card: skipped. With a card: the shader must build (a broken one fails here) and match the reference.
    #[test]
    fn gain_on_the_card_equals_the_reference() {
        if crate::gpu_device::shared().is_err() {
            eprintln!("no graphics card, skipped");
            return;
        }
        let Some(_) = gain::PATH.for_test(gain::setup) else { return };
        let stage = Gain { gains: [0.5, 2.0, 1.25, 1.0] };
        let input = image();
        let gpu = run_on_card(&stage, &input).expect("GPU run");
        let d = compare(&stage.run_cpu(&input), &gpu).unwrap();
        assert!(d.within(0.0, 0.0), "{d:?}");
    }

    #[test]
    fn readback_does_not_block() {
        let Ok(dev) = crate::gpu_device::shared() else { return };
        let input = image();
        let up = GpuImage::upload_f32(dev, input.width, input.height, input.channels, &input.data, 7).unwrap();
        let rb = up.read_back(dev);
        let t = std::time::Instant::now();
        let bytes = loop {
            if let Some(r) = rb.try_take(dev) {
                break r.unwrap();
            }
            assert!(t.elapsed() < PATIENCE);
            std::thread::yield_now();
        };
        assert_eq!(bytemuck::cast_slice::<u8, f32>(&bytes), &input.data[..]);
    }

    #[test]
    fn gain_shader_translates_for_all_backends() {
        let module = naga::front::wgsl::parse_str(gain::SHADER).expect("parse");
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&module).expect("valid");
    }
}
