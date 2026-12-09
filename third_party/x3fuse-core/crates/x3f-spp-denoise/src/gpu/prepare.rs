//! graineo addition: the last stages of the Merrill preparation on the card of the noise reduction (fast way only):
//! speckle detection and replacement, the row sums of the row offset fits and the subtraction of the row offsets. The
//! prepared image is uploaded once after the highlight reconstruction, stays on the card through these stages and is
//! then kept there for the tile noise reduction ([`CardImage`]); one readback gives the host its copy.
//!
//! The host (`x3f-sys`, `prepare_card`) owns the decisions between the steps: the order of the speckle replacement
//! (groups of touching speckles in raster order), the fits of the offsets in f64 from the row sums, the row offsets.
//! Only on the host's device (`x3f_base::shared_device`), where the kept image is accounted by the host.

use std::sync::Mutex;
use std::time::Instant;

use super::{gpu_error, CardImage, Context, GPU};
use crate::{Control, Result};

const SHADER: &str = include_str!("prepare.wgsl");
const ENTRIES: [&str; 4] = ["speckle_detect", "speckle_replace", "offset_sums", "offset_apply"];

/// The compiled kernels of `prepare.wgsl` on one device.
pub(super) struct Kernels {
    layout: wgpu::BindGroupLayout,
    pipelines: [wgpu::ComputePipeline; 4],
}

impl Kernels {
    /// Builds the kernels in a validation scope: a faulty kernel must not count as an error of the host's device
    /// (which would send every GPU job of the job in progress to the processor); then the preparation stays on the
    /// processor.
    pub(super) fn new(device: &wgpu::Device) -> std::result::Result<Kernels, String> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("SPP preparation"),
            entries: &[
                storage(0, true),
                storage(1, false),
                storage(2, true),
                storage(3, true),
                storage(4, false),
                storage(5, false),
                storage(6, false),
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("SPP preparation"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("SPP prepare.wgsl"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipelines = ENTRIES.map(|entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pl),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        });
        match pollster::block_on(scope.pop()) {
            Some(error) => Err(error.to_string()),
            None => Ok(Kernels { layout, pipelines }),
        }
    }
}

/// Readback buffer of the prepared image, kept for the next photo of the same size (a new buffer of that size costs
/// its clearing, tens of milliseconds); freed by [`super::release`].
pub(super) static READBACK: Mutex<Option<(wgpu::Buffer, Option<x3f_base::gpu_host::Booking>)>> = Mutex::new(None);

/// The prepared image on the card between the steps; [`PrepareJob::finish`] reads it back and keeps it.
pub struct PrepareJob {
    image: CardImage,
    stride: usize,
    timing: bool,
}

/// A speckle found on the card: position `(y << 16) | x` and the channel marks (C0 bit 4, C1 bit 2, C2 bit 1).
pub type Speckle = [u32; 2];

impl PrepareJob {
    /// Uploads the image after the highlight reconstruction (interleaved RGB, `stride` floats per row).
    pub fn upload(data: &[f32], stride: usize) -> Result<PrepareJob> {
        let timing = super::super::prof::enabled();
        let t = Instant::now();
        let image = super::upload_prepared(data)?;
        let mut guard = GPU.lock().unwrap_or_else(|e| e.into_inner());
        let ctx = guard.as_mut().and_then(|c| c.as_mut().ok()).ok_or_else(|| gpu_error("no device"))?;
        kernels(ctx);
        if timing {
            eprintln!("SPP GPU   preparation upload: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
        }
        Ok(PrepareJob { image, stride, timing })
    }

    /// The speckles of rows `rows[0] ..= rows[1]`, columns `columns[0] ..= columns[1]` with the thresholds `lut`
    /// (3 × 4096), in raster order; `None` when there are `limit` or more (the host then decides on the processor).
    pub fn detect_speckles(&self, lut: &[f32], rows: [u32; 2], columns: [u32; 2], limit: u32, control: Control<'_>) -> Result<Option<Vec<Speckle>>> {
        let capacity = limit as usize;
        let mut guard = lock();
        let ctx: &Context = context(&mut guard, &self.image)?;
        let device = &ctx.device;
        let params = [self.stride as u32, rows[0], rows[1], columns[0], columns[1], limit, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let table = storage(device, "SPP speckle thresholds", bytemuck::cast_slice(lut));
        let out = empty(device, "SPP speckles", (capacity * 8) as u64);
        let count = storage(device, "SPP speckle count", &[0u8; 4]);
        let read_count = readback(device, 4);
        let mut encoder = device.create_command_encoder(&Default::default());
        let w = columns[1] - columns[0] + 1;
        let h = rows[1] - rows[0] + 1;
        dispatch(ctx, &mut encoder, 0, &params, &self.image.buffer, &table, None, &out, &count, None, [w.div_ceil(64), h, 1]);
        encoder.copy_buffer_to_buffer(&count, 0, &read_count, 0, 4);
        ctx.queue.submit([encoder.finish()]);
        let found = {
            map(ctx, &read_count, 4, control)?;
            let n = bytemuck::cast_slice::<u8, u32>(&read_count.slice(..).get_mapped_range().map_err(gpu_error)?)[0];
            read_count.unmap();
            n
        };
        if found >= limit {
            return Ok(None);
        }
        let mut speckles: Vec<Speckle> = Vec::new();
        if found > 0 {
            let bytes = u64::from(found) * 8;
            let read = readback(device, bytes);
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_buffer_to_buffer(&out, 0, &read, 0, bytes);
            ctx.queue.submit([encoder.finish()]);
            map(ctx, &read, bytes, control)?;
            speckles = bytemuck::cast_slice::<u8, [u32; 2]>(&read.slice(..bytes).get_mapped_range().map_err(gpu_error)?).to_vec();
            read.unmap();
        }
        ctx.check()?;
        speckles.sort_unstable_by_key(|s| s[0]);
        Ok(Some(speckles))
    }

    /// Replaces the speckles: `starts` (groups + 1 entries) delimits groups of touching speckles in `speckles`, each in
    /// raster order. `width`, `height`: the image; `evidence`/`keep`: the constants of the replacement.
    pub fn replace_speckles(&self, starts: &[u32], speckles: &[Speckle], width: u32, height: u32, lut: &[f32], evidence: [f32; 2], keep: f32) -> Result<()> {
        let groups = starts.len().saturating_sub(1) as u32;
        if groups == 0 {
            return Ok(());
        }
        let mut guard = lock();
        let ctx: &Context = context(&mut guard, &self.image)?;
        let device = &ctx.device;
        let mut list: Vec<u32> = starts.to_vec();
        list.extend(speckles.iter().flatten());
        let params = [
            self.stride as u32,
            width,
            height,
            groups,
            0,
            0,
            evidence[0].to_bits(),
            evidence[1].to_bits(),
            keep.to_bits(),
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ];
        let table = storage(device, "SPP speckle thresholds", bytemuck::cast_slice(lut));
        let list = storage(device, "SPP speckle groups", bytemuck::cast_slice(&list));
        let mut encoder = device.create_command_encoder(&Default::default());
        dispatch(ctx, &mut encoder, 1, &params, &self.image.buffer, &table, Some(&list), &ctx_dummy(device), &ctx_dummy(device), None, [groups.div_ceil(64), 1, 1]);
        ctx.queue.submit([encoder.finish()]);
        ctx.check()
    }

    /// The row sums of the offset fits: `patches` per patch `[y0, x0, size, first output row, first coordinate]`,
    /// `coordinates` the normalised column coordinates of all sizes, `rows` output rows in all. Returns the 15 sums per
    /// row (see `prepare.wgsl`, `offset_sums`) and the first sample of every patch.
    pub fn offset_sums(&self, patches: &[[u32; 5]], coordinates: &[f32], rows: usize, control: Control<'_>) -> Result<(Vec<f32>, Vec<f32>)> {
        let mut guard = lock();
        let ctx: &Context = context(&mut guard, &self.image)?;
        let device = &ctx.device;
        let n = patches.len() as u32;
        let size = patches.iter().map(|p| p[2]).max().unwrap_or(0);
        // patches over y and z: at most 65 535 workgroups per dimension
        let per_row = n.min(1024).max(1);
        let lines = n.div_ceil(per_row);
        let params = [self.stride as u32, n, per_row, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let table = storage(device, "SPP offset coordinates", bytemuck::cast_slice(coordinates));
        let list = storage(device, "SPP offset patches", bytemuck::cast_slice(patches));
        let sums_bytes = (rows * 15 * 4) as u64;
        let shifts_bytes = (patches.len() * 3 * 4) as u64;
        let sums = empty(device, "SPP offset row sums", sums_bytes);
        let shifts = empty(device, "SPP offset first samples", shifts_bytes);
        let read_sums = readback(device, sums_bytes);
        let read_shifts = readback(device, shifts_bytes);
        let mut encoder = device.create_command_encoder(&Default::default());
        dispatch(ctx, &mut encoder, 2, &params, &self.image.buffer, &table, Some(&list), &shifts, &ctx_dummy(device), Some(&sums), [size.div_ceil(64), lines, per_row]);
        encoder.copy_buffer_to_buffer(&sums, 0, &read_sums, 0, sums_bytes);
        encoder.copy_buffer_to_buffer(&shifts, 0, &read_shifts, 0, shifts_bytes);
        ctx.queue.submit([encoder.finish()]);
        map(ctx, &read_sums, sums_bytes, control)?;
        map(ctx, &read_shifts, shifts_bytes, control)?;
        let row_sums = bytemuck::cast_slice::<u8, f32>(&read_sums.slice(..sums_bytes).get_mapped_range().map_err(gpu_error)?).to_vec();
        let first = bytemuck::cast_slice::<u8, f32>(&read_shifts.slice(..shifts_bytes).get_mapped_range().map_err(gpu_error)?).to_vec();
        read_sums.unmap();
        read_shifts.unmap();
        ctx.check()?;
        Ok((row_sums, first))
    }

    /// Subtracts `offsets` (3 per row, rows `0 .. offsets.len() / 3`) from the columns `columns[0] .. columns[1]`.
    pub fn subtract_rows(&self, offsets: &[f32], columns: [u32; 2]) -> Result<()> {
        let rows = (offsets.len() / 3) as u32;
        if rows == 0 || columns[1] <= columns[0] {
            return Ok(());
        }
        let mut guard = lock();
        let ctx: &Context = context(&mut guard, &self.image)?;
        let device = &ctx.device;
        let params = [self.stride as u32, rows, columns[0], columns[1], 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let table = storage(device, "SPP row offsets", bytemuck::cast_slice(offsets));
        let mut encoder = device.create_command_encoder(&Default::default());
        dispatch(ctx, &mut encoder, 3, &params, &self.image.buffer, &table, None, &ctx_dummy(device), &ctx_dummy(device), None, [(columns[1] - columns[0]).div_ceil(64), rows, 1]);
        ctx.queue.submit([encoder.finish()]);
        ctx.check()
    }

    /// Reads the prepared image back into `data` (same length as uploaded) and hands over the image kept on the card.
    pub fn finish(self, data: &mut [f32], control: Control<'_>) -> Result<CardImage> {
        self.read(data, control)?;
        Ok(self.image)
    }

    /// Reads the image on the card into `data` (same length as uploaded).
    pub fn read(&self, data: &mut [f32], control: Control<'_>) -> Result<()> {
        let t = Instant::now();
        let mut guard = lock();
        let ctx: &Context = context(&mut guard, &self.image)?;
        let bytes = (self.image.len * 4) as u64;
        if data.len() != self.image.len {
            return Err(gpu_error("prepared image of another size"));
        }
        let read = {
            let mut kept = READBACK.lock().unwrap_or_else(|e| e.into_inner());
            match kept.as_ref() {
                Some((b, _)) if b.size() == bytes.max(4) => b.clone(),
                _ => {
                    *kept = None;
                    let b = readback(&ctx.device, bytes);
                    *kept = Some((b.clone(), x3f_base::gpu_host::book(b.size(), false)));
                    b
                }
            }
        };
        let mut encoder = ctx.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&self.image.buffer, 0, &read, 0, bytes);
        ctx.queue.submit([encoder.finish()]);
        let result = (|| {
            map(ctx, &read, bytes, control)?;
            let mapped = read.slice(..bytes).get_mapped_range().map_err(gpu_error)?;
            super::parallel_copy(bytemuck::cast_slice_mut(data), &mapped);
            ctx.check()
        })();
        read.unmap();
        result?;
        if self.timing {
            eprintln!("SPP GPU   preparation readback: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
        }
        Ok(())
    }
}

/// Builds the kernels of this file on the current device (part of the warm-up).
pub(super) fn warm_up() {
    let mut guard = lock();
    if let Some(Ok(ctx)) = guard.as_mut() {
        kernels(ctx);
    }
}

fn lock() -> std::sync::MutexGuard<'static, Option<std::result::Result<Context, String>>> {
    GPU.lock().unwrap_or_else(|e| e.into_inner())
}

/// The context `image` lives on, with a job started.
fn context<'a>(guard: &'a mut Option<std::result::Result<Context, String>>, image: &CardImage) -> Result<&'a mut Context> {
    let ctx = guard.as_mut().and_then(|c| c.as_mut().ok()).ok_or_else(|| gpu_error("no device"))?;
    if ctx.generation != image.generation {
        return Err(gpu_error("kept image from another device"));
    }
    ctx.check()?;
    kernels(ctx);
    if let Some(Err(error)) = &ctx.prepare {
        return Err(gpu_error(error));
    }
    ctx.begin_job();
    Ok(ctx)
}

fn kernels(ctx: &mut Context) {
    if ctx.prepare.is_none() {
        let built = Kernels::new(&ctx.device);
        if let Err(error) = &built {
            eprintln!("SPP preparation kernels not usable: {error}");
        }
        ctx.prepare = Some(built);
    }
}

fn storage(device: &wgpu::Device, label: &str, bytes: &[u8]) -> wgpu::Buffer {
    use wgpu::util::DeviceExt;
    let mut contents = bytes.to_vec();
    if contents.len() < 4 {
        contents.resize(4, 0);
    }
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: &contents,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
    })
}

fn empty(device: &wgpu::Device, label: &str, bytes: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: bytes.max(4),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

fn readback(device: &wgpu::Device, bytes: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("SPP preparation readback"),
        size: bytes.max(4),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn ctx_dummy(device: &wgpu::Device) -> wgpu::Buffer {
    empty(device, "SPP preparation placeholder", 4)
}

#[allow(clippy::too_many_arguments)]
fn dispatch(
    ctx: &Context,
    encoder: &mut wgpu::CommandEncoder,
    entry: usize,
    params: &[u32; 16],
    image: &wgpu::Buffer,
    table: &wgpu::Buffer,
    list: Option<&wgpu::Buffer>,
    out: &wgpu::Buffer,
    count: &wgpu::Buffer,
    sums: Option<&wgpu::Buffer>,
    groups: [u32; 3],
) {
    let p = storage(&ctx.device, "SPP preparation parameters", bytemuck::cast_slice(params));
    // one placeholder per unused binding: a buffer bound read-only and read-write in one dispatch is invalid
    let (dummy_list, dummy_sums) = (ctx_dummy(&ctx.device), ctx_dummy(&ctx.device));
    let Some(Ok(k)) = ctx.prepare.as_ref() else { unreachable!("kernels checked by `context`") };
    let group = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("SPP preparation"),
        layout: &k.layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: p.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: image.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: table.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: list.unwrap_or(&dummy_list).as_entire_binding() },
            wgpu::BindGroupEntry { binding: 4, resource: out.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 5, resource: count.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 6, resource: sums.unwrap_or(&dummy_sums).as_entire_binding() },
        ],
    });
    let mut pass = encoder.begin_compute_pass(&Default::default());
    pass.set_pipeline(&k.pipelines[entry]);
    pass.set_bind_group(0, &group, &[]);
    pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
}

/// Maps `buffer` for reading (blocking, cancellable). graineo: waits for the buffer's own last use, not for an empty
/// queue (see `super::map_cancellable`).
fn map(ctx: &Context, buffer: &wgpu::Buffer, bytes: u64, control: Control<'_>) -> Result<()> {
    super::map_cancellable(&ctx.device, buffer, bytes, wgpu::MapMode::Read, || {
        control.check()?;
        ctx.check()
    })
}
