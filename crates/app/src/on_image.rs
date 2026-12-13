//! Shared input and look of the "on the photo" modes (1.8): tones (T, `tone_eq_ui`), colours (C, `color_adjust`) and
//! white balance (W, `wb_adjust`).
//!
//! Input rules, the same in every mode:
//! - a notched mouse wheel (`MouseWheelUnit::Line`/`Page`) changes the value; one swing is one gesture,
//! - click and drag vertically changes it as well; the target is fixed when the drag starts,
//! - two fingers on a trackpad (`MouseWheelUnit::Point`) never change anything: they pan and zoom as always,
//! - ⌘ + wheel is left to the zoom.
//!
//! A gesture (one drag, or one wheel swing that ends [`SWING_END`] after its last notch) is one step of the history:
//! the history waits while [`Gestures::running`].

use std::time::Duration;
use sysdirs::clock::Instant;

use eframe::egui::{self, Color32, Stroke};

use crate::lr;

/// A wheel swing ends this long after its last notch (one history step per swing).
pub const SWING_END: Duration = Duration::from_millis(450);

/// Notches of a real mouse wheel in this frame and whether ⇧ was held (winit reports a wheel without precise deltas
/// as lines on macOS, trackpads and the Magic Mouse as points). ⌘ + wheel is left to the zoom.
pub fn wheel_notches(i: &egui::InputState) -> (f32, bool) {
    let mut n = 0.0;
    let mut shift = false;
    for e in &i.raw.events {
        if let egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page, delta, modifiers, .. } = e {
            if !modifiers.command {
                // with ⇧ macOS turns the wheel into a horizontal one
                n += delta.y + delta.x;
                shift |= modifiers.shift;
            }
        }
    }
    (n, shift)
}

/// What the input of one frame does to a mode (read by [`Frame::read`], made by hand in tests).
#[derive(Clone, Copy, Debug, Default)]
pub struct Frame {
    /// the pointer is over the photo
    pub over: bool,
    /// a primary drag started (past egui's click threshold: a click never starts a drag)
    pub drag_started: bool,
    /// the primary button drags, and how far it moved vertically (points, down positive)
    pub dragging: bool,
    pub dy: f32,
    /// the drag ended or the button is up
    pub released: bool,
    pub shift: bool,
    pub alt: bool,
    /// notches of a real mouse wheel and whether ⇧ was held with them
    pub notches: f32,
    pub wheel_shift: bool,
}

impl Frame {
    pub fn read(ui: &egui::Ui, resp: &egui::Response, over: bool) -> Self {
        let (shift, alt, down) = ui.input(|i| (i.modifiers.shift, i.modifiers.alt, i.pointer.primary_down()));
        let (notches, wheel_shift) = if over { ui.input(wheel_notches) } else { (0.0, false) };
        Frame {
            over,
            drag_started: resp.drag_started_by(egui::PointerButton::Primary),
            dragging: resp.dragged_by(egui::PointerButton::Primary),
            dy: resp.drag_delta().y,
            released: resp.drag_stopped() || !down,
            shift,
            alt,
            notches: notches + test_wheel(),
            wheel_shift,
        }
    }
}

/// One change of a mode: `amount` in wheel notches (a drag converts its points, up positive), the modifiers held, and
/// whether it came from the wheel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Input {
    pub amount: f32,
    pub shift: bool,
    pub alt: bool,
    pub wheel: bool,
}

/// The running drag and wheel swing of a mode; `T` is what a gesture acts on (fixed when it starts) plus the values
/// at its start.
#[derive(Debug)]
pub struct Gestures<T> {
    swing: Option<(T, Instant)>,
    drag: Option<T>,
}

impl<T> Default for Gestures<T> {
    fn default() -> Self {
        Self { swing: None, drag: None }
    }
}

impl<T> Gestures<T> {
    /// Is a gesture still running (a drag, or a swing that may go on)?
    pub fn running(&self) -> bool {
        self.drag.is_some() || self.swing.as_ref().is_some_and(|(_, last)| last.elapsed() < SWING_END)
    }

    /// The target of the running gesture.
    pub fn active(&self) -> Option<&T> {
        self.drag.as_ref().or(self.swing.as_ref().map(|(t, _)| t))
    }

    /// Apply one frame: `begin` makes the target of a new gesture (`None`: nothing under the pointer, nothing
    /// changes), `apply` gets every change; `drag_per_notch` points of vertical drag count as one notch. Returns
    /// whether a wheel swing moved (the caller asks for a repaint after [`SWING_END`] so the history sees its end).
    pub fn step(&mut self, f: Frame, drag_per_notch: f32, mut begin: impl FnMut() -> Option<T>, mut apply: impl FnMut(&mut T, Input)) -> bool {
        if f.drag_started {
            self.drag = if f.over { begin() } else { None };
        }
        if let Some(t) = self.drag.as_mut() {
            if f.dragging && f.dy != 0.0 {
                apply(t, Input { amount: -f.dy / drag_per_notch, shift: f.shift, alt: f.alt, wheel: false });
            }
        }
        if f.released && !f.dragging {
            self.drag = None;
        }
        if self.swing.as_ref().is_some_and(|(_, last)| last.elapsed() >= SWING_END) {
            self.swing = None;
        }
        if f.notches == 0.0 || self.drag.is_some() || !f.over {
            return false;
        }
        if self.swing.is_none() {
            self.swing = begin().map(|t| (t, Instant::now()));
        }
        let Some((t, last)) = self.swing.as_mut() else { return false };
        *last = Instant::now();
        apply(t, Input { amount: f.notches, shift: f.wheel_shift, alt: f.alt, wheel: true });
        true
    }
}

// ---------------------------------------------------------------------------------------------------------------
// look

/// Size of the box beside the pointer.
pub const BOX: egui::Vec2 = egui::vec2(224.0, 92.0);
/// Distance of the box from the pointer.
const GAP: f32 = 22.0;

/// Where the box of a mode goes: below right of the pointer, flipped at the edges of `area`.
pub fn box_at(area: egui::Rect, p: egui::Pos2, size: egui::Vec2) -> egui::Rect {
    let x = if p.x + GAP + size.x <= area.right() - 4.0 { p.x + GAP } else { p.x - GAP - size.x };
    let y = if p.y + GAP + size.y <= area.bottom() - 4.0 { p.y + GAP } else { p.y - GAP - size.y };
    egui::Rect::from_min_size(egui::pos2(x.max(area.left() + 4.0), y.max(area.top() + 4.0)), size)
}

/// Paint the floating surface of a mode box with its title (caps) and, on the right, `steps` small marks of which
/// the `active` one is lit (the property the mode changes). Returns a painter faded with the lights and the content
/// rect below the title, or `None` while the lights hide it.
pub fn paint_box(ui: &egui::Ui, painter: &egui::Painter, rect: egui::Rect, id: &str, title: &str, steps: usize, active: usize) -> Option<(egui::Painter, egui::Rect)> {
    let gone = crate::panel_buttons::lights_off_fade(ui.ctx(), egui::Id::unique(if id == "wb" { "on-image-box-wb" } else { "on-image-box-color" }));
    if gone >= 1.0 {
        return None;
    }
    let mut p = painter.clone();
    p.multiply_opacity(0.94 * (1.0 - gone));
    crate::float_backdrop::paint(&p, rect, lr::RADIUS_SURFACE);
    let text = lr::TEXT_STRONG();
    let g = lr::caps(&p, title, lr::semibold(lr::UI_SIZE), text);
    let top = rect.top() + 14.0;
    p.galley(egui::pos2(rect.left() + 8.0, top - g.size().y / 2.0), g, text);
    for k in 0..steps {
        let c = egui::pos2(rect.right() - 12.0 - 12.0 * (steps - 1 - k) as f32, top);
        if k == active {
            p.circle_filled(c, 3.5, text);
        } else {
            p.circle_stroke(c, 3.0, Stroke::new(1.0, lr::TEXT_DIM()));
        }
    }
    let content = egui::Rect::from_min_max(egui::pos2(rect.left() + 8.0, rect.top() + 26.0), egui::pos2(rect.right() - 8.0, rect.bottom() - 6.0));
    Some((p, content))
}

/// Crosshair and ring at the pointer (never the panning hand).
pub fn ring(ctx: &egui::Context, painter: &egui::Painter, p: egui::Pos2, radius: f32) {
    ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
    painter.circle_stroke(p, radius + 1.0, Stroke::new(1.0, Color32::from_black_alpha(140)));
    painter.circle_stroke(p, radius, Stroke::new(1.5, Color32::from_white_alpha(220)));
}

/// A thin marker on a strip at `x`: white with a dark outline (readable over any colour).
pub fn strip_marker(p: &egui::Painter, strip: egui::Rect, x: f32) {
    let x = x.clamp(strip.left(), strip.right());
    p.vline(x, (strip.top() - 3.0)..=(strip.bottom() + 3.0), Stroke::new(3.0, Color32::from_black_alpha(160)));
    p.vline(x, (strip.top() - 3.0)..=(strip.bottom() + 3.0), Stroke::new(1.5, Color32::WHITE));
}

// ---------------------------------------------------------------------------------------------------------------
// test aid (own data folder only): GRAINEO_ONIMAGE_TEST="mode=color|color:sat|color:lum|wb[:tint];on=<s>;pointer=<u>,<v>;wheel=<n>@<s>"

#[derive(Debug, Default, PartialEq)]
pub struct TestAid {
    pub mode: String,
    pub on: f32,
    pub pointer: Option<[f32; 2]>,
    pub wheel: Option<(f32, f32)>,
}

pub fn parse_test(v: &str) -> TestAid {
    let mut t = TestAid { on: 3.0, ..Default::default() };
    for part in v.split(';') {
        let Some((k, v)) = part.split_once('=') else { continue };
        match k.trim() {
            "mode" => t.mode = v.trim().to_string(),
            "on" => t.on = v.trim().parse().unwrap_or(3.0),
            "pointer" => t.pointer = v.split_once(',').and_then(|(a, b)| Some([a.trim().parse().ok()?, b.trim().parse().ok()?])),
            "wheel" => t.wheel = v.split_once('@').and_then(|(n, s)| Some((n.trim().parse().ok()?, s.trim().parse().ok()?))),
            _ => {}
        }
    }
    t
}

pub fn test_aid() -> Option<&'static TestAid> {
    static AID: std::sync::OnceLock<Option<TestAid>> = std::sync::OnceLock::new();
    AID.get_or_init(|| {
        engine::env::var_os("GRAINEO_DATA_DIR")?;
        engine::env::var("GRAINEO_ONIMAGE_TEST").ok().map(|v| parse_test(&v))
    })
    .as_ref()
}

fn test_clock() -> f32 {
    static FIRST: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    FIRST.get_or_init(Instant::now).elapsed().as_secs_f32()
}

/// The test mode to switch on now (once, `on` seconds after the photo was first drawn).
pub fn test_mode_due(ctx: &egui::Context) -> Option<&'static str> {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let t = test_aid()?;
    if DONE.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    if test_clock() < t.on {
        ctx.request_repaint_after(Duration::from_millis(200));
        return None;
    }
    DONE.store(true, std::sync::atomic::Ordering::Relaxed);
    Some(t.mode.as_str())
}

/// The stand-in pointer (fractions of the shown photo) of the test aid.
pub fn test_pointer(image: egui::Rect) -> Option<egui::Pos2> {
    let [u, v] = test_aid()?.pointer?;
    Some(image.min + egui::vec2(u, v) * image.size())
}

/// Wheel notches of the test aid (once, at their time).
fn test_wheel() -> f32 {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let Some((n, at)) = test_aid().and_then(|t| t.wheel) else { return 0.0 };
    if DONE.load(std::sync::atomic::Ordering::Relaxed) || test_clock() < at {
        return 0.0;
    }
    DONE.store(true, std::sync::atomic::Ordering::Relaxed);
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wheel(n: f32) -> Frame {
        Frame { over: true, notches: n, released: true, ..Default::default() }
    }

    #[test]
    fn trackpad_swipe_never_changes_a_value() {
        let ctx = egui::Context::default();
        let ev = |unit, delta: egui::Vec2| egui::Event::MouseWheel { unit, delta, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: egui::Modifiers::NONE };
        let mut got = Vec::new();
        for events in [vec![ev(egui::MouseWheelUnit::Point, egui::vec2(0.0, 40.0))], vec![ev(egui::MouseWheelUnit::Line, egui::vec2(0.0, 2.0))]] {
            let _ = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| got.push(ui.input(wheel_notches)));
        }
        assert_eq!(got[0].0, 0.0, "trackpad points are no notches");
        assert_eq!(got[1].0, 2.0);
        // and a frame without notches and without a drag changes nothing
        let mut g: Gestures<f32> = Gestures::default();
        let mut calls = 0;
        assert!(!g.step(Frame { over: true, released: true, ..Default::default() }, 10.0, || Some(0.0), |_, _| calls += 1));
        assert_eq!(calls, 0);
        assert!(!g.running());
    }

    #[test]
    fn wheel_and_drag_change_and_keep_their_target() {
        let mut g: Gestures<(usize, f32)> = Gestures::default();
        let mut target = 3;
        let add = |t: &mut (usize, f32), i: Input| t.1 += i.amount;
        assert!(g.step(wheel(1.0), 10.0, || Some((target, 0.0)), add));
        target = 5;
        g.step(wheel(2.0), 10.0, || Some((target, 0.0)), add);
        assert_eq!(g.active(), Some(&(3, 3.0)), "one swing keeps the target it started on");
        assert!(g.running());
        // a drag: up 20 points = 2 notches, its target fixed when it starts
        let mut g: Gestures<(usize, f32)> = Gestures::default();
        g.step(Frame { over: true, drag_started: true, dragging: true, dy: -20.0, ..Default::default() }, 10.0, || Some((7, 0.0)), add);
        assert_eq!(g.active(), Some(&(7, 2.0)));
        g.step(Frame { over: true, dragging: true, dy: 5.0, ..Default::default() }, 10.0, || Some((1, 0.0)), add);
        assert_eq!(g.active(), Some(&(7, 1.5)));
        g.step(Frame { over: true, released: true, ..Default::default() }, 10.0, || None, add);
        assert!(g.active().is_none() && !g.running(), "release ends the drag");
        // nothing under the pointer: nothing starts
        let mut g: Gestures<(usize, f32)> = Gestures::default();
        g.step(wheel(1.0), 10.0, || None, add);
        assert!(g.active().is_none());
        // off the photo: the wheel does nothing
        g.step(Frame { over: false, notches: 1.0, ..Default::default() }, 10.0, || Some((1, 0.0)), add);
        assert!(g.active().is_none());
    }

    #[test]
    fn box_flips_at_the_edges() {
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        assert_eq!(box_at(area, egui::pos2(100.0, 100.0), BOX).min, egui::pos2(122.0, 122.0));
        let r = box_at(area, egui::pos2(790.0, 590.0), BOX);
        assert!(area.contains_rect(r) && r.max.x < 790.0 && r.max.y < 590.0);
    }

    #[test]
    fn test_aid_parses() {
        let t = parse_test("mode=color:sat;pointer=0.4,0.5;wheel=3@6");
        assert_eq!(t.mode, "color:sat");
        assert_eq!(t.pointer, Some([0.4, 0.5]));
        assert_eq!(t.wheel, Some((3.0, 6.0)));
        assert_eq!(t.on, 3.0);
    }
}
