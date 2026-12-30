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
//! Momentum stops at:
//! - fingers put on the touchpad ([`crate::touchpad_contact`]: the hold gesture of Wayland; no such signal on X11
//!   and Windows),
//! - a click, which is what a one-finger tap (left) or two-finger tap (right) arrives as: that click only stops and
//!   is swallowed, press and release, as in other programs. The same holds for the first click within
//!   [`TAP_WINDOW`] after a stop by the fingers (the tap that follows its own hold gesture),
//! - pointer movement of more than [`POINTER_TRAVEL`] or the pointer leaving the window (a finger moves on the pad:
//!   the nearest thing to "finger down" without a hold gesture),
//! - new finger movement (also the opposite direction), a notched wheel, a key, loss of the window focus.
//!
//! `GRAINEO_SCROLL_TRACE=1` (no data folder needed, for testers): start and each stop with its cause on stderr.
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

/// After the fingers stopped the momentum: the first click within this time (s) is their tap and is swallowed.
const TAP_WINDOW: f64 = 0.35;
/// Pointer movement (points) from where the momentum began that ends it.
const POINTER_TRAVEL: f32 = 6.0;
/// At the start of the momentum the pointer may still move this long (s): fingers rarely lift at the same instant.
const LIFT_GRACE: f64 = 0.12;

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
    /// when the momentum began (for [`LIFT_GRACE`])
    coast_start: f64,
    /// last known pointer position, and where it was when the momentum began
    pointer: Option<egui::Pos2>,
    anchor: Option<egui::Pos2>,
    /// the fingers stopped the momentum at this time and their tap has not come yet
    contact_at: Option<f64>,
    /// buttons whose press was swallowed: the release goes the same way
    swallowed: Vec<egui::PointerButton>,
}

/// Why a momentum ended (trace).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stop {
    Touch,
    Click,
    Pointer,
    Input,
    Scroll,
    Held,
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
    /// `hold`: no momentum now, `touch`: fingers were put on the touchpad) and adds the momentum events to `events`.
    pub fn process(&mut self, time: f64, events: &mut Vec<Event>, line_speed: f32, hold: bool, touch: bool) -> Wake {
        // the first thing in the frame: a running momentum ends before new input takes over
        let mut front: Vec<Event> = Vec::new();
        let mut explicit_end: Option<f64> = None;
        let was_coasting = self.coasting;
        let mut why = if !was_coasting {
            None
        } else if touch {
            Some(Stop::Touch)
        } else if hold {
            Some(Stop::Held)
        } else {
            None
        };
        let mut cancel = hold || (touch && was_coasting);
        let mut fresh = false;
        // a click stops only: while the momentum runs, and the tap that follows a stop by the fingers
        let mut stop_click = was_coasting || self.contact_at.is_some_and(|t| time - t <= TAP_WINDOW);
        let mut clicked = false;
        let mut drop: Vec<usize> = Vec::new();
        for (i, e) in events.iter().enumerate() {
            match e {
                Event::MouseWheel { source: egui::MouseWheelSource::Momentum, .. } => {}
                Event::MouseWheel { unit, delta, phase, modifiers, .. } => {
                    if !modifiers.is_none() || !touchpad_like(*unit, *delta) {
                        cancel = true;
                        why = why.or(Some(Stop::Input));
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
                            why = why.or(Some(Stop::Scroll));
                        }
                    }
                }
                Event::PointerButton { button, pressed: true, .. } => {
                    cancel = true;
                    if stop_click {
                        stop_click = false;
                        clicked = true;
                        why = Some(Stop::Click);
                        self.swallowed.push(*button);
                        drop.push(i);
                    } else {
                        why = why.or(Some(Stop::Input));
                    }
                }
                Event::PointerButton { button, pressed: false, .. } => {
                    cancel = true;
                    if let Some(k) = self.swallowed.iter().position(|b| b == button) {
                        self.swallowed.swap_remove(k);
                        drop.push(i);
                    }
                }
                Event::PointerMoved(pos) => self.pointer = Some(*pos),
                Event::PointerGone => {
                    self.pointer = None;
                    cancel = true;
                    why = why.or(Some(Stop::Pointer));
                }
                Event::Key { .. } | Event::Text(_) | Event::WindowFocused(false) => {
                    cancel = true;
                    why = why.or(Some(Stop::Input));
                }
                _ => {}
            }
        }
        for i in drop.into_iter().rev() {
            events.remove(i);
        }
        // the pointer moved away: a finger is on the pad
        let mut moved = false;
        if was_coasting && !cancel && !fresh {
            if time - self.coast_start <= LIFT_GRACE {
                self.anchor = self.pointer;
            } else if let (Some(a), Some(p)) = (self.anchor, self.pointer) {
                if a.distance(p) > POINTER_TRAVEL {
                    moved = true;
                    cancel = true;
                    why = Some(Stop::Pointer);
                }
            }
        }
        if clicked {
            self.contact_at = None;
        } else if was_coasting && (touch || moved) {
            self.contact_at = Some(time);
        } else if self.contact_at.is_some_and(|t| time - t > TAP_WINDOW) {
            self.contact_at = None;
        }
        if was_coasting && (cancel || fresh) && crate::touchpad_contact::trace() {
            eprintln!("scroll: stop ({})", format!("{:?}", why.unwrap_or(Stop::Input)).to_lowercase());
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
                self.coast_start = time;
                self.anchor = self.pointer;
                if crate::touchpad_contact::trace() {
                    eprintln!("scroll: momentum {:.0} pt/s", v.length());
                }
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
    let held = HELD.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|p| crate::drawn_pass::recent(p, pass));
    let line = ctx.options(|o| o.input_options.line_scroll_speed);
    // every frame, so that the queue of the listener never grows
    let touch = crate::touchpad_contact::take();
    let wake = STATE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Momentum::default).process(time, &mut raw.events, line, held, touch);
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
            m.process(t, &mut vec![e], 40.0, false, false);
        }
        t += 0.016;
        let mut ev = if line { vec![] } else { vec![wheel(Point, Vec2::ZERO, End, egui::Modifiers::NONE)] };
        let (mut sum, mut frames) = (Vec2::ZERO, 0);
        loop {
            let w = m.process(t, &mut ev, 40.0, false, false);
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
            m.process(k as f64 * 0.016, &mut ev, 40.0, false, false);
            let mut ev = vec![wheel(Point, Vec2::new(0.0, 50.0), Move, egui::Modifiers::SHIFT)];
            m.process(k as f64 * 0.016 + 0.008, &mut ev, 40.0, false, false);
        }
        let mut ev = vec![wheel(Point, Vec2::ZERO, End, egui::Modifiers::NONE)];
        m.process(0.3, &mut ev, 40.0, false, false);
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
                m.process(t, &mut vec![wheel(Point, Vec2::new(0.0, 40.0), Move, egui::Modifiers::NONE)], 40.0, false, false);
            }
            m.process(t + 0.016, &mut vec![wheel(Point, Vec2::ZERO, End, egui::Modifiers::NONE)], 40.0, false, false);
            assert!(m.coasting());
            let mut ev = match stopper {
                0 => vec![wheel(Point, Vec2::new(0.0, -5.0), Move, egui::Modifiers::NONE)],
                1 => vec![Event::WindowFocused(false)],
                _ => vec![],
            };
            m.process(t + 0.05, &mut ev, 40.0, stopper == 2, false);
            if stopper != 0 {
                assert!(!m.coasting());
            }
            assert_eq!(momentum_sum(&ev), Vec2::ZERO);
            // the running momentum is ended for egui with an End event in front
            assert!(matches!(ev.first(), Some(Event::MouseWheel { phase: End, source: Momentum, .. })));
        }
    }

    fn press(button: egui::PointerButton, pressed: bool) -> Event {
        Event::PointerButton { pos: egui::pos2(100.0, 100.0), button, pressed, modifiers: egui::Modifiers::NONE }
    }
    fn buttons(ev: &[Event]) -> usize {
        ev.iter().filter(|e| matches!(e, Event::PointerButton { .. })).count()
    }
    /// A momentum that is running, and its time.
    fn coasting() -> (super::Momentum, f64) {
        let mut m = super::Momentum::default();
        let mut t = 0.0;
        for _ in 0..10 {
            t += 0.016;
            m.process(t, &mut vec![wheel(Point, Vec2::new(0.0, 40.0), Move, egui::Modifiers::NONE)], 40.0, false, false);
        }
        t += 0.016;
        m.process(t, &mut vec![wheel(Point, Vec2::ZERO, End, egui::Modifiers::NONE)], 40.0, false, false);
        assert!(m.coasting());
        (m, t)
    }

    #[test]
    fn fingers_on_the_pad_stop_the_momentum_and_their_tap_does_not_click() {
        let (mut m, t) = coasting();
        let mut ev = vec![];
        assert_eq!(m.process(t + 0.05, &mut ev, 40.0, false, true), Wake::None);
        assert!(!m.coasting());
        assert!(matches!(ev.as_slice(), [Event::MouseWheel { phase: End, source: Momentum, .. }]));
        // the tap of those fingers arrives as a click a moment later: swallowed, also the release in a later frame
        let mut ev = vec![press(egui::PointerButton::Secondary, true)];
        m.process(t + 0.2, &mut ev, 40.0, false, false);
        assert!(ev.is_empty(), "{ev:?}");
        let mut ev = vec![press(egui::PointerButton::Secondary, false)];
        m.process(t + 0.25, &mut ev, 40.0, false, false);
        assert!(ev.is_empty(), "{ev:?}");
        // only the first one: the next click is a click
        let mut ev = vec![press(egui::PointerButton::Primary, true), press(egui::PointerButton::Primary, false)];
        m.process(t + 0.3, &mut ev, 40.0, false, false);
        assert_eq!(buttons(&ev), 2);
    }

    #[test]
    fn a_click_during_the_momentum_only_stops_it() {
        let (mut m, t) = coasting();
        // tap-to-click: press and release in one frame, then a real click
        let mut ev = vec![press(egui::PointerButton::Primary, true), press(egui::PointerButton::Primary, false)];
        m.process(t + 0.05, &mut ev, 40.0, false, false);
        assert!(!m.coasting());
        assert_eq!(buttons(&ev), 0);
        assert_eq!(momentum_sum(&ev), Vec2::ZERO);
        let mut ev = vec![press(egui::PointerButton::Primary, true), press(egui::PointerButton::Primary, false)];
        m.process(t + 0.1, &mut ev, 40.0, false, false);
        assert_eq!(buttons(&ev), 2);
    }

    #[test]
    fn without_momentum_a_click_stays_a_click() {
        let mut m = super::Momentum::default();
        // fingers on the pad without a momentum arm nothing
        m.process(1.0, &mut vec![], 40.0, false, true);
        let mut ev = vec![press(egui::PointerButton::Primary, true), press(egui::PointerButton::Primary, false)];
        m.process(1.1, &mut ev, 40.0, false, false);
        assert_eq!(buttons(&ev), 2);
        // long after a stop by the fingers the tap window is over
        let (mut m, t) = coasting();
        m.process(t + 0.05, &mut vec![], 40.0, false, true);
        let mut ev = vec![press(egui::PointerButton::Primary, true)];
        m.process(t + 0.05 + TAP_WINDOW + 0.1, &mut ev, 40.0, false, false);
        assert_eq!(buttons(&ev), 1);
        // a slow drag that ends without momentum: the click after it counts
        let mut m = super::Momentum::default();
        m.process(0.1, &mut vec![wheel(Point, Vec2::new(0.0, 1.0), Move, egui::Modifiers::NONE)], 40.0, false, false);
        m.process(0.2, &mut vec![wheel(Point, Vec2::ZERO, End, egui::Modifiers::NONE)], 40.0, false, false);
        assert!(!m.coasting());
        let mut ev = vec![press(egui::PointerButton::Primary, true)];
        m.process(0.25, &mut ev, 40.0, false, false);
        assert_eq!(buttons(&ev), 1);
    }

    #[test]
    fn a_key_stops_and_is_kept() {
        let (mut m, t) = coasting();
        let key = Event::Key { key: egui::Key::ArrowDown, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        let mut ev = vec![key.clone()];
        m.process(t + 0.05, &mut ev, 40.0, false, false);
        assert!(!m.coasting());
        assert!(ev.contains(&key));
    }

    #[test]
    fn pointer_movement_stops_the_momentum_but_not_while_the_fingers_lift() {
        let (mut m, t) = coasting();
        // jitter of a lifting finger right at the start: ignored, and it moves the reference point
        let mut ev = vec![Event::PointerMoved(egui::pos2(100.0, 100.0))];
        m.process(t + 0.02, &mut ev, 40.0, false, false);
        let mut ev = vec![Event::PointerMoved(egui::pos2(110.0, 100.0))];
        m.process(t + 0.05, &mut ev, 40.0, false, false);
        assert!(m.coasting());
        // later: a small tremble keeps it, a real movement ends it
        let mut ev = vec![Event::PointerMoved(egui::pos2(113.0, 100.0))];
        m.process(t + 0.2, &mut ev, 40.0, false, false);
        assert!(m.coasting());
        let mut ev = vec![Event::PointerMoved(egui::pos2(125.0, 100.0))];
        m.process(t + 0.22, &mut ev, 40.0, false, false);
        assert!(!m.coasting());
        assert_eq!(momentum_sum(&ev), Vec2::ZERO);
        // the pointer leaves the window
        let (mut m, t) = coasting();
        m.process(t + 0.2, &mut vec![Event::PointerGone], 40.0, false, false);
        assert!(!m.coasting());
    }

    #[test]
    fn the_opposite_direction_takes_over_at_once() {
        let (mut m, t) = coasting();
        let mut ev = vec![wheel(Point, Vec2::new(0.0, -30.0), Start, egui::Modifiers::NONE)];
        m.process(t + 0.05, &mut ev, 40.0, false, false);
        assert!(!m.coasting());
        assert_eq!(momentum_sum(&ev), Vec2::ZERO);
    }

    /// macOS brings its own momentum: the module is off there, nothing is injected and no click is swallowed.
    #[cfg(target_os = "macos")]
    #[test]
    fn off_on_macos() {
        if engine::env::var_os("GRAINEO_SCROLL_MOMENTUM").is_none() {
            assert!(!enabled());
            let ctx = egui::Context::default();
            let mut raw = egui::RawInput::default();
            for _ in 0..12 {
                raw.events.push(wheel(Point, Vec2::new(0.0, 60.0), Move, egui::Modifiers::NONE));
            }
            raw.events.push(wheel(Point, Vec2::ZERO, End, egui::Modifiers::NONE));
            raw.events.push(press(egui::PointerButton::Primary, true));
            let before = raw.events.clone();
            input(&ctx, &mut raw);
            assert_eq!(raw.events, before);
            assert!(STATE.lock().unwrap().is_none());
        }
    }
}
