//! The fog on the card (`fog_medium.wgsl`) against the processor (`develop::fog::shade`): a synthetic picture with a
//! depth raster, a sky, lamps and banks, through the same library the output kernels use, with and without banks,
//! with and without depth, with glow and ground fog. The card must be there (skipped otherwise); a shader that does
//! not build fails. Run it on Metal and on lavapipe (`scripts/gpu-equivalence.sh`).
//!
//! The values differ by the card's `exp`/`exp2`/`log2`: the limit is a relative 2e-3 on the fogged value.

use develop::atmosphere::Atmosphere;
use develop::fog::{self, FogField, FogPx, Input, Place, SkyMask, Space};

const KERNEL: &str = r#"
@group(0) @binding(0) var<storage, read> fg: array<f32>;
@group(0) @binding(1) var<storage, read> src: array<f32>;
@group(0) @binding(2) var<storage, read_write> dst: array<f32>;
@group(0) @binding(3) var<storage, read> info: array<u32>;
fn fgv(i: u32) -> f32 { return fg[i]; }
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) g: vec3<u32>) {
    let w = info[0];
    let n = w * info[1];
    if (g.x >= n) { return; }
    let rgb = vec3<f32>(src[3u * g.x], src[3u * g.x + 1u], src[3u * g.x + 2u]);
    let fl = vec3<f32>(fgv(21u), fgv(22u), fgv(23u));
    let o = fog_shade(0u, rgb, max(dot(fl, rgb), 0.0), f32(g.x % w), f32(g.x / w));
    dst[3u * g.x] = o.x;
    dst[3u * g.x + 1u] = o.y;
    dst[3u * g.x + 2u] = o.z;
}
"#;

const LUM: [f32; 3] = [0.2126, 0.7152, 0.0722];

fn scene(w: usize, h: usize) -> Vec<f32> {
    let mut d = vec![0f32; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let mut p = if y < h / 3 { [0.5, 0.65, 1.0] } else { [0.05 + 0.2 * (((x * 7 + y * 3) % 17) as f32 / 17.0); 3] };
            // a lamp
            if (40..44).contains(&x) && (80..84).contains(&y) {
                p = [4.0, 3.0, 1.5];
            }
            d[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&p);
        }
    }
    d
}

fn run_card(pack: &[f32], src: &[f32], w: usize, h: usize) -> Option<Vec<f32>> {
    if !develop::quattro_hi::gpu::available_for_test() {
        return None;
    }
    let dev = pools::shared_gpu().ok()?;
    let src_text = format!("{KERNEL}\n{}", fog::GPU_WGSL);
    let module = dev.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("fog test"), source: wgpu::ShaderSource::Wgsl(src_text.into()) });
    let pipeline = dev.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("fog test"),
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let s = wgpu::BufferUsages::STORAGE;
    let fg = pools::buffer_init(&dev.device, Some("fg"), bytemuck::cast_slice(pack), s);
    let sb = pools::buffer_init(&dev.device, Some("src"), bytemuck::cast_slice(src), s);
    let info = pools::buffer_init(&dev.device, Some("info"), bytemuck::cast_slice(&[w as u32, h as u32]), s);
    let bytes = (w * h * 3 * 4) as u64;
    let dst = dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some("dst"), size: bytes, usage: s | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
    let layout = pipeline.get_bind_group_layout(0);
    let bind = dev.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: fg.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: sb.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: dst.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: info.as_entire_binding() },
        ],
    });
    let mut enc = dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    {
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(((w * h) as u32).div_ceil(64), 1, 1);
    }
    dev.queue.submit([enc.finish()]);
    pools::read_buffer(&dev, &dst, 0, bytes, pools::GpuFormat::F32).wait_f32(&dev, pools::gpu_stage::PATIENCE).ok()
}

#[test]
fn the_fog_on_the_card_equals_the_processor() {
    let (w, h) = (192usize, 128usize);
    let data = scene(w, h);
    // depth: near at the bottom, far at the top; a sky mask for the top third
    let depth = masks::DepthData { width: 48, height: 32, data: (0..48 * 32).map(|i| (65535.0 * (i / 48) as f32 / 31.0) as u16).collect() };
    let sky = SkyMask { width: 24, height: 16, data: (0..24 * 16).map(|i| if i / 24 < 5 { 1.0 } else { 0.0 }).collect() };
    let field = FogField::build(Input { data: &data, width: w, height: h, lum: LUM }, Some(&depth), Some(&sky));
    let veil = FogField::build(Input { data: &data, width: w, height: h, lum: LUM }, None, None);
    let cases: Vec<(&str, &FogField, Atmosphere)> = vec![
        ("depth, no banks", &field, Atmosphere { amount: 0.7, variation: 0.0, ..Default::default() }),
        ("depth, banks, glow", &field, Atmosphere { amount: 0.9, variation: 0.8, glow: 1.0, seed: 77, ..Default::default() }),
        ("depth, ground fog", &field, Atmosphere { amount: 0.6, ground: 0.8, variation: 0.3, ..Default::default() }),
        ("veil", &veil, Atmosphere { amount: 0.8, depth: false, variation: 0.0, ..Default::default() }),
    ];
    let mut ran = false;
    for (name, f, a) in cases {
        // a crop of the picture at its place, as the output kernels of a region do
        let place = Place::whole(w, h);
        let p = FogPx::new(&a, f, &Space::srgb(), place);
        let mut cpu = data.clone();
        fog::apply(&mut cpu, w, LUM, f, &p);
        let Some(card) = run_card(&fog::pack(f, &p), &data, w, h) else {
            eprintln!("no graphics card, skipped");
            return;
        };
        ran = true;
        let (mut worst, mut mean) = (0f32, 0f64);
        for (c, g) in cpu.iter().zip(&card) {
            let d = (c - g).abs() / c.abs().max(0.05);
            worst = worst.max(d);
            mean += f64::from(d);
        }
        mean /= cpu.len() as f64;
        eprintln!("{name}: worst relative difference {worst:.5}, mean {mean:.6}");
        assert!(worst < 2e-3, "{name}: card and processor differ by {worst}");
        // the fog must have changed the picture, or the test compares two copies of the input
        let moved = cpu.iter().zip(&data).filter(|(c, d)| (**c - **d).abs() > 1e-3).count();
        assert!(moved > cpu.len() / 4, "{name}: the fog changed hardly anything ({moved})");
    }
    assert!(ran);
}
