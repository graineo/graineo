//! The own noise reduction of the Sigma preview ([`crate::denoise::denoise_scaled`]) on the card, as one
//! [`pools::GpuStage`] (`denoise_gpu.wgsl`): bilateral base, edge-guided recursive averaging in both directions,
//! luminance diffusion and the detail quotient, all on the resident image; one upload, one read back.
//!
//! It makes the first picture of a high-ISO Merrill photo (and every first picture on the reference way) wait less;
//! the processor function stays the reference and the fallback (`GRAINEO_ANALYSIS_GPU=0`).

use pools::{GpuDevice, GpuError, GpuImage, GpuStage, HostImage};

use crate::denoise::Prepared;
use crate::gpu_kernels::Kernels;

const ENTRIES: [&str; 11] = ["dn_scale", "dn_block_means", "dn_radii", "dn_bilateral", "dn_median", "dn_edges", "dn_factors", "dn_lines", "dn_luma", "dn_diffuse", "dn_combine"];

static KERNELS: pools::GpuPath<Kernels> = pools::GpuPath::new("preview noise reduction");

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub(crate) static WARM: pools::Warm = pools::Warm { label: "preview noise reduction", formats: &[pools::WarmFormat::Any], run: || { let _ = kernels(); } };

fn build(dev: &'static GpuDevice) -> Result<Kernels, pools::NoDevice> {
    // SAFETY: every loop of denoise_gpu.wgsl is bounded by a parameter (window, line length, block, scale) and steps
    // forward by 1 or 2.
    unsafe { Kernels::new(dev, "preview noise reduction", include_str!("denoise_gpu.wgsl"), &ENTRIES) }
}

fn kernels() -> Result<&'static Kernels, GpuError> {
    crate::analysis_gpu::kernels()?; // the common switch GRAINEO_ANALYSIS_GPU=0
    KERNELS.get(build).ok_or(GpuError::Unavailable)
}

/// Bilateral output pixels per submit (window up to 19 × 19 at preview size; far below the Windows watchdog).
const BAND_PIXELS: usize = 1 << 20;

/// [`crate::denoise::denoise_scaled`] with its parameters resolved ([`Prepared`]).
pub struct PreviewDenoise {
    pub p: Prepared,
}

impl GpuStage for PreviewDenoise {
    fn name(&self) -> &'static str {
        "preview noise reduction"
    }
    fn footprint(&self, width: u32, height: u32, _channels: u32) -> u64 {
        // t, base, row pass, median, output (3 ch each), factors, normaliser, l, l_ad (1 ch)
        width as u64 * height as u64 * 4 * (5 * 3 + 5)
    }
    fn run_cpu(&self, input: &HostImage) -> HostImage {
        let mut data = input.data.clone();
        self.p.run(&mut data, input.width as usize, input.height as usize);
        HostImage { data, ..*input }
    }
    fn run_gpu(&self, dev: &GpuDevice, input: &GpuImage) -> Result<GpuImage, GpuError> {
        if input.format != pools::GpuFormat::F32 || input.channels != 3 {
            return Err(GpuError::Unavailable);
        }
        let k = kernels()?;
        let p = &self.p;
        let (w, h) = (input.width as usize, input.height as usize);
        let n = w * h;
        let errors_before = pools::gpu_errors();
        let mut keep = Vec::new();
        let mut par = |v: &[f32]| {
            let b = k.params(dev, v);
            keep.push(b.clone());
            b
        };
        let sg = p.sat_gain;
        let t = k.buffer(dev, n * 3);
        let mut enc = Kernels::encoder(dev);
        k.pass(dev, &mut enc, "dn_scale", &par(&[n as f32, sg[0], sg[1], sg[2]]), &[&input.buffer], &t, None, n as u32);
        // window radius per block
        let block = p.block();
        let (bw, bh) = (w.div_ceil(block), h.div_ceil(block));
        let means = k.buffer(dev, bw * bh);
        k.pass(dev, &mut enc, "dn_block_means", &par(&[w as f32, h as f32, block as f32, bw as f32, bh as f32]), &[&t], &means, None, (bw * bh) as u32);
        let radii = k.buffer(dev, bw * bh);
        let tb = p.radius_table().map(f32::from);
        k.pass(dev, &mut enc, "dn_radii", &par(&[bw as f32, bh as f32, tb[0], tb[1], tb[2], tb[3], tb[4], p.scale as f32]), &[&means], &radii, None, (bw * bh) as u32);
        Kernels::submit(dev, enc, errors_before, "preview noise reduction")?;
        // bilateral base in bands of rows
        let bil = k.buffer(dev, n * 3);
        let rows = (BAND_PIXELS / w.max(1)).clamp(1, h);
        let nm_rows = p.noise_model();
        let nm = nm_rows.as_flattened();
        for first in (0..h).step_by(rows) {
            let r = rows.min(h - first);
            let mut v = vec![w as f32, h as f32, block as f32, bw as f32, p.noise_scaling(), p.alpha(), first as f32, r as f32];
            v.extend_from_slice(nm);
            let mut enc = Kernels::encoder(dev);
            k.pass(dev, &mut enc, "dn_bilateral", &par(&v), &[&t, &radii], &bil, None, (w * r) as u32);
            Kernels::submit(dev, enc, errors_before, "preview noise reduction")?;
        }
        let mut enc = Kernels::encoder(dev);
        // recursion factors from the edges
        let med = k.buffer(dev, n * 3);
        k.pass(dev, &mut enc, "dn_median", &par(&[w as f32, h as f32, p.lin_shift]), &[&t], &med, None, n as u32);
        let e = k.buffer(dev, n);
        k.pass(dev, &mut enc, "dn_edges", &par(&[w as f32, h as f32, nm[0], nm[1], nm[2], nm[3], nm[4], nm[5]]), &[&med], &e, None, n as u32);
        let a = k.buffer(dev, n);
        k.pass(dev, &mut enc, "dn_factors", &par(&[w as f32, h as f32, p.edge().0, p.edge().1, p.edge().2, p.scale as f32]), &[&e], &a, None, n as u32);
        // recursive averaging: rows, then columns (the median buffer is free again and takes the rows' result)
        let norm = e; // the edge strength is no longer needed: normaliser of the line pass
        k.pass(dev, &mut enc, "dn_lines", &par(&[w as f32, h as f32, 1.0, w as f32]), &[&bil, &a], &med, Some(&norm), h as u32);
        let base = bil; // the bilateral result is no longer needed
        k.pass(dev, &mut enc, "dn_lines", &par(&[h as f32, w as f32, w as f32, 1.0]), &[&med, &a], &base, Some(&norm), w as u32);
        // luminance detail
        let l = k.buffer(dev, n);
        let wl = p.wl;
        k.pass(dev, &mut enc, "dn_luma", &par(&[n as f32, wl[0], wl[1], wl[2]]), &[&t], &l, None, n as u32);
        let l1 = a; // the factors are no longer needed
        k.pass(dev, &mut enc, "dn_diffuse", &par(&[w as f32, h as f32, 1.0, p.inm[0], p.inm[1], p.inm[2]]), &[&l], &l1, None, n as u32);
        k.pass(dev, &mut enc, "dn_diffuse", &par(&[w as f32, h as f32, 2.0, 0.0, 0.0, 0.0]), &[&l1], &l, None, n as u32);
        let out = GpuImage::new(dev, input.width, input.height, 3, pools::GpuFormat::F32, input.key)?;
        k.pass(dev, &mut enc, "dn_combine", &par(&[n as f32, wl[0], wl[1], wl[2], p.eps, p.residual().0, p.residual().1, p.residual().2, sg[0], sg[1], sg[2]]), &[&base, &t, &l], &out.buffer, None, n as u32);
        Kernels::submit(dev, enc, errors_before, "preview noise reduction")?;
        drop(keep);
        Ok(out)
    }
}

/// [`crate::denoise::denoise_scaled`] on the card when it can, else on the processor.
pub fn denoise_scaled(lin: &mut crate::Linear, cal: &crate::Calibration, sliders: crate::denoise::DenoiseSliders, factor: usize) {
    let Some(p) = Prepared::new(cal, sliders, factor) else { return };
    let (w, h) = (lin.width, lin.height);
    let stage = PreviewDenoise { p };
    if w >= 3 && h >= 3 {
        let input_bytes = GpuImage::bytes_for(w as u32, h as u32, 3, pools::GpuFormat::F32);
        let done = pools::compute_path::on_card(pools::Stage::SigmaNoise, || crate::gpu_kernels::on_card(stage.name(), input_bytes + stage.footprint(w as u32, h as u32, 3), input_bytes, w * h, |dev| {
            let up = GpuImage::upload_f32(dev, w as u32, h as u32, 3, &lin.data, 0)?;
            let out = {
                let _t = pools::gpu_timing::Span::start("preview noise reduction");
                stage.run_gpu(dev, &up)?
            };
            crate::gpu_kernels::read_f32(dev, &out.buffer, w * h * 3)
        }));
        if let Some(data) = done {
            lin.data = data;
            return;
        }
    }
    let _step = pools::compute_path::on_processor(pools::Stage::SigmaNoise, None);
    let _t = pools::gpu_timing::Span::start("preview noise reduction (processor)");
    stage.p.run(&mut lin.data, w, h);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_validates_and_translates() {
        crate::gpu_kernels::assert_translates(include_str!("denoise_gpu.wgsl"));
        for e in ENTRIES {
            assert!(include_str!("denoise_gpu.wgsl").contains(&format!("fn {e}(")), "{e}");
        }
    }

    /// A noisy scene in the units of the own pipeline (white ≈ 1 after sat · gain scaling).
    fn noisy(w: usize, h: usize) -> Vec<f32> {
        crate::analysis_gpu::tests_scene(w, h).iter().enumerate().map(|(i, v)| (v + 0.03 * (((i * 2654435761) % 1000) as f32 / 1000.0 - 0.5)).max(0.0)).collect()
    }

    #[test]
    fn preview_noise_reduction_on_the_card_equals_the_reference() {
        if pools::shared_gpu().is_err() || KERNELS.for_test(build).is_none() {
            return;
        }
        for (iso, factor) in [(1600.0, 2usize), (400.0, 1), (6400.0, 3)] {
            let p = Prepared::synthetic(iso, factor);
            let (w, h) = (640usize, 427usize);
            let input = HostImage { width: w as u32, height: h as u32, channels: 3, data: noisy(w, h) };
            let stage = PreviewDenoise { p };
            let cpu = stage.run_cpu(&input);
            let gpu = pools::gpu_stage::run_on_card(&stage, &input).expect("GPU run");
            let d = pools::gpu_stage::compare(&cpu, &gpu).unwrap();
            eprintln!("iso {iso} factor {factor}: {d:?}");
            // values around 0 … 1: a thousandth is far below one 8-bit step
            assert!(d.p99 < 1e-3 && d.max < 2e-2, "{d:?}");
        }
    }
}
