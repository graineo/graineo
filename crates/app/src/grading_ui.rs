//! Section "Farbtonung" (colour grading) in Edit: one shared circle with the points shadows, midtones, highlights and
//! global (layout "C", user 03.12.2026), or the three classic wheels (menu ⋮ → "Drei Räder", remembered in
//! `settings.json` as `gradingView`).
//!
//! Circle: a shape choice on top (free, one hue, analogous, complementary, split, triad; [`crate::grading_shape`]),
//! start points (two-tone chips that set the three points and the fitting shape), the circle (strength on a square-root
//! scale so small strengths get room), chips that choose the point, then the sliders of the chosen point (hue with a
//! rainbow track, saturation grey → colour, luminance = brilliance per range) and below, in `main`, the sliders of all
//! ranges (balance, transition). The global point acts with process 3 or later only; it is drawn while chosen or set.

use std::sync::Mutex;

use develop::Settings;
use eframe::egui::{self, Color32, Stroke};

use crate::grading_shape::{self as shape, Points, Shape};
use crate::lr;

/// Section title (help card, copy group, menu).
pub const TITLE: &str = "Farbtonung";
const VIEW_KEY: &str = "gradingView";
/// Names of the points (translation keys); index 3 = global.
const NAMES: [&str; 4] = ["Tiefen", "Mitten", "Lichter", "Global"];
const GLOBAL: usize = 3;

struct State {
    /// three wheels instead of the circle (loaded once)
    wheels: Option<bool>,
    /// photo index and its shape (detected once per photo)
    shape: Option<(usize, Shape)>,
    /// chosen point 0 … 3
    selected: usize,
}

static STATE: Mutex<State> = Mutex::new(State { wheels: None, shape: None, selected: 0 });

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Test aid (own data folder only): `GRAINEO_GRADING_TEST="wheels;shape=triad;select=1;start=2@4"` – view, shape,
/// chosen point, a start point clicked after s seconds; opens the section. Nothing is stored.
fn test_spec() -> Option<String> {
    engine::env::var_os("GRAINEO_DATA_DIR")?;
    engine::env::var("GRAINEO_GRADING_TEST").ok()
}

fn test_part(key: &str) -> Option<String> {
    test_spec()?.split(';').find_map(|p| if p == key { Some(String::new()) } else { p.strip_prefix(key).and_then(|r| r.strip_prefix('=')).map(str::to_string) })
}

/// Should the section start open (test aid)?
pub fn test_open() -> bool {
    test_spec().is_some()
}

fn wheels_view() -> bool {
    *state().wheels.get_or_insert_with(|| {
        if test_spec().is_some() {
            return test_part("wheels").is_some();
        }
        !cfg!(test) && crate::ui_memory::value(VIEW_KEY).as_str() == Some("wheels")
    })
}

fn set_wheels_view(on: bool) {
    state().wheels = Some(on);
    if !cfg!(test) && test_spec().is_none() {
        crate::ui_memory::save(VIEW_KEY, serde_json::Value::String(if on { "wheels" } else { "circle" }.into()));
    }
}

/// Is the circle shown (not the three wheels)?
pub fn circle_view() -> bool {
    !wheels_view()
}

/// Menu ⋮ entry of the section (`Section::menu_entries`): the other view.
pub fn menu_entries() -> &'static [&'static str] {
    if wheels_view() {
        &["Ein Kreis"]
    } else {
        &["Drei Räder"]
    }
}

/// The menu entry chosen (`SectionResponse::menu_entry`): switch the view.
pub fn menu_chosen(entry: Option<usize>) {
    if entry == Some(0) {
        set_wheels_view(!wheels_view());
    }
}

fn shape_for(index: usize, p: &Points) -> Shape {
    let mut st = state();
    match st.shape {
        Some((i, sh)) if i == index => sh,
        _ => {
            let sh = test_part("shape").and_then(|v| shape_by_key(&v)).unwrap_or_else(|| shape::detect(p));
            st.shape = Some((index, sh));
            if let Some(sel) = test_part("select").and_then(|v| v.parse().ok()) {
                st.selected = sel;
            }
            sh
        }
    }
}

fn shape_by_key(v: &str) -> Option<Shape> {
    Some(match v {
        "free" => Shape::Free,
        "mono" => Shape::Mono,
        "analogous" => Shape::Analogous,
        "complementary" => Shape::Complementary,
        "split" => Shape::Split,
        "triad" => Shape::Triad,
        _ => return None,
    })
}

/// Symbol and tooltip of a shape in the selector.
fn shape_symbol(sh: Shape) -> &'static str {
    match sh {
        Shape::Free => "○",
        Shape::Mono => "│",
        Shape::Analogous => "◠",
        Shape::Complementary => "—",
        Shape::Split => "Y",
        Shape::Triad => "△",
    }
}

/// Start points: internal name (the chip shows its tooltip [`start_tip`]), [shadows, midtones, highlights], shape.
const STARTS: [(&str, Points, Shape); 5] = [
    ("Blaugrün/Orange", [[195.0, 0.35], [15.0, 0.10], [15.0, 0.30]], Shape::Complementary),
    ("Warm/Kalt", [[225.0, 0.25], [45.0, 0.05], [45.0, 0.25]], Shape::Complementary),
    ("Sepia", [[35.0, 0.25], [35.0, 0.20], [35.0, 0.15]], Shape::Mono),
    ("Kühl entsättigt", [[210.0, 0.20], [210.0, 0.08], [210.0, 0.10]], Shape::Mono),
    ("Cross", [[200.0, 0.30], [100.0, 0.12], [55.0, 0.35]], Shape::Free),
];

fn start_tip(i: usize) -> &'static str {
    match i {
        0 => "Startpunkt Blaugrün/Orange: kühle Tiefen, warme Lichter (danach frei nachziehen, ⌘Z nimmt es zurück)",
        1 => "Startpunkt Warm/Kalt: blaue Tiefen, goldene Lichter",
        2 => "Startpunkt Sepia: alle Bereiche warm braun",
        3 => "Startpunkt Kühl entsättigt: leicht blaue Tönung, Farben zurückgenommen",
        _ => "Startpunkt Cross: Tiefen blaugrün, Mitten grün, Lichter gelb wie Crossentwicklung",
    }
}

/// Wheel index of the kernel for a chosen point (0 … 2 the tonal wheels, 3 global).
fn wheel_of(i: usize) -> usize {
    i.min(3)
}

/// Square-root radial scale: radius fraction of a strength, and back.
fn radius_of(strength: f32) -> f32 {
    strength.clamp(0.0, 1.0).sqrt()
}

fn strength_at(radius: f32) -> f32 {
    radius.clamp(0.0, 1.0).powi(2)
}

/// The whole body of the section except balance and transition (drawn by `main` below it).
pub fn body(ui: &mut egui::Ui, s: &mut Settings, d: &Settings, index: usize) {
    if wheels_view() {
        let w = ((ui.available_width() - 16.0) / 3.0).min(110.0);
        ui.horizontal(|ui| {
            // colours from the picture's tint (grading_color), as on the circle
            let process = s.process;
            lr::color_wheel_with(ui, "Schatten", &mut s.grade_shadows, w, &|h, v| crate::grading_color::color(process, 0, h, v));
            lr::color_wheel_with(ui, "Mitte", &mut s.grade_midtones, w, &|h, v| crate::grading_color::color(process, 1, h, v));
            lr::color_wheel_with(ui, "Lichter", &mut s.grade_highlights, w, &|h, v| crate::grading_color::color(process, 2, h, v));
        });
        return;
    }
    let mut p = shape::points(s);
    let mut sh = shape_for(index, &p);
    let global_ok = s.process >= develop::process::V18;
    // shape
    {
        let options: Vec<(Shape, &str)> = Shape::ALL.iter().map(|&k| (k, shape_symbol(k))).collect();
        let tips: Vec<&str> = Shape::ALL.iter().map(|&k| k.label().1).collect();
        let mut chosen = sh;
        let row = lr::SegRow { tips: &tips, pad: 6.0, fill: false, label_w: 52.0 };
        if lr::labeled_segmented(ui, "Form", &mut chosen, &options, row) && chosen != sh {
            crate::history::reset_gesture();
            p = shape::snap(p, chosen);
            sh = chosen;
            state().shape = Some((index, sh));
        }
    }
    // start points
    ui.horizontal(|ui| {
        lr::field_label_w(ui, crate::tr("Start"), 52.0);
        if let Some(i) = start_chips(ui, s.process).or_else(test_start) {
            crate::history::reset_gesture();
            let (_, pts, start_shape) = STARTS[i];
            p = pts;
            sh = start_shape;
            state().shape = Some((index, sh));
            // "Kühl entsättigt" also takes the colours back where the fine adjustment exists
            if i == 3 && develop::process::modern(s) {
                s.grade_fine.saturation = [-0.25; 3];
            }
        }
    });
    ui.add_space(4.0);
    let mut sel = state().selected;
    if sel == GLOBAL && !global_ok {
        sel = 0;
    }
    let mut global = s.grade_global;
    circle(ui, &mut p, &mut global, sh, &mut sel, global_ok, s.process);
    ui.add_space(4.0);
    // chips
    let options: Vec<(usize, &str)> = (0..if global_ok { 4 } else { 3 }).map(|i| (i, NAMES[i])).collect();
    let tips = ["Tiefen wählen", "Mitten wählen", "Lichter wählen", "Global wählen: tönt alle Bereiche (ab Bildberechnung 1.8)"];
    lr::segmented_full_with_tips(ui, &mut sel, &options, &tips[..options.len()]);
    state().selected = sel;
    // sliders of the chosen point
    lr::subheading(ui, NAMES[sel]);
    let def = if sel == GLOBAL { d.grade_global } else { shape::points(d)[sel] };
    let mut v = if sel == GLOBAL { global } else { p[sel] };
    let mut hue = v[0] as f64;
    if lr::slider_gradient_multi(ui, "Farbton", &mut hue, 0.0..=360.0, def[0] as f64, 1.0, "Farbton dieses Bereichs; mit einer Form drehen die anderen mit", &crate::grading_color::hue_stops(s.process, wheel_of(sel), v[1])) {
        v[0] = hue as f32;
        if sel == GLOBAL {
            global[0] = v[0];
        } else {
            shape::turn(&mut p, sh, sel, v[0]);
        }
    }
    let mut sat = (v[1] * 100.0) as f64;
    if lr::slider_gradient_multi(ui, "Sättigung", &mut sat, 0.0..=100.0, 0.0, 1.0, "Stärke der Tönung (Abstand zur Mitte des Kreises)", &crate::grading_color::strength_stops(s.process, wheel_of(sel), v[0])) {
        v[1] = sat as f32 / 100.0;
        if sel == GLOBAL {
            global[1] = v[1];
        } else {
            p[sel][1] = v[1];
        }
    }
    // luminance = brilliance per range (process 2 or later; none for global)
    let lum_ok = develop::process::modern(s) && sel != GLOBAL;
    ui.add_enabled_ui(lum_ok, |ui| {
        let i = sel.min(2);
        let mut l = (s.grade_fine.brilliance[i] * 100.0) as f64;
        if lr::slider_hint(ui, "Luminanz", &mut l, -100.0..=100.0, 0.0, 1.0, "Hebt oder senkt die Helligkeit dieses Tonbereichs, gegen eine ausgewaschene Tönung (ab Bildberechnung 1.7)") {
            s.grade_fine.brilliance[i] = l as f32 / 100.0;
        }
    });
    if p != shape::points(s) {
        shape::set_points(s, p);
    }
    if global != s.grade_global {
        s.grade_global = global;
    }
}

/// Test aid: click on start point n after s seconds (`start=n@s`), once.
fn test_start() -> Option<usize> {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let v = test_part("start")?;
    let (n, at) = v.split_once('@').map_or((v.as_str(), 0.0), |(n, a)| (n, a.parse().unwrap_or(0.0)));
    let start = *TEST_T0.get_or_init(sysdirs::clock::Instant::now);
    if start.elapsed().as_secs_f64() < at || DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    n.parse().ok().filter(|i: &usize| *i < STARTS.len())
}

static TEST_T0: std::sync::OnceLock<sysdirs::clock::Instant> = std::sync::OnceLock::new();

/// Two-tone chips of the start points (shadows colour left, highlights colour right).
fn start_chips(ui: &mut egui::Ui, process: u8) -> Option<usize> {
    let d = 16.0;
    let gap = 8.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2((d + gap) * STARTS.len() as f32, d + 8.0), egui::Sense::hover());
    let mut clicked = None;
    for (i, (_, pts, _)) in STARTS.iter().enumerate() {
        let c = egui::pos2(rect.left() + d / 2.0 + 3.0 + i as f32 * (d + gap), rect.center().y);
        let resp = ui.interact(egui::Rect::from_center_size(c, egui::vec2(d + 6.0, d + 6.0)), egui::Id::unique(("grading-start", i)), egui::Sense::click());
        let painter = ui.painter();
        if resp.hovered() {
            painter.circle_stroke(c, d / 2.0 + 3.0, Stroke::new(1.0, lr::gray(0x60)));
        }
        // the directions at full display chroma, so the five start points are told apart at a glance
        let (a, b) = (crate::grading_color::strong(process, 0, pts[0][0]), crate::grading_color::strong(process, 2, pts[2][0]));
        // left half shadows, right half highlights
        let half = |from: f32, col: Color32| {
            let mut pts = vec![c];
            for k in 0..=12 {
                let ang = (from + k as f32 * 15.0).to_radians();
                pts.push(c + egui::vec2(ang.cos(), -ang.sin()) * d / 2.0);
            }
            egui::Shape::convex_polygon(pts, col, Stroke::NONE)
        };
        painter.add(half(90.0, a));
        painter.add(half(270.0, b));
        painter.circle_stroke(c, d / 2.0, Stroke::new(1.0, Color32::from_black_alpha(90)));
        if resp.clicked() {
            clicked = Some(i);
        }
        lr::hover_tip(ui, &resp, start_tip(i));
    }
    clicked
}

/// Fill of a point: shadows dark, midtones grey, highlights light (global: a ring with a core).
fn point_fill(i: usize) -> Color32 {
    match i {
        0 => Color32::from_gray(0x24),
        1 => Color32::from_gray(0x80),
        2 => Color32::from_gray(0xe6),
        _ => Color32::from_gray(0xb0),
    }
}

/// The circle with the points.
fn circle(ui: &mut egui::Ui, p: &mut Points, global: &mut [f32; 2], sh: Shape, sel: &mut usize, global_ok: bool, process: u8) {
    let size = ui.available_width().min(200.0);
    let (outer, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), size), egui::Sense::hover());
    let rect = egui::Rect::from_center_size(outer.center(), egui::vec2(size, size));
    let resp = ui.interact(rect, egui::Id::unique("grading-circle"), egui::Sense::click_and_drag());
    let c = rect.center();
    let r = size * 0.5 - 4.0;
    // strength 1 at the inner edge of the hue ring (grading_color::RIM_RING)
    let rp = r - crate::grading_color::RIM_RING;
    let value = |p: &Points, g: &[f32; 2], i: usize| if i == GLOBAL { *g } else { p[i] };
    let at = |v: [f32; 2]| c + shape::dir(v[0]) * rp * radius_of(v[1]);
    let shown = |i: usize, g: &[f32; 2], sel: usize| i < GLOBAL || (global_ok && (sel == GLOBAL || g[1] > 0.0));
    // the point under the pointer: the chosen one first (it lies on top), else the nearest within 12 pt
    let pick = |pos: egui::Pos2, p: &Points, g: &[f32; 2], sel: usize| -> Option<usize> {
        if shown(sel, g, sel) && at(value(p, g, sel)).distance(pos) <= 12.0 {
            return Some(sel);
        }
        (0..4).filter(|&i| shown(i, g, sel)).map(|i| (i, at(value(p, g, i)).distance(pos))).filter(|x| x.1 <= 12.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0)
    };
    let drag_id = egui::Id::unique("grading-circle-drag");
    let mods = ui.input(|i| i.modifiers);
    if resp.drag_started() || resp.clicked() {
        let origin = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos());
        if let Some(i) = origin.and_then(|o| pick(o, p, global, *sel)) {
            *sel = i;
            ui.ctx().data_mut(|m| m.insert_temp(drag_id, Some(i)));
        } else {
            ui.ctx().data_mut(|m| m.insert_temp::<Option<usize>>(drag_id, None));
        }
    }
    let dragged: Option<usize> = ui.ctx().data(|m| m.get_temp(drag_id)).flatten();
    if resp.double_clicked() || (resp.clicked() && mods.alt) {
        // double-click or ⌥-click on a point: neutral
        if let Some(i) = resp.interact_pointer_pos().and_then(|pos| pick(pos, p, global, *sel)) {
            crate::history::reset_gesture();
            if i == GLOBAL {
                global[1] = 0.0;
            } else {
                p[i][1] = 0.0;
            }
        }
    } else if let (true, Some(i), Some(pos)) = (resp.dragged(), dragged, resp.interact_pointer_pos()) {
        let v = pos - c;
        let (hue_on, strength_on) = shape::drag_parts(mods);
        let hue = (-v.y).atan2(v.x).to_degrees().rem_euclid(360.0);
        let strength = strength_at(v.length() / rp);
        if i == GLOBAL {
            if hue_on {
                global[0] = hue;
            }
            if strength_on {
                global[1] = strength;
            }
        } else {
            if hue_on {
                shape::turn(p, sh, i, hue);
            }
            if strength_on {
                p[i][1] = strength;
            }
        }
    }
    if resp.drag_stopped() {
        ui.ctx().data_mut(|m| m.insert_temp::<Option<usize>>(drag_id, None));
    }
    let painter = ui.painter_at(outer);
    // the colours the chosen wheel gives the picture (grading_color, one texture per process, wheel, size and theme)
    let tex = crate::grading_color::disc_texture(ui.ctx(), process, wheel_of(*sel), (r * 2.0 * ui.ctx().pixels_per_point()).round() as usize);
    painter.image(tex.id(), egui::Rect::from_center_size(c, egui::vec2(r * 2.0, r * 2.0)), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
    painter.circle_stroke(c, r, Stroke::new(1.0, lr::gray(0x50)));
    shape::paint_shape_lines(&painter, sh, p, c, |h| c + shape::dir(h) * r);
    let active_drag = dragged.filter(|_| resp.dragged());
    if let Some(i) = active_drag {
        shape::paint_strength_ring(&painter, c, rp, radius_of(value(p, global, i)[1]));
    }
    // points: the chosen one last (on top); hidden ones get a mini dot beside the one covering them
    let mut order: Vec<usize> = (0..4).filter(|&i| shown(i, global, *sel) && i != *sel).collect();
    if shown(*sel, global, *sel) {
        order.push(*sel);
    }
    for &i in order.iter() {
        let pos = at(value(p, global, i));
        let ring = if i == *sel { Stroke::new(2.0, lr::TEXT_STRONG()) } else { Stroke::new(1.0, Color32::from_gray(0x10)) };
        if i == GLOBAL {
            painter.circle_stroke(pos, 7.0, Stroke::new(2.0, point_fill(i)));
            painter.circle_stroke(pos, 8.5, ring);
            painter.circle_filled(pos, 2.5, point_fill(i));
        } else {
            painter.circle(pos, 6.5, point_fill(i), ring);
        }
    }
    // mini dots: in the order of the hidden points, each in its own fill
    let mut used = std::collections::HashMap::<usize, usize>::new();
    for (k, &i) in order.iter().enumerate() {
        let pos = at(value(p, global, i));
        if let Some(&top) = order[k + 1..].iter().find(|&&j| at(value(p, global, j)).distance(pos) < 7.0) {
            let n = used.entry(top).or_insert(0);
            let m = at(value(p, global, top)) + egui::vec2(11.0 + *n as f32 * 7.0, -10.0);
            *n += 1;
            painter.circle(m, 3.0, point_fill(i), Stroke::new(1.0, Color32::from_gray(0x10)));
        }
    }
    // value sign beside the dragged point, pushed outward (never over the centre), painted only
    if let Some(i) = active_drag {
        let v = value(p, global, i);
        paint_value_sign(&painter, ui.style(), outer, c, at(v), i, v, process);
    }
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    let keys = format!("{} · {}", crate::shortcuts::display("grade_strength"), crate::shortcuts::display("grade_hue"));
    let tip = match resp.hover_pos().and_then(|pos| pick(pos, p, global, *sel)) {
        Some(i) => {
            let v = value(p, global, i);
            format!("{} {:.0}° · {:.0} % ({keys})", crate::tr(NAMES[i]), v[0], v[1] * 100.0)
        }
        None => crate::trf!("Punkt ziehen: Farbton und Stärke ({keys})", keys = keys),
    };
    lr::hover_tip(ui, &resp, &tip);
}

/// Small sign „Tiefen 198° · 30 %“ with a colour field, on the card ground with a fine rim, beside point `pos`.
#[allow(clippy::too_many_arguments)]
fn paint_value_sign(painter: &egui::Painter, style: &egui::Style, area: egui::Rect, center: egui::Pos2, pos: egui::Pos2, i: usize, v: [f32; 2], process: u8) {
    let txt = crate::trf!("{name} {h}° · {s} %", name = crate::tr(NAMES[i]), h = v[0].round() as i32 % 360, s = (v[1] * 100.0).round() as i32);
    let galley = painter.layout_no_wrap(txt, egui::TextStyle::Small.resolve(style), lr::TEXT());
    let size = galley.size() + egui::vec2(8.0 + 12.0, 4.0);
    let out = (pos - center).normalized();
    let out = if out.length() > 0.5 { out } else { egui::vec2(1.0, -1.0).normalized() };
    // the near corner of the sign sits 16 pt outward from the point
    let anchor = pos + out * 16.0;
    let min = egui::pos2(if out.x >= 0.0 { anchor.x } else { anchor.x - size.x }, if out.y >= 0.0 { anchor.y } else { anchor.y - size.y });
    let mut rect = egui::Rect::from_min_size(min, size);
    rect = rect.translate(egui::vec2((area.left() - rect.left()).max(0.0) + (area.right() - rect.right()).min(0.0), (area.top() - rect.top()).max(0.0) + (area.bottom() - rect.bottom()).min(0.0)));
    painter.rect(rect, 3.0, lr::PANEL(), Stroke::new(1.0, lr::RULE()), egui::StrokeKind::Inside);
    let swatch = egui::Rect::from_center_size(egui::pos2(rect.left() + 8.0, rect.center().y), egui::vec2(8.0, 8.0));
    painter.rect_filled(swatch, 1.0, crate::grading_color::strong(process, wheel_of(i), v[0]));
    painter.galley(egui::pos2(rect.left() + 16.0, rect.center().y - galley.size().y / 2.0), galley, lr::TEXT());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_root_scale_round_trips_and_gives_small_strengths_room() {
        for s in [0.0, 0.01, 0.1, 0.5, 1.0] {
            assert!((strength_at(radius_of(s)) - s).abs() < 1e-6);
        }
        assert!(radius_of(0.1) > 0.3, "10 % sits a third out");
    }

    #[test]
    fn start_points_fit_their_shape() {
        for (name, pts, sh) in STARTS {
            assert_eq!(shape::snap(pts, sh), pts, "{name}");
            assert!(pts.iter().all(|q| q[1] <= 0.4), "{name}: moderate strengths");
        }
    }
}
