//! The heaviest parts of the high-ISO chain on the graphics card: the range filter of the first stage
//! (`window.wgsl`, windows up to 31 × 31 cells) and, as one job, the reconstruction of the full resolution
//! (`upscale.wgsl`: smoothing of the top layer and the joint filter) with what follows it (`finish.wgsl`: detail
//! signal, brightness ratio, local contrast, sharpening): the inputs go up once, the result comes back once. Each
//! returns `None` when the card is not allowed, not there, too small for the image, or does not answer in time; the
//! processor computes then. [`warm_up`] opens the card and builds the shaders ahead of the first photo.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;


use super::Px;

/// Where the chain computes its two graphics-card parts, chosen once from the way of computing of the base key
/// ([`crate::SppKey::engine`]) and carried with the photo's inputs ([`super::Inputs`]): no global switch below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Exec {
    /// every part on the processor: the bit-exact reference (`scripts/check.sh`)
    Processor,
    /// range filter and reconstruction on the graphics card where usable (visually indistinguishable, test
    /// `quattro_gpu_equivalence`); the processor takes over when the card is not allowed or fails
    GraphicsCard,
}

impl Exec {
    /// The way `engine`: `Reference` = processor, `Fast` = graphics card unless the way of computing keeps the stage on
    /// the processor ([`pools::exec`], measuring aid `GRAINEO_QUATTRO_GPU=0`).
    pub fn for_engine(engine: crate::spp::SppEngine) -> Self {
        let fast = engine == crate::spp::SppEngine::Fast && pools::exec::stage(pools::Stage::QuattroHi);
        if fast {
            Exec::GraphicsCard
        } else {
            Exec::Processor
        }
    }

    /// Does this way compute on the graphics card right now (allowed, not given up)?
    pub fn uses_card(self) -> bool {
        self == Exec::GraphicsCard && allowed()
    }
}

/// The processor computes a part of the chain that has a card path, held while it does ([`pools::compute_path`]).
pub(super) fn on_processor(exec: Exec) -> pools::compute_path::Step {
    let chosen = (exec == Exec::Processor).then_some(pools::compute_path::Cause::Planned("exact way chosen"));
    pools::compute_path::on_processor(pools::Stage::QuattroHi, chosen)
}

/// `run` tries a part of the chain on the card.
pub(super) fn on_card<T>(run: impl FnOnce() -> Option<T>) -> Option<T> {
    pools::compute_path::on_card(pools::Stage::QuattroHi, run)
}

/// May the chain use the graphics card at all? (setting "Grafikkarte verwenden", device not lost, card answered)
pub(super) fn allowed() -> bool {
    pools::gpu_allowed() && !GAVE_UP.load(Ordering::Relaxed)
}

/// Is a usable graphics card there (and allowed)?
pub fn available() -> bool {
    card(Exec::GraphicsCard).is_some()
}

/// For tests: is a card there to compare against? `false` (skip) without a card or with the card switched off; a
/// shader that does not build panics instead of skipping the comparison.
pub fn available_for_test() -> bool {
    Exec::GraphicsCard.uses_card() && CARD.for_test(Card::open).is_some()
}

/// Set once the card failed to answer in time: every later job goes to the processor.
static GAVE_UP: AtomicBool = AtomicBool::new(false);

/// Longest wait for one job.
const PATIENCE: Duration = Duration::from_secs(20);

/// Edge of a workgroup (see `window.wgsl`).
const GROUP: u32 = 16;

/// Entry points of `finish.wgsl`, in the order of [`Card::finish`].
const FINISH: [&str; 6] = ["detail_luma", "detail_ratio", "contrast_luma", "contrast_rows", "contrast_apply", "sharpen"];
const DETAIL_LUMA: usize = 0;
const DETAIL_RATIO: usize = 1;
const CONTRAST_LUMA: usize = 2;
const CONTRAST_ROWS: usize = 3;
const CONTRAST_APPLY: usize = 4;
const SHARPEN: usize = 5;
/// Entry points of `top.wgsl`, in the order of [`Card::top`].
const TOP: [&str; 3] = ["means", "lattice", "clamp"];
const TOP_MEANS: usize = 0;
const TOP_LATTICE: usize = 1;
const TOP_CLAMP: usize = 2;

struct Card {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    range_mean: wgpu::ComputePipeline,
    /// range filter of the first stage below the high-ISO chain (`quattro_noise`)
    region_mean: wgpu::ComputePipeline,
    /// edge map of the first stage (`grid_denoise::edge_map`)
    edge_map: wgpu::ComputePipeline,
    upscale_layout: wgpu::BindGroupLayout,
    /// smoothing of the top layer, joint filter
    upscale: [wgpu::ComputePipeline; 2],
    finish_layout: wgpu::BindGroupLayout,
    /// the passes of `finish.wgsl`, see [`FINISH`]
    finish: [wgpu::ComputePipeline; 6],
    pack_layout: wgpu::BindGroupLayout,
    /// `pack.wgsl`: the finished colour as counts, three values per pixel
    pack: wgpu::ComputePipeline,
    singles_layout: wgpu::BindGroupLayout,
    /// `singles.wgsl`: single outliers of the top layer (step 1)
    singles: wgpu::ComputePipeline,
    top_layout: wgpu::BindGroupLayout,
    /// `top.wgsl`: cell means, highlight-pixel lattice and spike clamp of the top layer kept on the card
    top: [wgpu::ComputePipeline; 3],
    tint_layout: wgpu::BindGroupLayout,
    /// `tint.wgsl`: the colour stage (step 2b), blend and chroma clamp
    tint: [wgpu::ComputePipeline; 2],
    largest_buffer: u64,
    /// one job at a time
    /// buffers of the last job, reused by the next one of the same size (next photo, slider change)
    pool: pools::BufferPool,
}

/// Binds `buffers` in order with exactly `sizes` bytes each (a reused buffer may be larger; `arrayLength` in the
/// shaders must see the size of this job's data).
pub(super) fn bind_exact(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, buffers: &[&wgpu::Buffer], sizes: &[u64]) -> wgpu::BindGroup {
    let entries: Vec<wgpu::BindGroupEntry> = buffers
        .iter()
        .zip(sizes)
        .enumerate()
        .map(|(i, (b, &size))| wgpu::BindGroupEntry {
            binding: i as u32,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: b, offset: 0, size: std::num::NonZeroU64::new(size.max(4).div_ceil(4) * 4) }),
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout, entries: &entries })
}

static CARD: pools::GpuPath<Card> = pools::GpuPath::new("quattro");

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub(crate) static WARM: pools::Warm = pools::Warm { label: "quattro", formats: &[pools::WarmFormat::Quattro], run: || warm_up() };

pub(super) fn usable(exec: Exec) -> bool {
    card(exec).is_some()
}

fn card(exec: Exec) -> Option<&'static Card> {
    if !exec.uses_card() {
        return None;
    }
    CARD.get(Card::open)
}

impl Card {
    /// Shaders and pipelines on the shared compute device (`pools::gpu_device`); a shader the driver rejects is a
    /// setup failure (the processor computes, tests fail).
    fn open(dev: &'static pools::GpuDevice) -> Result<Card, pools::NoDevice> {
        const NAME: &str = "Quattro high-ISO chain";
        let (device, queue) = (dev.device.clone(), dev.queue.clone());
        let entries: Vec<wgpu::BindGroupLayoutEntry> = (0..5u32)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: binding < 4 }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            })
            .collect();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(NAME), entries: &entries });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let scope = pools::gpu_scope::ErrorScope::open(&device);
        // SAFETY (loops of `window.wgsl`): window loops `−r ≤ d ≤ r` with `r` clamped to `MAX_RADIUS` in the shader.
        let module = unsafe { pools::trusted_shader(&device, NAME, include_str!("window.wgsl")) };
        let [range_mean, region_mean, edge_map] = ["range_mean", "region_mean", "edge_map"].map(|entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: pools::pipeline_cache(),
            })
        });
        let upscale_entries: Vec<wgpu::BindGroupLayoutEntry> = (0..7u32)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: binding < 5 }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            })
            .collect();
        let upscale_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("upscale"), entries: &upscale_entries });
        let upscale_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&upscale_layout)], immediate_size: 0 });
        // SAFETY (loops of `upscale.wgsl`): constant `RADIUS` around an invocation inside the image (guarded, no wrap),
        // 4 × 4 taps, and `max(own − 2, 0) ≤ g ≤ min(own + 2, last)` with small invocation indices.
        let upscale_module = unsafe { pools::trusted_shader(&device, "upscale", include_str!("upscale.wgsl")) };
        let upscale = ["calm_top", "join"].map(|entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&upscale_pipeline_layout),
                module: &upscale_module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: pools::pipeline_cache(),
            })
        });
        let finish_entries: Vec<wgpu::BindGroupLayoutEntry> = (0..4u32)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: binding == 0 }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            })
            .collect();
        let finish_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("finish"), entries: &finish_entries });
        let finish_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&finish_layout)], immediate_size: 0 });
        // SAFETY (loops of `finish.wgsl`): 3 × 3 taps inside the image (guarded), box windows `id ± r` only for
        // invocations at least `r` inside the image.
        let finish_module = unsafe { pools::trusted_shader(&device, "finish", include_str!("finish.wgsl")) };
        let finish = FINISH.map(|entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&finish_pipeline_layout),
                module: &finish_module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: pools::pipeline_cache(),
            })
        });
        let pack_entries: Vec<wgpu::BindGroupLayoutEntry> = (0..3u32)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: binding < 2 }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            })
            .collect();
        let pack_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("pack"), entries: &pack_entries });
        let pack_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&pack_layout)], immediate_size: 0 });
        // SAFETY (`pack.wgsl`): no loops, every access guarded by the image size.
        let pack_module = unsafe { pools::trusted_shader(&device, "pack", include_str!("pack.wgsl")) };
        let pack = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("pack"),
            layout: Some(&pack_pipeline_layout),
            module: &pack_module,
            entry_point: Some("pack"),
            compilation_options: Default::default(),
            cache: pools::pipeline_cache(),
        });
        let singles_entries: Vec<wgpu::BindGroupLayoutEntry> = (0..4u32)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: binding < 2 }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            })
            .collect();
        let singles_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("singles"), entries: &singles_entries });
        let singles_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&singles_layout)], immediate_size: 0 });
        // SAFETY (`singles.wgsl`): 5 × 5 window loops only for invocations at least 3 pixels inside the image, fixed
        // 24-element loops.
        let singles_module = unsafe { pools::trusted_shader(&device, "singles", include_str!("singles.wgsl")) };
        let singles = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("singles"),
            layout: Some(&singles_pipeline_layout),
            module: &singles_module,
            entry_point: Some("singles"),
            compilation_options: Default::default(),
            cache: pools::pipeline_cache(),
        });
        let tint_entries: Vec<wgpu::BindGroupLayoutEntry> = (0..5u32)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: binding < 2 }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            })
            .collect();
        let tint_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("tint"), entries: &tint_entries });
        let tint_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&tint_layout)], immediate_size: 0 });
        // SAFETY (`tint.wgsl`): fixed loops (7 hues, 3 channels, the 7 × 7 window with clamped coordinates), table
        // indices clamped to the table sizes, every cell access guarded by the grid size.
        let tint_module = unsafe { pools::trusted_shader(&device, "tint", &[include_str!("tint.wgsl"), crate::quattro_color::AXES_WGSL].join("\n")) };
        let tint = ["blend", "clamp_chroma"].map(|entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&tint_pipeline_layout),
                module: &tint_module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: pools::pipeline_cache(),
            })
        });
        let top_entries: Vec<wgpu::BindGroupLayoutEntry> = (0..3u32)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: binding < 2 }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            })
            .collect();
        let top_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("top"), entries: &top_entries });
        let top_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&top_layout)], immediate_size: 0 });
        // SAFETY (`top.wgsl`): no loops; every access guarded by the image size (means: inside the grid, lattice:
        // inside the lattice of the grid, clamp: inner pixels only).
        let top_module = unsafe { pools::trusted_shader(&device, "top", include_str!("top.wgsl")) };
        let top = TOP.map(|entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&top_pipeline_layout),
                module: &top_module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: pools::pipeline_cache(),
            })
        });
        if let Some(e) = scope.pop() {
            return Err(pools::NoDevice::Failed(format!("{NAME}: shader not usable: {e}")));
        }
        let largest_buffer = dev.max_buffer;
        Ok(Card { device, queue, layout, range_mean, region_mean, edge_map, upscale_layout, upscale, finish_layout, finish, pack_layout, pack, singles_layout, singles, top_layout, top, tint_layout, tint, largest_buffer, pool: pools::BufferPool::new() })
    }

    /// Waits for this chain's own submission `index` (not for other work on the shared queue) and the mapping of
    /// `slice`, at most [`PATIENCE`]. `None` on any failure.
    fn wait_for(&self, slice: &wgpu::BufferSlice, index: wgpu::SubmissionIndex, scope: pools::gpu_scope::ErrorScope, errors_before: u64) -> Option<()> {
        wait_for(&self.device, slice, index, scope, errors_before)
    }

    /// The range filter over a `w × h` image: `image` and `factors` hold three values per cell, `curve` is the
    /// weight curve. Returns three values per cell.
    fn run(&self, pipeline: &wgpu::ComputePipeline, w: usize, h: usize, radius: usize, image: &[Px], factors: &[Px], curve: &[f32]) -> Option<Vec<Px>> {
        let cells = w * h;
        let bytes = (cells * 12) as u64;
        if cells == 0 || image.len() != cells || factors.len() != cells || curve.is_empty() || bytes > self.largest_buffer || !fits_memory(4 * cells) {
            return None;
        }
        let _turn = pools::card::turn("quattro card")?;
        let errors_before = pools::gpu_errors();
        let storage = wgpu::BufferUsages::STORAGE;
        let mut job = self.pool.job(&self.device);
        let settings: [u32; 4] = [w as u32, h as u32, radius as u32, 0];
        let job_buffer = job.filled(&self.queue, "range job", bytemuck::cast_slice(&settings), storage);
        let image_buffer = job.filled(&self.queue, "range image", bytemuck::cast_slice(image), storage);
        let factor_buffer = job.filled(&self.queue, "range factors", bytemuck::cast_slice(factors), storage);
        let curve_buffer = job.filled(&self.queue, "range curve", bytemuck::cast_slice(curve), storage);
        let result = job.buffer("range result", bytes, storage | wgpu::BufferUsages::COPY_SRC);
        let readback = job.buffer("range readback", bytes, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
        let bind = bind_exact(&self.device, &self.layout, &[&job_buffer, &image_buffer, &factor_buffer, &curve_buffer, &result], &[16, bytes, bytes, (curve.len() * 4) as u64, bytes]);
        let scope = pools::gpu_scope::ErrorScope::open(&self.device);
        // bands of rows, one submit each: no single job may outlast the driver's watchdog on a slow card
        let band = range_band_rows(w, radius);
        let timed = std::env::var_os("GRAINEO_QUATTRO_TIMING").is_some();
        let mut longest = 0f64;
        let mut last = None;
        for first in (0..h).step_by(band) {
            let rows = band.min(h - first);
            self.queue.write_buffer(&job_buffer, 12, bytemuck::cast_slice(&[first as u32]));
            let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
                pass.set_bind_group(0, &bind, &[]);
                pass.set_pipeline(pipeline);
                pass.dispatch_workgroups((w as u32).div_ceil(GROUP), (rows as u32).div_ceil(GROUP), 1);
            }
            if first + rows >= h {
                encoder.copy_buffer_to_buffer(&result, 0, &readback, 0, bytes);
            }
            let index = self.queue.submit([encoder.finish()])?;
            if timed {
                let started = sysdirs::clock::Instant::now();
                let _ = pools::gpu_queue::poll_until(&self.device, &index, PATIENCE, "quattro range filter (timing)");
                longest = longest.max(started.elapsed().as_secs_f64());
            }
            last = Some(index);
        }
        if timed {
            eprintln!("quattro timing: range filter r={radius} on the card: {} bands of {band} rows, longest submit {:.1} ms", h.div_ceil(band), longest * 1e3);
        }
        let slice = readback.slice(..bytes);
        self.wait_for(&slice, last?, scope, errors_before)?;
        let view = slice.get_mapped_range().ok()?;
        let out: Vec<Px> = bytemuck::cast_slice::<u8, Px>(&view).to_vec();
        drop(view);
        readback.unmap();
        job.finish(true);
        Some(out)
    }
}

impl Card {
    /// Single outliers of the top layer (`w × h`) in place, see [`super::outliers::top_singles`]. Returns the number
    /// of changed pixels.
    fn singles(&self, top: &mut [f32], w: usize, h: usize, numbers: [f32; 6]) -> Option<usize> {
        let pixels = w * h;
        let bytes = (pixels * 4) as u64;
        if pixels == 0 || top.len() != pixels || bytes > self.largest_buffer || !fits_memory(pixels) {
            return None;
        }
        let _turn = pools::card::turn("quattro card")?;
        let errors_before = pools::gpu_errors();
        let storage = wgpu::BufferUsages::STORAGE;
        let mut job = self.pool.job(&self.device);
        // the first two settings are the size as whole numbers (`Job` in the shader)
        let mut settings = [0f32; 8];
        settings[0] = f32::from_bits(w as u32);
        settings[1] = f32::from_bits(h as u32);
        settings[2..].copy_from_slice(&numbers);
        let job_buffer = job.filled(&self.queue, "singles job", bytemuck::cast_slice(&settings), storage);
        let source = job.filled(&self.queue, "singles source", bytemuck::cast_slice(top), storage);
        let result = job.buffer("singles result", bytes, storage | wgpu::BufferUsages::COPY_SRC);
        // the readback holds the image and, behind it, the counter
        let counter = job.filled(&self.queue, "singles count", bytemuck::cast_slice(&[0u32; 4]), storage | wgpu::BufferUsages::COPY_SRC);
        let readback = job.buffer("singles readback", bytes + 16, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
        let bind = bind_exact(&self.device, &self.singles_layout, &[&job_buffer, &source, &result, &counter], &[32, bytes, bytes, 16]);
        let scope = pools::gpu_scope::ErrorScope::open(&self.device);
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
            pass.set_bind_group(0, &bind, &[]);
            pass.set_pipeline(&self.singles);
            pass.dispatch_workgroups((w as u32).div_ceil(GROUP), (h as u32).div_ceil(GROUP), 1);
        }
        encoder.copy_buffer_to_buffer(&result, 0, &readback, 0, bytes);
        encoder.copy_buffer_to_buffer(&counter, 0, &readback, bytes, 16);
        let index = self.queue.submit([encoder.finish()])?;
        let slice = readback.slice(..bytes + 16);
        self.wait_for(&slice, index, scope, errors_before)?;
        let view = slice.get_mapped_range().ok()?;
        top.copy_from_slice(bytemuck::cast_slice(&view[..bytes as usize]));
        let changed = bytemuck::cast_slice::<u8, u32>(&view[bytes as usize..])[0] as usize;
        drop(view);
        readback.unmap();
        job.finish(true);
        Some(changed)
    }
}

/// The top layer kept on the card from its single outliers on ([`top_kept`]).
pub(super) struct KeptTop {
    /// after the single outliers and the lattice fill (the top layer of [`super::Inputs`])
    pub top: wgpu::Buffer,
    /// `top` with its spikes clamped, as the reconstruction reads it ([`super::upscale::top_for_card`])
    pub sharp: wgpu::Buffer,
    /// 2 × 2 means of the grid cells after the single outliers (before the lattice fill)
    pub singles_means: Vec<f32>,
    /// the same of `top` when the lattice was filled
    pub filled_means: Option<Vec<f32>>,
    /// changed single outliers
    pub changed: usize,
}

/// Lattice of [`top_kept`] in grid cells: first column and row, spacing, number of columns and rows.
pub(super) type LatticeCells = [u32; 6];

impl Card {
    /// [`top_kept`] on this card.
    fn top_kept(&self, top: &[f32], w: usize, h: usize, numbers: [f32; 6], lattice: Option<LatticeCells>) -> Option<KeptTop> {
        let pixels = w * h;
        let bytes = (pixels * 4) as u64;
        let cells = (w / 2) * (h / 2);
        let cell_bytes = (cells * 4) as u64;
        if pixels == 0 || top.len() != pixels || w % 2 != 0 || h % 2 != 0 || bytes > self.largest_buffer || !fits_memory(pixels) {
            return None;
        }
        let _turn = pools::card::turn("quattro card")?;
        let errors_before = pools::gpu_errors();
        let storage = wgpu::BufferUsages::STORAGE;
        let own = |label: &str| self.device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: bytes, usage: storage | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let mut job = self.pool.job(&self.device);
        let mut settings = [0f32; 8];
        settings[0] = f32::from_bits(w as u32);
        settings[1] = f32::from_bits(h as u32);
        settings[2..].copy_from_slice(&numbers);
        let singles_job = job.filled(&self.queue, "singles job", bytemuck::cast_slice(&settings), storage);
        let model = super::TOP_MODEL.map(|v| v as f32);
        let l = lattice.unwrap_or([0; 6]);
        let mut top_settings = [0u32; 12];
        top_settings[..2].copy_from_slice(&[w as u32, h as u32]);
        top_settings[2..8].copy_from_slice(&l);
        top_settings[8..11].copy_from_slice(&model.map(f32::to_bits));
        let top_job = job.filled(&self.queue, "top job", bytemuck::cast_slice(&top_settings), storage);
        let source = job.filled(&self.queue, "singles source", bytemuck::cast_slice(top), storage);
        let singled = own("quattro top layer");
        let counter = job.filled(&self.queue, "singles count", bytemuck::cast_slice(&[0u32; 4]), storage | wgpu::BufferUsages::COPY_SRC);
        let means = job.buffer("top means", cell_bytes, storage | wgpu::BufferUsages::COPY_SRC);
        let filled_means = job.buffer("top means filled", cell_bytes, storage | wgpu::BufferUsages::COPY_SRC);
        let sharp = own("quattro top layer clamped");
        let read_bytes = 16 + cell_bytes * if lattice.is_some() { 2 } else { 1 };
        let readback = job.buffer("top readback", read_bytes, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
        let scope = pools::gpu_scope::ErrorScope::open(&self.device);
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        let image = ((w as u32).div_ceil(GROUP), (h as u32).div_ceil(GROUP));
        let grid = (((w / 2) as u32).div_ceil(GROUP), ((h / 2) as u32).div_ceil(GROUP));
        let pass = |encoder: &mut wgpu::CommandEncoder, pipeline: &wgpu::ComputePipeline, bind: &wgpu::BindGroup, groups: (u32, u32)| {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
            pass.set_bind_group(0, bind, &[]);
            pass.set_pipeline(pipeline);
            pass.dispatch_workgroups(groups.0, groups.1, 1);
        };
        let top_pass = |encoder: &mut wgpu::CommandEncoder, entry: usize, src: &wgpu::Buffer, dst: &wgpu::Buffer, dst_bytes: u64, groups: (u32, u32)| {
            let bind = bind_exact(&self.device, &self.top_layout, &[&top_job, src, dst], &[48, bytes, dst_bytes]);
            pass(encoder, &self.top[entry], &bind, groups);
        };
        let bind = bind_exact(&self.device, &self.singles_layout, &[&singles_job, &source, &singled, &counter], &[32, bytes, bytes, 16]);
        pass(&mut encoder, &self.singles, &bind, image);
        top_pass(&mut encoder, TOP_MEANS, &singled, &means, cell_bytes, grid);
        let kept = if lattice.is_some() {
            let filled = own("quattro top layer");
            encoder.copy_buffer_to_buffer(&singled, 0, &filled, 0, bytes);
            top_pass(&mut encoder, TOP_LATTICE, &singled, &filled, bytes, (l[4].div_ceil(GROUP), l[5].div_ceil(GROUP)));
            top_pass(&mut encoder, TOP_MEANS, &filled, &filled_means, cell_bytes, grid);
            filled
        } else {
            singled
        };
        top_pass(&mut encoder, TOP_CLAMP, &kept, &sharp, bytes, image);
        encoder.copy_buffer_to_buffer(&counter, 0, &readback, 0, 16);
        encoder.copy_buffer_to_buffer(&means, 0, &readback, 16, cell_bytes);
        if lattice.is_some() {
            encoder.copy_buffer_to_buffer(&filled_means, 0, &readback, 16 + cell_bytes, cell_bytes);
        }
        let index = self.queue.submit([encoder.finish()])?;
        let slice = readback.slice(..read_bytes);
        self.wait_for(&slice, index, scope, errors_before)?;
        let view = slice.get_mapped_range().ok()?;
        let changed = bytemuck::cast_slice::<u8, u32>(&view[..16])[0] as usize;
        let floats = |from: u64| bytemuck::cast_slice::<u8, f32>(&view[from as usize..(from + cell_bytes) as usize]).to_vec();
        let singles_means = floats(16);
        let filled_means = lattice.is_some().then(|| floats(16 + cell_bytes));
        drop(view);
        readback.unmap();
        job.finish(true);
        Some(KeptTop { top: kept, sharp, singles_means, filled_means, changed })
    }
}

/// Single outliers of the top layer (`w × h`, pairs already repaired) on the card with the result kept there, then
/// the highlight-pixel lattice filled (`lattice`, see [`super::lattice::fill_top`]) and the spikes clamped for the
/// reconstruction; read back only the cell means the grid needs. `numbers` as [`top_singles`]. `None`: the processor
/// way.
pub(super) fn top_kept(exec: Exec, top: &[f32], w: usize, h: usize, numbers: [f32; 6], lattice: Option<LatticeCells>) -> Option<KeptTop> {
    card(exec)?.top_kept(top, w, h, numbers, lattice)
}

/// Reads `floats` values back from a buffer kept on the card.
pub(super) fn read_floats(exec: Exec, buffer: &wgpu::Buffer, floats: usize) -> Option<Vec<f32>> {
    let c = card(exec)?;
    let bytes = (floats * 4) as u64;
    let errors_before = pools::gpu_errors();
    let scope = pools::gpu_scope::ErrorScope::open(&c.device);
    let readback = c.device.create_buffer(&wgpu::BufferDescriptor { label: Some("quattro readback"), size: bytes, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let mut encoder = c.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    encoder.copy_buffer_to_buffer(buffer, 0, &readback, 0, bytes);
    let index = c.queue.submit([encoder.finish()])?;
    let slice = readback.slice(..bytes);
    wait_for(&c.device, &slice, index, scope, errors_before)?;
    let view = slice.get_mapped_range().ok()?;
    let out = bytemuck::cast_slice::<u8, f32>(&view).to_vec();
    drop(view);
    readback.unmap();
    Some(out)
}

/// Single outliers of the top layer ([`super::outliers::top_singles`]) on the graphics card: `numbers` = dim and
/// dark limits, range, noise model. The same decisions and values (test `singles_on_the_card_match`).
pub(super) fn top_singles(exec: Exec, top: &mut [f32], w: usize, h: usize, numbers: [f32; 6]) -> Option<usize> {
    let c = card(exec)?;
    c.singles(top, w, h, numbers)
}


/// Waits for the chain's own submission `index` on `device` (not for other work on the shared queue) and the mapping
/// of `slice`, at most [`PATIENCE`]. `None` on any failure; a card that does not answer is given up for this run.
pub(super) fn wait_for(device: &wgpu::Device, slice: &wgpu::BufferSlice, index: wgpu::SubmissionIndex, scope: pools::gpu_scope::ErrorScope, errors_before: u64) -> Option<()> {
    let (done, mapped) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = done.send(r);
    });
    if pools::gpu_queue::poll_until(device, &index, PATIENCE, "quattro high-ISO chain").is_err() {
        // the driver hangs or the device is gone: no more jobs on the card in this run
        GAVE_UP.store(true, Ordering::Relaxed);
        eprintln!("Quattro high-ISO chain: the graphics card did not answer within {PATIENCE:?}, the processor computes");
        return None;
    }
    if let Some(e) = scope.pop() {
        eprintln!("Quattro high-ISO chain: job on the graphics card failed, the processor computes: {e}");
        return None;
    }
    mapped.recv_timeout(PATIENCE).ok()?.ok()?;
    (pools::gpu_errors() == errors_before).then_some(())
}

/// Waits for the chain's own submission `index` without reading anything back (work whose result stays on the card),
/// at most [`PATIENCE`]; `None` on any failure as [`wait_for`].
pub(super) fn wait_done(device: &wgpu::Device, index: wgpu::SubmissionIndex, scope: pools::gpu_scope::ErrorScope, errors_before: u64) -> Option<()> {
    match pools::gpu_queue::poll_until(device, &index, PATIENCE, "quattro high-ISO chain") {
        Ok(_) => {}
        Err(wgpu::PollError::Timeout) => {
            GAVE_UP.store(true, Ordering::Relaxed);
            eprintln!("Quattro high-ISO chain: the graphics card did not answer within {PATIENCE:?}, the processor computes");
            return None;
        }
        // the submission itself failed (its error is in the scope): this job only
        Err(e) => {
            let _ = scope.pop();
            eprintln!("Quattro high-ISO chain: job on the graphics card failed, the processor computes: {e}");
            return None;
        }
    }
    if let Some(e) = scope.pop() {
        eprintln!("Quattro high-ISO chain: job on the graphics card failed, the processor computes: {e}");
        return None;
    }
    (pools::gpu_errors() == errors_before).then_some(())
}

/// Expected peak memory of developing one photo through the chain with the card, per full-resolution pixel: the
/// prepared file, the output, the buffers of the chain on the processor and those on the card (measured: a peak
/// footprint of 4.1 GB for 25.6 million pixels; the processor path peaks at 3.2 GB), plus the whole image kept on the
/// card for steps 3 and 4 (colour and detail, one luma) instead of one band.
const PEAK_BYTES_PER_PIXEL: u64 = 180;
/// Share of the physical memory that peak may take; above it the processor path runs, which needs less.
const PEAK_MEMORY_SHARE: f64 = 0.5;

/// Does a photo of `pixels` full-resolution pixels fit the memory with the card in use? Unknown memory: yes.
pub(super) fn fits_memory(pixels: usize) -> bool {
    let ok = fits(pixels, pools::physical_memory());
    if ok {
        // idle pooled buffers of other stages make way before this job allocates (budget beforehand)
        pools::make_room((pixels as u64).saturating_mul(PEAK_BYTES_PER_PIXEL));
    }
    ok
}

fn fits(pixels: usize, memory: Option<u64>) -> bool {
    memory.is_none_or(|m| (pixels as u64).saturating_mul(PEAK_BYTES_PER_PIXEL) as f64 <= m as f64 * PEAK_MEMORY_SHARE)
}

/// Window taps (cells × window area) the range filter computes per job: ≈ 20 ms on an M1 Pro, so even a card ten to
/// fifty times slower stays well inside the driver's watchdog (Windows TDR ≈ 2 s). The bands are separate submits.
const RANGE_TAPS_PER_JOB: usize = 1 << 27;

/// Rows of the grid per range-filter job for a grid `w` wide and a window of `radius`: a multiple of [`GROUP`].
pub(super) fn range_band_rows(w: usize, radius: usize) -> usize {
    let window = (2 * radius + 1) * (2 * radius + 1);
    let rows = RANGE_TAPS_PER_JOB / (w.max(1) * window);
    (rows / GROUP as usize).max(1) * GROUP as usize
}

/// Rows of the full-resolution image the joint filter computes per job: bounds the buffers on the card.
const BAND_ROWS: usize = 512;

/// Range filter of the first stage ([`super::grid_denoise`]) on the graphics card.
pub(super) fn range_filter(exec: Exec, img: &[Px], factors: &[Px], w: usize, h: usize, r: usize, curve: &[f32]) -> Option<Vec<Px>> {
    let c = card(exec)?;
    c.run(&c.range_mean, w, h, r, img, factors, curve)
}

/// Edge map of the first stage ([`super::grid_denoise`]) on the graphics card: `limits` the squared differences each
/// cell allows, window radius `r`. The card counts, the division stays here: the same values as the processor path.
pub(super) fn edge_map(exec: Exec, img: &[Px], limits: &[Px], w: usize, h: usize, r: usize) -> Option<Vec<f32>> {
    let c = card(exec)?;
    c.run(&c.edge_map, w, h, r, img, limits, &[0.0]).map(|out| out.iter().map(|p| if p[0] < 0.0 { 0.0 } else { (1.0 - p[0] / 120.0).clamp(0.0, 1.0) }).collect())
}

/// Range filter of the first stage below the high-ISO chain ([`crate::quattro_noise::region_filter`]) on the
/// graphics card: `pre` the pre-averaged image, `inverse` the inverse noise variances per cell, weights
/// `exp(neg_k · D)` for `D ≤ d_max`. Visually the same as the processor path (test `quattro_gpu_equivalence`).
pub fn region_filter(exec: Exec, pre: &[Px], inverse: &[Px], w: usize, h: usize, r: usize, neg_k: f32, d_max: f32) -> Option<Vec<Px>> {
    let c = card(exec)?;
    c.run(&c.region_mean, w, h, r, pre, inverse, &[neg_k, d_max])
}

/// Inputs of [`upscale`] beyond the images: the settings and tables of `upscale.wgsl` in one list, the limits of the
/// detail signal (dead band, absolute limit, luma factor, relative limit) and the exponent on the brightness ratio.
pub(super) struct UpscaleNumbers {
    pub upscale: Vec<f32>,
    pub detail: [f32; 4],
    pub exponent: f32,
}

/// Position of the band's first row among the settings of `upscale.wgsl`.
const BAND_SETTING: usize = 6;
/// Positions of the contrast pass among the settings of `finish.wgsl`.
const CONTRAST_SETTING: usize = 7;
/// Number of settings of `finish.wgsl` before its table.
const FINISH_SETTINGS: usize = 16;

/// Steps 3 and 4 on the graphics card ([`super::upscale`]): `sharp` = top layer with its spikes clamped (`2gw × 2gh`).
/// The top layer is smoothed in one job, the joint filter follows in bands of [`BAND_ROWS`] rows (separate submits
/// for the driver's watchdog), then the detail signal and the brightness ratio, and with `polish` the local contrast
/// and the sharpening, all on the image kept on the card. Returns the colour (three values per pixel) and, without
/// `polish`, the detail signal per pixel. With `polish` the colour is multiplied by `scale` (values → counts) on the
/// card and also handed back as the buffer it lies in.
#[allow(clippy::too_many_arguments)]
/// Bands of the joint filter of [`upscale`] submitted ahead of the card at most.
const BANDS_IN_FLIGHT: usize = 2;

pub(super) fn upscale(exec: Exec, denoised: Data<Px>, plain: Data<Px>, colour: Colour, gw: usize, gh: usize, sharp: Data<f32>, numbers: &UpscaleNumbers, polish: Option<&super::polish::CardPolish>, scale: f32) -> Option<CardResult> {
    use rayon::prelude::*;
    let c = card(exec)?;
    let mut clock = super::Clock::start();
    let (w, h) = (2 * gw, 2 * gh);
    let pixels = w * h;
    let image_bytes = (pixels * 16) as u64;
    let band_bytes = (w * BAND_ROWS * 16) as u64;
    let cells = gw * gh;
    if pixels == 0 || sharp.len() != pixels || denoised.len() != cells || plain.len() != cells || image_bytes > c.largest_buffer || !fits_memory(pixels) {
        return None;
    }
    let _turn = pools::card::turn("quattro upscale")?;
    // a job below the display keeps at most one band unfinished in the queue (a job of higher purpose waits behind
    // no more than that); the display keeps two for throughput
    let bands_in_flight = if pools::card::purpose() >= pools::card::Purpose::Display { BANDS_IN_FLIGHT } else { 1 };
    let errors_before = pools::gpu_errors();
    let storage = wgpu::BufferUsages::STORAGE;
    let mut job = c.pool.job(&c.device);
    let cell_bytes = (cells * 12) as u64;
    // inputs kept on the card are bound as they are; the others go up now
    let mut sent = |data: &[u8]| job.filled(&c.queue, "upscale input", data, storage);
    let settings_buffer = sent(bytemuck::cast_slice(&numbers.upscale));
    let denoised_buffer = denoised.on_card(&mut sent);
    let plain_buffer = plain.on_card(&mut sent);
    let sharp_buffer = sharp.on_card(&mut sent);
    let (colour_buffer, tint_bind) = match colour {
        Colour::Cells(cells_rgb) => {
            if cells_rgb.len() != cells {
                return None;
            }
            (sent(bytemuck::cast_slice(cells_rgb)), None)
        }
        // the colour stage on the card, from the denoised grid it already holds
        Colour::Stage(tint_numbers) => {
            let mut tint_numbers = tint_numbers.to_vec();
            tint_numbers[0] = f32::from_bits(gw as u32);
            tint_numbers[1] = f32::from_bits(gh as u32);
            let tint_settings = sent(bytemuck::cast_slice(&tint_numbers));
            let yuv = job.buffer("tint yuv", cell_bytes, storage);
            let balanced = job.buffer("tint balanced", cell_bytes, storage);
            let out = job.buffer("tint colour", cell_bytes, storage);
            let bind = bind_exact(&c.device, &c.tint_layout, &[&tint_settings, denoised_buffer.get(), &yuv, &balanced, &out], &[(tint_numbers.len() * 4) as u64, cell_bytes, cell_bytes, cell_bytes, cell_bytes]);
            (out, Some((bind, tint_settings, yuv, balanced)))
        }
    };
    let smoothed = job.buffer("upscale smoothed", (pixels * 4) as u64, storage);
    let joined = job.buffer("upscale image", image_bytes, storage | wgpu::BufferUsages::COPY_SRC);
    let luma = job.buffer("finish luma", (pixels * 4) as u64, storage);
    let readback = job.buffer("upscale readback", band_bytes, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
    let buffers: [&wgpu::Buffer; 7] = [&settings_buffer, denoised_buffer.get(), plain_buffer.get(), &colour_buffer, sharp_buffer.get(), &smoothed, &joined];
    let sizes = [(numbers.upscale.len() * 4) as u64, cell_bytes, cell_bytes, cell_bytes, (pixels * 4) as u64, (pixels * 4) as u64, image_bytes];
    let bind = bind_exact(&c.device, &c.upscale_layout, &buffers, &sizes);

    let mut settings = vec![0f32; FINISH_SETTINGS];
    settings[..7].copy_from_slice(&[w as f32, h as f32, numbers.detail[0], numbers.detail[1], numbers.detail[2], numbers.detail[3], numbers.exponent]);
    match polish {
        Some(p) => {
            settings[10..15].copy_from_slice(&p.sharpening);
            settings.extend_from_slice(&p.amounts);
        }
        None => settings.push(0.0),
    }
    let finish_numbers = job.filled(&c.queue, "finish settings", bytemuck::cast_slice(&settings), storage);
    // the row means of the contrast reuse the smoothed top layer: the joint filter is done with it by then
    let finish_bind = bind_exact(&c.device, &c.finish_layout, &[&finish_numbers, buffers[6], &luma, buffers[5]], &[(settings.len() * 4) as u64, image_bytes, (pixels * 4) as u64, (pixels * 4) as u64]);
    clock.lap("upscale on the card: inputs sent");

    let scope = pools::gpu_scope::ErrorScope::open(&c.device);
    let groups = |rows: usize| ((w as u32).div_ceil(GROUP), (rows as u32).div_ceil(GROUP));
    let dispatch = |encoder: &mut wgpu::CommandEncoder, bind: &wgpu::BindGroup, pipeline: &wgpu::ComputePipeline, rows: usize| {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
        pass.set_bind_group(0, bind, &[]);
        pass.set_pipeline(pipeline);
        let (x, y) = groups(rows);
        pass.dispatch_workgroups(x, y, 1);
    };
    // `None` when the submission did not reach the card (wgpu 31): the job stops, the processor computes
    let submit = |record: &dyn Fn(&mut wgpu::CommandEncoder)| -> Option<wgpu::SubmissionIndex> {
        let mut encoder = c.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        record(&mut encoder);
        c.queue.submit([encoder.finish()])
    };
    // the joint filter band by band; nothing is read back in between. At most `BANDS_IN_FLIGHT` bands wait on the
    // card: the shared queue holds little of this job (other paths do not wait behind the whole photo), and a job for
    // a photo the user has left stops between two bands (`pools::abandon`)
    let mut last = None;
    let mut in_flight = std::collections::VecDeque::new();
    // first the smoothing of the top layer, then the joint filter (which reads the smoothed rows around its band), both
    // band by band
    let bands = [0usize, 1].into_iter().flat_map(|step| (0..h).step_by(BAND_ROWS).map(move |first| (step, first)));
    for (step, first) in bands {
        while in_flight.len() >= bands_in_flight {
            let oldest: wgpu::SubmissionIndex = in_flight.pop_front().expect("in flight");
            pools::gpu_queue::poll_until(&c.device, &oldest, PATIENCE, "quattro upscale band").ok()?;
        }
        // the photo was left: stop; a job of higher purpose waits: it goes first
        if pools::card::between_slices().is_err() {
            return None;
        }
        let rows = BAND_ROWS.min(h - first);
        c.queue.write_buffer(buffers[0], (BAND_SETTING * 4) as u64, bytemuck::cast_slice(&[first as f32]));
        last = Some(submit(&|encoder| {
            if step == 0 && first == 0 {
                if let Some((tint_bind, ..)) = &tint_bind {
                    for pipeline in &c.tint {
                        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
                        pass.set_bind_group(0, tint_bind, &[]);
                        pass.set_pipeline(pipeline);
                        pass.dispatch_workgroups((gw as u32).div_ceil(GROUP), (gh as u32).div_ceil(GROUP), 1);
                    }
                }
            }
            dispatch(encoder, &bind, &c.upscale[step], rows);
        })?);
        in_flight.extend(last.clone());
    }
    let timed = super::timing();
    let settle = |clock: &mut super::Clock, what: &str, index: &Option<wgpu::SubmissionIndex>| {
        if timed {
            if let Some(index) = index {
                let _ = pools::gpu_queue::poll_until(&c.device, index, PATIENCE, "quattro upscale (timing)");
            }
            clock.lap(what);
        }
    };
    settle(&mut clock, "upscale on the card: joint filter", &last);
    last = Some(submit(&|encoder| {
        dispatch(encoder, &finish_bind, &c.finish[DETAIL_LUMA], h);
        dispatch(encoder, &finish_bind, &c.finish[DETAIL_RATIO], h);
    })?);
    // with step 4 on the card: the finished colour packed as counts into a buffer of its own (not pooled), which
    // stays on the card for the Sigma output stage
    let mut packed = None;
    if let Some(p) = polish {
        // one submit per contrast pass: each reads its own radius and strength
        for (radius, strength) in p.passes {
            if w <= 2 * radius + 1 || h <= 2 * radius + 1 {
                continue;
            }
            c.queue.write_buffer(&finish_numbers, (CONTRAST_SETTING * 4) as u64, bytemuck::cast_slice(&[radius as f32, strength, p.dead_band]));
            submit(&|encoder| {
                for step in [CONTRAST_LUMA, CONTRAST_ROWS, CONTRAST_APPLY] {
                    dispatch(encoder, &finish_bind, &c.finish[step], h);
                }
            })?;
        }
        let packed_bytes = (pixels * 12) as u64;
        let out = c.device.create_buffer(&wgpu::BufferDescriptor { label: Some("quattro counts"), size: packed_bytes, usage: storage | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
        let pack_numbers = job.filled(&c.queue, "pack settings", bytemuck::cast_slice(&[w as f32, h as f32, scale, 0.0]), storage);
        let pack_bind = bind_exact(&c.device, &c.pack_layout, &[&pack_numbers, buffers[6], &out], &[16, image_bytes, packed_bytes]);
        last = Some(submit(&|encoder| {
            dispatch(encoder, &finish_bind, &c.finish[SHARPEN], h);
            dispatch(encoder, &pack_bind, &c.pack, h);
        })?);
        packed = Some(out);
    }
    settle(&mut clock, "upscale on the card: detail, contrast, sharpening", &last);

    // read back band by band through one band-sized buffer
    let mut rgb = vec![0f32; pixels * 3];
    let mut detail = polish.is_none().then(|| vec![0f32; pixels]);
    let mut scope = Some(scope);
    for (band, rgb_band) in rgb.chunks_mut(w * BAND_ROWS * 3).enumerate() {
        let band_pixels = rgb_band.len() / 3;
        let (source, offset, bytes) = match &packed {
            Some(out) => (out, (band * w * BAND_ROWS * 12) as u64, (band_pixels * 12) as u64),
            None => (buffers[6], (band * w * BAND_ROWS * 16) as u64, (band_pixels * 16) as u64),
        };
        let index = submit(&|encoder| encoder.copy_buffer_to_buffer(source, offset, &readback, 0, bytes))?;
        let slice = readback.slice(..bytes);
        // the error scope covers all the work above; it is checked with the first band
        match scope.take() {
            Some(s) => c.wait_for(&slice, index, s, errors_before)?,
            None => c.wait_for(&slice, index, pools::gpu_scope::ErrorScope::open(&c.device), errors_before)?,
        }
        {
            let view = slice.get_mapped_range().ok()?;
            match detail.as_mut() {
                _ if packed.is_some() => rgb_band.copy_from_slice(bytemuck::cast_slice(&view)),
                Some(d) => {
                    let values: &[[f32; 4]] = bytemuck::cast_slice(&view);
                    let d_band = &mut d[band * w * BAND_ROWS..][..values.len()];
                    rgb_band.par_chunks_mut(3).zip(d_band.par_iter_mut()).zip(values.par_iter()).for_each(|((c, d), v)| {
                        c.copy_from_slice(&v[..3]);
                        *d = v[3];
                    });
                }
                None => {
                    let values: &[[f32; 4]] = bytemuck::cast_slice(&view);
                    rgb_band.par_chunks_mut(3).zip(values.par_iter()).for_each(|(c, v)| c.copy_from_slice(&v[..3]));
                }
            }
        }
        readback.unmap();
    }
    job.finish(true);
    clock.lap("upscale on the card: computed and read");
    Some(CardResult { rgb, detail, resident: packed })
}

/// An input of [`upscale`]: values on the processor (sent with the job) or a buffer already on the shared device
/// (kept with the photo's inputs, [`super::Inputs`]) holding exactly that many values.
pub(super) enum Data<'a, T> {
    Host(&'a [T]),
    Card(&'a wgpu::Buffer, usize),
}

impl<'a, T: bytemuck::Pod> Data<'a, T> {
    fn len(&self) -> usize {
        match self {
            Data::Host(v) => v.len(),
            Data::Card(_, n) => *n,
        }
    }

    fn on_card(&self, send: &mut dyn FnMut(&[u8]) -> wgpu::Buffer) -> Bound<'a> {
        match self {
            Data::Host(v) => Bound::Sent(send(bytemuck::cast_slice(v))),
            Data::Card(b, _) => Bound::Kept(b),
        }
    }
}

/// A buffer bound by [`upscale`]: sent with this job or kept on the card.
enum Bound<'a> {
    Sent(wgpu::Buffer),
    Kept(&'a wgpu::Buffer),
}

impl Bound<'_> {
    fn get(&self) -> &wgpu::Buffer {
        match self {
            Bound::Sent(b) => b,
            Bound::Kept(b) => b,
        }
    }
}

/// The colour of the grid cells for [`upscale`]: computed on the processor, or the colour stage runs on the card
/// from the denoised grid (`tint.wgsl` settings and tables, [`super::tint::card_numbers`]).
pub(super) enum Colour<'a> {
    Cells(&'a [Px]),
    Stage(&'a [f32]),
}

/// The inputs of one prepared photo kept on the card, booked in the device's memory book (`pools::gpu_ledger`) while
/// they live: several prepared photos (the one shown, the ones loaded ahead) together stay within the budget beside
/// every other resident image; a photo that would go beyond it takes the processor way instead of failing on the card.
pub(super) struct Resident(#[allow(dead_code)] pools::gpu_ledger::Booking);

impl Resident {
    /// Claims `bytes` (largest buffer `largest`) for a photo of `pixels` full-resolution pixels; `None` when they do
    /// not fit beside what is booked (resting buffers of other owners are given back first).
    pub(super) fn claim(exec: Exec, bytes: u64, largest: u64, pixels: usize) -> Option<Resident> {
        let c = card(exec)?;
        let dev = pools::shared_gpu().ok()?;
        if largest > c.largest_buffer || !dev.fits(0, largest, pixels) {
            return None;
        }
        match dev.ledger.book(pools::gpu_ledger::Class::Resident, bytes) {
            Some(b) => Some(Resident(b)),
            None => {
                if std::env::var_os("GRAINEO_QUATTRO_LOG").is_some() {
                    eprintln!("Quattro high-ISO chain: {} MB on the card do not fit ({}), the processor computes", bytes >> 20, dev.ledger.report());
                }
                None
            }
        }
    }
}

/// Uploads `data` into a buffer of its own on the shared device (not pooled), for inputs kept with a photo.
pub(super) fn keep(exec: Exec, label: &str, data: &[u8]) -> Option<wgpu::Buffer> {
    use wgpu::util::DeviceExt;
    let c = card(exec)?;
    if data.len() as u64 > c.largest_buffer {
        return None;
    }
    let scope = c.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let buffer = c.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: data, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC });
    pollster::block_on(scope.pop()).is_none().then_some(buffer)
}

/// Result of [`upscale`]: the colour (three values per pixel; with step 4 on the card already multiplied by the
/// count factor), the detail signal without step 4, and with step 4 the colour as it stays on the card (`rgb`
/// exactly, for `sigma_out_gpu::adopt`).
pub(super) struct CardResult {
    pub rgb: Vec<f32>,
    pub detail: Option<Vec<f32>>,
    pub resident: Option<wgpu::Buffer>,
}

/// Opens the card and builds the chain's shaders, ahead of the first Quattro photo (otherwise its first job pays
/// for it, 0.1–0.3 s). Only for the fast way with the card allowed; then runs one tiny range-filter job so the
/// driver has set up its queues too. Call from a thread of low priority.
pub fn warm_up() {
    let exec = Exec::for_engine(crate::spp::preferred_engine());
    let Some(c) = card(exec) else { return };
    let (w, h) = (GROUP as usize, GROUP as usize);
    let image = vec![[100f32; 3]; w * h];
    let _ = c.run(&c.region_mean, w, h, 1, &image, &image, &[-1.0, 10.0]);
}

/// The colour stage alone on the card (`tint.wgsl`), for the equivalence test against [`super::tint::tint`].
#[cfg(test)]
pub(super) fn tint_for_test(grid: &[Px], w: usize, h: usize, numbers: &[f32]) -> Option<Vec<Px>> {
    let c = card(Exec::GraphicsCard)?;
    let storage = wgpu::BufferUsages::STORAGE;
    let bytes = (w * h * 12) as u64;
    let mut job = c.pool.job(&c.device);
    let mut numbers = numbers.to_vec();
    numbers[0] = f32::from_bits(w as u32);
    numbers[1] = f32::from_bits(h as u32);
    let settings = job.filled(&c.queue, "tint settings", bytemuck::cast_slice(&numbers), storage);
    let input = job.filled(&c.queue, "tint grid", bytemuck::cast_slice(grid), storage);
    let [yuv, balanced] = ["tint yuv", "tint balanced"].map(|l| job.buffer(l, bytes, storage));
    let out = job.buffer("tint colour", bytes, storage | wgpu::BufferUsages::COPY_SRC);
    let readback = job.buffer("tint readback", bytes, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
    let bind = bind_exact(&c.device, &c.tint_layout, &[&settings, &input, &yuv, &balanced, &out], &[(numbers.len() * 4) as u64, bytes, bytes, bytes, bytes]);
    let errors_before = pools::gpu_errors();
    let scope = pools::gpu_scope::ErrorScope::open(&c.device);
    let mut encoder = c.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    for pipeline in &c.tint {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
        pass.set_bind_group(0, &bind, &[]);
        pass.set_pipeline(pipeline);
        pass.dispatch_workgroups((w as u32).div_ceil(GROUP), (h as u32).div_ceil(GROUP), 1);
    }
    encoder.copy_buffer_to_buffer(&out, 0, &readback, 0, bytes);
    let index = c.queue.submit([encoder.finish()])?;
    let slice = readback.slice(..bytes);
    c.wait_for(&slice, index, scope, errors_before)?;
    let v = bytemuck::cast_slice::<u8, Px>(&slice.get_mapped_range().ok()?).to_vec();
    readback.unmap();
    job.finish(true);
    Some(v)
}

#[cfg(test)]
mod tests {
    #[test]
    fn card_only_when_the_whole_development_fits_half_the_memory() {
        // sd Quattro H, 25.6 million pixels: 4.4 GB expected; dp Quattro, 19.6 million: 3.3 GB
        assert!(super::fits(25_600_000, Some(16 << 30)));
        assert!(!super::fits(25_600_000, Some(8 << 30)));
        assert!(super::fits(19_600_000, Some(8 << 30)));
        assert!(super::fits(25_600_000, None));
    }
}
