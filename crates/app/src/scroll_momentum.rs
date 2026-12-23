//! Kinetic scrolling (momentum) for trackpad gestures where the system brings none (Linux, Windows).
//!
//! macOS hands over its own momentum events (`MouseWheelSource::Momentum`), so nothing is added there (the module
//! is off, so nothing is doubled). Elsewhere winit delivers only the finger movement: on Wayland pixel deltas with
//! a start/end phase, on X11 fractional line deltas without any end. When the fingers lift, this module keeps
//! scrolling with a decaying speed, as GTK and the browsers do.
//!
//! One owner for every scroll area (side panels, grid, filmstrip, zones): the momentum is injected as ordinary
//! `Event::MouseWheel` events (source `Momentum`) in `raw_input_hook`, so each consumer of `smooth_scroll_delta`
//! behaves as for a real gesture. Not touched:
//! - a notched mouse wheel (integer line deltas) stays exactly as it is,
//! - events with a modifier key (zoom, ⇧ brush size, tone/colour/white-balance modes at the photo) never coast,
//! - over the photo ([`hold`], zoom and loupe steps) there is no momentum.
//!
//! Momentum stops at: new finger movement, a notched wheel, a click, a key, loss of the window focus.
//!
//! Test hook `GRAINEO_SCROLL_MOMENTUM=1` (with `GRAINEO_DATA_DIR`): switches the module on for macOS too.

use egui::{Event, Vec2};
use std::collections::VecDeque;
use std::sync::Mutex;

/// Time constant of the decay (s): after this the speed is 1/e; the distance covered is speed × TAU.
const TAU: f32 = 0.32;
/// Below this speed (points/s) at the end of a gesture there is no momentum (finger rested or a slow drag).
const START_SPEED: f32 = 180.0;
/// Below this speed (pts/s) the momentum ends.
const STOP_SPEED: f32 = 25.0;
/// Upper bound of the start speed (pts/s).
const MAX_SPEED: f32 = 7000.0;
/// Window before the end of the gesture over which the speed is measured (s).
const WINDOW: f64 = 0.1;
/// Without a phase end (X11): this long without events ends the gesture (s).
pub const GAP: f64 = 0.06;
/// Longest step of the decay computed in one frame (s).
const MAX_STEP: f64 = 0.05;

/// What the caller has to do after [`Momentum::process`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wake {
    None,
    /// draw the next frame (momentum is running)
    Frame,
    /// draw a frame after this many seconds (gesture end must be noticed)
    After(f64),
}

#[derive(Default)]
pub struct Momentum {
    samples: VecDeque<(f64, Vec2)>,
    tracking: bool,
    last_event: f64,
    coasting: bool,
    started: bool,
    velocity: Vec2,
    last_time: f64,
}

/// A fractional line delta comes from a touchpad (X11); a mouse wheel notch is a whole number.
fn touchpad_like(unit: egui::MouseWheelUnit, delta: Vec2) -> bool {
    match unit {
        egui::MouseWheelUnit::Point => true,
        egui::MouseWheelUnit::Line => delta.x.fract() != 0.0 || delta.y.fract() != 0.0,
        egui::MouseWheelUnit::Page => false,
    }
}

impl Momentum {
    pub fn coasting(&self) -> bool {
        self.coasting
    }

    fn stop(&mut self, out: &mut Vec<Event>) {
        if self.started {
            out.push(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: Vec2::ZERO,
                phase: egui::TouchPhase::End,
                modifiers: egui::Modifiers::NONE,
                source: egui::MouseWheelSource::Momentum,
            });
        }
        self.coasting = false;
        self.started = false;
        self.velocity = Vec2::ZERO;
    }

    fn forget(&mut self) {
        self.samples.clear();
        self.tracking = false;
    }

    /// Speed (pts/s) over the [`WINDOW`] before `end`.
    fn speed_at(&mut self, end: f64) -> Vec2 {
        let sum: Vec2 = self.samples.iter().filter(|(t, _)| *t > end - WINDOW && *t <= end).fold(Vec2::ZERO, |a, (_, d)| a + *d);
        self.samples.clear();
        self.tracking = false;
        let v = sum / WINDOW as f32;
        let len = v.length();
        if len < START_SPEED {
            Vec2::ZERO
        } else {
            v * (len.min(MAX_SPEED) / len)
        }
    }

    /// Looks at the events of the coming frame (`time`: its time, `line_speed`: points per line of a line delta,
    /// `hold`: no momentum now) and adds the momentum events to `events`.
    pub fn process(&mut self, time: f64, events: &mut Vec<Event>, line_speed: f32, hold: bool) -> Wake {
        // the first thing in the frame: a running momentum ends before new input takes over
        let mut front: Vec<Event> = Vec::new();
        let mut explicit_end: Option<f64> = None;
        let mut cancel = hold;
        let mut fresh = false;
        for e in events.iter() {
            match e {
                Event::MouseWheel { source: egui::MouseWheelSource::Momentum, .. } => {}
                Event::MouseWheel { unit, delta, phase, modifiers, .. } => {
                    if !modifiers.is_none() || !touchpad_like(*unit, *delta) {
                        cancel = true;
                        continue;
                    }
                    match phase {
                        egui::TouchPhase::End | egui::TouchPhase::Cancel => {
                            if *phase == egui::TouchPhase::End {
                                explicit_end = Some(time);
                            } else {
                                self.forget();
                            }
                        }
                        _ => {
                            let pts = if *unit == egui::MouseWheelUnit::Line { *delta * line_speed } else { *delta };
                            if *phase == egui::TouchPhase::Start {
                                self.samples.clear();
                            }
                            self.samples.push_back((time, pts));
                            self.tracking = true;
                            self.last_event = time;
                            fresh = true;
                        }
                    }
                }
                Event::PointerButton { .. } | Event::Key { .. } | Event::Text(_) | Event::WindowFocused(false) => cancel = true,
                _ => {}
            }
        }
        if cancel {
            self.forget();
        }
        if cancel || fresh {
            self.stop(&mut front);
            if !front.is_empty() {
                events.splice(0..0, front);
            }
        }
        while self.samples.front().is_some_and(|(t, _)| *t < time - 1.0) {
            self.samples.pop_front();
        }
        // end of a gesture: by the phase, or (without one) by silence
        let end = explicit_end.or_else(|| (self.tracking && !fresh && time - self.last_event >= GAP).then_some(self.last_event));
        if let (Some(end), false) = (end, cancel) {
            let v = self.speed_at(end);
            if v != Vec2::ZERO {
                self.velocity = v;
                self.coasting = true;
                self.last_time = time;
            }
        }
        if self.coasting {
            if !self.started {
                events.push(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: Vec2::ZERO,
                    phase: egui::TouchPhase::Start,
                    modifiers: egui::Modifiers::NONE,
                    source: egui::MouseWheelSource::Momentum,
                });
                self.started = true;
            }
            let dt = (time - self.last_time).clamp(0.0, MAX_STEP) as f32;
            self.last_time = time;
            let decay = (-dt / TAU).exp();
            let step = self.velocity * (TAU * (1.0 - decay));
            self.velocity *= decay;
            if self.velocity.length() < STOP_SPEED {
                let mut tail = Vec::new();
                self.stop(&mut tail);
                events.extend(tail);
                return Wake::None;
            }
            if step != Vec2::ZERO {
                events.push(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: step,
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                    source: egui::MouseWheelSource::Momentum,
                });
            }
            return Wake::Frame;
        }
        if self.tracking {
            return Wake::After(GAP + 0.005);
        }
        Wake::None
    }
}

static STATE: Mutex<Option<Momentum>> = Mutex::new(None);
static HELD: Mutex<Option<u64>> = Mutex::new(None);

fn enabled() -> bool {
    cfg!(not(target_os = "macos")) || crate::sections::test_hooks::var("GRAINEO_SCROLL_MOMENTUM").is_some()
}

/// The pointer is over the photo (zoom, loupe steps, pan): no momentum in this and the next frame.
pub fn hold(ctx: &egui::Context) {
    if enabled() {
        *HELD.lock().unwrap_or_else(|e| e.into_inner()) = Some(ctx.cumulative_pass_nr());
    }
}

/// From `raw_input_hook`: adds the momentum events.
pub fn input(ctx: &egui::Context, raw: &mut egui::RawInput) {
    if !enabled() {
        return;
    }
    let time = raw.time.unwrap_or_else(|| ctx.input(|i| i.time));
    let pass = ctx.cumulative_pass_nr();
    let held = HELD.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|p| pass.saturating_sub(p) <= 1);
    let line = ctx.options(|o| o.input_options.line_scroll_speed);
    let wake = STATE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Momentum::default).process(time, &mut raw.events, line, held);
    match wake {
        Wake::None => {}
        Wake::Frame => ctx.request_repaint(),
        Wake::After(s) => ctx.request_repaint_after(std::time::Duration::from_secs_f64(s)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{MouseWheelSource::*, MouseWheelUnit::*, TouchPhase::*};

    fn wheel(unit: egui::MouseWheelUnit, d: Vec2, phase: egui::TouchPhase, m: egui::Modifiers) -> Event {
        Event::MouseWheel { unit, delta: d, phase, modifiers: m, source: Unknown }
    }
    fn momentum_sum(ev: &[Event]) -> Vec2 {
        ev.iter().filter_map(|e| match e { Event::MouseWheel { delta, source: Momentum, .. } => Some(*delta), _ => None }).fold(Vec2::ZERO, |a, d| a + d)
    }
    /// A flick at `speed` pts/s for 0.2 s with a phase end, then frames of 16 ms until it ends: total momentum.
    fn flick(speed: f32, line: bool) -> (Vec2, usize) {
        let mut m = super::Momentum::default();
        let mut t = 0.0;
        for _ in 0..12 {
            t += 0.016;
            let d = Vec2::new(0.0, speed * 0.016);
            let e = if line { wheel(Line, d / 40.0, Move, egui::Modifiers::NONE) } else { wheel(Point, d, Move, egui::Modifiers::NONE) };
            m.process(t, &mut vec![e], 40.0, false);
        }
        t += 0.016;
        let mut ev = if line { vec![] } else { vec![wheel(Point, Vec2::ZERO, End, egui::Modifiers::NONE)] };
        let (mut sum, mut frames) = (Vec2::ZERO, 0);
        loop {
            let w = m.process(t, &mut ev, 40.0, false);
            sum += momentum_sum(&ev);
            ev.clear();
            if w == Wake::None && !m.coasting() && frames > 0 || frames > 2000 {
                break;
            }
            if w == Wake::None && frames == 0 && !m.coasting() && line && t < 1.0 {
                // silence is detected only after GAP
            }
            t += 0.016;
            frames += 1;
        }
        (sum, frames)
    }

    #[test]
    fn a_fast_flick_coasts_about_speed_times_tau() {
        let (sum, frames) = flick(2000.0, false);
        assert!((sum.y - 2000.0 * TAU).abs() < 2000.0 * TAU * 0.15, "{sum:?}");
        assert!(frames > 20 && frames < 200, "{frames}");
    }

    #[test]
    fn the_distance_grows_with_speed_and_x11_line_deltas_coast_after_the_gap() {
        let (slow, _) = flick(600.0, true);
        let (fast, _) = flick(3000.0, true);
        assert!(slow.y > 100.0, "{slow:?}");
        assert!(fast.y > slow.y * 3.0, "{slow:?} {fast:?}");
    }

    #[test]
    fn a_slow_drag_does_not_coast() {
        let (sum, _) = flick(100.0, false);
        assert_eq!(sum, Vec2::ZERO);
    }

    #[test]
    fn a_whole_line_wheel_and_modifiers_never_coast() {
        let mut m = super::Momentum::default();
        for k in 0..10 {
            let mut ev = vec![wheel(Line, Vec2::new(0.0, 3.0), Move, egui::Modifiers::NONE)];
            m.process(k as f64 * 0.016, &mut ev, 40.0, false);
            let mut ev = vec![wheel(Point, Vec2::new(0.0, 50.0), Move, egui::Modifiers::SHIFT)];
            m.process(k as f64 * 0.016 + 0.008, &mut ev, 40.0, false);
        }
        let mut ev = vec![wheel(Point, Vec2::ZERO, End, egui::Modifiers::NONE)];
        m.process(0.3, &mut ev, 40.0, false);
        assert!(!m.coasting());
        assert_eq!(momentum_sum(&ev), Vec2::ZERO);
    }

    #[test]
    fn new_movement_a_click_or_the_hold_stop_the_momentum() {
        for stopper in 0..3 {
            let mut m = super::Momentum::default();
            let mut t = 0.0;
            for _ in 0..10 {
                t += 0.016;
                m.process(t, &mut vec![wheel(Point, Vec2::new(0.0, 40.0), Move, egui::Modifiers::NONE)], 40.0, false);
            }
            m.process(t + 0.016, &mut vec![wheel(Point, Vec2::ZERO, End, egui::Modifiers::NONE)], 40.0, false);
            assert!(m.coasting());
            let mut ev = match stopper {
                0 => vec![wheel(Point, Vec2::new(0.0, -5.0), Move, egui::Modifiers::NONE)],
                1 => vec![Event::WindowFocused(false)],
                _ => vec![],
            };
            m.process(t + 0.05, &mut ev, 40.0, stopper == 2);
            if stopper != 0 {
                assert!(!m.coasting());
            }
            assert_eq!(momentum_sum(&ev), Vec2::ZERO);
            // the running momentum is ended for egui with an End event in front
            assert!(matches!(ev.first(), Some(Event::MouseWheel { phase: End, source: Momentum, .. })));
        }
    }
}
