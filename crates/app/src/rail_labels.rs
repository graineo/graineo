//! Option "Schienenpunkte beschriften": the points of the left rail with a word after the symbol (a 132 pt rail instead
//! of 48 pt). Off by default; right click on the rail or Settings -> Interface; remembered in the interface memory.
//! `GRAINEO_RAIL_LABELS=1` (with `GRAINEO_DATA_DIR`) turns it on for one run without remembering it.

use eframe::egui;

const KEY: &str = "rail.labels";
/// Width of the left rail with words (the narrow one is [`crate::lr::RAIL_W`]).
pub const LABELED_W: f32 = 150.0;

fn forced() -> bool {
    engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var("GRAINEO_RAIL_LABELS").as_deref() == Ok("1")
}

/// Are the rail points labelled?
pub fn on() -> bool {
    forced() || crate::sections::runtime::is_open(KEY).unwrap_or(false)
}

pub fn set(on: bool) {
    crate::sections::runtime::set_open(KEY, on);
}

/// Width of the left rail now.
pub fn width() -> f32 {
    if on() { LABELED_W } else { crate::lr::RAIL_W }
}

/// The bare switch (a row of the settings brings its own label).
pub fn switch(ui: &mut egui::Ui) {
    let mut value = on();
    if crate::lr::switch(ui, &mut value) {
        set(value);
    }
}

/// The switch row of the rail's context menu and of the settings. Returns whether it was toggled.
pub fn switch_row(ui: &mut egui::Ui) -> bool {
    let mut value = on();
    let changed = crate::lr::switch_label(ui, &mut value, &crate::tr("Schienenpunkte beschriften")).clicked();
    if changed {
        set(value);
    }
    changed
}
