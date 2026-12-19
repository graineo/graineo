//! The depth range of a depth mask ([`masks::DepthBand`]): a bar with the depths of the photo from near (left, light)
//! to far (right, dark), the chosen range as a curve over it, and handles: the core moves as a whole, its two borders
//! and the two outer ends of the soft transitions are dragged one by one. Double-click: back to the default range. The
//! mouse wheel never changes it (it scrolls the panel). Over the bar sits the histogram of the depths ([`depth_histogram`]),
//! its columns inside the range lit, outside dimmed. On the photo the view "Scheibe" dims everything outside the range and
//! the view "Karte" shows the depth map in grey with the selection in colour ([`view_texture`]).

use egui::{Color32, Pos2, Rect, Sense, Stroke};
use masks::{DepthBand, DepthData};

use crate::lr;

/// Height of the bar.
const BAR_H: f32 = 26.0;
/// Height of the histogram over the bar.
const HIST_H: f32 = 22.0;
/// Columns of the histogram.
pub(crate) const HIST_BINS: usize = 96;
/// Pointer distance (points) within which a handle is taken.
const GRAB: f32 = 7.0;
/// Narrowest core of the range (share of the depths).
pub(crate) const MIN_CORE: f32 = 0.01;

/// What a drag on the bar moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grip {
    /// the core with its transitions
    Core,
    Near,
    Far,
    /// outer end of the transition below `near`
    SoftNear,
    /// outer end of the transition above `far`
    SoftFar,
}

/// The handle under the position `t` (0…1 of the bar, `px`: points per unit), nearest first; inside the core: the core.
fn grip_at(b: &DepthBand, t: f32, px: f32) -> Option<Grip> {
    let marks = [(Grip::Near, b.near), (Grip::Far, b.far), (Grip::SoftNear, b.near - b.soft_near), (Grip::SoftFar, b.far + b.soft_far)];
    let best = marks.iter().map(|(g, x)| (*g, ((t - x) * px).abs())).filter(|(_, d)| *d <= GRAB).min_by(|a, c| a.1.total_cmp(&c.1));
    match best {
        Some((g, _)) => Some(g),
        None if (b.near..=b.far).contains(&t) => Some(Grip::Core),
        None => None,
    }
}

/// `b` with the handle `g` moved by `dt` (share of the bar); every value stays in 0…1, the core at least
/// [`MIN_CORE`] wide.
fn drag(b: DepthBand, g: Grip, dt: f32) -> DepthBand {
    let mut n = b;
    match g {
        Grip::Core => {
            let w = b.far - b.near;
            n.near = (b.near + dt).clamp(0.0, 1.0 - w);
            n.far = n.near + w;
        }
        Grip::Near => n.near = (b.near + dt).clamp(0.0, (b.far - MIN_CORE).max(0.0)),
        Grip::Far => n.far = (b.far + dt).clamp((b.near + MIN_CORE).min(1.0), 1.0),
        Grip::SoftNear => n.soft_near = (b.soft_near - dt).clamp(0.0, 1.0),
        Grip::SoftFar => n.soft_far = (b.soft_far + dt).clamp(0.0, 1.0),
    }
    n
}

/// Colour of the depth `t` on the bar and in the map: near light, far dark.
fn depth_grey(t: f32) -> u8 {
    (235.0 - 200.0 * t.clamp(0.0, 1.0)).round() as u8
}

/// The depths of a nearness map as `HIST_BINS` columns from near to far, 0…1 each: the share of the pixels in the
/// column relative to an even spread, full height from twice the even share. A nearness *rank* spreads evenly by
/// construction, so what shows are the places where it cannot: large flat planes (sky, a wall) are tall columns, and
/// only a rank spread with gaps would show them as low columns.
pub(crate) fn depth_histogram(map: &DepthData) -> [f32; HIST_BINS] {
    let mut count = [0u32; HIST_BINS];
    for &v in &map.data {
        count[(v as usize * HIST_BINS / 65536).min(HIST_BINS - 1)] += 1;
    }
    let even = map.data.len() as f32 / HIST_BINS as f32;
    if even <= 0.0 {
        return [0.0; HIST_BINS];
    }
    count.map(|n| (n as f32 / (2.0 * even)).min(1.0))
}

/// The histogram of the nearness map `ranks`, computed once per map (cached in the context).
fn histogram_of(ctx: &egui::Context, ranks: &str) -> Option<[f32; HIST_BINS]> {
    let key = egui::Id::unique("depth_histogram");
    if let Some((id, h)) = ctx.data_mut(|d| d.get_temp::<(String, [f32; HIST_BINS])>(key)) {
        if id == ranks {
            return Some(h);
        }
    }
    let map = masks::raster::resolve_depth(ranks)?;
    let h = depth_histogram(&map);
    ctx.data_mut(|d| d.insert_temp(key, (ranks.to_string(), h)));
    Some(h)
}

/// The bar with its histogram (of the nearness map `ranks`). Returns whether the range changed.
pub(crate) fn bar(ui: &mut egui::Ui, band: &mut DepthBand, ranks: &str) -> bool {
    let before = *band;
    if let Some(h) = histogram_of(ui.ctx(), ranks) {
        ui.horizontal(|ui| {
            ui.add_space(lr::TEXT_INSET);
            let w = (lr::visible_width(ui) - 2.0 * lr::TEXT_INSET).max(60.0);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(w, HIST_H), Sense::hover());
            paint_histogram(ui, rect, &h, band);
        });
        ui.add_space(-ui.spacing().item_spacing.y + 1.0);
    }
    ui.horizontal(|ui| {
        ui.add_space(lr::TEXT_INSET);
        let w = (lr::visible_width(ui) - 2.0 * lr::TEXT_INSET).max(60.0);
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, BAR_H), Sense::click_and_drag());
        let id = resp.id.with("grip");
        let px = rect.width();
        let t_of = |p: Pos2| ((p.x - rect.left()) / px).clamp(0.0, 1.0);
        let hover = resp.hover_pos().and_then(|p| grip_at(band, t_of(p), px));
        if resp.drag_started() {
            let g = resp.interact_pointer_pos().and_then(|p| grip_at(band, t_of(p), px));
            ui.ctx().data_mut(|d| d.insert_temp(id, g));
        }
        if resp.dragged() {
            if let Some(g) = ui.ctx().data_mut(|d| d.get_temp::<Option<Grip>>(id)).flatten() {
                let fine = if ui.input(|i| i.modifiers.alt) { 0.1 } else { 1.0 };
                *band = drag(*band, g, resp.drag_delta().x / px * fine);
            }
        }
        if resp.drag_stopped() {
            ui.ctx().data_mut(|d| d.remove::<Option<Grip>>(id));
        }
        if resp.double_clicked() {
            crate::history::reset_gesture();
            *band = DepthBand { invert: band.invert, ..DepthBand::default() };
        }
        if ui.is_enabled() && (resp.hovered() || resp.dragged()) {
            ui.ctx().set_cursor_icon(if hover == Some(Grip::Core) || resp.dragged() { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::Default });
        }
        paint(ui, rect, band, hover);
        // the pipette over the photo: the depth under the pointer as a line
        if let Some(t) = crate::depth_ui::pick_hover() {
            let x = rect.left() + t * rect.width();
            ui.painter().line_segment([egui::pos2(x, rect.top() - HIST_H), egui::pos2(x, rect.bottom())], Stroke::new(1.0, lr::TEXT_STRONG()));
        }
        lr::hover_tip(ui, &resp, crate::tr("Tiefenbereich: Mitte ziehen verschiebt ihn, die Griffe ändern Kern und weichen Übergang (⌥ fein) · Doppelklick: Standard"));
    });
    ui.horizontal(|ui| {
        // no gap between the inset and the label line: the spacing would push the line's right end out of the panel
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(lr::TEXT_INSET);
        let font = egui::TextStyle::Small.resolve(ui.style());
        let w = (lr::visible_width(ui) - 2.0 * lr::TEXT_INSET).max(60.0);
        let (line, _) = ui.allocate_exact_size(egui::vec2(w, 14.0), Sense::hover());
        let p = ui.painter();
        p.text(line.left_center(), egui::Align2::LEFT_CENTER, crate::tr("Nah"), font.clone(), lr::TEXT_DIM());
        p.text(line.right_center(), egui::Align2::RIGHT_CENTER, crate::tr("Fern"), font.clone(), lr::TEXT_DIM());
        let text = crate::trf!("{a} – {b} %", a = format!("{:.0}", band.near * 100.0), b = format!("{:.0}", band.far * 100.0));
        p.text(line.center(), egui::Align2::CENTER_CENTER, text, font, lr::TEXT());
    });
    *band != before
}

/// The columns of the histogram on `rect`: those where the range has weight in the light text colour (by weight),
/// the others dimmed.
fn paint_histogram(ui: &egui::Ui, rect: Rect, hist: &[f32; HIST_BINS], band: &DepthBand) {
    let p = ui.painter();
    let col_w = rect.width() / HIST_BINS as f32;
    for (i, v) in hist.iter().enumerate() {
        let w = band.weight((i as f32 + 0.5) / HIST_BINS as f32);
        let h = (v * (rect.height() - 2.0)).max(1.0);
        let x = rect.left() + i as f32 * col_w;
        let r = Rect::from_min_max(egui::pos2(x + 0.5, rect.bottom() - h), egui::pos2(x + col_w - 0.5, rect.bottom()));
        p.rect_filled(r, 0.0, lr::gray(0x48).lerp_to_gamma(lr::gray(0xc8), w));
    }
}

fn paint(ui: &egui::Ui, rect: Rect, band: &DepthBand, hover: Option<Grip>) {
    let p = ui.painter();
    // the depths: a gradient from near (light) to far (dark)
    let mut mesh = egui::Mesh::default();
    let n = 32;
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let g = depth_grey(t);
        let c = Color32::from_gray(g);
        let x = rect.left() + t * rect.width();
        mesh.colored_vertex(egui::pos2(x, rect.top()), c);
        mesh.colored_vertex(egui::pos2(x, rect.bottom()), c);
    }
    for i in 0..n as u32 {
        let a = 2 * i;
        mesh.add_triangle(a, a + 1, a + 2);
        mesh.add_triangle(a + 1, a + 3, a + 2);
    }
    p.add(egui::Shape::mesh(mesh));
    // the weight of the range as a filled curve (accent), full weight at the top
    let accent = lr::ACCENT();
    let pts: Vec<Pos2> = (0..=120)
        .map(|i| {
            let t = i as f32 / 120.0;
            egui::pos2(rect.left() + t * rect.width(), rect.bottom() - band.weight(t) * (rect.height() - 4.0))
        })
        .collect();
    let mut fill = egui::Mesh::default();
    for q in &pts {
        fill.colored_vertex(*q, accent.gamma_multiply(0.35));
        fill.colored_vertex(egui::pos2(q.x, rect.bottom()), accent.gamma_multiply(0.35));
    }
    for i in 0..pts.len() as u32 - 1 {
        let a = 2 * i;
        fill.add_triangle(a, a + 1, a + 2);
        fill.add_triangle(a + 1, a + 3, a + 2);
    }
    p.add(egui::Shape::mesh(fill));
    p.add(egui::Shape::line(pts, Stroke::new(1.5, accent)));
    p.rect_stroke(rect, 0.0, Stroke::new(1.0, lr::RULE()), egui::StrokeKind::Inside);
    // handles: borders of the core as bars, outer ends of the transitions as small ticks
    let x = |t: f32| rect.left() + t.clamp(0.0, 1.0) * rect.width();
    let strong = |g: Grip| if hover == Some(g) { lr::TEXT_STRONG() } else { lr::TEXT() };
    for (g, t) in [(Grip::Near, band.near), (Grip::Far, band.far)] {
        let r = Rect::from_center_size(egui::pos2(x(t), rect.center().y), egui::vec2(4.0, rect.height() + 4.0));
        p.rect_filled(r, 1.0, strong(g));
        p.rect_stroke(r, 1.0, Stroke::new(1.0, lr::gray(0x20)), egui::StrokeKind::Outside);
    }
    for (g, t) in [(Grip::SoftNear, band.near - band.soft_near), (Grip::SoftFar, band.far + band.soft_far)] {
        let c = egui::pos2(x(t), rect.bottom() - 3.0);
        p.add(egui::Shape::convex_polygon(vec![c + egui::vec2(-4.0, 3.0), c + egui::vec2(4.0, 3.0), c + egui::vec2(0.0, -4.0)], strong(g), Stroke::new(1.0, lr::gray(0x20))));
    }
}

/// What the photo shows of a depth range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum View {
    #[default]
    Off,
    /// the photo dimmed outside the range, the range slightly tinted
    Slice,
    /// the depth in grey (near light), the range in colour
    Map,
}

/// The weight of the range for each of the 1024 steps of a 16-bit rank.
fn weight_steps(band: &DepthBand) -> Vec<f32> {
    (0..1024).map(|i| band.weight(i as f32 / 1023.0)).collect()
}

/// The range over the photo as a texture in the mask space ([`View::Slice`]: transparent inside the range, dark outside,
/// a light tint of the accent colour inside; [`View::Map`]: depth in grey, the range tinted by its weight). Cached per
/// map, range and view.
pub(crate) fn view_texture(ctx: &egui::Context, ranks: &str, band: &DepthBand, view: View) -> Option<egui::TextureHandle> {
    let key = egui::Id::unique("depth_map_overlay");
    let stamp = (ranks.to_string(), [band.near, band.far, band.soft_near, band.soft_far].map(f32::to_bits), band.invert, view);
    if let Some((s, t)) = ctx.data_mut(|d| d.get_temp::<((String, [u32; 4], bool, View), egui::TextureHandle)>(key)) {
        if s == stamp {
            return Some(t);
        }
    }
    let map = masks::raster::resolve_depth(ranks)?;
    let (w, h) = (map.width as usize, map.height as usize);
    let accent = [235.0f32, 120.0, 50.0];
    let steps = weight_steps(band);
    let pixels: Vec<Color32> = map
        .data
        .iter()
        .map(|&v| {
            let wt = steps[(v >> 6) as usize];
            if view == View::Slice {
                // premultiplied: black over the part outside, the accent over the part inside
                let (out, inn) = (0.68 * (1.0 - wt), 0.14 * wt);
                let c = accent.map(|x| (x * inn).round() as u8);
                Color32::from_rgba_premultiplied(c[0], c[1], c[2], ((out + inn) * 255.0).round() as u8)
            } else {
                let g = depth_grey(v as f32 / 65535.0) as f32;
                let a = wt * 0.7;
                let c = accent.map(|x| (g + (x - g) * a).round() as u8);
                Color32::from_rgb(c[0], c[1], c[2])
            }
        })
        .collect();
    let t = ctx.load_texture("depth_map", egui::ColorImage::new([w, h], pixels), egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(key, (stamp, t.clone())));
    Some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_are_found_and_moved_within_bounds() {
        let b = DepthBand { near: 0.3, far: 0.5, soft_near: 0.1, soft_far: 0.2, invert: false };
        let px = 200.0;
        assert_eq!(grip_at(&b, 0.3, px), Some(Grip::Near));
        assert_eq!(grip_at(&b, 0.505, px), Some(Grip::Far));
        assert_eq!(grip_at(&b, 0.2, px), Some(Grip::SoftNear));
        assert_eq!(grip_at(&b, 0.7, px), Some(Grip::SoftFar));
        assert_eq!(grip_at(&b, 0.4, px), Some(Grip::Core));
        assert_eq!(grip_at(&b, 0.95, px), None);
        // the core keeps its width and stays inside
        let m = drag(b, Grip::Core, 0.9);
        assert!((m.far - 1.0).abs() < 1e-6 && (m.far - m.near - 0.2).abs() < 1e-6);
        // a border never passes the other one
        let n = drag(b, Grip::Near, 0.5);
        assert!(n.near <= n.far - MIN_CORE + 1e-6 && n.valid());
        // transitions grow outward
        assert!((drag(b, Grip::SoftNear, -0.05).soft_near - 0.15).abs() < 1e-6);
        assert!((drag(b, Grip::SoftFar, 0.05).soft_far - 0.25).abs() < 1e-6);
        assert_eq!(drag(b, Grip::SoftFar, -1.0).soft_far, 0.0);
    }

    #[test]
    fn histogram_shows_flat_planes_and_gaps() {
        // an even rank spread: every column at half height
        let even = DepthData { width: 96, height: 1, data: (0..96u32).map(|i| (i as f32 * 682.667 + 341.0) as u16).collect() };
        let h = depth_histogram(&even);
        assert!(h.iter().all(|v| (v - 0.5).abs() < 1e-6), "{h:?}");
        // half the pixels in one column (a sky): that column is full, a column without pixels is empty
        let mut data: Vec<u16> = vec![65535; 96];
        data.extend((0..96u32).map(|i| (i * 340) as u16));
        let h = depth_histogram(&DepthData { width: 192, height: 1, data });
        assert_eq!(h[HIST_BINS - 1], 1.0);
        assert_eq!(h[HIST_BINS - 2], 0.0);
        assert!(depth_histogram(&DepthData { width: 0, height: 0, data: vec![] }).iter().all(|v| *v == 0.0));
    }
}
