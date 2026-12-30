//! The whole-image analyses next to a picture on the card, as [`pools::GpuStage`]s (`analysis_gpu.wgsl`):
//!
//! - [`FillMap`]: the Fill Light log gain map of [`crate::filllight`] (pyramid low-pass, local spread, two means).
//! - [`HazeCells`]: the cell means of the dehaze grid ([`crate::dehaze::HazeField::analyze`]); the estimate on the
//!   small grid stays on the processor.
//! - [`ToneCells`]: the mean log2 brightness per cell of the tone equalizer ([`crate::tone_eq::Grid::analyze`]); the
//!   guided filter on the small grid stays on the processor.
//!
//! The processor functions stay the reference and the fallback; the choice is made in [`crate::companions`]. Results
//! differ from the reference only in rounding (summation order, `log`/`sqrt` of the card), see the tests.

use pools::{GpuDevice, GpuError, GpuImage, GpuStage, HostImage};

use crate::gpu_kernels::Kernels;

const ENTRIES: [&str; 10] = ["fill_luma", "fill_down", "fill_binomial", "fill_blend", "fill_dev2", "fill_spread", "reduce_sum", "fill_final", "haze_cells", "tone_cells"];

static KERNELS: pools::GpuPath<Kernels> = pools::GpuPath::new("image analyses");

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub(crate) static WARM: pools::Warm = pools::Warm { label: "image analyses", formats: &[pools::WarmFormat::Any], run: || { let _ = kernels(); } };

pub(crate) fn kernels() -> Result<&'static Kernels, GpuError> {
    if !pools::exec::stage(pools::Stage::Analysis) {
        return Err(GpuError::Unavailable);
    }
    // SAFETY: every loop of analysis_gpu.wgsl has a fixed or buffer-size bound and a step of 1 (or halves to 0).
    KERNELS.get(|dev| unsafe { Kernels::new(dev, "image analyses", include_str!("analysis_gpu.wgsl"), &ENTRIES) }).ok_or(GpuError::Unavailable)
}

/// The output of `values` f32 values in the device's memory book, booked before it is made (a refusal: the caller
/// computes on the processor).
fn book(dev: &GpuDevice, values: usize) -> Result<Option<std::sync::Arc<pools::gpu_ledger::Booking>>, GpuError> {
    let bytes = (values.max(1) * 4) as u64;
    dev.ledger.book(pools::gpu_ledger::Class::Work, bytes).map(|b| Some(std::sync::Arc::new(b))).ok_or(GpuError::TooLarge)
}

fn rgb(input: &GpuImage) -> Result<(), GpuError> {
    if input.format != pools::GpuFormat::F32 || input.channels != 3 {
        return Err(GpuError::Unavailable);
    }
    Ok(())
}

/// Sum of the `n` values of `src` into `stats[slot]` (tree of group sums on the card).
fn sum_into(dev: &GpuDevice, k: &Kernels, enc: &mut wgpu::CommandEncoder, src: &wgpu::Buffer, n: usize, stats: &wgpu::Buffer, slot: usize, keep: &mut Vec<wgpu::Buffer>) {
    let mut cur = src.clone();
    let mut n = n;
    loop {
        let groups = n.div_ceil(256);
        if groups == 1 {
            let p = k.params(dev, &[n as f32, slot as f32]);
            k.pass(dev, enc, "reduce_sum", &p, &[&cur], stats, None, 256);
            keep.push(p);
            return;
        }
        let next = k.buffer(dev, groups);
        let p = k.params(dev, &[n as f32, 0.0]);
        k.pass(dev, enc, "reduce_sum", &p, &[&cur], &next, None, (groups * 256) as u32);
        keep.push(p);
        keep.push(cur);
        cur = next;
        n = groups;
    }
}

/// Fill Light log gain map ([`crate::filllight::log_gain_map`] / [`crate::filllight::log_gain_map_counts`]):
/// luminance `Y = weights · rgb`, output one value per pixel.
pub struct FillMap {
    pub weights: [f32; 3],
}

impl FillMap {
    /// The weights of [`crate::filllight::log_gain_map_counts`] (counts of Sigma's base).
    pub const COUNTS: [f32; 3] = [0.25, 0.65, 0.10];

    /// The weights of [`crate::filllight::log_gain_map`] for the own pipeline.
    pub fn own(cal: &crate::Calibration) -> [f32; 3] {
        let sat = cal.saturation as f32;
        let g: [f32; 3] = cal.wb_gain.map(|v| (cal.count_scale * v) as f32);
        [sat * 0.25 * g[0], sat * 0.65 * g[1], sat * 0.10 * g[2]]
    }

    /// Pyramid levels from `w × h` down to ≤ 2 pixels (as `filllight::pyramid_filter`).
    fn levels(w: usize, h: usize) -> Vec<(usize, usize)> {
        let mut l = vec![(w, h)];
        while l.last().unwrap().0 > 2 && l.last().unwrap().1 > 2 {
            let (a, b) = *l.last().unwrap();
            l.push((a.div_ceil(2), b.div_ceil(2)));
        }
        l
    }

    /// `filllight::pyramid_filter` of `src` (`w × h`) into a new buffer.
    fn pyramid(dev: &GpuDevice, k: &Kernels, enc: &mut wgpu::CommandEncoder, src: &wgpu::Buffer, w: usize, h: usize, keep: &mut Vec<wgpu::Buffer>) -> wgpu::Buffer {
        let sizes = Self::levels(w, h);
        let mut levels = vec![src.clone()];
        for win in sizes.windows(2) {
            let ((sw, sh), (ow, oh)) = (win[0], win[1]);
            let out = k.buffer(dev, ow * oh);
            let p = k.params(dev, &[sw as f32, sh as f32, ow as f32, oh as f32]);
            k.pass(dev, enc, "fill_down", &p, &[levels.last().unwrap()], &out, None, (ow * oh) as u32);
            keep.push(p);
            levels.push(out);
        }
        // coarse to fine
        let last = sizes.len() - 1;
        let (cw, ch) = sizes[last];
        let mut acc = k.buffer(dev, cw * ch);
        let p = k.params(dev, &[cw as f32, ch as f32]);
        k.pass(dev, enc, "fill_binomial", &p, &[&levels[last]], &acc, None, (cw * ch) as u32);
        keep.push(p);
        let (mut aw, mut ah) = (cw, ch);
        for (i, li) in (0..last).rev().enumerate() {
            let (lw, lh) = sizes[li];
            let wi = 0.9 * 0.65f32.powi(i as i32 + 1);
            let out = k.buffer(dev, lw * lh);
            let p = k.params(dev, &[aw as f32, ah as f32, lw as f32, lh as f32, wi]);
            k.pass(dev, enc, "fill_blend", &p, &[&acc, &levels[li]], &out, None, (lw * lh) as u32);
            keep.push(p);
            keep.push(std::mem::replace(&mut acc, out));
            (aw, ah) = (lw, lh);
        }
        keep.extend(levels.into_iter().skip(1));
        acc
    }

    /// The map as a buffer of `w · h` values on the card (stays resident for the output stage).
    pub fn run_buffer(&self, dev: &GpuDevice, input: &GpuImage) -> Result<wgpu::Buffer, GpuError> {
        rgb(input)?;
        if x3f_core::merrill_new::active("filllight") {
            return Err(GpuError::Unavailable);
        }
        let k = kernels()?;
        let (w, h) = (input.width as usize, input.height as usize);
        let n = w * h;
        let errors_before = pools::gpu_errors();
        let mut keep = Vec::new();
        let l = k.buffer(dev, n);
        let mut enc = Kernels::encoder(dev);
        let p = k.params(dev, &[n as f32, 0.0, self.weights[0], self.weights[1], self.weights[2]]);
        k.pass(dev, &mut enc, "fill_luma", &p, &[&input.buffer], &l, None, n as u32);
        keep.push(p);
        let b = Self::pyramid(dev, k, &mut enc, &l, w, h, &mut keep);
        Kernels::submit(dev, enc, errors_before, "fill map")?;
        let mut enc = Kernels::encoder(dev);
        let stats = k.buffer(dev, 2);
        sum_into(dev, k, &mut enc, &l, n, &stats, 0, &mut keep);
        let dev2 = k.buffer(dev, n);
        let pn = k.params(dev, &[n as f32]);
        k.pass(dev, &mut enc, "fill_dev2", &pn, &[&l, &b], &dev2, None, n as u32);
        let var = Self::pyramid(dev, k, &mut enc, &dev2, w, h, &mut keep);
        Kernels::submit(dev, enc, errors_before, "fill map")?;
        let mut enc = Kernels::encoder(dev);
        let s = dev2; // reused: the variance input is no longer needed
        k.pass(dev, &mut enc, "fill_spread", &pn, &[&var], &s, None, n as u32);
        sum_into(dev, k, &mut enc, &s, n, &stats, 1, &mut keep);
        let out = k.buffer(dev, n);
        k.pass(dev, &mut enc, "fill_final", &pn, &[&l, &b, &s, &stats], &out, None, n as u32);
        Kernels::submit(dev, enc, errors_before, "fill map")?;
        Ok(out)
    }
}

impl GpuStage for FillMap {
    fn name(&self) -> &'static str {
        "fill light map"
    }
    fn footprint(&self, width: u32, height: u32, _channels: u32) -> u64 {
        // l, b, deviation/spread, variance, output, pyramid levels (≈ 1/3 more each)
        (width as u64 * height as u64) * 4 * 7
    }
    fn run_cpu(&self, input: &HostImage) -> HostImage {
        let (w, h) = (input.width as usize, input.height as usize);
        let lin = crate::Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: w, height: h, data: input.data.clone(), detail: None };
        let weights = self.weights;
        let data = if weights == Self::COUNTS {
            crate::filllight::log_gain_map_counts(&lin)
        } else {
            crate::filllight::log_gain_map_weights(&lin, weights)
        };
        HostImage { width: input.width, height: input.height, channels: 1, data }
    }
    fn run_gpu(&self, dev: &GpuDevice, input: &GpuImage) -> Result<GpuImage, GpuError> {
        let booking = book(dev, input.pixels())?;
        let buffer = self.run_buffer(dev, input)?;
        Ok(GpuImage { buffer, width: input.width, height: input.height, channels: 1, format: pools::GpuFormat::F32, key: input.key, booking })
    }
}

/// Grid size of the dehaze analysis for an image of `w × h` (as [`crate::dehaze::HazeField::analyze`]).
pub fn haze_grid_size(w: usize, h: usize) -> (usize, usize) {
    let step = w.max(h).div_ceil(crate::dehaze::GRID_EDGE).max(1);
    (w.div_ceil(step).max(1), h.div_ceil(step).max(1))
}

/// Mean RGB per cell of the dehaze grid; output `gw × gh × 3`.
pub struct HazeCells;

impl GpuStage for HazeCells {
    fn name(&self) -> &'static str {
        "dehaze cells"
    }
    fn footprint(&self, width: u32, height: u32, _channels: u32) -> u64 {
        let (gw, gh) = haze_grid_size(width as usize, height as usize);
        (gw * gh * 12) as u64
    }
    fn run_cpu(&self, input: &HostImage) -> HostImage {
        let (gw, gh, px) = crate::dehaze::HazeField::analyze(&input.data, input.width as usize, input.height as usize, 1.0).grid_cells();
        HostImage { width: gw as u32, height: gh as u32, channels: 3, data: px }
    }
    fn run_gpu(&self, dev: &GpuDevice, input: &GpuImage) -> Result<GpuImage, GpuError> {
        rgb(input)?;
        let k = kernels()?;
        let (gw, gh) = haze_grid_size(input.width as usize, input.height as usize);
        let booking = book(dev, gw * gh * 3)?;
        let out = k.buffer(dev, gw * gh * 3);
        let errors_before = pools::gpu_errors();
        let mut enc = Kernels::encoder(dev);
        let p = k.params(dev, &[input.width as f32, input.height as f32, gw as f32, gh as f32]);
        k.pass(dev, &mut enc, "haze_cells", &p, &[&input.buffer], &out, None, (gw * gh) as u32);
        Kernels::submit(dev, enc, errors_before, "dehaze cells")?;
        Ok(GpuImage { buffer: out, width: gw as u32, height: gh as u32, channels: 3, format: pools::GpuFormat::F32, key: input.key, booking })
    }
}

/// Mean log2 brightness per cell of the tone equalizer grid for white `white`; output `gw × gh × 1`.
pub struct ToneCells {
    pub white: f32,
}

impl GpuStage for ToneCells {
    fn name(&self) -> &'static str {
        "tone equalizer cells"
    }
    fn footprint(&self, width: u32, height: u32, _channels: u32) -> u64 {
        let (_, gw, gh) = crate::tone_eq::grid_cells(width as usize, height as usize);
        (gw * gh * 4) as u64
    }
    fn run_cpu(&self, input: &HostImage) -> HostImage {
        let (w, h) = (input.width as usize, input.height as usize);
        let (cell, gw, gh) = crate::tone_eq::grid_cells(w, h);
        let data = crate::tone_eq::cell_means(&input.data, w, h, self.white, cell, gw, gh);
        HostImage { width: gw as u32, height: gh as u32, channels: 1, data }
    }
    fn run_gpu(&self, dev: &GpuDevice, input: &GpuImage) -> Result<GpuImage, GpuError> {
        rgb(input)?;
        let k = kernels()?;
        let (cell, gw, gh) = crate::tone_eq::grid_cells(input.width as usize, input.height as usize);
        let booking = book(dev, gw * gh)?;
        let out = k.buffer(dev, gw * gh);
        let errors_before = pools::gpu_errors();
        let mut enc = Kernels::encoder(dev);
        let p = k.params(dev, &[input.width as f32, input.height as f32, gw as f32, gh as f32, cell as f32, crate::tone_eq::floor_of(self.white)]);
        k.pass(dev, &mut enc, "tone_cells", &p, &[&input.buffer], &out, None, (gw * gh) as u32);
        Kernels::submit(dev, enc, errors_before, "tone equalizer cells")?;
        Ok(GpuImage { buffer: out, width: gw as u32, height: gh as u32, channels: 1, format: pools::GpuFormat::F32, key: input.key, booking })
    }
}

/// Runs `stage` on interleaved RGB `data` (`w × h`) on the card without copying it into a [`HostImage`] first and
/// reads the result back; `None` when the card cannot (the caller takes the reference).
pub fn run_rgb(stage: &dyn GpuStage, data: &[f32], w: usize, h: usize) -> Option<Vec<f32>> {
    if data.len() != w * h * 3 || w == 0 || h == 0 {
        return None;
    }
    let input_bytes = GpuImage::bytes_for(w as u32, h as u32, 3, pools::GpuFormat::F32);
    // the kernels and the upload before the card's turn, the wait for the read back after it (`on_card_staged`): an
    // analysis computed ahead never keeps a slider's render waiting for host work
    crate::gpu_kernels::on_card_staged(
        stage.name(),
        input_bytes + stage.footprint(w as u32, h as u32, 3),
        input_bytes,
        w * h,
        |dev| {
            kernels()?;
            GpuImage::upload_f32(dev, w as u32, h as u32, 3, data, 0)
        },
        |dev, up| {
            let out = {
                let _t = pools::gpu_timing::Span::start(stage.name());
                stage.run_gpu(dev, &up)?
            };
            let values = out.width as usize * out.height as usize * out.channels as usize;
            Ok((pools::read_buffer(dev, &out.buffer, 0, values as u64 * 4, pools::GpuFormat::F32), up, out))
        },
        |dev, (readback, _up, _out)| {
            let _t = pools::gpu_timing::Span::start("read back");
            readback.wait_f32(dev, pools::gpu_stage::PATIENCE)
        },
    )
}

/// Test scene for the analyses (linear RGB around 1).
#[cfg(test)]
pub(crate) fn tests_scene(w: usize, h: usize) -> Vec<f32> {
    tests::scene(w, h, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A smooth scene with edges and noise, linear RGB around `scale`.
    pub(crate) fn scene(w: usize, h: usize, scale: f32) -> Vec<f32> {
        let mut s = 12345u32;
        let mut noise = || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            (s as f32 / u32::MAX as f32) - 0.5
        };
        let mut d = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
                let base = if (u - 0.6).hypot(v - 0.4) < 0.2 { 0.9 } else { 0.05 + 0.4 * u * v };
                for c in 0..3 {
                    d.push(((base * (0.8 + 0.1 * c as f32)) + 0.02 * noise()).max(0.0) * scale);
                }
            }
        }
        d
    }

    fn rel(reference: &[f32], gpu: &[f32]) -> (f64, f64) {
        let range = reference.iter().fold(0f32, |m, v| m.max(v.abs())).max(1e-6) as f64;
        let mut d: Vec<f64> = reference.iter().zip(gpu).map(|(a, b)| (*a as f64 - *b as f64).abs() / range).collect();
        d.sort_by(f64::total_cmp);
        (d[(d.len() - 1) * 99 / 100], d[d.len() - 1])
    }

    fn card() -> bool {
        pools::shared_gpu().is_ok() && KERNELS.for_test(|dev| unsafe { Kernels::new(dev, "image analyses", include_str!("analysis_gpu.wgsl"), &ENTRIES) }).is_some()
    }

    #[test]
    fn shaders_validate_and_translate() {
        crate::gpu_kernels::assert_translates(include_str!("analysis_gpu.wgsl"));
        for e in ENTRIES {
            assert!(include_str!("analysis_gpu.wgsl").contains(&format!("fn {e}(")), "{e}");
        }
    }

    #[test]
    fn fill_map_on_the_card_equals_the_reference() {
        if !card() {
            return;
        }
        for (w, h) in [(301usize, 207usize), (1024, 683)] {
            let data = scene(w, h, 4000.0);
            let stage = FillMap { weights: FillMap::COUNTS };
            let cpu = stage.run_cpu(&HostImage { width: w as u32, height: h as u32, channels: 3, data: data.clone() });
            let gpu = run_rgb(&stage, &data, w, h).expect("GPU run");
            let (p99, max) = rel(&cpu.data, &gpu);
            eprintln!("fill map {w}×{h}: relative p99 {p99:.2e} max {max:.2e}");
            assert!(p99 < 1e-3 && max < 1e-2, "p99 {p99} max {max}");
        }
    }

    #[test]
    fn haze_and_tone_cells_on_the_card_equal_the_reference() {
        if !card() {
            return;
        }
        let (w, h) = (1500usize, 1001usize);
        let data = scene(w, h, 1.0);
        let input = HostImage { width: w as u32, height: h as u32, channels: 3, data: data.clone() };
        let cpu = HazeCells.run_cpu(&input);
        let gpu = run_rgb(&HazeCells, &data, w, h).expect("GPU run");
        let (p99, max) = rel(&cpu.data, &gpu);
        assert!(max < 1e-5, "haze p99 {p99} max {max}");
        let t = ToneCells { white: 1.0 };
        let cpu = t.run_cpu(&input);
        let gpu = run_rgb(&t, &data, w, h).expect("GPU run");
        let (p99, max) = rel(&cpu.data, &gpu);
        assert!(max < 1e-5, "tone p99 {p99} max {max}");
    }
}
