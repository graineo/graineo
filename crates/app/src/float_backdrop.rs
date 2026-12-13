//! Blur behind floating surfaces (1.7): floating fields, the info bar in the photo and the mini equalizer lie on
//! [`lr::PANEL_FLOAT`] over a strongly blurred copy of the photo below them, as the design's `backdrop-filter: blur`.
//!
//! egui cannot blur what lies below a shape. Instead the app keeps a small blurred copy of the photo shown (long edge
//! [`BLUR_EDGE`] px, made off the frame from the finished preview whenever a new preview arrives, see [`request`]) and
//! paints the part under a surface stretched with the same mapping as the photo itself (zoom, pan, rotation, crop and
//! perspective: [`Mapping`], set by the viewer every frame). Over areas without photo only the surface shows (the plain
//! panel colour, so the text of a panel or field below never shines through); the photo's alpha fades out across its
//! edge ([`FADE`]). Per frame only a small mesh is built (no new blur), so zooming and
//! panning cost nothing beyond it.
//!
//! The surface's own opacity follows the backdrop (1.9): the darkest and brightest tone of the blurred copy under it
//! decide how dense the panel colour must be for its text to keep WCAG contrast ([`lr::panel_float_alpha_over`],
//! at least [`lr::PANEL_FLOAT_MIN_ALPHA`]), smoothed in time so it never flickers while zooming or panning.
//!
//! Surfaces drawn before the viewer (fields of the right panel) reserve a shape slot ([`reserve`]) that [`flush`]
//! fills once the viewer has placed the photo, so the blur never lags a frame behind a zoom or pan.

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use eframe::egui;
use egui::{Color32, Pos2, Rect};

use crate::lr;

/// Long edge of the blurred copy (px). At a fitted photo of ~1100 pt one texel is ~3.4 pt, so [`BLUR_SIGMA`] gives a
/// blur of ~14 pt like the design.
pub const BLUR_EDGE: usize = 320;
/// Standard deviation of the blur in texels (three box passes).
pub const BLUR_SIGMA: f32 = 4.0;
/// Width of the soft edge where the photo ends under a surface (points).
pub const FADE: f32 = 16.0;

/// How the photo lies on the screen this frame.
#[derive(Clone, Copy, Debug)]
pub struct Mapping {
    /// photo (entry index) the mapping belongs to
    pub index: usize,
    /// the frame of the photo (crop, rotation, perspective) and its source size in pixels
    pub frame: develop::geometry::Frame,
    pub full: [f32; 2],
    /// the whole photo on the screen (zoomed larger than the view)
    pub photo: Rect,
    /// its visible part (photo ∩ image area)
    pub visible: Rect,
}

struct Blurred {
    index: usize,
    generation: u64,
    image: Option<egui::ColorImage>,
}

#[derive(Default)]
struct Local {
    mapping: Option<Mapping>,
    texture: Option<(usize, egui::TextureHandle)>,
    /// CPU copy of the blurred texture (size, pixels) for measuring the backdrop under a surface
    pixels: Option<([usize; 2], Vec<Color32>)>,
    /// opacity of every surface of the last frame and of this one (rectangle, opacity), for the smoothing in time
    alpha_prev: Vec<(Rect, f32)>,
    alpha_now: Vec<(Rect, f32)>,
    /// start of the last frame (smoothing step)
    frame_at: Option<sysdirs::clock::Instant>,
    frame_dt: f32,
    /// reserved slots: layer, shape index, rectangle, corner radius
    slots: Vec<(egui::LayerId, egui::layers::ShapeIdx, Rect, f32, f32)>,
    /// surfaces painted right away this frame and their time (µs), for the measurement log
    paint_us: f32,
    paint_n: usize,
}

thread_local!(static LOCAL: RefCell<Local> = RefCell::new(Local::default()));

/// Job for the blur: photo, generation, width, height, RGB.
type Job = (usize, u64, usize, usize, Arc<Vec<u8>>);
static JOB: Mutex<Option<Job>> = Mutex::new(None);
static DONE: Mutex<Option<Blurred>> = Mutex::new(None);
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// A blur is queued or running: it takes the newest job until none is left (one at a time).
static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Duration of the last blur in microseconds (measurement, `GRAINEO_LOG`).
pub static LAST_BLUR_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A new preview of photo `index` is on screen: make its blurred copy (off the frame: natively a thread, in the browser
/// after the frame; a newer request replaces one still waiting).
pub fn request(ctx: &egui::Context, index: usize, width: usize, height: usize, rgb: Arc<Vec<u8>>) {
    if width == 0 || height == 0 || rgb.len() < width * height * 3 {
        return;
    }
    let generation = GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    *JOB.lock().unwrap_or_else(|e| e.into_inner()) = Some((index, generation, width, height, rgb));
    if RUNNING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let ctx = ctx.clone();
    sysdirs::thread::background("float-blur", move || loop {
        let job = JOB.lock().unwrap_or_else(|e| e.into_inner()).take();
        let Some((index, generation, w, h, px)) = job else {
            RUNNING.store(false, std::sync::atomic::Ordering::Release);
            // a request between the last look and the flag: take it too
            if JOB.lock().unwrap_or_else(|e| e.into_inner()).is_some() && !RUNNING.swap(true, std::sync::atomic::Ordering::AcqRel) {
                continue;
            }
            return;
        };
        let t = sysdirs::clock::Instant::now();
        let image = blurred(w, h, &px);
        LAST_BLUR_US.store(t.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        *DONE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Blurred { index, generation, image: Some(image) });
        ctx.request_repaint();
    });
}

/// The blurred copy of `rgb` (`w` × `h`): box-averaged down to [`BLUR_EDGE`], then three box passes per axis.
pub fn blurred(w: usize, h: usize, rgb: &[u8]) -> egui::ColorImage {
    let scale = (w.max(h) as f32 / BLUR_EDGE as f32).max(1.0);
    let (bw, bh) = (((w as f32 / scale).round() as usize).max(1), ((h as f32 / scale).round() as usize).max(1));
    // area average: every target texel takes the mean of its block of source pixels (sampled with a stride on large
    // blocks, plenty for a picture that is blurred anyway)
    let mut img = vec![[0f32; 3]; bw * bh];
    for (ty, row) in img.chunks_mut(bw).enumerate() {
        let y0 = ty * h / bh;
        let y1 = ((ty + 1) * h / bh).max(y0 + 1).min(h);
        let sy = ((y1 - y0) / 4).max(1);
        for (tx, out) in row.iter_mut().enumerate() {
            let x0 = tx * w / bw;
            let x1 = ((tx + 1) * w / bw).max(x0 + 1).min(w);
            let sx = ((x1 - x0) / 4).max(1);
            let mut acc = [0f32; 3];
            let mut n = 0f32;
            for y in (y0..y1).step_by(sy) {
                for x in (x0..x1).step_by(sx) {
                    let i = (y * w + x) * 3;
                    acc[0] += rgb[i] as f32;
                    acc[1] += rgb[i + 1] as f32;
                    acc[2] += rgb[i + 2] as f32;
                    n += 1.0;
                }
            }
            *out = [acc[0] / n, acc[1] / n, acc[2] / n];
        }
    }
    // three box blurs approximate a Gaussian: box width from sigma (sigma² = 3 · (w² − 1) / 12)
    let r = ((((12.0 * BLUR_SIGMA * BLUR_SIGMA / 3.0) + 1.0).sqrt() - 1.0) / 2.0).round().max(1.0) as usize;
    for _ in 0..3 {
        box_pass(&mut img, bw, bh, r, true);
        box_pass(&mut img, bw, bh, r, false);
    }
    let pixels = img.iter().map(|p| Color32::from_rgb(p[0].round() as u8, p[1].round() as u8, p[2].round() as u8)).collect();
    egui::ColorImage::new([bw, bh], pixels)
}

/// One box blur of radius `r` along rows (`horizontal`) or columns, edges extended.
fn box_pass(img: &mut [[f32; 3]], w: usize, h: usize, r: usize, horizontal: bool) {
    let (n, lines) = if horizontal { (w, h) } else { (h, w) };
    let mut line = vec![[0f32; 3]; n];
    let k = (2 * r + 1) as f32;
    for l in 0..lines {
        let at = |i: usize| if horizontal { l * w + i } else { i * w + l };
        for (i, v) in line.iter_mut().enumerate() {
            *v = img[at(i)];
        }
        let get = |i: isize| line[i.clamp(0, n as isize - 1) as usize];
        let mut acc = [0f32; 3];
        for i in -(r as isize)..=(r as isize) {
            let p = get(i);
            acc = [acc[0] + p[0], acc[1] + p[1], acc[2] + p[2]];
        }
        for i in 0..n {
            img[at(i)] = [acc[0] / k, acc[1] / k, acc[2] / k];
            let (out, inn) = (get(i as isize - r as isize), get(i as isize + r as isize + 1));
            acc = [acc[0] - out[0] + inn[0], acc[1] - out[1] + inn[1], acc[2] - out[2] + inn[2]];
        }
    }
}

/// The viewer placed the photo (or none: `None`). Also takes over a finished blurred copy.
pub fn set_mapping(ctx: &egui::Context, m: Option<Mapping>) {
    let done = DONE.lock().unwrap_or_else(|e| e.into_inner()).take();
    LOCAL.with(|l| {
        let mut l = l.borrow_mut();
        if let Some(mut d) = done {
            if d.generation == GENERATION.load(std::sync::atomic::Ordering::Relaxed) || l.texture.as_ref().is_none_or(|(i, _)| *i != d.index) {
                if let Some(img) = d.image.take() {
                    l.pixels = Some((img.size, img.pixels.clone()));
                    match l.texture.as_mut() {
                        Some((i, t)) => {
                            t.set(img, egui::TextureOptions::LINEAR);
                            *i = d.index;
                        }
                        None => l.texture = Some((d.index, ctx.load_texture("float-blur", img, egui::TextureOptions::LINEAR))),
                    }
                }
            }
        }
        l.mapping = m;
    });
}

/// Forget the photo mapping (start of a frame: views without a photo show only the surface).
pub fn clear_mapping() {
    LOCAL.with(|l| {
        let mut l = l.borrow_mut();
        l.mapping = None;
        let now = sysdirs::clock::Instant::now();
        l.frame_dt = l.frame_at.map_or(0.0, |t| (now - t).as_secs_f32().min(0.25));
        l.frame_at = Some(now);
        l.alpha_prev = std::mem::take(&mut l.alpha_now);
    });
}

/// Reserve the place of a surface's ground in `painter`'s layer (before its content); [`flush`] fills it.
pub fn reserve(painter: &egui::Painter) -> (egui::LayerId, egui::layers::ShapeIdx) {
    (painter.layer_id(), painter.add(egui::Shape::Noop))
}

/// The surface of a reserved slot covers `rect` (rounded by `radius`) with an opacity (a surface fading out, e.g. a floating field while the lights go off).
pub fn place_faded(slot: (egui::LayerId, egui::layers::ShapeIdx), rect: Rect, radius: f32, opacity: f32) {
    LOCAL.with(|l| l.borrow_mut().slots.push((slot.0, slot.1, rect, radius, opacity)));
}

/// Fill all reserved slots with blur and surface (after the viewer, once per frame).
pub fn flush(ctx: &egui::Context) {
    let slots = LOCAL.with(|l| std::mem::take(&mut l.borrow_mut().slots));
    let n = slots.len();
    let t = sysdirs::clock::Instant::now();
    for (layer, idx, rect, radius, opacity) in slots {
        let mut painter = ctx.layer_painter(layer).with_clip_rect(rect.expand(1.0));
        painter.multiply_opacity(opacity);
        let shapes = shapes(ctx, rect, radius);
        painter.set(idx, egui::Shape::Vec(shapes));
    }
    let us = t.elapsed().as_secs_f32() * 1e6;
    let (paint_us, paint_n) = LOCAL.with(|l| {
        let mut l = l.borrow_mut();
        (std::mem::take(&mut l.paint_us), std::mem::take(&mut l.paint_n))
    });
    let (us, n) = (us + paint_us, n + paint_n);
    // measurement (own data folder only): GRAINEO_FLOAT_TIMING=1 writes the cost of every frame's grounds and of the
    // last blur to stderr
    if engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var_os("GRAINEO_FLOAT_TIMING").is_some() && n > 0 {
        eprintln!("float-timing surfaces {n} flush_us {us:.0} blur_us {}", LAST_BLUR_US.load(std::sync::atomic::Ordering::Relaxed));
    }
}

/// Paint a surface right away (surfaces drawn after the viewer, e.g. the mini equalizer).
pub fn paint(painter: &egui::Painter, rect: Rect, radius: f32) {
    let t = sysdirs::clock::Instant::now();
    for s in shapes(painter.ctx(), rect, radius) {
        painter.add(s);
    }
    let us = t.elapsed().as_secs_f32() * 1e6;
    LOCAL.with(|l| {
        let mut l = l.borrow_mut();
        l.paint_us += us;
        l.paint_n += 1;
    });
}

/// Blurred photo (when it lies under `rect`) and the surface over it.
fn shapes(ctx: &egui::Context, rect: Rect, radius: f32) -> Vec<egui::Shape> {
    // where no photo lies below (panels, other fields, the window ground) the surface shows as the plain panel: what
    // the design's blur makes of panel text and edges, without the ghost of the text below
    let mut out = vec![egui::Shape::rect_filled(rect, radius, lr::PANEL())];
    let (mapping, tex) = LOCAL.with(|l| {
        let l = l.borrow();
        (l.mapping, l.texture.as_ref().map(|(i, t)| (*i, t.id())))
    });
    let mut target = 1.0;
    if let (Some(m), Some((i, tex))) = (mapping, tex) {
        if i == m.index && rect.intersects(m.visible.expand(FADE)) {
            out.push(egui::Shape::mesh(blur_mesh(rect, radius, &m, tex)));
            target = LOCAL.with(|l| match &l.borrow().pixels {
                Some((size, px)) => match backdrop_extremes(rect, &m, *size, px) {
                    Some((d, b)) => lr::panel_float_alpha_over(d, b),
                    None => 1.0,
                },
                None => lr::panel_float_alpha(),
            });
        }
    }
    let alpha = smoothed(ctx, rect, target);
    let p = lr::PANEL();
    out.push(egui::Shape::rect_filled(rect, radius, Color32::from_rgba_unmultiplied(p.r(), p.g(), p.b(), (alpha * 255.0).round() as u8)));
    out
}

/// Time constants of the opacity (s): denser at once when the photo below gets harder to read on, thinner slowly, so
/// zooming and panning never make the field flicker.
const RISE_S: f32 = 0.06;
const FALL_S: f32 = 0.45;

/// The opacity of the surface at `rect` this frame: `target`, smoothed in time against the surface of the last frame
/// that overlaps it most (surfaces have no identity; a moved or resized field still overlaps its last place).
fn smoothed(ctx: &egui::Context, rect: Rect, target: f32) -> f32 {
    LOCAL.with(|l| {
        let mut l = l.borrow_mut();
        let prev = l
            .alpha_prev
            .iter()
            .map(|(r, a)| (if r.intersects(rect) { r.intersect(rect).area() } else { 0.0 }, *a))
            .filter(|(o, _)| *o > 0.0)
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, a)| a);
        let a = match prev {
            Some(p) if (p - target).abs() > 0.01 => {
                let tau = if target > p { RISE_S } else { FALL_S };
                let k = 1.0 - (-l.frame_dt / tau).exp();
                ctx.request_repaint();
                p + (target - p) * k
            }
            _ => target,
        };
        l.alpha_now.push((rect, a));
        a
    })
}

/// Darkest and brightest colour (by luminance) of the backdrop under `rect`: the blurred copy sampled on a grid of at
/// most 12 × 12 points, mixed with the plain panel where the photo fades out ([`edge_alpha`]). `None` when nothing of
/// the photo lies below.
fn backdrop_extremes(rect: Rect, m: &Mapping, size: [usize; 2], px: &[Color32]) -> Option<(Color32, Color32)> {
    if size[0] == 0 || size[1] == 0 || px.len() < size[0] * size[1] {
        return None;
    }
    let panel = lr::PANEL();
    let luma = |c: Color32| 0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32;
    let n = |len: f32| ((len / 12.0).ceil() as usize).clamp(2, 12);
    let (nx, ny) = (n(rect.width()), n(rect.height()));
    let mut lo: Option<(f32, Color32)> = None;
    let mut hi: Option<(f32, Color32)> = None;
    for j in 0..ny {
        for i in 0..nx {
            let p = egui::pos2(rect.left() + rect.width() * (i as f32 + 0.5) / nx as f32, rect.top() + rect.height() * (j as f32 + 0.5) / ny as f32);
            let a = edge_alpha(p, m.visible);
            if a <= 0.0 {
                continue;
            }
            let uv = uv_of(p, m);
            let x = ((uv.x * size[0] as f32) as isize).clamp(0, size[0] as isize - 1) as usize;
            let y = ((uv.y * size[1] as f32) as isize).clamp(0, size[1] as isize - 1) as usize;
            let c = px[y * size[0] + x];
            let mix = |q: u8, b: u8| (q as f32 * a + b as f32 * (1.0 - a)).round() as u8;
            let c = Color32::from_rgb(mix(c.r(), panel.r()), mix(c.g(), panel.g()), mix(c.b(), panel.b()));
            let v = luma(c);
            if lo.is_none_or(|(w, _)| v < w) {
                lo = Some((v, c));
            }
            if hi.is_none_or(|(w, _)| v > w) {
                hi = Some((v, c));
            }
        }
    }
    Some((lo?.1, hi?.1))
}

/// Alpha of the blurred photo at `p`: 1 inside the visible photo, fading out over [`FADE`] across its edge.
pub fn edge_alpha(p: Pos2, visible: Rect) -> f32 {
    let dx = (visible.left() - p.x).max(p.x - visible.right());
    let dy = (visible.top() - p.y).max(p.y - visible.bottom());
    // signed distance to the rectangle (negative inside)
    let d = if dx > 0.0 || dy > 0.0 { egui::vec2(dx.max(0.0), dy.max(0.0)).length() } else { dx.max(dy) };
    (0.5 - d / FADE).clamp(0.0, 1.0)
}

/// Texture coordinate of screen point `p` in the blurred copy (it covers the whole source image).
fn uv_of(p: Pos2, m: &Mapping) -> Pos2 {
    let u = (p - m.photo.min) / m.photo.size();
    let s = m.frame.to_src([u.x, u.y]);
    egui::pos2(s[0] / m.full[0].max(1.0), s[1] / m.full[1].max(1.0))
}

/// Lines of the mesh along one axis: the rectangle's edges, the corner radius, the photo's edge ± half the fade (so
/// the fade is exact) and a step of at most 48 points between (perspective).
fn lines(a: f32, b: f32, r: f32, edges: [f32; 2]) -> Vec<f32> {
    let mut v = vec![a, b, a + r, b - r];
    for e in edges {
        for x in [e - FADE / 2.0, e, e + FADE / 2.0] {
            if x > a + r && x < b - r {
                v.push(x);
            }
        }
    }
    let n = ((b - a) / 48.0).ceil().max(1.0) as usize;
    for i in 1..n {
        let x = a + (b - a) * i as f32 / n as f32;
        if x > a + r && x < b - r {
            v.push(x);
        }
    }
    v.sort_by(|p, q| p.total_cmp(q));
    v.dedup_by(|p, q| (*p - *q).abs() < 0.25);
    v
}

/// Mesh of the blurred photo over the rounded rectangle `rect`.
fn blur_mesh(rect: Rect, radius: f32, m: &Mapping, tex: egui::TextureId) -> egui::Mesh {
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    let xs = lines(rect.left(), rect.right(), r, [m.visible.left(), m.visible.right()]);
    let ys = lines(rect.top(), rect.bottom(), r, [m.visible.top(), m.visible.bottom()]);
    let mut mesh = egui::Mesh::with_texture(tex);
    let vertex = |mesh: &mut egui::Mesh, p: Pos2| {
        let a = edge_alpha(p, m.visible);
        mesh.vertices.push(egui::epaint::Vertex { pos: p, uv: uv_of(p, m), color: Color32::WHITE.gamma_multiply(a) });
        mesh.vertices.len() as u32 - 1
    };
    let nx = xs.len();
    let base = mesh.vertices.len() as u32;
    for &y in &ys {
        for &x in &xs {
            vertex(&mut mesh, egui::pos2(x, y));
        }
    }
    let corner = |x: f32, y: f32| (x < rect.left() + r - 0.1 || x > rect.right() - r + 0.1) && (y < rect.top() + r - 0.1 || y > rect.bottom() - r + 0.1);
    for j in 0..ys.len() - 1 {
        for i in 0..nx - 1 {
            // the four corner cells are rounded fans instead
            if corner((xs[i] + xs[i + 1]) / 2.0, (ys[j] + ys[j + 1]) / 2.0) {
                continue;
            }
            let a = base + (j * nx + i) as u32;
            let b = a + nx as u32;
            mesh.add_triangle(a, a + 1, b + 1);
            mesh.add_triangle(a, b + 1, b);
        }
    }
    if r > 0.5 {
        for (cx, cy, a0) in [
            (rect.left() + r, rect.top() + r, std::f32::consts::PI),
            (rect.right() - r, rect.top() + r, 1.5 * std::f32::consts::PI),
            (rect.right() - r, rect.bottom() - r, 0.0),
            (rect.left() + r, rect.bottom() - r, 0.5 * std::f32::consts::PI),
        ] {
            let c = vertex(&mut mesh, egui::pos2(cx, cy));
            let n = 6;
            let mut prev = None;
            for k in 0..=n {
                let a = a0 + std::f32::consts::FRAC_PI_2 * k as f32 / n as f32;
                let v = vertex(&mut mesh, egui::pos2(cx + r * a.cos(), cy + r * a.sin()));
                if let Some(p) = prev {
                    mesh.add_triangle(c, p, v);
                }
                prev = Some(v);
            }
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blurred_copy_is_small_and_keeps_the_mean() {
        let (w, h) = (1200, 800);
        let mut rgb = vec![0u8; w * h * 3];
        // left half white, right half black
        for y in 0..h {
            for x in 0..w / 2 {
                let i = (y * w + x) * 3;
                rgb[i..i + 3].copy_from_slice(&[255, 255, 255]);
            }
        }
        let img = blurred(w, h, &rgb);
        assert_eq!(img.size, [BLUR_EDGE, (BLUR_EDGE as f32 * 800.0 / 1200.0).round() as usize]);
        let row = img.size[1] / 2;
        let at = |x: usize| img.pixels[row * img.size[0] + x].r();
        // far from the edge unchanged, at the edge a soft ramp
        assert_eq!(at(5), 255);
        assert_eq!(at(img.size[0] - 5), 0);
        let mid = at(img.size[0] / 2);
        assert!((90..=165).contains(&mid), "{mid}");
        assert!(at(img.size[0] / 2 - 3) > mid && at(img.size[0] / 2 + 3) < mid);
    }

    #[test]
    fn the_blur_fades_out_across_the_photo_edge() {
        let v = Rect::from_min_max(egui::pos2(100.0, 100.0), egui::pos2(500.0, 400.0));
        assert_eq!(edge_alpha(egui::pos2(300.0, 250.0), v), 1.0);
        assert_eq!(edge_alpha(egui::pos2(100.0, 250.0), v), 0.5);
        assert_eq!(edge_alpha(egui::pos2(100.0 - FADE, 250.0), v), 0.0);
        assert_eq!(edge_alpha(egui::pos2(100.0 + FADE / 2.0, 250.0), v), 1.0);
        // monotonic across the edge
        let a: Vec<f32> = (0..20).map(|i| edge_alpha(egui::pos2(80.0 + i as f32 * 2.0, 250.0), v)).collect();
        assert!(a.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn the_mesh_follows_zoom_and_pan_exactly() {
        let frame = develop::geometry::Frame::from_settings(&develop::Settings::default(), 6000, 4000, 1);
        let photo = Rect::from_min_size(egui::pos2(-200.0, -100.0), egui::vec2(3000.0, 2000.0));
        let m = Mapping { index: 0, frame, full: [6000.0, 4000.0], photo, visible: Rect::from_min_max(egui::pos2(270.0, 46.0), egui::pos2(1050.0, 700.0)) };
        // the point of the photo under a screen position maps to the same place of the copy
        let p = egui::pos2(1300.0, 900.0);
        let uv = uv_of(p, &m);
        assert!((uv.x - 0.5).abs() < 1e-4 && (uv.y - 0.5).abs() < 1e-4, "{uv:?}");
        // panned by 37 points: the same photo point is 37 points further
        let m2 = Mapping { photo: photo.translate(egui::vec2(37.0, 0.0)), ..m };
        let uv2 = uv_of(p + egui::vec2(37.0, 0.0), &m2);
        assert!((uv2.x - uv.x).abs() < 1e-5);
        let mesh = blur_mesh(Rect::from_min_size(egui::pos2(600.0, 60.0), egui::vec2(280.0, 400.0)), 6.0, &m, egui::TextureId::Managed(1));
        assert!(!mesh.indices.is_empty() && mesh.vertices.len() < 2000, "{}", mesh.vertices.len());
        // every vertex inside the rounded rectangle
        assert!(mesh.vertices.iter().all(|v| v.pos.x >= 599.99 && v.pos.x <= 880.01 && v.pos.y >= 59.99 && v.pos.y <= 460.01));
    }
}
