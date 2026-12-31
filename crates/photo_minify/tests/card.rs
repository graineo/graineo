//! The window's shader against the reference on the processor, and against the scaled export. The backend is chosen as
//! for the other equivalence tests (`WGPU_BACKEND`, `GRAINEO_GPU_EQUIVALENCE`, `GRAINEO_GPU_ALLOW_SOFTWARE`).

use egui::{Color32, ColorImage, Pos2, Rect, TextureId};
use egui_wgpu::wgpu;
use photo_minify::Averaging;

struct Card {
    software: bool,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

fn card() -> Card {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).expect("graphics card");
    let info = adapter.get_info();
    eprintln!("gpu-equivalence adapter: {} ({:?})", info.name, info.backend);
    if let Ok(want) = std::env::var("GRAINEO_GPU_EQUIVALENCE") {
        assert_eq!(format!("{:?}", info.backend).to_lowercase(), want);
    }
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("device");
    Card { software: info.device_type == wgpu::DeviceType::Cpu, device, queue }
}

/// Noise, a slanted hard edge, a fine line grating and a flat bright corner.
fn picture(w: usize, h: usize) -> Vec<[u8; 3]> {
    let mut seed = 7u32;
    (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = (seed >> 24) as f32 / 255.0 * 120.0 - 60.0;
            let base = if x * 5 + y > w * 3 { 190.0 } else { 70.0 };
            match (x < w / 2, y < h / 2) {
                (false, false) => [255; 3],
                (true, false) if x % 5 < 2 => [230, 220, 200],
                (true, false) => [20, 25, 30],
                _ => [(base + noise) as u8, (base + noise * 0.5) as u8, base as u8],
            }
        })
        .collect()
}

/// `picture` (`w`×`h`) drawn into `rect` of a window of `out` pixels by egui's renderer. `float`: as a float photo
/// texture (preserved gamut, HDR), else as an egui texture.
fn drawn(c: &Card, picture: &[[u8; 3]], size: [usize; 2], out: [usize; 2], rect: Rect, averaged: Option<Averaging>, float: bool) -> Vec<[f32; 3]> {
    drawn_times(c, picture, size, out, rect, averaged, float, 1, 1.0).0
}

/// The same, drawn `times` over in one go, and the milliseconds from submitting to the finished pixels.
#[allow(clippy::too_many_arguments)]
fn drawn_times(c: &Card, picture: &[[u8; 3]], [w, h]: [usize; 2], out: [usize; 2], rect: Rect, averaged: Option<Averaging>, float: bool, times: usize, pixels_per_point: f32) -> (Vec<[f32; 3]>, f64) {
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = egui_wgpu::Renderer::new(&c.device, format, egui_wgpu::RendererOptions { dithering: false, ..Default::default() });
    if let Some(a) = averaged {
        renderer.set_averaging(a);
    }
    let id = if float {
        let one = |v: u8| egui_half(v as f32 / 255.0);
        let data: Vec<u8> = picture.iter().flat_map(|p| [one(p[0]), one(p[1]), one(p[2]), egui_half(1.0)]).flat_map(u16::to_le_bytes).collect();
        let size = wgpu::Extent3d { width: w as u32, height: h as u32, depth_or_array_layers: 1 };
        let t = c.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        c.queue.write_texture(t.as_image_copy(), &data, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w as u32 * 8), rows_per_image: None }, size);
        renderer.register_photo_texture(&c.device, &t.create_view(&Default::default()), false, true)
    } else {
        let id = TextureId::Managed(3);
        let bytes: Vec<u8> = picture.iter().flatten().copied().collect();
        renderer.update_texture(&c.device, &c.queue, id, &egui::epaint::ImageDelta::full(ColorImage::from_rgb([w, h], &bytes), egui::TextureOptions::LINEAR));
        id
    };
    let mut mesh = egui::Mesh::with_texture(if averaged.is_some() { photo_minify::averaged(id) } else { id });
    for _ in 0..times {
        mesh.add_rect_with_uv(rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    }
    let jobs = [egui::ClippedPrimitive { clip_rect: Rect::EVERYTHING, primitive: egui::epaint::Primitive::Mesh(mesh) }];
    let screen = egui_wgpu::ScreenDescriptor { size_in_pixels: [out[0] as u32, out[1] as u32], pixels_per_point };
    let size = wgpu::Extent3d { width: out[0] as u32, height: out[1] as u32, depth_or_array_layers: 1 };
    let target = c.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let row = (out[0] * 4).next_multiple_of(256);
    let buffer = c.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (row * out[1]) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
    let mut encoder = c.device.create_command_encoder(&Default::default());
    renderer.update_buffers(&c.device, &c.queue, &mut encoder, &jobs, &screen);
    {
        let view = target.create_view(&Default::default());
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &view, resolve_target: None, depth_slice: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
            ..Default::default()
        });
        renderer.render(&mut pass.forget_lifetime(), &jobs, &screen);
    }
    encoder.copy_texture_to_buffer(target.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row as u32), rows_per_image: None } }, size);
    let start = std::time::Instant::now();
    c.queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    c.device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    let bytes = buffer.slice(..).get_mapped_range().expect("mapped").to_vec();
    ((0..out[0] * out[1]).map(|i| std::array::from_fn(|k| bytes[(i / out[0]) * row + (i % out[0]) * 4 + k] as f32 / 255.0)).collect(), ms)
}

/// f32 (0 … 1) as the bits of a half float.
fn egui_half(v: f32) -> u16 {
    if v < 1.0 / 16384.0 {
        return (v * 16777216.0).round() as u16;
    }
    let bits = v.to_bits();
    ((((bits >> 23) as i32 - 112) << 10) as u32 + ((bits >> 13) & 0x3ff) + ((bits >> 12) & 1)) as u16
}

fn floats(p: &[[u8; 3]]) -> Vec<[f32; 3]> {
    p.iter().map(|p| p.map(|v| v as f32 / 255.0)).collect()
}

/// Root mean square and largest difference, in 8-bit steps.
fn difference(a: &[[f32; 3]], b: &[[f32; 3]]) -> (f32, f32) {
    let d: Vec<f32> = a.iter().flatten().zip(b.iter().flatten()).map(|(a, b)| (a - b).abs() * 255.0).collect();
    ((d.iter().map(|d| d * d).sum::<f32>() / d.len() as f32).sqrt(), d.iter().copied().fold(0.0, f32::max))
}

fn mean(p: &[[f32; 3]]) -> f32 {
    p.iter().flatten().sum::<f32>() / (p.len() * 3) as f32 * 255.0
}

#[test]
fn the_card_reduces_like_the_reference() {
    let c = card();
    let (size, out) = ([1176, 784], [900, 620]);
    let p = picture(size[0], size[1]);
    // widths on screen from just below 1:1 to 1:7, also between pixels
    for (width, x, y) in [(1160.0, 0.0, 0.0), (890.0, 3.0, 5.0), (735.3, 10.4, 7.7), (369.0, 20.0, 9.5), (160.6, 2.3, 3.1)] {
        let rect = [x, y, width, width * 784.0 / 1176.0];
        for averaging in [Averaging::Sharp, Averaging::Quick] {
            let want = photo_minify::reduced(&floats(&p), size, out, rect, averaging);
            for float in [false, true] {
                let got = drawn(&c, &p, size, out, Rect::from_min_size(Pos2::new(x, y), egui::vec2(rect[2], rect[3])), Some(averaging), float);
                let (rms, max) = difference(&got, &want);
                eprintln!("{averaging:?} width {width} float {float}: rms {rms:.3} max {max:.2} mean {:+.3}", mean(&got) - mean(&want));
                assert!(rms < 0.4 && max < 2.5, "{averaging:?}, width {width}, float {float}: rms {rms}, max {max}");
            }
        }
    }
}

#[test]
fn a_reduced_photo_looks_like_the_scaled_export() {
    let c = card();
    let (size, out) = ([1176, 784], [369, 246]);
    let p = picture(size[0], size[1]);
    let img = develop::Rgb16 { width: size[0], height: size[1], data: p.iter().flatten().map(|v| *v as u16 * 257).collect() };
    let export = develop::resize::resize_cpu(&img, out[0], out[1], develop::resize::ResizeFilter::Balanced);
    let export: Vec<[f32; 3]> = export.data.chunks_exact(3).map(|p| [p[0], p[1], p[2]].map(|v| v as f32 / 65535.0)).collect();
    let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(369.0, 246.0));
    let against = |a: Option<Averaging>| difference(&drawn(&c, &p, size, out, rect, a, false), &export).0;
    let (sharp, quick, plain) = (against(Some(Averaging::Sharp)), against(Some(Averaging::Quick)), against(None));
    eprintln!("against the export: sharp {sharp:.2}, quick {quick:.2}, plain lookup {plain:.2}");
    assert!(sharp < 0.6 && quick < 12.0 && plain > 25.0, "sharp {sharp}, quick {quick}, plain {plain}");
}

#[test]
fn full_size_and_enlarged_stay_as_they_were() {
    let c = card();
    let size = [200, 140];
    let p = picture(size[0], size[1]);
    for scale in [1.0, 1.5, 3.0] {
        let rect = Rect::from_min_size(Pos2::new(1.0, 2.0), egui::vec2(200.0, 140.0) * scale);
        let b = drawn(&c, &p, size, [620, 440], rect, None, false);
        for averaging in [Averaging::Sharp, Averaging::Quick] {
            let a = drawn(&c, &p, size, [620, 440], rect, Some(averaging), false);
            let (_, max) = difference(&a, &b);
            assert!(max <= 1.01, "{averaging:?}, scale {scale}: {max}");
        }
    }
}

/// A stored preview at its own resolution shows its own pixels, unmixed, whatever the scaling of the display and
/// wherever the view was dragged to.
#[test]
fn a_preview_at_its_own_resolution_shows_its_own_pixels() {
    let c = card();
    let ([w, h], out) = ([201, 134], [260, 190]);
    let p = picture(w, h);
    let size = egui::vec2(w as f32, h as f32);
    for ppp in [1.0, 1.25, 1.5, 2.0] {
        // the photo behind the preview is 3:2 to the fraction, the view lies between the pixels
        for (x, y, height) in [(20.3, 17.6, 134.0), (31.5, 24.5, 133.6), (12.0, 9.8, 134.4)] {
            let rect = Rect::from_min_size(Pos2::new(x / ppp, y / ppp), egui::vec2(size.x, height) / ppp);
            let on = photo_minify::on_pixels(rect, size, ppp);
            let (left, top) = ((on.min.x * ppp).round() as usize, (on.min.y * ppp).round() as usize);
            assert!((on.center() - rect.center()).abs().max_elem() * ppp <= 0.501, "{rect:?} {on:?}");
            let compare = |rect: Rect, averaging| {
                let got = drawn_times(&c, &p, [w, h], out, rect, Some(averaging), false, 1, ppp).0;
                let seen: Vec<[f32; 3]> = (0..w * h).map(|i| got[(top + i / w) * out[0] + left + i % w]).collect();
                difference(&seen, &floats(&p)).1
            };
            for averaging in [Averaging::Sharp, Averaging::Quick] {
                let (before, after) = (compare(rect, averaging), compare(on, averaging));
                eprintln!("{averaging:?} scale {ppp} at {x},{y}: largest difference {before:.1} before, {after:.1} on pixels");
                assert!(after < 1.01 && before > 20.0, "{averaging:?} {ppp} {x},{y}: {before} {after}");
            }
        }
    }
    // reduced or enlarged: nothing to line up
    let rect = Rect::from_min_size(Pos2::new(3.3, 4.4), size * 0.8);
    assert_eq!(photo_minify::on_pixels(rect, size, 1.0), rect);
}

#[test]
fn ids_are_marked_once_and_reach_their_texture() {
    for id in [TextureId::Managed(5), TextureId::User(5)] {
        let a = photo_minify::averaged(id);
        assert_ne!(a, id);
        assert_eq!(photo_minify::averaged(a), a);
    }
    assert_ne!(photo_minify::averaged(TextureId::Managed(5)), photo_minify::averaged(TextureId::User(5)));
}

/// Time of one frame's photo on this card: `cargo test --release -p photo_minify --test card speed -- --ignored --nocapture`.
#[test]
#[ignore = "measurement"]
fn speed() {
    let c = card();
    let times = 8;
    for (size, widths) in [([2352, 1568], vec![738usize, 1138, 1476, 2100]), ([4704, 3136], vec![2000, 2800, 4200]), ([8192, 5464], vec![2800, 3400])] {
        let p = picture(size[0], size[1]);
        if c.software && size[0] > 2352 {
            continue;
        }
        for w in widths {
            let out = [w, w * size[1] / size[0]];
            let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(out[0] as f32, out[1] as f32));
            for float in [false, true] {
                let ms = |averaged: Option<Averaging>, n: usize| (0..3).map(|_| drawn_times(&c, &p, size, out, rect, averaged, float, n, 1.0).1).fold(f64::MAX, f64::min);
                let one = |averaged: Option<Averaging>| (ms(averaged, times + 1) - ms(averaged, 1)) / times as f64;
                eprintln!("{}x{} -> {w} px, float {float}: sharp {:.2} ms, quick {:.2} ms, plain lookup {:.2} ms", size[0], size[1], one(Some(Averaging::Sharp)), one(Some(Averaging::Quick)), one(None));
            }
        }
    }
}
