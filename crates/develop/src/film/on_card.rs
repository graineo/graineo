//! The film simulation on an image that stays on the card.
//!
//! The scene of the output stage goes straight into the film chain and the film picture straight into the look chain, all
//! on the shared device: no read back and no upload in between. The steps the processor does after the film chain (colour
//! care, scan levels, below full film intensity the blend with the output without film) run in [`finish`].
//!
//! [`super::develop`] stays the reference and the fallback: every function here returns `None` when the card cannot, and
//! the caller computes as before.

use std::sync::Arc;
use sysdirs::clock::Instant;

use pools::{GpuDevice, GpuFormat, GpuImage};

use super::*;

pub(super) struct Pipes {
    layout: wgpu::BindGroupLayout,
    finish: wgpu::ComputePipeline,
    /// bound when there is no output without film
    dummy: wgpu::Buffer,
}

static PIPES: pools::GpuPath<Pipes> = pools::GpuPath::new("film on the card");

pub(super) fn pipes() -> Option<&'static Pipes> {
    PIPES.get(Pipes::new)
}

impl Pipes {
    fn new(dev: &'static GpuDevice) -> Result<Pipes, pools::NoDevice> {
        let d = &dev.device;
        pools::gpu_device::validated(d, || {
            // SAFETY (loop of `on_card.wgsl`): constant bound `< 8`, step 1.
            let module = unsafe { pools::trusted_shader(d, "film on the card", include_str!("on_card.wgsl")) };
            let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None }, count: None };
            let storage = |read_only| wgpu::BufferBindingType::Storage { read_only };
            let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("film on the card"),
                entries: &[entry(0, wgpu::BufferBindingType::Uniform), entry(1, storage(true)), entry(2, storage(true)), entry(3, storage(false))],
            });
            let pl = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
            let finish = d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some("film finish"), layout: Some(&pl), module: &module, entry_point: Some("finish"), compilation_options: Default::default(), cache: pools::pipeline_cache() });
            let dummy = d.create_buffer(&wgpu::BufferDescriptor { label: Some("film dummy"), size: 16, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false });
            Pipes { layout, finish, dummy }
        })
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    pixels: u32,
    has_base: u32,
    amount: f32,
    levels: u32,
    tune: [f32; 4],
    tune2: [f32; 4],
}

/// May the film of these settings run on an image of `pixels` on the card? Asked before the output stage computes the
/// scene: what is refused only later (too large for the card, shaders of [`finish`] still being built) would compute it
/// twice.
pub fn possible(fs: &FilmSettings, pixels: usize) -> bool {
    // the grain balance (Sigma) smooths the colour noise on the processor first
    fs.is_active()
        && fs.sensor_noise.is_none()
        && pixels > TINY_ON_CPU
        && use_gpu()
        && gpu().is_some_and(|g| pixels <= g.max_pixels())
        && pools::gpu_job_fits(pixels)
        && pipes().is_some()
}

/// The film chain on the scene-linear image `scene` on the card (three floats per pixel, overwritten): sRGB-encoded floats
/// before [`finish`]. As [`super::develop`]; `None`: the card cannot. Done when it returns: only then do the turn, the
/// booked memory and the end of the program ([`pools::ending`]) know that the card is free again.
pub fn develop(scene: GpuImage, fs: &FilmSettings, geo: Geo) -> Option<GpuImage> {
    let (w, h) = (scene.width as usize, scene.height as usize);
    if !possible(fs, w * h) || scene.format != GpuFormat::F32 || scene.channels != 3 {
        return None;
    }
    let dev = pools::shared_gpu().ok()?;
    let (pipe, _) = prepared(fs, geo, w, h, correction(fs).ok()?).ok()?;
    let purpose = pools::card::purpose();
    let t = Instant::now();
    let buffer = with_film_gate(|| {
        run_on_gpu(purpose, w * h, |g| {
            let size = ImageBuf { width: w as u32, height: h as u32, data: Vec::new() };
            let (done, out) = spektrafilm_gpu::wgpu_backend::on_card(scene.buffer.clone(), || pipe.process_resident_borrowed(&size, g).is_some());
            // an empty submission behind the steps of the chain
            let end = dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("film end") }).finish();
            pools::gpu_queue::submit_and_wait(&dev.device, &dev.queue, end, pools::gpu_stage::PATIENCE, "film").ok()?;
            out.filter(|_| done)
        })
        .flatten()
    })?;
    if timing() {
        eprintln!("film: image {w}×{h} on the card in {:.1?}", t.elapsed());
    }
    let booking = dev.ledger.book_anyway(pools::gpu_ledger::Class::Work, buffer.size());
    Some(GpuImage { buffer, width: w as u32, height: h as u32, channels: 3, format: GpuFormat::F32, key: 0, booking: Some(Arc::new(booking)) })
}

/// The steps after the film chain: colour care, scan levels, and the blend with `base` (the output without film, 16 bit) at
/// `amount` of the film. Result: 16-bit sRGB for the look chain.
pub fn finish(film: &GpuImage, fs: &FilmSettings, base: Option<(&GpuImage, f32)>) -> Option<GpuImage> {
    let dev = pools::shared_gpu().ok()?;
    let p = pipes()?;
    if base.is_some_and(|(b, _)| b.format != GpuFormat::U16 || (b.width, b.height) != (film.width, film.height)) {
        return None;
    }
    let (_, _, scan) = resolve(fs).ok()?;
    let t = color_tune::tune_for(&fs.stock, fs.look_datasheet, fs.green_tune, fs.blue_tune);
    let levels = scan::levels(fs, scan);
    let (black, white) = levels.unwrap_or((0.0, 1.0));
    let params = Params {
        pixels: film.pixels() as u32,
        has_base: base.is_some() as u32,
        amount: base.map_or(1.0, |(_, a)| a.clamp(0.0, 1.0)),
        levels: levels.is_some() as u32,
        tune: [t.green_deg, t.blue_gain, t.blue_deg, t.cyan_deg],
        tune2: [t.cyan_gain, t.warm, black, white],
    };
    let _turn = pools::card::turn("film finish")?;
    let out = GpuImage::new(dev, film.width, film.height, 3, GpuFormat::U16, 0).ok()?;
    let uniform = pools::buffer_init(&dev.device, Some("film finish"), bytemuck::bytes_of(&params), wgpu::BufferUsages::UNIFORM);
    let bufs = [&uniform, &film.buffer, base.map_or(&p.dummy, |(b, _)| &b.buffer), &out.buffer];
    let bind = dev.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &p.layout,
        entries: &bufs.iter().enumerate().map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() }).collect::<Vec<_>>(),
    });
    // two pixels per invocation, groups of 256, folded into rows
    let n = film.pixels().div_ceil(2).div_ceil(256) as u32;
    let x = n.clamp(1, 32768);
    let mut enc = dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("film finish") });
    {
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("film finish"), timestamp_writes: None });
        pass.set_pipeline(&p.finish);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(x, n.div_ceil(x), 1);
    }
    pools::gpu_queue::submit(&dev.queue, [enc.finish()], "film finish").is_ok().then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(dev: &GpuDevice, img: &GpuImage) -> Vec<u16> {
        let bytes = img.bytes();
        let rb = dev.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: bytes, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let mut enc = dev.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&img.buffer, 0, &rb, 0, bytes);
        let i = pools::gpu_queue::submit(&dev.queue, [enc.finish()], "test").unwrap();
        pools::gpu_queue::map_read(&dev.device, rb.slice(..), &i, std::time::Duration::from_secs(20), "test").unwrap();
        let v = bytemuck::cast_slice::<u8, u16>(&rb.slice(..).get_mapped_range().unwrap())[..img.pixels() * 3].to_vec();
        v
    }

    /// An image that stays on the card gets the picture of [`super::super::develop`], which reads the same film chain back
    /// and finishes it on the processor: colour care, scan levels and blend. An odd number of pixels (packed two by two).
    #[test]
    fn staying_on_the_card_changes_nothing() {
        let film = |stock: &str| FilmSettings { active: true, stock: stock.into(), ..FilmSettings::default() };
        if data_dir().is_none() || !possible(&film("kodak_portra_400"), 1 << 20) {
            eprintln!("no film data or no card, skipped");
            return;
        }
        let dev = pools::shared_gpu().unwrap();
        let (w, h) = (701usize, 403usize);
        // every hue from dark to bright (the colour care works by hue)
        let data: Vec<f32> = (0..w * h)
            .flat_map(|i| {
                let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
                [0.0, 1.0, 2.0].map(|c: f32| 0.6 * y * y * (1.02 + (std::f32::consts::TAU * (x + c / 3.0)).cos()))
            })
            .collect();
        let geo = Geo::full(w, h);
        let scene = Linear { mono: false, haze: None, toneq: None, fog: None, highlights: None, width: w, height: h, data, detail: None };
        let base = Rgb16 { width: w, height: h, data: (0..w * h * 3).map(|i| (i * 7 % 65536) as u16).collect() };
        let on_card = GpuImage::new(dev, w as u32, h as u32, 3, GpuFormat::U16, 0).unwrap();
        let mut words = vec![0u32; base.data.len().div_ceil(2)];
        bytemuck::cast_slice_mut::<u32, u16>(&mut words)[..base.data.len()].copy_from_slice(&base.data);
        dev.queue.write_buffer(&on_card.buffer, 0, bytemuck::cast_slice(&words));
        // (without the neutral balance where there are scan levels: its cache does not tell them apart, so the value would
        // depend on the other tests)
        let cases = [
            ("tuned negative", film("kodak_portra_400"), 1.0),
            ("sliders, datasheet", FilmSettings { look_datasheet: true, green_tune: 0.8, blue_tune: -0.7, ..film("kodak_ektar_100") }, 1.0),
            ("warm slide, scan levels", FilmSettings { scan_black: 0.03, scan_white: 0.8, auto_balance: false, ..film("kodak_kodachrome_64") }, 1.0),
            ("black and white, blended", film("ilford_hp5_plus"), 0.6),
        ];
        for (name, fs, amount) in cases {
            let mut want = super::super::develop(&scene, &fs, geo).unwrap();
            if amount < 1.0 {
                crate::profile::blend(&mut want, &base, amount);
            }
            let up = GpuImage::upload_f32(dev, w as u32, h as u32, 3, &scene.data, 0).unwrap();
            let got = finish(&develop(up, &fs, geo).unwrap(), &fs, (amount < 1.0).then_some((&on_card, amount))).unwrap();
            let got = read(dev, &got);
            let diff = || want.data.iter().zip(&got).map(|(a, b)| a.abs_diff(*b) as f64 / 257.0);
            let (mean, worst) = (diff().sum::<f64>() / got.len() as f64, diff().fold(0.0, f64::max));
            eprintln!("{name}: mean {mean:.5}, largest {worst:.4} 8-bit levels");
            assert!(mean < 0.01 && worst < 1.0, "{name}: mean {mean}, largest {worst} 8-bit levels");
        }
    }
}
