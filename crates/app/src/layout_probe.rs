//! Test aid `GRAINEO_LAYOUT_PROBE=1` (with `GRAINEO_DATA_DIR`): one line on stderr per change of the window layout,
//! `layout-probe <area> center=x,y,w,h fach=… rail=… right=… right_rail=…` (points). The panels report their rectangles
//! when they are drawn; the line of a frame is written at the start of the next one. The left side of every area (rail,
//! fach) must have the same rectangles, so switching areas never makes it jump (`scripts/layout-probe.sh` runs all areas
//! and compares them, and the order and places of the rail points: `points=`, and which points carry which mark: `marks=`).

use egui::Rect;
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

#[derive(Default)]
struct State {
    rects: BTreeMap<&'static str, Rect>,
    /// the points of the left rail in drawing order (key, rect)
    points: Vec<(String, Rect)>,
    /// the marks drawn on the points of the left rail (key, "block" | "stroke"), in drawing order
    marks: Vec<(String, &'static str)>,
    area: String,
    last: String,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(Default::default)
}

pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("GRAINEO_DATA_DIR").is_some() && std::env::var("GRAINEO_LAYOUT_PROBE").is_ok_and(|v| v == "1"))
}

/// A panel reports where it was drawn (`rail`, `fach`, `center`, `right`, `right_rail`).
pub fn note(name: &'static str, rect: Rect) {
    if enabled() {
        state().lock().unwrap().rects.insert(name, rect);
    }
}

/// A point of the left rail reports where it was drawn; the order of the calls is the order on the rail.
pub fn note_point(key: &str, rect: Rect) {
    if enabled() {
        state().lock().unwrap().points.push((key.to_string(), rect));
    }
}

/// The mark drawn on a point of the left rail (`rail_rules::Mark`); a point without a mark reports nothing.
pub fn note_mark(key: &str, mark: &'static str) {
    if enabled() {
        state().lock().unwrap().marks.push((key.to_string(), mark));
    }
}

/// Start of a frame: writes the line of the previous frame when it changed, then starts a new one for `area`.
pub fn begin_frame(area: &str) {
    if !enabled() {
        return;
    }
    let mut s = state().lock().unwrap();
    if !s.rects.is_empty() {
        let mut line = format!("layout-probe {}", s.area);
        for (k, r) in &s.rects {
            line += &format!(" {k}={:.1},{:.1},{:.1},{:.1}", r.left(), r.top(), r.width(), r.height());
        }
        // the points of the left rail (`points=key@x,y;…`): the same keys at the same places in every area
        let points: Vec<String> = s.points.iter().map(|(k, r)| format!("{k}@{:.0},{:.0}", r.left(), r.top())).collect();
        line += &format!(" points={}", points.join(";"));
        // the marks drawn on the rail (`marks=key:block;…`): the area that owns the middle is always among them
        let marks: Vec<String> = s.marks.iter().map(|(k, m)| format!("{k}:{m}")).collect();
        line += &format!(" marks={}", marks.join(";"));
        if line != s.last {
            eprintln!("{line}");
            s.last = line;
        }
    }
    s.rects.clear();
    s.points.clear();
    s.marks.clear();
    s.area = area.to_string();
}
