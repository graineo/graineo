//! Brush size and hardness by mouse wheel (a deliberate exception to "the wheel never changes values"):
//! while a brush is active and the pointer is over the photo, ⇧ + wheel changes the size and ⌃⇧ + wheel (macOS also
//! ⌘⇧; Windows/Linux Ctrl+Shift) the hardness. Without a modifier the wheel keeps zooming and scrolling.
//!
//! A notched wheel moves in fixed steps (size ×1.1 per notch, hardness ±5 %); a trackpad changes smoothly in proportion
//! to its delta (50 points = one notch). macOS turns ⇧ + wheel into a horizontal scroll, so x and y count alike.
//!
//! How it works: every brush tool calls [`arm`] in each frame it shows its ring over the photo. The next frame's raw
//! input ([`filter`], from `raw_input_hook`) then takes the matching wheel events away before egui sees them (no zoom,
//! no scroll, no horizontal pan) and keeps them for the tool, which gets them from its next [`arm`].

use eframe::egui;
use std::sync::Mutex;
use sysdirs::clock::Instant;

/// Size factor per wheel notch.
pub const SIZE_STEP: f32 = 1.1;
/// Hardness change per wheel notch (fraction of 0…1).
pub const HARDNESS_STEP: f32 = 0.05;
/// Trackpad points that count as one notch.
pub const POINTS_PER_NOTCH: f32 = 50.0;
/// How long the value hint stays at the pointer after the last change (seconds).
const HINT_SECONDS: f32 = 1.0;

/// What the wheel asks of the brush: a size factor (1 = unchanged) and a hardness change (fraction of 0…1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Change {
    pub size: f32,
    pub hardness: f32,
}

impl Default for Change {
    fn default() -> Self {
        Change { size: 1.0, hardness: 0.0 }
    }
}

impl Change {
    pub fn is_none(&self) -> bool {
        self.size == 1.0 && self.hardness == 0.0
    }
}

/// Which value the wheel changed last (for the hint).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Size,
    Hardness,
}

struct Wheel {
    /// pass in which a brush last showed its ring over the photo
    armed: Option<u64>,
    pending: Change,
    last: Option<(Instant, Kind)>,
}

static STATE: Mutex<Wheel> = Mutex::new(Wheel { armed: None, pending: Change { size: 1.0, hardness: 0.0 }, last: None });

fn state() -> std::sync::MutexGuard<'static, Wheel> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Which brush value a wheel event with these modifiers changes: ⇧ alone = size, ⇧ with ⌃ (or ⌘ on macOS) = hardness.
/// ⌥ or nothing: none (zoom and scrolling as usual).
pub fn kind_of(m: egui::Modifiers) -> Option<Kind> {
    if !m.shift || m.alt {
        return None;
    }
    if m.ctrl || m.mac_cmd || m.command {
        Some(Kind::Hardness)
    } else {
        Some(Kind::Size)
    }
}

/// The change of one wheel event: notches for a wheel (`Line`/`Page`), points (trackpad) proportional.
pub fn step(kind: Kind, unit: egui::MouseWheelUnit, delta: egui::Vec2) -> Change {
    // ⇧ makes macOS report the wheel horizontally: x and y count alike
    let raw = delta.x + delta.y;
    let notches = match unit {
        egui::MouseWheelUnit::Line => raw,
        egui::MouseWheelUnit::Page => raw * 3.0,
        egui::MouseWheelUnit::Point => raw / POINTS_PER_NOTCH,
    };
    match kind {
        Kind::Size => Change { size: SIZE_STEP.powf(notches), hardness: 0.0 },
        Kind::Hardness => Change { size: 1.0, hardness: HARDNESS_STEP * notches },
    }
}

/// From `raw_input_hook`: while a brush showed its ring in the last frame, takes the wheel events with ⇧ out of the
/// input and keeps their change for the brush.
pub fn filter(ctx: &egui::Context, raw: &mut egui::RawInput) {
    let mut s = state();
    let pass = ctx.cumulative_pass_nr();
    if !s.armed.is_some_and(|a| pass.saturating_sub(a) <= 1) {
        s.armed = None;
        s.pending = Change::default();
        return;
    }
    let mut taken = false;
    raw.events.retain(|e| match e {
        egui::Event::MouseWheel { unit, delta, modifiers, .. } => match kind_of(*modifiers) {
            Some(kind) => {
                let c = step(kind, *unit, *delta);
                s.pending.size *= c.size;
                s.pending.hardness += c.hardness;
                if !c.is_none() {
                    s.last = Some((Instant::now(), kind));
                }
                taken = true;
                false
            }
            None => true,
        },
        _ => true,
    });
    if taken {
        ctx.request_repaint();
    }
}

/// A brush shows its ring over the photo in this frame: the wheel with ⇧ belongs to it in the next frames. Returns the
/// change collected since its last call (apply it, then clamp to the brush's own range).
pub fn arm(ctx: &egui::Context) -> Change {
    let mut s = state();
    s.armed = Some(ctx.cumulative_pass_nr());
    std::mem::take(&mut s.pending)
}

/// The value hint next to the brush ring (`radius` in screen points) for a moment after a wheel change: `size` or
/// `hardness` (whichever changed last; a brush without hardness passes `None`).
pub fn hint(painter: &egui::Painter, pos: egui::Pos2, radius: f32, size: &str, hardness: Option<&str>) {
    let Some((at, kind)) = state().last else { return };
    let age = at.elapsed().as_secs_f32();
    if age > HINT_SECONDS {
        return;
    }
    let text = match kind {
        Kind::Size => size,
        Kind::Hardness => match hardness {
            Some(h) => h,
            None => return,
        },
    };
    painter.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    let font = egui::FontId::monospace(11.0);
    let galley = painter.layout_no_wrap(text.to_string(), font, crate::lr::TEXT_STRONG());
    let at = pos + egui::vec2(radius * std::f32::consts::FRAC_1_SQRT_2 + 8.0, radius * std::f32::consts::FRAC_1_SQRT_2 + 8.0);
    let r = egui::Rect::from_min_size(at, galley.size()).expand2(egui::vec2(5.0, 3.0));
    painter.rect_filled(r, 0.0, egui::Color32::from_black_alpha(190));
    painter.galley(at, galley, crate::lr::TEXT_STRONG());
}

/// Size text of a brush in percent for the hint ("Größe 12,5 %").
pub fn size_pct(v: f32) -> String {
    use crate::menu::i18n::DeComma as _;
    crate::trf!("Größe {a} %", a = format!("{:.1}", v * 100.0).de_comma())
}

/// Hardness text for the hint ("Härte 55 %").
pub fn hardness_pct(v: f32) -> String {
    crate::trf!("Härte {a} %", a = format!("{:.0}", v * 100.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, MouseWheelUnit as U};

    #[test]
    fn modifiers_choose_size_or_hardness() {
        assert_eq!(kind_of(Modifiers::NONE), None, "plain wheel stays zoom");
        assert_eq!(kind_of(Modifiers::SHIFT), Some(Kind::Size));
        assert_eq!(kind_of(Modifiers { shift: true, ctrl: true, ..Default::default() }), Some(Kind::Hardness));
        assert_eq!(kind_of(Modifiers { shift: true, mac_cmd: true, command: true, ..Default::default() }), Some(Kind::Hardness));
        assert_eq!(kind_of(Modifiers { shift: true, alt: true, ..Default::default() }), None, "⌥ stays zoom");
        assert_eq!(kind_of(Modifiers::COMMAND), None, "⌘ alone stays zoom");
    }

    #[test]
    fn notches_are_fixed_steps() {
        let up = step(Kind::Size, U::Line, egui::vec2(0.0, 1.0));
        assert!((up.size - 1.1).abs() < 1e-6);
        // macOS: ⇧ makes it horizontal
        let x = step(Kind::Size, U::Line, egui::vec2(-2.0, 0.0));
        assert!((x.size - 1.0 / 1.21).abs() < 1e-5);
        let h = step(Kind::Hardness, U::Line, egui::vec2(0.0, -1.0));
        assert_eq!(h.size, 1.0);
        assert!((h.hardness + 0.05).abs() < 1e-6);
    }

    #[test]
    fn trackpad_is_proportional() {
        let a = step(Kind::Size, U::Point, egui::vec2(0.0, 5.0));
        let b = step(Kind::Size, U::Point, egui::vec2(0.0, 50.0));
        assert!(a.size > 1.0 && a.size < 1.02, "a small swipe changes a little: {}", a.size);
        assert!((b.size - 1.1).abs() < 1e-5, "50 points = one notch");
        let h = step(Kind::Hardness, U::Point, egui::vec2(0.0, 25.0));
        assert!((h.hardness - 0.025).abs() < 1e-6);
    }

    #[test]
    fn filter_takes_shift_wheel_only_while_armed() {
        let ctx = egui::Context::default();
        let wheel = |m: Modifiers| egui::Event::MouseWheel { unit: U::Line, delta: egui::vec2(0.0, 1.0), modifiers: m, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel };
        // not armed: nothing taken
        let _ = arm(&ctx);
        state().armed = None;
        let mut raw = egui::RawInput { events: vec![wheel(Modifiers::SHIFT)], ..Default::default() };
        filter(&ctx, &mut raw);
        assert_eq!(raw.events.len(), 1);
        // armed: ⇧ taken, plain wheel left for the zoom
        let _ = arm(&ctx);
        let mut raw = egui::RawInput { events: vec![wheel(Modifiers::SHIFT), wheel(Modifiers::NONE), wheel(Modifiers { shift: true, ctrl: true, ..Default::default() })], ..Default::default() };
        filter(&ctx, &mut raw);
        assert_eq!(raw.events.len(), 1);
        let c = arm(&ctx);
        assert!((c.size - 1.1).abs() < 1e-6 && (c.hardness - 0.05).abs() < 1e-6, "{c:?}");
        assert!(arm(&ctx).is_none(), "taken once");
    }
}
