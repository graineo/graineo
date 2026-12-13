//! White balance on the photo (W, 1.8): the pipette mode gains the input of the photo modes (on_image.rs).
//!
//! W steps like C (`color_adjust`): W switches the mode on for the temperature, W again for the tint, a third W ends it;
//! Esc ends it at any time. A notched wheel or a vertical drag changes the chosen value, ⇧ (or ⌥) finer, as in C.
//! A click still sets the spot under the pointer neutral (temperature and tint) and the mode stays on, as C stays on:
//! the value can be fine-tuned right after; ⇧-click adds one more sample (the mean of all). A click and a drag are told
//! apart by egui's drag threshold: a press that moves less is a click (pipette), one that moves further is a drag (no
//! pipette sample). Two fingers on a trackpad never change anything.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use eframe::egui::{self, Color32, Stroke};

use develop::Settings;

use crate::lr;
use crate::on_image::{self, Gestures};

/// Points of vertical drag per notch; ⇧ or ⌥ (wheel and drag): a fifth as fast, as in C.
const DRAG_PER_NOTCH: f32 = 4.0;
const FINE: f32 = 0.2;
/// Height of the box (two value rows and the bar).
const BOX_H: f32 = 84.0;

/// Which white balance the photo has.
#[derive(Clone, Copy)]
pub enum Kind<'a> {
    /// Sigma: relative temperature and tint −1 … +1
    Sigma,
    /// another camera's RAW: Kelvin and tint
    Raw(&'a rawdev::RawFacts),
    /// a finished image (JPEG …): relative −100 … +100
    Finished(&'a rawdev::RawFacts),
}

impl<'a> Kind<'a> {
    pub fn of(doc: Option<&'a rawdev::RawFacts>) -> Self {
        match doc {
            None => Kind::Sigma,
            Some(d) if d.finished => Kind::Finished(d),
            Some(d) => Kind::Raw(d),
        }
    }

    /// (temperature, tint) as the sliders show them.
    pub fn read(self, s: &Settings) -> (f32, f32) {
        match self {
            Kind::Sigma => (s.wb_temp, s.wb_tint),
            Kind::Raw(d) => d.temp_tint(s),
            Kind::Finished(d) => {
                let (t, g) = d.temp_tint(s);
                rawdev::wb::relative_from(t, g)
            }
        }
    }

    /// Store (temperature, tint) as the sliders would.
    pub fn write(self, s: &mut Settings, (t, g): (f32, f32)) {
        match self {
            Kind::Sigma => {
                s.wb_temp = round(t, 0.01).clamp(-1.0, 1.0);
                s.wb_tint = round(g, 0.01).clamp(-1.0, 1.0);
            }
            Kind::Raw(_) => {
                s.raw.wb_mode = "custom".into();
                s.raw.temperature = t.clamp(1500.0, 50000.0).round();
                s.raw.tint = g.clamp(-150.0, 150.0).round();
            }
            Kind::Finished(_) => {
                let (k, _) = rawdev::wb::relative_to(t.clamp(-100.0, 100.0).round(), 0.0);
                let (_, tint) = rawdev::wb::relative_to(0.0, g.clamp(-100.0, 100.0).round());
                s.raw.wb_mode = "custom".into();
                s.raw.temperature = k;
                s.raw.tint = tint;
            }
        }
    }

    /// The value after `notches` from `start`: + warmer / more magenta. Kelvin go in equal steps of mired.
    pub fn moved(self, start: (f32, f32), tint: bool, notches: f32) -> (f32, f32) {
        let (t, g) = start;
        match (self, tint) {
            (Kind::Sigma, false) => (t + 0.01 * notches, g),
            (Kind::Sigma, true) => (t, g + 0.01 * notches),
            (Kind::Raw(_), false) => (1e6 / (1e6 / t.max(1.0) - 3.0 * notches).max(20.0), g),
            (Kind::Raw(_), true) => (t, g + notches),
            (Kind::Finished(_), false) => (t + notches, g),
            (Kind::Finished(_), true) => (t, g + notches),
        }
    }

    /// The notches [`Kind::moved`] may go from `start` before [`Kind::write`] clamps the value: a gesture's total stays
    /// inside, so turning back at a limit acts at once (no dead zone of notches beyond it).
    pub fn notch_range(self, (t, g): (f32, f32), tint: bool) -> (f32, f32) {
        let (lo, hi) = match (self, tint) {
            (Kind::Sigma, false) => ((-1.0 - t) / 0.01, (1.0 - t) / 0.01),
            (Kind::Sigma, true) => ((-1.0 - g) / 0.01, (1.0 - g) / 0.01),
            (Kind::Raw(_), false) => {
                let m = 1e6 / t.max(1.0);
                ((m - 1e6 / 1500.0) / 3.0, (m - 20.0) / 3.0)
            }
            (Kind::Raw(_), true) => (-150.0 - g, 150.0 - g),
            (Kind::Finished(_), false) => (-100.0 - t, 100.0 - t),
            (Kind::Finished(_), true) => (-100.0 - g, 100.0 - g),
        };
        // a start outside the range never jumps: the total may stay at 0
        (lo.min(0.0), hi.max(0.0))
    }

    /// Position 0 … 1 of a value on the bar (Kelvin in mired between 2000 and 12000 K, warm to the right).
    fn bar(self, v: f32, tint: bool) -> f32 {
        let f = match (self, tint) {
            (Kind::Sigma, _) => (v + 1.0) / 2.0,
            (Kind::Raw(_), false) => (1e6 / 2000.0 - 1e6 / v.max(1.0)) / (1e6 / 2000.0 - 1e6 / 12000.0),
            (Kind::Raw(_), true) => (v + 150.0) / 300.0,
            (Kind::Finished(_), _) => (v + 100.0) / 200.0,
        };
        f.clamp(0.0, 1.0)
    }

    fn text(self, v: f32, tint: bool) -> String {
        use crate::menu::i18n::DeComma;
        match (self, tint) {
            (Kind::Sigma, _) => lr::slider_value_text(v as f64, 2, true, false).de_comma(),
            (Kind::Raw(_), false) => format!("{:.0} K", v),
            _ => lr::slider_value_text(v.round() as f64, 0, true, false),
        }
    }
}

/// Factor of one input: ⇧ or ⌥ (wheel or drag) make it finer, as in C.
fn fine(i: on_image::Input) -> f32 {
    if i.shift || i.alt { FINE } else { 1.0 }
}

fn round(v: f32, step: f32) -> f32 {
    (v / step).round() * step
}

/// One gesture: tint or temperature (the step of the mode when it starts) and the values at its start.
#[derive(Clone, Copy, Debug)]
struct Grab {
    tint: bool,
    start: (f32, f32),
    total: f32,
}

/// The gestures and the photo (index) they belong to: another photo starts afresh.
static GESTURES: Mutex<Option<(usize, Gestures<Grab>)>> = Mutex::new(None);
/// The mode's second step: the tint is changed (else the temperature).
static TINT: AtomicBool = AtomicBool::new(false);

/// W (shortcut): off → temperature → tint → off, as C steps through its properties. Returns whether the mode is on.
pub fn cycle(on: bool) -> bool {
    let (on, tint) = next(on, TINT.load(Ordering::Relaxed));
    TINT.store(tint, Ordering::Relaxed);
    engine::log(&format!("white balance photo mode {}", if !on { "off" } else if tint { "tint" } else { "temperature" }));
    on
}

/// The step after W: (on, tint).
fn next(on: bool, tint: bool) -> (bool, bool) {
    match (on, tint) {
        (false, _) => (true, false),
        (true, false) => (true, true),
        (true, true) => (false, false),
    }
}

/// Is the tint the value changed (second step)?
pub fn tint_step() -> bool {
    TINT.load(Ordering::Relaxed)
}

fn gestures() -> std::sync::MutexGuard<'static, Option<(usize, Gestures<Grab>)>> {
    GESTURES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Is a change still running (the history waits for its end)?
pub fn gesture_running() -> bool {
    gestures().as_ref().is_some_and(|(_, g)| g.running())
}

/// The pipette was switched off (W, Esc, the button): forget a running gesture; the next start is the temperature.
pub fn reset() {
    if gestures().is_some() {
        *gestures() = None;
    }
    TINT.store(false, Ordering::Relaxed);
}

/// Should the test aid switch the W mode on now? (`mode=wb` in GRAINEO_ONIMAGE_TEST; `wb:tint` as after W W)
pub fn test_due(ctx: &egui::Context) -> bool {
    let due = on_image::test_aid().is_some_and(|t| t.mode.starts_with("wb")) && on_image::test_mode_due(ctx).is_some();
    if due && on_image::test_aid().is_some_and(|t| t.mode == "wb:tint") {
        TINT.store(true, Ordering::Relaxed);
    }
    due
}

/// While the pipette is on: wheel and drag change the temperature or, in the second step, the tint (⇧ or ⌥ finer); the
/// box beside `beside` (the pipette's loupe, else the pointer) shows both values and a bar of the one changed.
#[allow(clippy::too_many_arguments)]
pub fn photo_mode(ui: &egui::Ui, resp: &egui::Response, painter: &egui::Painter, area: egui::Rect, pointer: Option<egui::Pos2>, beside: Option<egui::Rect>, kind: Kind, index: usize, s: &mut Settings) {
    let ctx = ui.ctx();
    let mut guard = gestures();
    let g = of_photo(&mut guard, index);
    let f = on_image::Frame::read(ui, resp, pointer.is_some());
    let step_tint = tint_step();
    let now = kind.read(s);
    let mut changed = None;
    let swung = g.step(f, DRAG_PER_NOTCH, || Some(Grab { tint: step_tint, start: now, total: 0.0 }), |g, i| {
        let (lo, hi) = kind.notch_range(g.start, g.tint);
        g.total = (g.total + i.amount * fine(i)).clamp(lo, hi);
        changed = Some(kind.moved(g.start, g.tint, g.total));
    });
    if let Some(v) = changed {
        kind.write(s, v);
    }
    if swung {
        ctx.request_repaint_after(on_image::SWING_END + Duration::from_millis(50));
    }
    let tint = g.active().map_or(step_tint, |g| g.tint);
    drop(guard);
    let Some(p) = pointer else { return };
    let size = egui::vec2(on_image::BOX.x, BOX_H);
    let rect = beside.map_or_else(|| on_image::box_at(area, p, size), |l| beside_loupe(area, p, l, size));
    paint(ui, painter, rect, kind, kind.read(s), tint);
}

/// Where the box goes next to the pipette's loupe `l`: on the side of the loupe away from the pointer `p` (the loupe
/// stands below right of the pointer or flipped at the edges), its edge nearer to the pointer in line with the
/// loupe's. So the box, wider than the loupe, never lies over the point being sampled.
fn beside_loupe(area: egui::Rect, p: egui::Pos2, l: egui::Rect, size: egui::Vec2) -> egui::Rect {
    let x = if l.center().x >= p.x { l.left() } else { l.right() - size.x };
    let x = x.clamp(area.left() + 4.0, (area.right() - 4.0 - size.x).max(area.left() + 4.0));
    let below = l.bottom() + 6.0;
    let above = l.top() - 6.0 - size.y;
    let fits = |y: f32| y >= area.top() + 4.0 && y + size.y <= area.bottom() - 4.0;
    let clear = |y: f32| !egui::Rect::from_min_size(egui::pos2(x, y), size).expand(8.0).contains(p);
    let order = if l.center().y >= p.y { [below, above] } else { [above, below] };
    match order.into_iter().find(|&y| fits(y) && clear(y)) {
        Some(y) => egui::Rect::from_min_size(egui::pos2(x, y), size),
        // no room above or below the loupe: beside it, on the side away from the pointer
        None => {
            let x = if l.center().x >= p.x { l.right() + 6.0 } else { l.left() - 6.0 - size.x };
            let x = x.clamp(area.left() + 4.0, (area.right() - 4.0 - size.x).max(area.left() + 4.0));
            let y = l.top().clamp(area.top() + 4.0, (area.bottom() - 4.0 - size.y).max(area.top() + 4.0));
            egui::Rect::from_min_size(egui::pos2(x, y), size)
        }
    }
}

#[cfg(test)]
mod beside_loupe_tests {
    use super::*;

    /// The box never covers the pointer, wherever the loupe was flipped to (GitHub issue 15: pointer near the right
    /// edge, loupe above left, the box below the loupe lay over the pointer).
    #[test]
    fn box_never_covers_the_pointer() {
        let area = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(600.0, 330.0));
        let size = egui::vec2(on_image::BOX.x, BOX_H);
        let lens = egui::vec2(150.0, 147.0);
        let mut y = area.top() + 1.0;
        while y < area.bottom() {
            let mut x = area.left() + 1.0;
            while x < area.right() {
                let p = egui::pos2(x, y);
                // the loupe's own placement (`wb_picker::paint_loupe`)
                let lx = if p.x + 22.0 + lens.x <= area.right() - 4.0 { p.x + 22.0 } else { p.x - 22.0 - lens.x };
                let ly = if p.y + 22.0 + lens.y <= area.bottom() - 4.0 { p.y + 22.0 } else { p.y - 22.0 - lens.y };
                let l = egui::Rect::from_min_size(egui::pos2(lx.max(area.left() + 4.0), ly.max(area.top() + 4.0)), lens);
                let r = beside_loupe(area, p, l, size);
                assert!(!r.contains(p), "box {r:?} over the pointer {p:?} (loupe {l:?})");
                assert!(r.left() >= area.left() && r.right() <= area.right(), "box {r:?} leaves the area");
                x += 7.0;
            }
            y += 7.0;
        }
    }
}

/// The gestures of photo `index`: those of another photo (changed while the mode stays on) never go on here.
fn of_photo<T: Default>(slot: &mut Option<(usize, T)>, index: usize) -> &mut T {
    if slot.as_ref().is_some_and(|(i, _)| *i != index) {
        *slot = None;
    }
    &mut slot.get_or_insert_with(|| (index, T::default())).1
}

fn paint(ui: &egui::Ui, painter: &egui::Painter, rect: egui::Rect, kind: Kind, (t, g): (f32, f32), tint: bool) {
    let Some((p, c)) = on_image::paint_box(ui, painter, rect, "wb", "Weißabgleich", 2, tint as usize) else { return };
    let small = egui::FontId::proportional(lr::UI_SIZE - 1.0);
    for (k, (label, v)) in [("Temperatur", t), ("Tönung", g)].into_iter().enumerate() {
        let on = (k == 1) == tint;
        let y = c.top() + 8.0 + 16.0 * k as f32;
        let col = if on { lr::TEXT_STRONG() } else { lr::TEXT_DIM() };
        p.text(egui::pos2(c.left(), y), egui::Align2::LEFT_CENTER, crate::tr(label), small.clone(), col);
        p.text(egui::pos2(c.right(), y), egui::Align2::RIGHT_CENTER, kind.text(v, k == 1), small.clone(), col);
    }
    let bar = egui::Rect::from_min_max(egui::pos2(c.left(), c.bottom() - 10.0), egui::pos2(c.right(), c.bottom() - 2.0));
    let [a, b]: [Color32; 2] = if tint { lr::GRADIENT_TINT } else { lr::GRADIENT_TEMP };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(bar.left_top(), a);
    mesh.colored_vertex(bar.left_bottom(), a);
    mesh.colored_vertex(bar.right_top(), b);
    mesh.colored_vertex(bar.right_bottom(), b);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    p.add(egui::Shape::mesh(mesh));
    p.rect_stroke(bar, 0.0, Stroke::new(1.0, lr::overlay(60)), egui::StrokeKind::Outside);
    let x = bar.left() + bar.width() * kind.bar(if tint { g } else { t }, tint);
    on_image::strip_marker(&p, bar, x);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sigma_steps_and_rounds() {
        let k = Kind::Sigma;
        assert_eq!(k.moved((0.1, 0.0), false, 3.0), (0.13, 0.0));
        assert_eq!(k.moved((0.1, 0.2), true, -2.0), (0.1, 0.18));
        let mut s = Settings::default();
        k.write(&mut s, (1.4, -0.123));
        assert_eq!((s.wb_temp, s.wb_tint), (1.0, -0.12));
    }

    /// W steps like C: temperature, tint, off; ⇧ and ⌥ are finer for the wheel and the drag alike.
    #[test]
    fn w_steps_temperature_tint_off_and_shift_is_finer() {
        assert_eq!(next(false, false), (true, false));
        assert_eq!(next(true, false), (true, true));
        assert_eq!(next(true, true), (false, false));
        assert_eq!(next(false, true), (true, false), "off always starts with the temperature");
        let i = |shift, alt, wheel| on_image::Input { amount: 1.0, shift, alt, wheel };
        assert_eq!(fine(i(false, false, true)), 1.0);
        assert_eq!(fine(i(true, false, true)), FINE);
        assert_eq!(fine(i(true, false, false)), FINE);
        assert_eq!(fine(i(false, true, false)), FINE);
        assert_eq!(fine(i(false, true, true)), FINE);
    }

    /// At a limit the total stops: turning back acts with the first notch (no dead zone, as C).
    #[test]
    fn total_stays_inside_the_limits() {
        let k = Kind::Sigma;
        let (lo, hi) = k.notch_range((0.95, 0.0), false);
        assert!((hi - 5.0).abs() < 1e-3 && (lo + 195.0).abs() < 1e-3);
        let mut total: f32 = 0.0;
        for _ in 0..50 {
            total = (total + 1.0).clamp(lo, hi);
        }
        total = (total - 1.0).clamp(lo, hi);
        let mut s = Settings::default();
        k.write(&mut s, k.moved((0.95, 0.0), false, total));
        assert!((s.wb_temp - 0.99).abs() < 1e-5, "{}", s.wb_temp);
        let (lo, hi) = Kind::Sigma.notch_range((0.0, -1.0), true);
        assert_eq!((lo, hi.round()), (0.0, 200.0));
        // outside the range (an older value): never a jump
        let (lo, hi) = Kind::Sigma.notch_range((1.5, 0.0), false);
        assert!(lo < 0.0 && hi == 0.0);
    }

    /// The gestures belong to one photo: another photo starts afresh.
    #[test]
    fn gestures_bound_to_the_photo() {
        let mut slot: Option<(usize, Vec<u8>)> = None;
        of_photo(&mut slot, 3).push(1);
        assert_eq!(of_photo(&mut slot, 3), &vec![1]);
        assert!(of_photo(&mut slot, 4).is_empty());
    }

    #[test]
    fn bar_positions() {
        assert_eq!(Kind::Sigma.bar(0.0, false), 0.5);
        assert_eq!(Kind::Sigma.bar(-1.0, true), 0.0);
    }
}
