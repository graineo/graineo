//! Where the second window goes and what is remembered of it (`secondWindow` in `settings.json`): its screen, place and
//! size, full screen, which photo it shows and whether it was open. Pure rules; `second_window.rs` applies them.
//!
//! Lengths are units of the desktop (`external_screen::desktop`), so they do not depend on the interface size. A screen
//! is known by its name, size and place: its number may change when it is plugged in again.

use eframe::egui::{Pos2, Rect, Vec2};
use serde_json::{json, Value};

use crate::external_screen::Screen;
use crate::second_window_mode::Mode;

pub(crate) const KEY: &str = "secondWindow";

/// Share of the screen a normal window takes (each side) as long as nobody gave it another size.
pub(crate) const SHARE: f32 = 0.5;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Memory {
    pub open: bool,
    pub mode: Mode,
    /// `None`: never opened
    pub full_screen: Option<bool>,
    pub screen: Option<(String, Rect)>,
    /// the normal window, from the top left of its screen
    pub window: Option<Rect>,
}

fn mode_key(m: Mode) -> &'static str {
    match m {
        Mode::Hover => "hover",
        // a held photo does not outlive the window
        Mode::Follow | Mode::Hold => "follow",
    }
}

fn rect_json(r: Rect) -> Value {
    json!({ "x": r.min.x.round(), "y": r.min.y.round(), "width": r.width().round(), "height": r.height().round() })
}

fn rect_from(v: &Value) -> Option<Rect> {
    let n = |k: &str| v.get(k).and_then(Value::as_f64).map(|n| n as f32).filter(|n| n.abs() < 1e6);
    let r = Rect::from_min_size(Pos2::new(n("x")?, n("y")?), Vec2::new(n("width")?, n("height")?));
    (r.width() >= 1.0 && r.height() >= 1.0).then_some(r)
}

impl Memory {
    pub fn to_json(&self) -> Value {
        let mut v = json!({ "open": self.open, "mode": mode_key(self.mode) });
        if let Some(f) = self.full_screen {
            v["fullScreen"] = json!(f);
        }
        if let Some((name, r)) = &self.screen {
            v["screen"] = rect_json(*r);
            v["screen"]["name"] = json!(name);
        }
        if let Some(r) = self.window {
            v["window"] = rect_json(r);
        }
        v
    }

    /// Missing or broken parts are as if never remembered.
    pub fn from_json(v: &Value) -> Memory {
        Memory {
            open: v.get("open").and_then(Value::as_bool).unwrap_or(false),
            mode: if v.get("mode").and_then(Value::as_str) == Some("hover") { Mode::Hover } else { Mode::Follow },
            full_screen: v.get("fullScreen").and_then(Value::as_bool),
            screen: v.get("screen").and_then(|s| Some((s.get("name")?.as_str()?.to_owned(), rect_from(s)?))),
            window: v.get("window").and_then(rect_from),
        }
    }

    /// The remembered screen, if it is there.
    pub fn screen_in<'a>(&self, there: &'a [Screen]) -> Option<&'a Screen> {
        let (name, rect) = self.screen.as_ref()?;
        // two equal monitors are "Name" and "Name (2)" in the order of the system, which may change
        let alike = |s: &&Screen| model(&s.name) == model(name);
        there.iter().filter(alike).find(|s| s.rect == *rect).or_else(|| there.iter().find(|s| s.name == *name)).or_else(|| there.iter().find(alike))
    }

    /// Where the window opens. `main`: the screen of the main window. `None`: no screen is known.
    pub fn target(&self, there: &[Screen], main: Option<u32>) -> Option<Target> {
        let remembered = self.screen_in(there);
        let screen = remembered.or_else(|| there.iter().find(|s| Some(s.id) != main)).or(there.first())?;
        let half = Rect::from_center_size((screen.rect.size() * 0.5).to_pos2(), screen.rect.size() * SHARE);
        Some(Target {
            // never over the main window
            full: Some(screen.id) != main && self.full_screen.unwrap_or(true),
            window: fit(self.window.filter(|_| remembered.is_some()).unwrap_or(half), screen.rect),
            screen: screen.clone(),
        })
    }
}

/// The name without the number that tells equal ones apart.
fn model(name: &str) -> &str {
    name.rsplit_once(" (").filter(|(_, n)| n.strip_suffix(')').is_some_and(|n| n.parse::<u32>().is_ok())).map_or(name, |(m, _)| m)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Target {
    pub screen: Screen,
    /// fill the screen
    pub full: bool,
    /// the normal window, on the desktop
    pub window: Rect,
}

/// `window` (from the top left of its screen) on the desktop, wholly inside the screen.
fn fit(window: Rect, screen: Rect) -> Rect {
    let size = window.size().min(screen.size());
    let min = window.min.to_vec2().clamp(Vec2::ZERO, screen.size() - size);
    Rect::from_min_size(screen.min + min, size)
}

/// The screen holding the middle of `window`, else the one it overlaps most.
pub(crate) fn screen_at(there: &[Screen], window: Rect) -> Option<&Screen> {
    let share = |s: &Screen| s.rect.intersect(window).size().max(Vec2::ZERO);
    there.iter().find(|s| s.rect.contains(window.center())).or_else(|| there.iter().filter(|s| share(s).min_elem() > 0.0).max_by(|a, b| (share(a).x * share(a).y).total_cmp(&(share(b).x * share(b).y))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h))
    }

    fn screen(id: u32, name: &str, x: f32) -> Screen {
        Screen { id, name: name.to_owned(), rect: rect(x, 0.0, 1000.0, 800.0) }
    }

    fn on(name: &str, x: f32, full: bool, window: Rect) -> Memory {
        Memory { open: true, mode: Mode::Hover, full_screen: Some(full), screen: Some((name.into(), rect(x, 0.0, 1000.0, 800.0))), window: Some(window) }
    }

    #[test]
    fn remembered_as_it_was() {
        for m in [Memory::default(), on("TV", 1000.0, true, rect(10.0, 20.0, 300.0, 200.0)), Memory { window: None, ..on("TV", -1000.0, false, Rect::ZERO) }] {
            assert_eq!(Memory::from_json(&m.to_json()), m);
        }
        // a held photo is followed again
        assert_eq!(Memory::from_json(&Memory { mode: Mode::Hold, ..Default::default() }.to_json()).mode, Mode::Follow);
        for broken in [json!(null), json!({"open": 1, "mode": "x", "screen": {"name": "TV"}, "window": {"x": 1, "y": 2, "width": 0, "height": 5}})] {
            assert_eq!(Memory::from_json(&broken), Memory::default());
        }
    }

    #[test]
    fn where_it_opens() {
        let (a, tv) = (screen(1, "Built-in", 0.0), screen(2, "TV", 1000.0));
        let both = [a.clone(), tv.clone()];
        let new = Memory::default();
        // the first time: the other screen, filled
        let t = new.target(&both, Some(1)).unwrap();
        assert_eq!((t.screen.id, t.full, t.window), (2, true, rect(1250.0, 200.0, 500.0, 400.0)));
        // one screen: half of it, never filled
        let t = new.target(&both[..1], Some(1)).unwrap();
        assert_eq!((t.screen.id, t.full, t.window), (1, false, rect(250.0, 200.0, 500.0, 400.0)));
        // then where it was
        let t = on("TV", 1000.0, false, rect(10.0, 20.0, 300.0, 200.0)).target(&both, Some(1)).unwrap();
        assert_eq!((t.screen.id, t.full, t.window), (2, false, rect(1010.0, 20.0, 300.0, 200.0)));
        assert!(on("TV", 1000.0, true, rect(10.0, 20.0, 300.0, 200.0)).target(&both, Some(1)).unwrap().full);
        // the main window moved there meanwhile
        assert!(!on("TV", 1000.0, true, rect(10.0, 20.0, 300.0, 200.0)).target(&both, Some(2)).unwrap().full);
        // its screen is not there: another one, not at the old place
        let t = on("Beamer", 1000.0, false, rect(10.0, 20.0, 300.0, 200.0)).target(&both, Some(1)).unwrap();
        assert_eq!((t.screen.id, t.window), (2, rect(1250.0, 200.0, 500.0, 400.0)));
        assert_eq!(new.target(&[], None), None);
    }

    #[test]
    fn a_place_outside_is_brought_back() {
        let s = rect(1000.0, 0.0, 1000.0, 800.0);
        assert_eq!(fit(rect(900.0, -50.0, 300.0, 200.0), s), rect(1700.0, 0.0, 300.0, 200.0));
        assert_eq!(fit(rect(0.0, 0.0, 3000.0, 200.0), s), rect(1000.0, 0.0, 1000.0, 200.0));
    }

    #[test]
    fn equal_monitors_are_told_apart_by_their_place() {
        let m = on("DELL (2)", 2000.0, true, rect(0.0, 0.0, 10.0, 10.0));
        let id = |l: &[Screen]| m.screen_in(l).map(|s| s.id);
        // the system lists them the other way round now
        assert_eq!(id(&[screen(1, "DELL", 2000.0), screen(2, "DELL (2)", 1000.0)]), Some(1));
        assert_eq!(id(&[screen(1, "DELL", 500.0), screen(2, "DELL (2)", 1000.0)]), Some(2));
        assert_eq!(id(&[screen(1, "DELL", 500.0)]), Some(1));
        assert_eq!(id(&[screen(1, "TV", 2000.0)]), None);
        assert_eq!((model("DELL (2)"), model("DELL (b)"), model("DELL")), ("DELL", "DELL (b)", "DELL"));
    }

    #[test]
    fn the_screen_of_a_window() {
        let l = [screen(1, "a", 0.0), screen(2, "b", 1000.0)];
        let id = |r| screen_at(&l, r).map(|s| s.id);
        assert_eq!(id(rect(900.0, 0.0, 400.0, 100.0)), Some(2));
        assert_eq!(id(rect(900.0, 700.0, 150.0, 400.0)), Some(1), "its middle is below both");
        assert_eq!(id(rect(5000.0, 0.0, 10.0, 10.0)), None);
    }
}
