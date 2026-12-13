//! "Farben am Bild einstellen" (C, 1.8): changes the colour mixer right on the photo.
//!
//! The colour under the pointer (averaged over a small neighbourhood, so it does not flicker) picks the mixer range
//! that acts most on it (`develop::look::mixer_weights`: the soft ranges since process 3, the linear crossfades of
//! older edits). A notched wheel or a vertical drag changes that range's hue, saturation or luminance, the input of
//! all photo modes (on_image.rs: two fingers on a trackpad never change anything). C again steps hue → saturation →
//! luminance → off; Esc ends it. The colour band in the panel follows (its tab and the selected point), one drag or
//! one wheel swing is one step of the history.

use std::sync::Mutex;
use std::time::Duration;

use eframe::egui::{self, Color32, Stroke};

use develop::Settings;

use crate::color_band::{self, NODES};
use crate::lr;
use crate::on_image::{self, Gestures};

/// Shortcut (shortcuts.rs).
pub const SHORTCUT: &str = "color_adjust";
/// The three properties, as the tabs of the colour band.
pub const PROPS: [&str; 3] = ["Farbton", "Sättigung", "Luminanz"];
/// One notch of the wheel (value −1 … +1), with ⇧ or ⌥ fine.
const WHEEL_STEP: f32 = 0.02;
const WHEEL_FINE: f32 = 0.005;
/// Points of vertical drag per notch (⇧ or ⌥: a fifth as fast).
const DRAG_PER_NOTCH: f32 = 4.0;
const FINE: f32 = 0.2;
/// Half size of the averaged neighbourhood (pixels of the shown preview): 5 × 5.
const AVERAGE: i64 = 2;
/// Pixels with less chroma count as neutral: no range is changed.
const MIN_CHROMA: f32 = 0.06;
/// Radius of the pointer ring.
const RING: f32 = 9.0;

/// What one gesture acts on: the range and its value at the start.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Grab {
    node: usize,
    start: f32,
    total: f32,
}

#[derive(Debug)]
struct Mode {
    index: usize,
    pass: u64,
    prop: usize,
    gestures: Gestures<Grab>,
}

static MODE: Mutex<Option<Mode>> = Mutex::new(None);

fn mode() -> std::sync::MutexGuard<'static, Option<Mode>> {
    MODE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Is the mode on?
pub fn on() -> bool {
    mode().is_some()
}

/// The property changed (tab of the colour band), while the mode is on.
pub fn band_tab() -> Option<usize> {
    mode().as_ref().map(|m| m.prop)
}

/// The next state after C: off → hue → saturation → luminance → off.
fn next(prop: Option<usize>) -> Option<usize> {
    match prop {
        None => Some(0),
        Some(p) if p + 1 < PROPS.len() => Some(p + 1),
        Some(_) => None,
    }
}

/// C (shortcut or button): switch on, step to the next property, or off after luminance.
pub fn cycle(ctx: &egui::Context, index: usize) {
    let mut m = mode();
    let prop = next(m.as_ref().filter(|m| m.index == index).map(|m| m.prop));
    *m = prop.map(|prop| Mode { index, pass: ctx.cumulative_pass_nr(), prop, gestures: Gestures::default() });
    drop(m);
    engine::log(&format!("colour photo mode {}", prop.map_or("off".to_string(), |p| PROPS[p].to_string())));
    if prop.is_some() {
        crate::photo_modes::activated(crate::photo_modes::Mode::Colour);
    }
    ctx.request_repaint();
}

/// End the mode because another photo mode was switched on (photo_modes.rs); returns whether it was on.
pub fn end_quiet() -> bool {
    mode().take().is_some()
}

/// Esc: end the mode; returns whether it was on.
pub fn end() -> bool {
    let was = mode().take().is_some();
    if was {
        engine::log("colour photo mode off (Esc)");
    }
    was
}

/// Is a change still running (the history waits for its end)?
pub fn gesture_running() -> bool {
    mode().as_ref().is_some_and(|m| m.gestures.running())
}

/// Mean colour of the (2·[`AVERAGE`]+1)² pixels around `u`, `v` (fractions) of an 8-bit RGB image.
pub fn mean_colour(width: usize, height: usize, rgb: &[u8], u: f32, v: f32) -> Option<[u8; 3]> {
    if width == 0 || height == 0 || !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return None;
    }
    let cx = ((u * width as f32) as i64).min(width as i64 - 1);
    let cy = ((v * height as f32) as i64).min(height as i64 - 1);
    let (mut sum, mut n) = ([0u32; 3], 0u32);
    for y in (cy - AVERAGE).max(0)..=(cy + AVERAGE).min(height as i64 - 1) {
        for x in (cx - AVERAGE).max(0)..=(cx + AVERAGE).min(width as i64 - 1) {
            let i = (y as usize * width + x as usize) * 3;
            let Some(p) = rgb.get(i..i + 3) else { continue };
            for c in 0..3 {
                sum[c] += p[c] as u32;
            }
            n += 1;
        }
    }
    (n > 0).then(|| sum.map(|s| ((s + n / 2) / n) as u8))
}

/// The range that acts most on `hue` (the calculation's weights).
pub fn affected(hue: f32, width: &[f32; NODES], smooth: bool) -> usize {
    let w = develop::look::mixer_weights(hue, width, smooth);
    (0..NODES).max_by(|&a, &b| w[a].total_cmp(&w[b])).unwrap_or(0)
}

/// Value change of one input: ⇧ or ⌥ make the wheel and the drag finer (the same keys in W, `wb_adjust`).
fn step_of(i: on_image::Input) -> f32 {
    match (i.shift || i.alt, i.wheel) {
        (false, _) => WHEEL_STEP,
        (true, true) => WHEEL_FINE,
        (true, false) => WHEEL_STEP * FINE,
    }
}

/// Fully saturated colour of a hue (strip of the box).
fn hue_colour(hue: f32) -> Color32 {
    let (s, v) = (0.75f32, 0.9f32);
    let h = hue.rem_euclid(360.0) / 60.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    Color32::from_rgb(((r + m) * 255.0) as u8, ((g + m) * 255.0) as u8, ((b + m) * 255.0) as u8)
}

/// The mode on the shown photo, called every frame it is drawn. `shown`: the photo on screen (the colour is read from
/// the developed view, `crate::photo_copy::view_of`, at the place `crate::photo_point` maps the pointer to: the view
/// holds the whole unturned frame), `pointer`: the pointer over it, `alive`: the plain
/// developed photo in Develop (else the mode ends, as it does for another photo).
/// `foreign`: a non-Sigma photo ([`develop::process::mixer_touched`]).
#[allow(clippy::too_many_arguments)]
pub fn photo_mode(ui: &egui::Ui, resp: &egui::Response, painter: &egui::Painter, area: egui::Rect, shown: &crate::photo_point::Shown, index: usize, view: (i64, Option<&str>), pointer: Option<egui::Pos2>, alive: bool, foreign: bool, s: &mut Settings) {
    let ctx = ui.ctx();
    if let Some(m) = on_image::test_mode_due(ctx).and_then(|m| m.strip_prefix("color")) {
        let steps = match m { ":sat" => 2, ":lum" => 3, _ => 1 };
        for _ in 0..steps {
            cycle(ctx, index);
        }
    }
    let mut guard = mode();
    let Some(m) = guard.as_mut() else { return };
    if !alive || m.index != index || ctx.cumulative_pass_nr().saturating_sub(m.pass) > 2 {
        *guard = None;
        engine::log("colour photo mode off (view or photo changed)");
        return;
    }
    m.pass = ctx.cumulative_pass_nr();
    let pointer = on_image::test_pointer(shown.rect).or(pointer);
    let colour = pointer.and_then(|p| {
        let [u, v] = shown.src_uv(p);
        let (w, h, px) = crate::photo_copy::view_of(view.0, view.1)?;
        mean_colour(w, h, &px, u, v)
    });
    let hue = colour.map(engine::hue_hist::hue_chroma).filter(|(_, c)| *c >= MIN_CHROMA).map(|(h, _)| h);
    let smooth = develop::process::smooth_mixer(s);
    let under = hue.map(|h| affected(h, &s.hsl_width, smooth));
    let prop = m.prop;
    let f = on_image::Frame::read(ui, resp, pointer.is_some());
    let hsl = s.hsl;
    let mut changed = None;
    let swung = m.gestures.step(f, DRAG_PER_NOTCH, || under.map(|node| Grab { node, start: hsl[node][prop], total: 0.0 }), |g, i| {
        let step = step_of(i);
        g.total = (g.total + i.amount * step).clamp(-1.0 - g.start, 1.0 - g.start);
        changed = Some((g.node, color_band::snap(g.start + g.total)));
    });
    if let Some((node, v)) = changed {
        s.hsl[node][prop] = v;
        // touched in 1.8: a process-2 edit takes the soft ranges, as with the band (process.rs)
        develop::process::mixer_touched(s, foreign);
    }
    if swung {
        ctx.request_repaint_after(on_image::SWING_END + Duration::from_millis(50));
    }
    let node = m.gestures.active().map(|g| g.node).or(under);
    drop(guard);
    if let Some(n) = node {
        color_band::mark(ctx, n);
    }
    let Some(p) = pointer else { return };
    on_image::ring(ctx, painter, p, RING);
    paint(ui, painter, area, p, s, prop, node, hue, colour);
}

/// The box beside the pointer: the property (title, three marks), the range and its value, a swatch of the colour
/// under the pointer and the hue strip with the range's reach and the hue under the pointer.
#[allow(clippy::too_many_arguments)]
fn paint(ui: &egui::Ui, painter: &egui::Painter, area: egui::Rect, p: egui::Pos2, s: &Settings, prop: usize, node: Option<usize>, hue: Option<f32>, colour: Option<[u8; 3]>) {
    let rect = on_image::box_at(area, p, on_image::BOX);
    let Some((p, c)) = on_image::paint_box(ui, painter, rect, "color", PROPS[prop], PROPS.len(), prop) else { return };
    let small = egui::FontId::proportional(lr::UI_SIZE - 1.0);
    let line = c.top() + 8.0;
    let sw = egui::Rect::from_center_size(egui::pos2(c.right() - 7.0, line), egui::vec2(14.0, 14.0));
    if let Some([r, g, b]) = colour {
        p.rect_filled(sw, 2.0, Color32::from_rgb(r, g, b));
        p.rect_stroke(sw, 2.0, Stroke::new(1.0, lr::TEXT_DIM()), egui::StrokeKind::Outside);
    }
    match node {
        Some(n) => {
            let text = format!("{} · {}", crate::tr(color_band::NAMES[n]), color_band::value_text(s.hsl[n][prop]));
            p.text(egui::pos2(c.left(), line), egui::Align2::LEFT_CENTER, text, small, lr::TEXT());
        }
        None => {
            p.text(egui::pos2(c.left(), line), egui::Align2::LEFT_CENTER, crate::tr("Neutral – keine Farbe"), small, lr::TEXT_DIM());
        }
    }
    // the hue strip, red at the left edge as in the band
    let strip = egui::Rect::from_min_max(egui::pos2(c.left(), c.bottom() - 30.0), egui::pos2(c.right(), c.bottom() - 18.0));
    let mut mesh = egui::Mesh::default();
    let steps = 48;
    for k in 0..=steps {
        let x = k as f32 / steps as f32;
        let col = hue_colour(color_band::x_to_hue(x));
        let px = strip.left() + strip.width() * x;
        mesh.colored_vertex(egui::pos2(px, strip.top()), col);
        mesh.colored_vertex(egui::pos2(px, strip.bottom()), col);
        if k > 0 {
            let i = 2 * k as u32;
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i, i + 1);
        }
    }
    p.add(egui::Shape::mesh(mesh));
    // the reach of the range: its weight as a line below the strip (0 … 1)
    if let Some(n) = node {
        let smooth = develop::process::smooth_mixer(s);
        let reach = egui::Rect::from_min_max(egui::pos2(strip.left(), strip.bottom() + 2.0), egui::pos2(strip.right(), c.bottom()));
        let pts: Vec<egui::Pos2> = (0..=96)
            .map(|k| {
                let x = k as f32 / 96.0;
                let w = develop::look::mixer_weights(color_band::x_to_hue(x), &s.hsl_width, smooth)[n];
                egui::pos2(reach.left() + reach.width() * x, reach.bottom() - reach.height() * w.clamp(0.0, 1.0))
            })
            .collect();
        p.add(egui::Shape::line(pts, Stroke::new(1.5, lr::TEXT_STRONG())));
    }
    if let Some(h) = hue {
        on_image::strip_marker(&p, strip, strip.left() + strip.width() * color_band::hue_to_x(h));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c_steps_through_the_properties_and_off() {
        assert_eq!(next(None), Some(0));
        assert_eq!(next(Some(0)), Some(1));
        assert_eq!(next(Some(1)), Some(2));
        assert_eq!(next(Some(2)), None);
    }

    #[test]
    fn shift_or_alt_is_finer_for_wheel_and_drag() {
        let i = |shift, alt, wheel| on_image::Input { amount: 1.0, shift, alt, wheel };
        assert_eq!(step_of(i(false, false, true)), WHEEL_STEP);
        assert_eq!(step_of(i(true, false, true)), WHEEL_FINE);
        assert_eq!(step_of(i(false, true, true)), WHEEL_FINE);
        assert!(step_of(i(true, false, false)) < WHEEL_STEP && step_of(i(false, true, false)) < WHEEL_STEP);
    }

    #[test]
    fn the_range_under_the_colour_is_hit() {
        let w = [1.0; NODES];
        for smooth in [false, true] {
            assert_eq!(color_band::NAMES[affected(28.0, &w, smooth)], "Orange");
            assert_eq!(color_band::NAMES[affected(5.0, &w, smooth)], "Rot");
            assert_eq!(color_band::NAMES[affected(355.0, &w, smooth)], "Rot");
            assert_eq!(color_band::NAMES[affected(235.0, &w, smooth)], "Blau");
            assert_eq!(color_band::NAMES[affected(125.0, &w, smooth)], "Grün");
        }
        // an orange pixel of a photo
        let (h, c) = engine::hue_hist::hue_chroma([220, 120, 40]);
        assert!(c > MIN_CHROMA);
        assert_eq!(color_band::NAMES[affected(h, &w, true)], "Orange");
    }

    #[test]
    fn the_colour_is_averaged() {
        // 5 × 5 image: one bright pixel in the middle of grey ones does not decide alone
        let mut rgb = vec![100u8; 5 * 5 * 3];
        rgb[(2 * 5 + 2) * 3] = 255;
        let m = mean_colour(5, 5, &rgb, 0.5, 0.5).unwrap();
        assert_eq!(m, [106, 100, 100]);
        assert!(mean_colour(5, 5, &rgb, 1.5, 0.5).is_none());
    }

    #[test]
    fn a_gesture_changes_its_range_once_and_undo_sees_one_change() {
        // the gesture's range is fixed: moving over another colour while the swing runs keeps changing the same range
        let mut g: Gestures<Grab> = Gestures::default();
        let mut hsl = [[0.0f32; 3]; NODES];
        let wheel = |n| on_image::Frame { over: true, notches: n, released: true, ..Default::default() };
        for (under, n) in [(1usize, 1.0), (5, 2.0)] {
            let start = hsl;
            g.step(wheel(n), DRAG_PER_NOTCH, || Some(Grab { node: under, start: start[under][1], total: 0.0 }), |g, i| {
                g.total += i.amount * WHEEL_STEP;
                hsl[g.node][1] = color_band::snap(g.start + g.total);
            });
        }
        assert_eq!(hsl[1][1], 0.06);
        assert!(hsl.iter().enumerate().all(|(k, v)| k == 1 || v[1] == 0.0));
        assert!(g.running(), "the swing is still one gesture (one history step)");
    }
}
