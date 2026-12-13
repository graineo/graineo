//! Test hook (own data folder only) `GRAINEO_SECTION_ORDER=1`: writes the order of the sections of every tray and of
//! every further zone to stderr whenever it changes, so a run that drags sections around (`GRAINEO_INPUT`) can check
//! after every drop that all sections are there and in the expected order:
//!
//! - `section-order <tray> <key>@<top>+<height> …` – the docked sections of a tray in display order (slot top and
//!   height in points, the slots of `section_dock`)
//! - `zone-order <view> <side><index> <tray/key>@<top>+<height> …` – the sections of a further zone
//! - `section-fill <tray> <top> <bottom>` – the empty fill below the last card of a right-hand tray (`sections::card`),
//!   `section-fill <tray> none` when there is none

use std::cell::RefCell;
use std::collections::HashMap;

thread_local!(static LAST: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new()));

/// Is the hook on?
pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var("GRAINEO_SECTION_ORDER").is_ok_and(|v| v.trim() == "1"))
}

/// Print `line` under `id` when it differs from the last one printed there.
fn emit(id: String, line: String) {
    let changed = LAST.with(|l| {
        let mut l = l.borrow_mut();
        if l.get(&id) == Some(&line) {
            return false;
        }
        l.insert(id, line.clone());
        true
    });
    if changed {
        eprintln!("{line}");
    }
}

/// The docked slots of tray `panel` this frame (key, top, height; display order).
pub fn tray(panel: &str, slots: &[(String, f32, f32)]) {
    if !on() {
        return;
    }
    let list: Vec<String> = slots.iter().map(|(k, t, h)| format!("{k}@{t:.0}+{h:.0}")).collect();
    emit(format!("tray {panel}"), format!("section-order {panel} {}", list.join(" ")));
}

/// The sections of further zone `index` of `side` in view `view` (item and its rectangle; zone order).
pub fn zone(view: &str, side: &str, index: usize, items: &[(String, Option<eframe::egui::Rect>)]) {
    if !on() {
        return;
    }
    let list: Vec<String> = items.iter().map(|(i, r)| r.map_or(format!("{i}@-"), |r| format!("{i}@{:.0}+{:.0}", r.top(), r.height()))).collect();
    emit(format!("zone {view} {side}{index}"), format!("zone-order {view} {side}{index} {}", list.join(" ")));
}

/// The empty fill below the last card of a tray (`None`: no fill, the content reaches the bottom).
pub fn fill(panel: &str, fill: Option<eframe::egui::Rect>) {
    if !on() {
        return;
    }
    let line = match fill {
        Some(r) => format!("section-fill {panel} {:.0} {:.0}", r.top(), r.bottom()),
        None => format!("section-fill {panel} none"),
    };
    emit(format!("fill {panel}"), line);
}
