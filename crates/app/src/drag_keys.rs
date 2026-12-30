//! The keys held while a value is dragged (sliders, tone equalizer, colour band, depth range, detail graph): ⇧ moves it
//! finer, ⌥ only shows the picture of a slider that has one ([`crate::slider_reveal`]) and leaves the speed alone. The one
//! place for this rule. Arrow keys over a slider have their own (⇧ coarse, ⌥ fine).
//!
//! Pressing or letting go of ⇧ in the middle of a drag never moves the value: the drag is taken up anew from the value
//! shown and the place of the pointer at that moment.

use eframe::egui;

/// How fast a slider moves with ⇧.
const SLIDER_FINE: f64 = 0.1;

/// Is the drag a fine one?
pub fn fine(ui: &egui::Ui) -> bool {
    ui.input(|i| i.modifiers.shift)
}

/// Speed of a drag that goes by the movement since the last frame; `slow`: the one with ⇧.
pub fn speed(ui: &egui::Ui, slow: f32) -> f32 {
    if fine(ui) { slow } else { 1.0 }
}

/// A drag that goes by the movement since it began: value `from` and pointer `at` then.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grab<T> {
    pub from: T,
    at: f32,
    fine: bool,
}

impl<T: Copy> Grab<T> {
    pub fn new(from: T, at: f32, fine: bool) -> Self {
        Self { from, at, fine }
    }

    /// Movement of the pointer (now `at`) from where the value was [`Self::from`], with ⇧ (`fine`) `slow` times as far;
    /// `now`: the value shown.
    pub fn moved(&mut self, now: T, at: f32, fine: bool, slow: f32) -> f32 {
        if fine != self.fine {
            *self = Self::new(now, at, fine);
        }
        (at - self.at) * if fine { slow } else { 1.0 }
    }
}

/// A drag of a slider that takes whole steps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Steps {
    /// value under the pointer, between the steps
    raw: f64,
    /// value the drag was taken up at; it stays until the pointer is half a step away
    from: Option<f64>,
    fine: bool,
}

impl Steps {
    pub fn new(value: f64, fine: bool) -> Self {
        Self { raw: value, from: Some(value), fine }
    }

    /// The value after a movement by `share` of the track. `at` and `place`: value at a place 0 … 1 of the track and back;
    /// `step`: of a normal drag, a fine one takes a tenth. `shown`: the value before.
    pub fn moved(&mut self, shown: f64, share: f64, fine: bool, step: f64, at: impl Fn(f64) -> f64, place: impl Fn(f64) -> f64) -> f64 {
        if fine != self.fine {
            *self = Self::new(shown, fine);
        }
        let k = if fine { SLIDER_FINE } else { 1.0 };
        let (lo, hi) = (at(0.0), at(1.0));
        if share != 0.0 {
            self.raw = at((place(self.raw) + share * k).clamp(0.0, 1.0)).clamp(lo, hi);
        }
        let step = step * k;
        if let Some(from) = self.from {
            let at_end = self.raw != from && (self.raw <= lo || self.raw >= hi);
            if (self.raw - from).abs() < step * 0.5 && !at_end {
                return from;
            }
            self.from = None;
        }
        ((self.raw / step).round() * step).clamp(lo, hi)
    }
}

/// Is a pointer button held? ⌥ then belongs to the drag, not to the menu that ⌥ alone opens on Windows and Linux.
pub fn dragging(i: &egui::InputState) -> bool {
    i.pointer.any_down()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slide(s: &mut Steps, shown: f64, share: f64, fine: bool) -> f64 {
        s.moved(shown, share, fine, 1.0, |t| t * 100.0, |v| v / 100.0)
    }

    #[test]
    fn shift_is_ten_times_finer() {
        let mut s = Steps::new(20.0, false);
        assert_eq!(slide(&mut s, 20.0, 0.1, false), 30.0);
        let mut s = Steps::new(20.0, true);
        assert!((slide(&mut s, 20.0, 0.1, true) - 21.0).abs() < 1e-9);
        assert!((slide(&mut s, 21.0, 0.05, true) - 21.5).abs() < 1e-9);
    }

    /// ⇧ pressed and let go between two steps: the value stays until the pointer moves on, and then never goes back.
    #[test]
    fn changing_the_speed_keeps_the_value() {
        let mut s = Steps::new(20.0, false);
        let v = slide(&mut s, 20.0, 0.104, false);
        assert_eq!(v, 30.0, "between two steps");
        assert_eq!(slide(&mut s, v, 0.0, true), 30.0, "pressed");
        let v = slide(&mut s, v, 0.03, true);
        assert!((v - 30.3).abs() < 1e-9, "{v}");
        assert_eq!(slide(&mut s, v, 0.0, false), v, "let go");
        assert_eq!(slide(&mut s, v, 0.002, false), v, "less than half a step");
        assert_eq!(slide(&mut s, v, 0.006, false), 31.0);
    }

    #[test]
    fn the_ends_are_reached_from_between_the_steps() {
        let mut s = Steps::new(99.8, false);
        assert_eq!(slide(&mut s, 99.8, 0.5, false), 100.0);
        assert_eq!(slide(&mut s, 100.0, -5.0, false), 0.0);
    }

    #[test]
    fn a_grab_is_taken_up_anew_when_the_speed_changes() {
        let mut g = Grab::new(1.0f32, 100.0, false);
        assert_eq!(g.moved(1.0, 150.0, false, 0.2), 50.0);
        assert_eq!(g.moved(3.0, 150.0, true, 0.2), 0.0, "no movement at the change");
        assert_eq!(g.from, 3.0);
        assert_eq!(g.moved(3.0, 160.0, true, 0.2), 2.0);
        assert_eq!(g.moved(3.1, 160.0, false, 0.2), 0.0);
        assert_eq!(g.from, 3.1);
    }

    /// Drags a control in the window at `at` by `step` per frame, each frame with the modifiers given; the value after each.
    fn drag(at: egui::Pos2, step: egui::Vec2, keys: &[(bool, bool, bool)], mut draw: impl FnMut(&mut egui::Ui) -> f64) -> Vec<f64> {
        let ctx = egui::Context::default();
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        let (mut pos, mut values) = (at, Vec::new());
        let mut frame = |events: Vec<egui::Event>, shift, alt| {
            let events = [vec![egui::Event::ModifiersChanged(egui::Modifiers { shift, alt, ..Default::default() })], events].concat();
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 400.0))), events, ..Default::default() };
            let mut value = 0.0;
            let _ = crate::ui_test::run(&ctx, input, |ui| value = draw(ui));
            value
        };
        frame(vec![], false, false);
        frame(vec![egui::Event::PointerMoved(at)], false, false);
        frame(vec![button(at, true)], keys[0].1, keys[0].2);
        // far enough for egui to call it a drag
        for _ in 0..4 {
            pos += step;
            frame(vec![egui::Event::PointerMoved(pos)], keys[0].1, keys[0].2);
        }
        for &(moves, shift, alt) in keys {
            if moves {
                pos += step;
            }
            values.push(frame(if moves { vec![egui::Event::PointerMoved(pos)] } else { vec![] }, shift, alt));
        }
        values
    }

    /// Every kind of control: ⇧ in the middle of the drag moves nothing by itself, then slows it down by `factor`; ⌥ changes
    /// nothing; ⇧+⌥ is as fine as ⇧. `grid`: rounding of its values.
    fn obeys(name: &str, at: egui::Pos2, step: egui::Vec2, factor: f64, grid: f64, mut draw: impl FnMut(&mut egui::Ui, bool) -> f64) {
        const M: bool = true;
        let mut run = |keys: &[(bool, bool, bool)]| {
            let mut fresh = true;
            drag(at, step, keys, |ui| draw(ui, std::mem::take(&mut fresh)))
        };
        let plain = run(&[(M, false, false); 6]);
        let moved = plain[5] - plain[0];
        assert!(moved.abs() > 20.0 * grid, "{name}: {plain:?}");
        assert_eq!(run(&[(M, false, true); 6]), plain, "{name}: ⌥ leaves the speed");
        for alt in [false, true] {
            let fine = run(&[(M, true, alt); 6]);
            assert!((fine[5] - fine[0] - moved * factor).abs() <= 1.1 * grid, "{name}: ⇧, alt {alt}: {fine:?} of {moved}");
        }
        let v = run(&[(M, false, false), (false, true, false), (M, true, false), (M, true, true), (false, false, false), (false, false, true), (M, false, false)]);
        assert_eq!(v[1], v[0], "{name}: ⇧ pressed {v:?}");
        assert_eq!((v[4], v[5]), (v[3], v[3]), "{name}: ⇧ let go {v:?}");
        assert!(((v[3] - v[0]) - moved / 5.0 * 2.0 * factor).abs() <= 1.1 * grid, "{name}: {v:?}");
        assert!(((v[6] - v[5]) - moved / 5.0).abs() <= 1.1 * grid, "{name}: {v:?}");
    }

    #[test]
    fn every_control_obeys_the_rule() {
        let across = egui::vec2(6.0, 0.0);
        let mut v = 0.0;
        obeys("slider", egui::pos2(100.0, 28.0), across, 0.1, 1.0, |ui, fresh| {
            if fresh { v = 20.0 }
            crate::lr::slider(ui, "Kontrast", &mut v, -400.0..=400.0, 0.0, 1.0);
            v
        });
        let mut range = [0.0f32; 2];
        obeys("hue range", egui::pos2(100.0, 28.0), across * 4.0, 0.1, 1.0, |ui, fresh| {
            if fresh { range = [10.0, 95.0] }
            crate::lr::hue_range(ui, "Farbton", &mut range, [10.0, 95.0], 1.0, |_| egui::Color32::GRAY, "");
            f64::from(range[0])
        });
        let mut band = masks::DepthBand::default();
        obeys("depth range", egui::pos2(150.0, 14.0), across, 0.1, 1e-4, |ui, fresh| {
            if fresh { band = masks::DepthBand { near: 0.3, far: 0.5, ..Default::default() } }
            crate::depth_band_ui::bar(ui, &mut band, "");
            f64::from(band.near)
        });
        let mut s = develop::Settings::default();
        obeys("tone equalizer", egui::pos2(200.0, 60.0), egui::vec2(0.0, 3.0), 0.2, 0.05, |ui, fresh| {
            if fresh { s.tone_eq.zones = [1.8; develop::tone_eq::ZONES] }
            crate::tone_eq_ui::graph(ui, &mut s, 0);
            s.tone_eq.zones.iter().map(|z| f64::from(*z)).sum()
        });
        let (mut hsl, mut width, mut tab) = ([[0.0f32; 3]; 8], [1.0f32; 8], 0);
        obeys("colour band", egui::pos2(200.0, 80.0), egui::vec2(0.0, 6.0), 0.2, 0.011, |ui, fresh| {
            if fresh { hsl = [[0.9; 3]; 8] }
            crate::color_band::show(ui, &mut hsl, &mut width, true, &mut tab, 0);
            hsl.iter().map(|h| f64::from(h[0])).sum()
        });
    }
}
