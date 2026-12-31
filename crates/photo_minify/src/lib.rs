//! Photos drawn smaller than their texture look like an export scaled to the same size.
//!
//! The textures have no mipmaps, and the plain bilinear lookup reads four texels per screen pixel: below 1:1 it skips
//! texels, so grain, noise and fine structures came out up to twice as strong and harsher than in the scaled export.
//! [`averaged`] draws the same texture with a resampling kernel that grows with the reduction, computed on the card
//! while the photo is drawn (`sample_averaged` in `third_party/egui-wgpu/src/egui.wgsl`). So there is no reduced copy
//! that could be out of date, need memory or lag behind: every render, zoom step, rotation and HDR version is right in
//! the frame that shows it, colour proof and display profile apply as ever, and an idle window computes nothing.
//!
//! The kernel is Catmull-Rom on the encoded values, one of the export's own filters (`develop::resize`, "Balanced");
//! between 1:1 and 1:1.25 it fades in from the bilinear tent, so zooming shows no step. At 1:1 and enlarged the lookup is
//! bilinear as before. Weak cards average the plain area instead ([`suited_to`]). [`reduced`] is the same computation on the processor, the reference of the tests.
//!
//! Used for pictures of a photo in the viewers, not for overlays (clipping, masks) and not for grid tiles.

pub use egui_wgpu::Averaging;

/// The kernel a window's card can afford in every frame: strong ones (discrete cards, Apple) the sharp one, processor
/// graphics, browsers and software rendering the quick one (software: 45 to 70 ms per frame against 5 to 20).
pub fn suited_to(card: &egui_wgpu::wgpu::AdapterInfo) -> Averaging {
    use egui_wgpu::wgpu::DeviceType;
    const APPLE: u32 = 0x106b;
    match card.device_type {
        DeviceType::DiscreteGpu => Averaging::Sharp,
        DeviceType::IntegratedGpu if card.vendor == APPLE || card.name.starts_with("Apple") => Averaging::Sharp,
        _ => Averaging::Quick,
    }
}

/// The texture `id`, averaged where it is drawn smaller than it is.
pub fn averaged(id: egui::TextureId) -> egui::TextureId {
    egui_wgpu::averaged(id)
}

/// Where to draw a finished picture of `size` pixels that lies in `rect` (points) at its own resolution: exactly its
/// pixels, on whole pixels of the screen, so none of them is mixed with its neighbours (`rect` is moved by half a pixel
/// at most). At any other size there is nothing to line up and `rect` stays as it is.
pub fn on_pixels(rect: egui::Rect, size: egui::Vec2, pixels_per_point: f32) -> egui::Rect {
    // (the shape of a preview is rounded to whole pixels: up to one pixel more or less is still its own resolution)
    let off = rect.size() * pixels_per_point - size;
    if off.x.abs() >= 1.0 || off.y.abs() >= 1.0 {
        return rect;
    }
    let min = ((rect.center().to_vec2() * pixels_per_point - size * 0.5).round() / pixels_per_point).to_pos2();
    egui::Rect::from_min_size(min, size / pixels_per_point)
}

/// Kernel at distance `d` (texels) for `ratio` texels per screen pixel.
fn kernel(d: f32, ratio: f32, averaging: Averaging) -> f32 {
    if averaging == Averaging::Quick {
        return ((ratio + 1.0) / 2.0 - d.abs()).clamp(0.0, 1.0);
    }
    let x = d.abs() / ratio;
    let t = ((ratio - 1.0) / 0.25).clamp(0.0, 1.0);
    let sharp = t * t * (3.0 - 2.0 * t);
    let cubic = match x {
        x if x < 1.0 => (1.5 * x - 2.5) * x * x + 1.0,
        x if x < 2.0 => ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0,
        _ => 0.0,
    };
    (1.0 - sharp) * (1.0 - x).max(0.0) + sharp * cubic
}

/// Texels (clamped to the edge) and weights of the screen pixel whose centre lies at `at` (texels, from the edge).
fn weights(at: f32, ratio: f32, size: usize, averaging: Averaging) -> Vec<(usize, f32)> {
    let (c, r) = (at - 0.5, ratio.max(1.0));
    let range = (c - 2.0 * r).floor() as i64..=(c + 2.0 * r).ceil() as i64;
    let w: Vec<(usize, f32)> = range.map(|i| (i.clamp(0, size as i64 - 1) as usize, kernel(i as f32 - c, r, averaging))).collect();
    let sum: f32 = w.iter().map(|w| w.1).sum();
    w.into_iter().map(|(i, v)| (i, v / sum)).collect()
}

/// `src` (`w`×`h`, encoded RGB) as `ow`×`oh` screen pixels show it when it covers `rect` (x, y, width, height in screen
/// pixels, may lie between pixels); black outside.
pub fn reduced(src: &[[f32; 3]], [w, h]: [usize; 2], [ow, oh]: [usize; 2], rect: [f32; 4], averaging: Averaging) -> Vec<[f32; 3]> {
    let (rx, ry) = (w as f32 / rect[2], h as f32 / rect[3]);
    let column: Vec<_> = (0..ow).map(|x| weights((x as f32 + 0.5 - rect[0]) * rx, rx, w, averaging)).collect();
    let mut out = Vec::with_capacity(ow * oh);
    for y in 0..oh {
        let rows = weights((y as f32 + 0.5 - rect[1]) * ry, ry, h, averaging);
        for (x, columns) in column.iter().enumerate() {
            let (px, py) = (x as f32 + 0.5 - rect[0], y as f32 + 0.5 - rect[1]);
            let mut p = [0.0; 3];
            if px >= 0.0 && py >= 0.0 && px < rect[2] && py < rect[3] {
                for &(j, wy) in &rows {
                    for &(i, wx) in columns {
                        for (c, p) in p.iter_mut().enumerate() {
                            *p += src[j * w + i][c] * wx * wy;
                        }
                    }
                }
            }
            out.push(p.map(|v| v.clamp(0.0, 1.0)));
        }
    }
    out
}
