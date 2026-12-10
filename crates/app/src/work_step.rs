//! What the computing jobs are doing right now, for the tooltip of the turning spinner ("Foveon-Basis ·
//! Rauschminderung (Grafikkarte) · seit 4 s"). A job registers its kind when it starts and names its stage at a few
//! points; that is one short lock of a list of at most a handful of entries – nothing in the computing itself.
//!
//! When the spinner of the photo on screen appears at all (user, 09.12.2026: "den Spinner standardmäßig nicht
//! anzeigen und nur bei Bedarf"): the setting "Rechenanzeige" (Settings → Interface, key `computeIndicator`) shows it
//! only when the photo waits longer than `perf_mode::Tuning::spinner_after` (2 s, with its reason next to it,
//! `wait_reason.rs`), or "Immer" (⌃⌥I) after 0.3 s and with the step next to it all the time. Short work stays quiet;
//! nothing computes long without a sign. Locks of buttons and the export progress do not depend on it.

use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use eframe::egui;

/// What a job delivers to the photo on screen (for the wait line, `wait_reason.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// reading and unpacking the file
    File,
    /// the exact (Sigma) base
    Base,
    /// a preview, the wide-gamut version, a region or the whole image
    Preview,
}

struct Entry {
    id: u64,
    kind: &'static str,
    phase: Phase,
    /// name of the worker thread (to tell which job holds a gate)
    thread: Option<String>,
    stage: Option<&'static str>,
    since: Instant,
}

static ACTIVE: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

/// Setting key of the compute indicator: `"long"` (default) or `"always"`.
const SETTING: &str = "computeIndicator";

/// When the spinner of the photo on screen appears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Indicator {
    /// only when the photo waits longer than `Tuning::spinner_after`
    Long,
    /// after 0.3 s, with the step next to it all the time (⌃⌥I)
    Always,
}

/// 0 = not read yet, 1 = long, 2 = always
static INDICATOR: AtomicU8 = AtomicU8::new(0);

/// The indicator chosen (read once from the settings).
pub fn indicator() -> Indicator {
    match INDICATOR.load(Ordering::Relaxed) {
        2 => Indicator::Always,
        1 => Indicator::Long,
        _ => {
            let always = library::settings::value(SETTING).as_str() == Some("always");
            INDICATOR.store(if always { 2 } else { 1 }, Ordering::Relaxed);
            if always { Indicator::Always } else { Indicator::Long }
        }
    }
}

/// Choose the indicator (settings window, ⌃⌥I); saved.
pub fn set_indicator(i: Indicator) {
    INDICATOR.store(if i == Indicator::Always { 2 } else { 1 }, Ordering::Relaxed);
    library::settings::set(SETTING, serde_json::json!(if i == Indicator::Always { "always" } else { "long" }));
}

/// ⌃⌥I: switches between "Immer" and "Bei längerem Warten".
pub fn toggle_always() {
    set_indicator(if indicator() == Indicator::Always { Indicator::Long } else { Indicator::Always });
}

/// Seconds a photo waits before its spinner appears (pure, tests).
pub fn show_after_for(i: Indicator, long: f64) -> f64 {
    match i {
        Indicator::Always => 0.3,
        Indicator::Long => long,
    }
}

/// Seconds the photo on screen waits before its spinner appears.
pub fn show_after() -> f64 {
    show_after_for(indicator(), crate::perf_mode::tuning().spinner_after)
}

thread_local! {
    /// the job registered by this thread (so that code deep in a job can name its stage without passing the [`Step`])
    static HERE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn list() -> std::sync::MutexGuard<'static, Vec<Entry>> {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A registered job; leaves the list when dropped (also when the job panics).
pub struct Step(u64);

/// A job starts: `kind` is its translated name, `stage` the first stage if already known.
pub fn enter(kind: &'static str, phase: Phase, stage: Option<&'static str>) -> Step {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let thread = std::thread::current().name().map(str::to_owned);
    list().push(Entry { id, kind, phase, thread, stage, since: Instant::now() });
    HERE.with(|h| h.set(id));
    Step(id)
}

impl Step {
    /// The job moves on to another stage (translated text); the time "seit …" counts from the start of the job.
    pub fn stage(&self, stage: &'static str) {
        if let Some(e) = list().iter_mut().find(|e| e.id == self.0) {
            e.stage = Some(stage);
        }
    }
}

/// The job running on this thread moves on to another stage (nothing happens outside a registered job).
pub fn stage_here(stage: &'static str) {
    let id = HERE.with(|h| h.get());
    if id != 0 {
        if let Some(e) = list().iter_mut().find(|e| e.id == id) {
            e.stage = Some(stage);
        }
    }
}

impl Drop for Step {
    fn drop(&mut self) {
        HERE.with(|h| {
            if h.get() == self.0 {
                h.set(0)
            }
        });
        list().retain(|e| e.id != self.0);
    }
}

/// A running job as seen from outside.
#[derive(Clone, Debug)]
pub struct Job {
    pub kind: &'static str,
    pub phase: Phase,
    pub thread: Option<String>,
    pub since: Instant,
}

/// The running jobs, oldest first.
pub fn jobs() -> Vec<Job> {
    list().iter().map(|e| Job { kind: e.kind, phase: e.phase, thread: e.thread.clone(), since: e.since }).collect()
}

/// Text for the tooltip: the job started last, "Art · Stufe · seit 4 s", "+n" when more are running.
pub fn describe() -> Option<String> {
    let v = list();
    let Some(e) = v.last() else {
        // nothing computes: in the operating mode "Saving" the exact view waits for the dwell – say why
        return waiting();
    };
    // what is being done: the stage if known, otherwise the kind of job
    let mut t = e.stage.unwrap_or(e.kind).to_string();
    let secs = e.since.elapsed().as_secs();
    if secs >= 1 {
        t = format!("{t} · {}", crate::trf!("seit {n} s", n = secs));
    }
    if v.len() > 1 {
        t = format!("{t}  +{}", v.len() - 1);
    }
    Some(t)
}

/// Why nothing computes while the spinner shows: the exact view waits for the dwell of the operating mode "Saving".
static WAITING: Mutex<Option<String>> = Mutex::new(None);

/// The exact view of the photo shown waits (text for the tooltip) or not (`None`).
pub fn set_waiting(text: Option<String>) {
    *WAITING.lock().unwrap_or_else(|e| e.into_inner()) = text;
}

pub(crate) fn waiting() -> Option<String> {
    WAITING.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Tooltip of the spinner in the image area `area` (the spinner sits at its bottom left, see `spinner_spot`).
pub fn spinner_tip(ui: &egui::Ui, area: egui::Rect) {
    // where the spinner is drawn (bottom left of the photo, clear of the mini equalizer and floating fields)
    let rect = egui::Rect::from_center_size(crate::spinner_spot(area, &crate::spinner_avoid(ui.ctx())), egui::vec2(30.0, 30.0));
    let resp = ui.interact(rect, egui::Id::new("kreisel-tip"), egui::Sense::hover());
    // waiting longer than ≈ 2 s: a short line next to the spinner says what for
    crate::wait_reason::line(ui, rect);
    if let Some(text) = describe() {
        let test_hook = crate::env::var_os("GRAINEO_DATA_DIR").is_some() && crate::env::var_os("GRAINEO_SPINNER_TIP").is_some();
        if indicator() == Indicator::Always || test_hook {
            // shown without waiting for the pointer (⌃⌥I, or the test hook for screenshots)
            let mut tip = egui::Tooltip::always_open(ui.ctx().clone(), resp.layer_id, resp.id, resp.rect);
            tip.popup = tip.popup.align(egui::RectAlign::TOP_START);
            tip.show(|ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                ui.label(egui::RichText::new(&text).size(crate::lr::UI_SIZE - 0.5).color(crate::lr::TEXT()))
            });
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        } else {
            crate::lr::hover_tip(ui, &resp, &text);
            if resp.hovered() {
                // the "seit … s" counts on
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_and_cleanup() {
        let a = enter("Test-Art", Phase::Preview, None);
        let find = |kind: &str| list().iter().find(|e| e.kind == kind).map(|e| e.stage);
        assert_eq!(find("Test-Art"), Some(None));
        stage_here("Eins");
        assert_eq!(find("Test-Art"), Some(Some("Eins")));
        a.stage("Zwei");
        assert_eq!(find("Test-Art"), Some(Some("Zwei")));
        assert!(describe().is_some());
        drop(a);
        assert_eq!(find("Test-Art"), None);
        stage_here("Nichts"); // outside of a job: no effect, no panic
    }

    /// Short work stays quiet by default; "Immer" shows the spinner after 0.3 s as before.
    #[test]
    fn spinner_only_for_long_waits_by_default() {
        assert_eq!(show_after_for(Indicator::Long, 2.0), 2.0);
        assert_eq!(show_after_for(Indicator::Always, 2.0), 0.3);
        assert_eq!(crate::perf_mode::Tuning::default().spinner_after, 2.0);
    }
}
