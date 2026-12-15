//! The test hooks of the section system in one place (1.8.0 rebuild).
//! Every hook works only with a data folder of its own (`GRAINEO_DATA_DIR`), never with the real library; the table
//! in AGENTS.md describes them for the user. What a hook does stays at its place of use; here is only how it is read.
//!
//! | variable | read by | effect |
//! |---|---|---|
//! | `GRAINEO_OPEN_SECTIONS="<title or salt>,…"` | `sections::api` | these sections open at first sight |
//! | `GRAINEO_SECTIONS_OFF="<title>,…"` | `sections::api` | these sections stay switched off |
//! | `GRAINEO_SECTION_SOLO=0\|1`, `GRAINEO_SECTION_ARROWS=0\|1` | `sections::runtime` | solo mode / carets for this run |
//! | `GRAINEO_SECTION_MENU="<title>[@<s>]"`, `"row:<title>"`, `"switch:<title>"` | `sections::head` | a header's menu ⋯ opened, its row or switch shown as under the pointer |
//! | `GRAINEO_SECTION_DRAG="<key>@x,y[@start[@release]]"` | `sections::interact` | a header held without the mouse, through the one drag machine |
//! | `GRAINEO_TOOL_DRAG="<key>@x,y[@start[@release]]"` | `sections::interact` | a tool held without the mouse, through the same machine |
//! | `GRAINEO_SECTION_CARD="gap=<pt>,round=0\|1"` | `sections::card` | the look of the cards |
//! | `GRAINEO_CARD_TRACE=1` | `sections::card` | every card of a column to stderr |
//! | `GRAINEO_PANEL_HEIGHT=1` | `sections::host`, `scroll_hold` | content heights of trays and fields to stderr |
//! | `GRAINEO_TRAY_TRACE=1` | `sections::host`, `section_solo` | scroll offset, content and view height and scroll bar of the trays per frame, the held header of solo mode to stderr |
//! | `GRAINEO_PANELS_TEST="…"` | `panel_zones` | an arrangement of the zones for this run (nothing stored) |
//!
//! Test drivers of their own: `GRAINEO_SECTION_FUZZ` (`section_fuzz`), `GRAINEO_SECTION_CYCLE` (`section_cycle`),
//! `GRAINEO_SECTION_ORDER` (`section_order_trace`).

/// The value of test hook `name` (`None`: not set, or no data folder of its own).
pub fn var(name: &str) -> Option<String> {
    engine::env::var_os("GRAINEO_DATA_DIR")?;
    engine::env::var(name).ok()
}

/// Is test hook `name` set (with a data folder of its own)?
pub fn on(name: &str) -> bool {
    engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var_os(name).is_some()
}

/// A switch `name=0|1` (`None`: not set or another value).
pub fn switch(name: &str) -> Option<bool> {
    match var(name).as_deref().map(str::trim) {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    }
}

/// Is one of `names` in the comma-separated list of test hook `hook`?
pub fn listed(hook: &str, names: &[&str]) -> bool {
    var(hook).is_some_and(|v| v.split(',').any(|t| names.contains(&t.trim())))
}

/// `GRAINEO_PANEL_HEIGHT=1`: content heights to stderr.
pub fn panel_height() -> bool {
    on("GRAINEO_PANEL_HEIGHT")
}
