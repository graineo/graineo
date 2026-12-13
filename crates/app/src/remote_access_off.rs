//! Build without browser access (feature `remote` off, e.g. the browser build itself): same interface as
//! `remote_access.rs`, nothing ever runs.

/// Never on in this build.
pub fn running() -> bool {
    false
}

/// Nothing to show in the activity display.
pub fn activity() -> Option<(bool, String)> {
    None
}

/// Nothing to do per frame.
pub(crate) fn frame(_app: &mut crate::App, _ctx: &egui::Context) {}

/// Settings → Browser: empty in this build (phase 2 of the web version hides the page).
pub fn settings_page(_ui: &mut egui::Ui) {}

/// Names of paired devices for the bug report: none without remote access.
pub(crate) fn device_names() -> Vec<String> {
    Vec::new()
}
