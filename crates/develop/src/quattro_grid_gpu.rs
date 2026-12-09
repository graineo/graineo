//! Quattro below the high-ISO chain (the colour grid of the first stage, [`crate::quattro::Prepared::grid`]) on the
//! card: the colour cells (small, from the processor) and the stored top layer go up once; the 2× enlargement of the
//! cells, the detail of the top layer on the brightness and the local contrast on L* (Laplacian pyramid,
//! [`crate::quattro_color::local_contrast`]) run as one job (`quattro_grid_gpu.wgsl`). The finished counts come back
//! once and stay on the card for the Sigma output stage ([`crate::sigma_out_gpu::adopt`]).
//!
//! The processor functions (`quattro::grid_counts`) stay the reference and the fallback. Results differ only in
//! rounding (fused multiply-add, division of the card), see `tests`.

use pools::{GpuDevice, GpuError};

use crate::gpu_kernels::{read_f32, Kernels};

const ENTRIES: [&str; 8] = ["enlarge_rows", "detail", "lab", "shrink_rows", "shrink_cols", "up_rows", "up_amplify", "lab_back"];

static KERNELS: pools::GpuPath<Kernels> = pools::GpuPath::new("quattro colour grid");

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub(crate) static WARM: pools::Warm = pools::Warm { label: "quattro colour grid", formats: &[pools::WarmFormat::Quattro], run: || { if crate::analysis_gpu::kernels().is_ok() { let _ = KERNELS.get(build); } } };

fn build(dev: &'static GpuDevice) -> Result<Kernels, pools::NoDevice> {
    // SAFETY: every loop of quattro_grid_gpu.wgsl has a fixed bound and a step of 1.
    unsafe { Kernels::new(dev, "quattro colour grid", include_str!("quattro_grid_gpu.wgsl"), &ENTRIES) }
}

/// Is the card job switched on? Opt-in (`GRAINEO_QUATTRO_GRID_GPU=1`) while it is not faster in the app than the
/// processor: measured in December 2026 (M1 Pro, load 9–25, dp0 Quattro ISO 100, after the fixes of the shared queue
/// and with pooled work buffers) 178–676 ms (median ≈ 260) on the card for a repeated job (colour mode changed) against 244–955 ms (median ≈ 335–420) on
/// the processor, but 500–690 ms for the first job of a photo (fresh buffers, start of the card) against 235–300 ms;
/// opening a photo, the common case, is slower on the card.
pub fn enabled() -> bool {
    pools::exec::stage(pools::Stage::QuattroGrid)
}

/// What the card job needs from `grid_counts`.
pub(crate) struct GridJob<'a> {
    /// colour cells (RGB, `gw × gh`, interleaved) and the top value of each cell (counts)
    pub cells: &'a [f32],
    pub top_cells: &'a [f32],
    pub gw: usize,
    pub gh: usize,
    /// stored top layer of the full image (`w × h`), its black and its factor to counts
    pub top: &'a [u16],
    pub black: f32,
    pub gain: f32,
    pub w: usize,
    pub h: usize,
    /// enlargement without over- and undershoot (`quattro_nr::enlarge_limited`)
    pub limited: bool,
    pub floor: f32,
    pub add: bool,
    /// local contrast: white (counts of L* 100), gains per level, soft amplitude
    pub contrast: Option<(f32, &'a [f32], f32)>,
}

/// Runs the job on the shared card: the counts (`w × h × 3`) and the buffer that holds exactly them. `None` without a
/// usable card (the processor computes).
pub(crate) fn run(job: &GridJob) -> Option<(Vec<f32>, wgpu::Buffer)> {
    let n = job.w * job.h;
    // output, horizontal pass (4 planes), L*, a*b*, pyramid (≈ 1/3 of L*) and its row passes, the top layer
    let bytes = (n as u64) * 4 * (3 + 4 / 2 + 1 + 2 + 1 + 3) + (n as u64) * 2;
    crate::gpu_kernels::on_card("Quattro colour grid", bytes, (n as u64) * 12, n, |dev| {
        let k = KERNELS.get(build).ok_or(GpuError::Unavailable)?;
        run_on(dev, k, job)
    })
}

fn run_on(dev: &GpuDevice, k: &Kernels, job: &GridJob) -> Result<(Vec<f32>, wgpu::Buffer), GpuError> {
    let _t = pools::gpu_timing::Span::start("quattro colour grid");
    let (w, h, gw, gh) = (job.w, job.h, job.gw, job.gh);
    let n = w * h;
    if job.cells.len() != gw * gh * 3 || job.top_cells.len() != gw * gh || job.top.len() != n || gw == 0 || gh == 0 {
        return Err(GpuError::Unavailable);
    }
    let errors_before = pools::gpu_errors();
    let mut keep: Vec<wgpu::Buffer> = Vec::new();
    // four planes: R, G, B of the colour cells, top value
    let mut planes = vec![0f32; gw * gh * 4];
    for (i, p) in job.cells.chunks_exact(3).enumerate() {
        for c in 0..3 {
            planes[c * gw * gh + i] = p[c];
        }
    }
    planes[3 * gw * gh..].copy_from_slice(job.top_cells);
    let upload = pools::gpu_timing::Span::start("quattro colour grid: buffers and upload");
    pools::make_room((n as u64) * 4 * 14);
    let mut work = k.job(dev);
    let cells = work.upload("colour cells", bytemuck::cast_slice(&planes));
    let top = work.upload("top layer", bytemuck::cast_slice(job.top));
    let rows = work.buffer(4 * gh * w);
    // unified memory: the output is read straight from its buffer (no staging copy of 12 bytes per pixel)
    let direct = dev.direct_mapping();
    let out = if direct {
        let usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::MAP_READ;
        dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some("colour grid counts"), size: (n * 3 * 4) as u64, usage, mapped_at_creation: false })
    } else {
        k.buffer(dev, n * 3)
    };
    drop(upload);
    let mut enc = Kernels::encoder(dev);
    let p = work.params(&[w as f32, gw as f32, gh as f32]);
    k.pass(dev, &mut enc, "enlarge_rows", &p, &[&cells], &rows, None, (4 * gh * w) as u32);
    keep.push(p);
    let flag = |b: bool| if b { 1.0 } else { 0.0 };
    let p = work.params(&[w as f32, h as f32, gw as f32, gh as f32, flag(job.limited), job.black, job.gain, job.floor, flag(job.add)]);
    k.pass(dev, &mut enc, "detail", &p, &[&cells, &top, &rows], &out, None, n as u32);
    keep.push(p);
    let mut last = Kernels::submit(dev, enc, errors_before, "quattro colour grid")?;
    settle(dev, &last, "quattro colour grid: enlarge + detail on the card");
    drop(rows);
    if let Some((white, gains, soft)) = job.contrast.filter(|_| w >= 2 && h >= 2) {
        last = contrast(dev, k, &mut work, &out, w, h, white, gains, soft, errors_before, &mut keep)?;
        settle(dev, &last, "quattro colour grid: local contrast on the card");
    }
    let data = if direct { read_direct(dev, &out, n * 3, &last)? } else { read_f32(dev, &out, n * 3)? };
    if pools::gpu_errors() != errors_before {
        return Err(GpuError::Failed("quattro colour grid: GPU error".into()));
    }
    // read back: the card is done with every work buffer
    work.finish(true);
    Ok((data, out))
}

/// Measurement only (`GRAINEO_GPU_TIMING=1`): waits for submission `index` so the time of the card shows per part.
fn settle(dev: &GpuDevice, index: &wgpu::SubmissionIndex, what: &str) {
    if pools::gpu_timing::enabled() {
        let _ = pools::gpu_queue::poll_until(&dev.device, index, pools::gpu_stage::PATIENCE, what);
    }
}

/// Reads `values` f32 of a mappable buffer in place after submission `last` and unmaps it again (it stays usable on
/// the card).
fn read_direct(dev: &GpuDevice, buffer: &wgpu::Buffer, values: usize, last: &wgpu::SubmissionIndex) -> Result<Vec<f32>, GpuError> {
    let _t = pools::gpu_timing::Span::start("read back (mapped)");
    let slice = buffer.slice(..(values * 4) as u64);
    pools::gpu_queue::map_read(&dev.device, slice, last, pools::gpu_stage::PATIENCE, "quattro colour grid")?;
    let _copy = pools::gpu_timing::Span::start("quattro colour grid: copy out of the mapped buffer");
    let data = {
        let m = slice.get_mapped_range().map_err(|e| GpuError::Failed(format!("quattro colour grid: {e:?}")))?;
        bytemuck::cast_slice::<u8, f32>(&m).to_vec()
    };
    buffer.unmap();
    Ok(data)
}

/// [`crate::quattro_color::local_contrast`] on the counts in `rgb` (in place).
#[allow(clippy::too_many_arguments)]
fn contrast(dev: &GpuDevice, k: &Kernels, work: &mut crate::gpu_kernels::KernelJob, rgb: &wgpu::Buffer, w: usize, h: usize, white: f32, gains: &[f32], soft: f32, errors_before: u64, keep: &mut Vec<wgpu::Buffer>) -> Result<wgpu::SubmissionIndex, GpuError> {
    let n = w * h;
    let (fwd, back) = crate::quattro_color::lab_matrices(white);
    let l = work.buffer(n);
    let ab = work.buffer(2 * n);
    let mut enc = Kernels::encoder(dev);
    let mut p = vec![n as f32];
    p.extend_from_slice(&fwd);
    let pb = work.params(&p);
    k.pass(dev, &mut enc, "lab", &pb, &[rgb], &l, Some(&ab), n as u32);
    keep.push(pb);
    // levels down (quattro_color::pyramid_amplify)
    let mut levels: Vec<(wgpu::Buffer, usize, usize)> = vec![(l, w, h)];
    for _ in 0..gains.len() {
        let (a, aw, ah) = levels.last().unwrap();
        let (aw, ah) = (*aw, *ah);
        if aw < 2 || ah < 2 {
            break;
        }
        let (w2, h2) = (aw.div_ceil(2), ah.div_ceil(2));
        let tmp = work.buffer(w2 * ah);
        let p = work.params(&[aw as f32, ah as f32, w2 as f32]);
        k.pass(dev, &mut enc, "shrink_rows", &p, &[a], &tmp, None, (w2 * ah) as u32);
        keep.push(p);
        let next = work.buffer(w2 * h2);
        let p = work.params(&[w2 as f32, ah as f32, h2 as f32]);
        k.pass(dev, &mut enc, "shrink_cols", &p, &[&tmp], &next, None, (w2 * h2) as u32);
        keep.push(p);
        keep.push(tmp);
        levels.push((next, w2, h2));
    }
    let (mut acc, mut aw, _) = levels.pop().unwrap();
    let mut lower = acc.clone();
    while let Some((a, lw, lh)) = levels.pop() {
        let g = gains[levels.len()];
        let tmp = work.buffer(3 * lw * lh);
        let p = work.params(&[aw as f32, lw as f32, lh as f32]);
        k.pass(dev, &mut enc, "up_rows", &p, &[&lower, &acc], &tmp, None, (3 * lw * lh) as u32);
        keep.push(p);
        let next = work.buffer(lw * lh);
        let p = work.params(&[lw as f32, lh as f32, g, soft]);
        k.pass(dev, &mut enc, "up_amplify", &p, &[&tmp, &a], &next, None, (lw * lh) as u32);
        keep.push(p);
        keep.push(tmp);
        keep.push(std::mem::replace(&mut acc, next));
        keep.push(std::mem::replace(&mut lower, a));
        aw = lw;
    }
    let mut p = vec![n as f32];
    p.extend_from_slice(&back);
    let pb = work.params(&p);
    k.pass(dev, &mut enc, "lab_back", &pb, &[&acc, &ab], rgb, None, n as u32);
    keep.push(pb);
    keep.push(ab);
    Kernels::submit(dev, enc, errors_before, "quattro local contrast")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card() -> bool {
        pools::gpu_allowed() && pools::shared_gpu().is_ok() && KERNELS.for_test(build).is_some()
    }

    #[test]
    fn shader_translates() {
        crate::gpu_kernels::assert_translates(include_str!("quattro_grid_gpu.wgsl"));
    }

    /// Card against the processor (`quattro_nr::enlarge`, detail transfer of `grid_counts`, `local_contrast`).
    #[test]
    fn colour_grid_on_the_card_matches() {
        if !card() {
            eprintln!("no graphics card: skipped");
            return;
        }
        for &(w, h, limited) in &[(203usize, 151usize, false), (400, 266, true)] {
            let (gw, gh) = (w / 2, h / 2);
            let mut s = 12345u32;
            let mut rnd = || {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                (s >> 8) as f32 / (1u32 << 24) as f32
            };
            let cells: Vec<f32> = (0..gw * gh * 3).map(|i| 800.0 + 6000.0 * rnd() * (1.0 + ((i / 3) % gw) as f32 / gw as f32)).collect();
            let top_cells: Vec<f32> = cells.chunks_exact(3).map(|p| 0.8 * p[2] + 50.0 * rnd()).collect();
            let top: Vec<u16> = (0..w * h).map(|i| (2048.0 + 0.8 * top_cells[((i / w) / 2).min(gh - 1) * gw + ((i % w) / 2).min(gw - 1)] + 300.0 * rnd()) as u16).collect();
            let (black, gain, floor) = (2048.0f32, 1.0f32, 40.0f32);
            let white = 16384.0f32;
            let gains = crate::quattro_color::CONTRAST_GAINS;
            let job = GridJob { cells: &cells, top_cells: &top_cells, gw, gh, top: &top, black, gain, w, h, limited, floor, add: false, contrast: Some((white, &gains, crate::quattro_color::CONTRAST_SOFT)) };
            let (got, _) = run(&job).expect("card result");
            // processor
            let enlarge = if limited { crate::quattro_nr::enlarge_limited } else { crate::quattro_nr::enlarge };
            let up: [Vec<f32>; 3] = std::array::from_fn(|c| enlarge(&cells.chunks_exact(3).map(|p| p[c]).collect::<Vec<_>>(), gw, gh, w, h));
            let t_up = enlarge(&top_cells, gw, gh, w, h);
            let mut want = vec![0f32; w * h * 3];
            for i in 0..w * h {
                let o = [up[0][i], up[1][i], up[2][i]];
                let y = 0.299 * o[0] + 0.587 * o[1] + 0.114 * o[2];
                let dy = ((top[i] as f32 - black) * gain - t_up[i]) * y.max(0.0) / t_up[i].max(floor);
                let f = if y > 0.0 { ((y + dy) / y).max(0.0) } else { 1.0 };
                for c in 0..3 {
                    want[i * 3 + c] = o[c] * f;
                }
            }
            crate::quattro_color::local_contrast(&mut want, w, h, white, &gains, crate::quattro_color::CONTRAST_SOFT);
            let mut worst = 0f32;
            for (a, b) in got.iter().zip(&want) {
                worst = worst.max((a - b).abs() / b.abs().max(100.0));
            }
            assert!(worst < 1e-3, "{w}×{h} limited {limited}: relative {worst}");
        }
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    /// `cargo test --release -p develop quattro_grid_gpu::bench -- --ignored --nocapture`: times of the card job on a
    /// sd Quattro H sized image.
    #[test]
    #[ignore]
    fn time_full_size() {
        let (w, h) = (6192usize, 4128usize);
        let (gw, gh) = (w / 2, h / 2);
        let cells = vec![3000f32; gw * gh * 3];
        let top_cells = vec![2400f32; gw * gh];
        let top = vec![4000u16; w * h];
        let gains = crate::quattro_color::CONTRAST_GAINS;
        for contrast in [false, true, true, true] {
            let job = GridJob { cells: &cells, top_cells: &top_cells, gw, gh, top: &top, black: 2048.0, gain: 1.0, w, h, limited: false, floor: 40.0, add: false, contrast: contrast.then_some((16384.0, &gains[..], crate::quattro_color::CONTRAST_SOFT)) };
            let t = std::time::Instant::now();
            let r = run(&job);
            eprintln!("contrast {contrast}: {:?} ({})", t.elapsed(), r.is_some());
        }
    }
}
