//! Classic range-based reconstruction, full-size brightness smoothing on the graphics card: the two diffusion steps
//! and the removal of single peaks of [`super::region::run`] (`region_gpu.wgsl`). The processor computes these one
//! band of rows after the other on one thread; the card computes every pass for all pixels at once.
//!
//! [`Smoothing::start`] uploads the brightness and submits all passes without waiting, so the card works while the
//! processor computes the reduced image (shrink, range filter, local mean); [`Pending::finish`] then fetches the
//! result. The processor stays the reference and the fallback ([`Smoothing::cpu`]); the card is used under the same
//! switches as the rest of the chain ([`super::chain_gpu::enabled`]). Both compute the same `f32` operations in the same
//! order (the card without fused multiply-adds), so the results are the processor's.

use pools::{compute_path, GpuDevice, GpuError};

use super::region_filter as filter;

/// The smoothing of one image (from [`super::region::Parameter`]).
#[derive(Clone, Copy, Debug)]
pub struct Smoothing {
    pub noise_passes: u32,
    pub bright_model: [f32; 2],
    pub diffusion_passes: u32,
    pub conductance: i32,
    pub lambda: f32,
}

/// Smallest image the card takes (the band layout of the reference needs a few rows per band).
const MIN_SIDE: usize = 32;

impl Smoothing {
    /// The processor reference: smoothed brightness from `bright` (`w × h`).
    pub fn cpu(&self, bright: Vec<f32>, w: usize, h: usize) -> Vec<f32> {
        // the buffers keep earlier contents where the steps do not write (needed for identical results)
        if self.diffusion_passes != 0 {
            let mut b = vec![0.0f32; w * h];
            filter::diffusion_noise_model(&mut b, &bright, w, h, self.noise_passes, self.bright_model, self.lambda);
            let mut a = bright;
            let b_in = b.clone();
            filter::diffusion_fixed(&mut a, &b_in, w, h, self.diffusion_passes, self.conductance, self.lambda);
            filter::peaks(&mut b, &a, w, h);
            b
        } else {
            let mut a = vec![0.0f32; w * h];
            filter::diffusion_noise_model(&mut a, &bright, w, h, self.noise_passes, self.bright_model, self.lambda);
            let mut b = bright;
            filter::peaks(&mut b, &a, w, h);
            b
        }
    }

    /// Starts the smoothing: on the card when allowed and possible (submitted, not waited for), else nothing is done
    /// yet and [`Pending::finish`] computes on the processor.
    pub fn start(self, bright: Vec<f32>, w: usize, h: usize) -> Pending {
        let card = if super::chain_gpu::enabled() && w >= MIN_SIDE && h >= MIN_SIDE {
            match on_card(&self, &bright, w, h) {
                Ok(r) => Some(r),
                Err(GpuError::Unavailable | GpuError::TooLarge) => None,
                Err(e) => {
                    eprintln!("Classic reconstruction: GPU failed, the processor computes: {e:?}");
                    None
                }
            }
        } else {
            None
        };
        Pending { s: self, bright, w, h, card }
    }
}

/// A smoothing in flight ([`Smoothing::start`]).
pub struct Pending {
    s: Smoothing,
    bright: Vec<f32>,
    w: usize,
    h: usize,
    card: Option<Submitted>,
}

/// The smoothing submitted to the card: its read back, and the bytes of its four buffers in the device's memory book
/// until the result is fetched (the card works on them until then).
struct Submitted {
    dev: &'static GpuDevice,
    readback: pools::Readback,
    _booking: pools::gpu_ledger::Booking,
}

impl Pending {
    /// The smoothed brightness (waits for the card; on any card error the processor computes it).
    pub fn finish(self) -> Vec<f32> {
        if let Some(Submitted { dev, readback: r, _booking }) = self.card {
            let _t = pools::gpu_timing::Span::start("classic smoothing read back");
            let done = compute_path::on_card(pools::Stage::ClassicChain, || match r.wait_f32(dev, pools::gpu_stage::PATIENCE) {
                Ok(v) if v.len() == self.w * self.h => Some(v),
                Ok(_) => {
                    eprintln!("Classic reconstruction: GPU result has the wrong size, the processor computes");
                    None
                }
                Err(e) => {
                    eprintln!("Classic reconstruction: GPU failed, the processor computes: {e:?}");
                    None
                }
            });
            if let Some(v) = done {
                return v;
            }
        }
        let _step = compute_path::on_processor(pools::Stage::ClassicChain, None);
        self.s.cpu(self.bright, self.w, self.h)
    }
}

// ---- card ----

struct Kernels {
    layout: wgpu::BindGroupLayout,
    diffuse: wgpu::ComputePipeline,
    peaks: wgpu::ComputePipeline,
}

static KERNELS: pools::GpuPath<Kernels> = pools::GpuPath::new("Classic reconstruction");

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub(crate) static WARM: pools::Warm = pools::Warm { label: "Classic reconstruction", formats: &[pools::WarmFormat::Classic], run: || { let _ = KERNELS.get(setup); } };

fn setup(dev: &'static GpuDevice) -> Result<Kernels, pools::NoDevice> {
    pools::gpu_device::validated(&dev.device, || {
        let module = dev.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("classic reconstruction"), source: wgpu::ShaderSource::Wgsl(include_str!("region_gpu.wgsl").into()) });
        let entries: Vec<_> = (0..3u32)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: binding < 2 }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            })
            .collect();
        let layout = dev.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("classic reconstruction"), entries: &entries });
        let pl = dev.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipe = |entry: &str| dev.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(entry), layout: Some(&pl), module: &module, entry_point: Some(entry), compilation_options: Default::default(), cache: pools::pipeline_cache() });
        Kernels { diffuse: pipe("diffuse"), peaks: pipe("peaks"), layout }
    })
}

/// One thread per pixel, in rows of 65535 groups of 256.
fn groups(items: usize) -> (u32, u32) {
    let g = (items as u32).div_ceil(256);
    (g.min(65535), g.div_ceil(65535))
}

/// Rows whose last column the reference diffusion sets to 0: the last row each band writes.
fn band_ends(h: usize) -> Vec<u32> {
    filter::bands(h).iter().map(|&(_, e)| if h - 1 <= e { e - 1 } else { e + 1 } as u32).collect()
}

/// Uploads the brightness, records all passes in one command buffer and starts reading the result back. Holds the
/// card's turn ([`pools::card`]) for the submission only: the processor computes the reduced image meanwhile, and
/// a job of higher purpose then queues behind this one submission instead of waiting for that processor work.
fn on_card(s: &Smoothing, bright: &[f32], w: usize, h: usize) -> Result<Submitted, GpuError> {
    let dev = pools::shared_gpu().map_err(|_| GpuError::Unavailable)?;
    let bytes = (w * h * 4) as u64;
    if !dev.fits(bytes * 4, bytes, w * h) {
        return Err(GpuError::TooLarge);
    }
    let k = KERNELS.get(setup).ok_or(GpuError::Unavailable)?;
    let _turn = pools::card::turn("classic smoothing").ok_or(GpuError::Unavailable)?;
    let booking = dev.ledger.book(pools::gpu_ledger::Class::Work, bytes * 4).ok_or(GpuError::TooLarge)?;
    let _t = pools::gpu_timing::Span::start("classic smoothing");
    let buffer = |label: &str| dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: bytes, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    // `br` the brightness, `x` and `y` the outputs of the steps (fresh buffers are zero, as the reference's), `t` the
    // input of a later pass (the reference copies its output before each pass)
    let (br, x, y, t) = (buffer("classic brightness"), buffer("classic smoothing x"), buffer("classic smoothing y"), buffer("classic smoothing t"));
    dev.queue.write_buffer(&br, 0, bytemuck::cast_slice(bright));
    let ends = band_ends(h);
    let mut job = vec![w as u32, h as u32, 0, s.bright_model[0].to_bits(), s.bright_model[1].to_bits(), 0, s.lambda.to_bits(), 0, ends.len() as u32];
    job.extend(&ends);
    let noise_job = pools::buffer_init(&dev.device, Some("classic smoothing job"), bytemuck::cast_slice(&job), wgpu::BufferUsages::STORAGE);
    job[2] = 1;
    job[5] = (1.0f32 / (s.conductance.wrapping_mul(s.conductance) as f32)).to_bits();
    let fixed_job = pools::buffer_init(&dev.device, Some("classic smoothing job"), bytemuck::cast_slice(&job), wgpu::BufferUsages::STORAGE);
    let bind = |job: &wgpu::Buffer, src: &wgpu::Buffer, dst: &wgpu::Buffer| {
        dev.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("classic smoothing"),
            layout: &k.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: job.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: src.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: dst.as_entire_binding() },
            ],
        })
    };
    let g = groups(w * h);
    let errors_before = pools::gpu_errors();
    let mut enc = dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("classic smoothing") });
    let dispatch = |enc: &mut wgpu::CommandEncoder, pipe: &wgpu::ComputePipeline, b: &wgpu::BindGroup| {
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("classic smoothing"), timestamp_writes: None });
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, b, &[]);
        pass.dispatch_workgroups(g.0, g.1, 1);
    };
    // `diffusion`: the first pass reads `src`, every later one a copy of its own output
    let diffuse = |enc: &mut wgpu::CommandEncoder, job: &wgpu::Buffer, src: &wgpu::Buffer, dst: &wgpu::Buffer, passes: u32| {
        for i in 0..passes {
            if i == 0 {
                dispatch(enc, &k.diffuse, &bind(job, src, dst));
            } else {
                enc.copy_buffer_to_buffer(dst, 0, &t, 0, bytes);
                dispatch(enc, &k.diffuse, &bind(job, &t, dst));
            }
        }
    };
    let result = if s.diffusion_passes != 0 {
        diffuse(&mut enc, &noise_job, &br, &x, s.noise_passes);
        enc.copy_buffer_to_buffer(&br, 0, &y, 0, bytes);
        diffuse(&mut enc, &fixed_job, &x, &y, s.diffusion_passes);
        dispatch(&mut enc, &k.peaks, &bind(&noise_job, &y, &x));
        x
    } else {
        diffuse(&mut enc, &noise_job, &br, &x, s.noise_passes);
        dispatch(&mut enc, &k.peaks, &bind(&noise_job, &x, &br));
        br
    };
    dev.queue.submit([enc.finish()]);
    if pools::gpu_errors() != errors_before {
        return Err(GpuError::Failed("GPU error".into()));
    }
    Ok(Submitted { dev, readback: pools::read_buffer(dev, &result, 0, bytes, pools::GpuFormat::F32), _booking: booking })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: usize, h: usize) -> Vec<f32> {
        // smooth ramps with noise, a few isolated peaks and a flat area
        let mut s = 12345u32;
        (0..w * h)
            .map(|i| {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                let (x, y) = (i % w, i / w);
                let noise = (s >> 8) as f32 / (1u32 << 24) as f32 * 40.0;
                let peak = if (x * 7 + y * 13) % 97 == 0 { 900.0 } else { 0.0 };
                if x < w / 4 { 300.0 } else { (x + 2 * y) as f32 * 1.5 + noise + peak }
            })
            .collect()
    }

    /// Card against processor, both branches (with and without the fixed diffusion).
    #[test]
    fn card_matches_processor() {
        let Some(_) = KERNELS.for_test(setup) else { return };
        let (w, h) = (211, 157);
        for s in [
            Smoothing { noise_passes: 3, bright_model: [4.0, 0.02], diffusion_passes: 2, conductance: 9, lambda: 0.2 },
            Smoothing { noise_passes: 2, bright_model: [2.0, 0.05], diffusion_passes: 0, conductance: 2, lambda: 0.25 },
        ] {
            let bright = image(w, h);
            let cpu = s.cpu(bright.clone(), w, h);
            let sub = on_card(&s, &bright, w, h).expect("card");
            let card = sub.readback.wait_f32(sub.dev, pools::gpu_stage::PATIENCE).expect("read back");
            let differ: Vec<_> = (0..w * h).filter(|&i| cpu[i] != card[i]).map(|i| (i % w, i / w, cpu[i], card[i])).collect();
            assert!(differ.is_empty(), "{s:?}: {} values differ, first {:?}", differ.len(), &differ[..differ.len().min(8)]);
        }
    }
}
