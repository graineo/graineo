//! The first stage ([`super::grid_denoise`]) as one job on the graphics card: the grid goes up once, both scales
//! (pre-filter and range factors, range filter, edge map, edge-aware recursive mean), the resampling between them
//! and the mixing stay on the card (`grid.wgsl`, range filter from `window.wgsl`), the mixed grid comes back once.
//! The recursive mean runs one invocation per row, then per column. f32 where the processor path uses f64 (colour
//! differences, noise model, mixing): visually the same, not bit for bit (test `grid_stage_on_the_card_matches`).
//! Only for the fast way ([`super::gpu::Exec::GraphicsCard`]); `None` sends the stage to the processor.


use super::grid_denoise::{self, GridDenoise, ScaleNumbers};
use super::Px;

/// Edge of a workgroup of the image passes; the line passes run 64 lines per group.
const GROUP: u32 = 16;
const LINES: u32 = 64;

struct GridCard {
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// `grid.wgsl`: one layout for every pass (settings and five buffers)
    layout: wgpu::BindGroupLayout,
    prefilter: wgpu::ComputePipeline,
    edges: wgpu::ComputePipeline,
    unbalance: wgpu::ComputePipeline,
    running_mean: wgpu::ComputePipeline,
    resample: wgpu::ComputePipeline,
    mix: wgpu::ComputePipeline,
    /// `window.wgsl` `range_mean` with its own layout (job, image, factors, curve, result)
    range_layout: wgpu::BindGroupLayout,
    range_mean: wgpu::ComputePipeline,
    /// placeholders for the bindings a pass does not use (distinct: writable bindings must not alias)
    spare: [wgpu::Buffer; 5],
    largest_buffer: u64,
    pool: pools::BufferPool,
}

static CARD: pools::GpuPath<GridCard> = pools::GpuPath::new("quattro grid");

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub(crate) static WARM: pools::Warm = pools::Warm { label: "quattro grid", formats: &[pools::WarmFormat::Quattro], run: || { if super::gpu::usable(super::gpu::Exec::for_engine(crate::spp::preferred_engine())) { let _ = CARD.get(GridCard::open); } } };

fn storage_layout(device: &wgpu::Device, label: &str, count: u32, read_only: impl Fn(u32) -> bool) -> wgpu::BindGroupLayout {
    let entries: Vec<wgpu::BindGroupLayoutEntry> = (0..count)
        .map(|binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: read_only(binding) }, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        })
        .collect();
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries: &entries })
}

fn pipeline(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, module: &wgpu::ShaderModule, entry: &str) -> wgpu::ComputePipeline {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(layout)], immediate_size: 0 });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(entry), layout: Some(&pipeline_layout), module, entry_point: Some(entry), compilation_options: Default::default(), cache: pools::pipeline_cache() })
}

impl GridCard {
    fn open(dev: &'static pools::GpuDevice) -> Result<GridCard, pools::NoDevice> {
        let (device, queue) = (dev.device.clone(), dev.queue.clone());
        pools::gpu_device::validated(&device, || {
            let layout = storage_layout(&device, "quattro grid", 6, |b| b == 0);
            // SAFETY (loops of `grid.wgsl`): 3 × 3 and edge windows only for invocations inside the image by the
            // radius (radius clamped to 64), line loops bounded by the grid size, at most four resampling taps.
            let module = unsafe { pools::trusted_shader(&device, "quattro grid", include_str!("grid.wgsl")) };
            let [prefilter, edges, unbalance, running_mean, resample, mix] =
                ["prefilter", "edges", "unbalance", "running_mean", "resample", "mix"].map(|entry| pipeline(&device, &layout, &module, entry));
            let range_layout = storage_layout(&device, "quattro grid range", 5, |b| b < 4);
            // SAFETY (loops of `window.wgsl`): window loops `−r ≤ d ≤ r` with `r` clamped to `MAX_RADIUS` in the shader.
            let window = unsafe { pools::trusted_shader(&device, "quattro grid range", include_str!("window.wgsl")) };
            let range_mean = pipeline(&device, &range_layout, &window, "range_mean");
            let spare = std::array::from_fn(|_| device.create_buffer(&wgpu::BufferDescriptor { label: Some("quattro grid spare"), size: 16, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false }));
            GridCard { device: device.clone(), queue, layout, prefilter, edges, unbalance, running_mean, resample, mix, range_layout, range_mean, spare, largest_buffer: dev.max_buffer, pool: pools::BufferPool::new() }
        })
    }
}

/// Numbers of a pass: sizes as u32 bits, the rest as f32.
fn numbers(sizes: &[usize], rest: &[f32]) -> Vec<f32> {
    sizes.iter().map(|&n| f32::from_bits(n as u32)).chain(rest.iter().copied()).collect()
}

/// The commands of one job: passes are recorded into the open encoder; [`Run::submit`] sends them (the range filter
/// submits per band of rows, see [`super::gpu::range_band_rows`]).
struct Run<'a> {
    card: &'a GridCard,
    job: pools::gpu_buffers::Job<'a>,
    encoder: wgpu::CommandEncoder,
    last: Option<wgpu::SubmissionIndex>,
}

impl<'a> Run<'a> {
    fn buffer(&mut self, label: &str, floats: usize) -> wgpu::Buffer {
        self.job.buffer(label, (floats * 4) as u64, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST)
    }

    fn filled(&mut self, label: &str, data: &[f32]) -> wgpu::Buffer {
        self.job.filled(&self.card.queue, label, bytemuck::cast_slice(data), wgpu::BufferUsages::STORAGE)
    }

    fn submit(&mut self) {
        let encoder = std::mem::replace(&mut self.encoder, self.card.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None }));
        // `None` when the submission did not reach the card (wgpu 31); its error lands in the job's error scope
        self.last = self.card.queue.submit([encoder.finish()]);
    }

    /// One pass of `grid.wgsl` over `groups` workgroups with the numbers `s` and the buffers `buffers` (rest spare).
    fn pass(&mut self, pipeline: &wgpu::ComputePipeline, s: &[f32], buffers: &[&wgpu::Buffer], groups: (u32, u32)) {
        let settings = self.filled("quattro grid settings", s);
        let card = self.card;
        let entries: Vec<wgpu::BindGroupEntry> = std::iter::once(&settings)
            .chain(buffers.iter().copied())
            .chain(card.spare.iter().take(5 - buffers.len()))
            .enumerate()
            .map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() })
            .collect();
        let bind = card.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &card.layout, entries: &entries });
        let mut pass = self.encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
        pass.set_bind_group(0, &bind, &[]);
        pass.set_pipeline(pipeline);
        pass.dispatch_workgroups(groups.0.max(1), groups.1.max(1), 1);
    }

    fn image(w: usize, h: usize) -> (u32, u32) {
        ((w as u32).div_ceil(GROUP), (h as u32).div_ceil(GROUP))
    }

    /// Resamples `src` (`w × h`) to `nw × nh` (`halve` or double), rows first, as `grid_denoise::resample`.
    fn resample(&mut self, src: &wgpu::Buffer, w: usize, h: usize, nw: usize, nh: usize, halve: bool) -> wgpu::Buffer {
        let wide = self.buffer("quattro grid resample rows", 3 * nw * h);
        let out = self.buffer("quattro grid resampled", 3 * nw * nh);
        let card = self.card;
        let halve = f32::from_bits(u32::from(halve));
        self.pass(&card.resample, &numbers(&[w, h, nw, nh], &[halve, 0.0]), &[src, &wide], Self::image(nw, h));
        self.pass(&card.resample, &numbers(&[w, h, nw, nh], &[halve, f32::from_bits(1)]), &[&wide, &out], Self::image(nw, nh));
        out
    }

    /// All passes of one scale on `grid` (`w × h`, before the white balance); returns the smoothed grid.
    fn scale(&mut self, grid: &wgpu::Buffer, w: usize, h: usize, n: &ScaleNumbers) -> wgpu::Buffer {
        let card = self.card;
        let cells = w * h;
        let model = |m: &[[f32; 3]; 3]| m.iter().flatten().copied().collect::<Vec<f32>>();
        let dark = self.filled("quattro grid dark curve", &n.dark);
        let pre = self.buffer("quattro grid pre-filtered", 3 * cells);
        let factors = self.buffer("quattro grid factors", 3 * cells);
        let mut s = numbers(&[w, h], &n.gains);
        s.extend(model(&n.balanced));
        s.extend([n.black, n.full_until, n.none_from, n.dark_until, n.steps]);
        s.extend(n.dark_mix);
        s.push(f32::from_bits(n.dark.len() as u32));
        self.pass(&card.prefilter, &s, &[grid, &dark, &pre, &factors], Self::image(w, h));
        // the range filter in bands of rows, one submit each (driver watchdog)
        let out = self.buffer("quattro grid range result", 3 * cells);
        let curve = self.filled("quattro grid weight curve", &n.curve);
        let job = self.job.buffer("quattro grid range job", 16, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST);
        let cell_bytes = (cells * 12) as u64;
        let bind = super::gpu::bind_exact(&card.device, &card.range_layout, &[&job, &pre, &factors, &curve, &out], &[16, cell_bytes, cell_bytes, (n.curve.len() * 4) as u64, cell_bytes]);
        let band = super::gpu::range_band_rows(w, n.radius);
        for first in (0..h).step_by(band) {
            self.submit();
            let rows = band.min(h - first);
            card.queue.write_buffer(&job, 0, bytemuck::cast_slice(&[w as u32, h as u32, n.radius as u32, first as u32]));
            let mut pass = self.encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
            pass.set_bind_group(0, &bind, &[]);
            pass.set_pipeline(&card.range_mean);
            pass.dispatch_workgroups((w as u32).div_ceil(GROUP), (rows as u32).div_ceil(GROUP), 1);
        }
        self.pass(&card.unbalance, &numbers(&[w, h], &n.gains), &[&out], Self::image(w, h));
        let (radius, reach) = grid_denoise::CARD_EDGE;
        let map = self.buffer("quattro grid edge map", cells);
        let mut s = numbers(&[w, h, radius], &[0.0, 0.0]);
        s.extend(model(&n.plain));
        self.pass(&card.edges, &s, &[grid, &map], Self::image(w, h));
        let sums = self.buffer("quattro grid forward sums", 4 * cells);
        self.pass(&card.running_mean, &numbers(&[w, h], &[reach, 0.0]), &[&out, &map, &sums], ((h as u32).div_ceil(LINES), 1));
        self.pass(&card.running_mean, &numbers(&[w, h], &[reach, f32::from_bits(1)]), &[&out, &map, &sums], ((w as u32).div_ceil(LINES), 1));
        out
    }
}

/// Bytes the job holds on the card at most, per grid cell (full scale: grid, pre-filtered, factors, result, map,
/// forward sums, the enlarged half scale and its row pass; the half scale a quarter of that).
const BYTES_PER_CELL: usize = 4 * (3 + 3 + 3 + 3 + 1 + 4 + 3 + 3) * 5 / 4;

/// The stage on the card, `None` when the card is not to be used or fails (the processor computes then).
pub(super) fn denoise(grid: &[Px], w: usize, h: usize, p: &GridDenoise) -> Option<Vec<Px>> {
    if !super::gpu::usable(p.exec) || w < 4 || h < 4 {
        return None;
    }
    let card = CARD.get(GridCard::open)?;
    match run(card, grid, w, h, p, false)? {
        Out::Read(v) => Some(v),
        Out::Kept(_) => None,
    }
}

/// The stage on the card with its result kept there (a buffer of its own on the shared device, `w × h` cells of
/// three values), nothing read back; `None` as [`denoise`]. [`read`] fetches it when the processor needs it.
pub(super) fn denoise_kept(grid: &[Px], w: usize, h: usize, p: &GridDenoise) -> Option<wgpu::Buffer> {
    if !super::gpu::usable(p.exec) || w < 4 || h < 4 {
        return None;
    }
    let card = CARD.get(GridCard::open)?;
    match run(card, grid, w, h, p, true)? {
        Out::Kept(b) => Some(b),
        Out::Read(_) => None,
    }
}

/// Reads `cells` grid cells back from a buffer kept by [`denoise_kept`].
pub(super) fn read(buffer: &wgpu::Buffer, cells: usize) -> Option<Vec<Px>> {
    let card = CARD.get(GridCard::open)?;
    let bytes = (cells * 12) as u64;
    let errors_before = pools::gpu_errors();
    let scope = card.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let readback = card.device.create_buffer(&wgpu::BufferDescriptor { label: Some("quattro grid readback"), size: bytes, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let mut encoder = card.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    encoder.copy_buffer_to_buffer(buffer, 0, &readback, 0, bytes);
    let index = card.queue.submit([encoder.finish()])?;
    let slice = readback.slice(..bytes);
    super::gpu::wait_for(&card.device, &slice, index, scope, errors_before)?;
    let view = slice.get_mapped_range().ok()?;
    let out = bytemuck::cast_slice::<u8, Px>(&view).to_vec();
    drop(view);
    readback.unmap();
    Some(out)
}

/// Result of [`run`]: read back, or kept on the card.
enum Out {
    Read(Vec<Px>),
    Kept(wgpu::Buffer),
}

fn run(card: &GridCard, grid: &[Px], w: usize, h: usize, p: &GridDenoise, keep: bool) -> Option<Out> {
    let cells = w * h;
    let bytes = (cells * 12) as u64;
    // the full-resolution pixels of the photo are four per cell
    if 4 * bytes > card.largest_buffer || !super::gpu::fits_memory(4 * cells) || (cells * BYTES_PER_CELL) as u64 > pools::physical_memory().unwrap_or(u64::MAX) / 4 {
        return None;
    }
    let _turn = pools::card::turn("quattro grid")?;
    let errors_before = pools::gpu_errors();
    let scope = card.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let (hw, hh) = (grid_denoise::half_size(w), grid_denoise::half_size(h));
    let mut run = Run { card, job: card.pool.job(&card.device), encoder: card.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None }), last: None };
    let input = run.job.filled(&card.queue, "quattro grid", bytemuck::cast_slice(grid), wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
    let small = run.resample(&input, w, h, hw, hh, true);
    let fine = run.scale(&input, w, h, &grid_denoise::scale_numbers(p, 0));
    let coarse = run.scale(&small, hw, hh, &grid_denoise::scale_numbers(p, 1));
    let coarse = run.resample(&coarse, hw, hh, w, h, false);
    let (by_brightness, agreement) = grid_denoise::mix_tables();
    let by_brightness_buffer = run.filled("quattro grid mix brightness", &by_brightness);
    let agreement_buffer = run.filled("quattro grid mix agreement", &agreement);
    let least = p.night.map_or(0.0, |n| n.share);
    run.pass(&card.mix, &numbers(&[w, h], &[least, grid_denoise::MIX_OFFSET as f32, by_brightness.len() as f32]), &[&fine, &coarse, &by_brightness_buffer, &agreement_buffer], Run::image(w, h));
    if keep {
        // a buffer of its own (not pooled): it stays with the photo's inputs
        let kept = card.device.create_buffer(&wgpu::BufferDescriptor { label: Some("quattro grid denoised"), size: bytes, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        run.encoder.copy_buffer_to_buffer(&fine, 0, &kept, 0, bytes);
        run.submit();
        super::gpu::wait_done(&card.device, run.last.take()?, scope, errors_before)?;
        run.job.finish(true);
        return Some(Out::Kept(kept));
    }
    let readback = run.job.buffer("quattro grid readback", bytes, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
    run.encoder.copy_buffer_to_buffer(&fine, 0, &readback, 0, bytes);
    run.submit();
    let slice = readback.slice(..bytes);
    super::gpu::wait_for(&card.device, &slice, run.last.take()?, scope, errors_before)?;
    let view = slice.get_mapped_range().ok()?;
    let out: Vec<Px> = bytemuck::cast_slice::<u8, Px>(&view).to_vec();
    drop(view);
    readback.unmap();
    run.job.finish(true);
    Some(Out::Read(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quattro_hi::tests::noise;

    /// Card against processor on the whole stage: a scene with edges, dark and bright parts, a grey area and noise.
    #[test]
    fn grid_stage_on_the_card_matches() {
        if !super::super::gpu::available_for_test() {
            return;
        }
        let Some(card) = CARD.for_test(GridCard::open) else { return };
        let (w, h) = (203, 147);
        let grid: Vec<Px> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let level = if x < w / 3 { 60.0 } else if y < h / 2 { 900.0 } else { 4000.0 };
                let tint = if x > 2 * w / 3 && y > h / 3 { [1.4, 1.0, 0.7] } else { [1.0, 1.0, 1.0] };
                [level * tint[0] + 25.0 * noise(3 * i), level * tint[1] + 20.0 * noise(3 * i + 1), level * tint[2] + 15.0 * noise(3 * i + 2)]
            })
            .collect();
        for night in [None, grid_denoise::night(3200.0, 400_000.0)] {
            let p = GridDenoise { gains: [1.2, 1.0, 1.1], step: 2, variance: 1.0, night, exec: super::super::gpu::Exec::Processor };
            let reference = grid_denoise::denoise(&grid, w, h, &p);
            let Some(Out::Read(on_card)) = run(card, &grid, w, h, &p, false) else { panic!("stage on the card") };
            let worst = reference.iter().zip(&on_card).flat_map(|(r, c)| (0..3).map(move |k| (r[k] - c[k]).abs() / r[k].abs().max(50.0))).fold(0f32, f32::max);
            let mean = reference.iter().zip(&on_card).flat_map(|(r, c)| (0..3).map(move |k| (r[k] - c[k]).abs())).sum::<f32>() / (3 * w * h) as f32;
            assert!(worst < 0.01 && mean < 0.05, "night {night:?}: largest relative difference {worst}, mean {mean}");
        }
    }
}
