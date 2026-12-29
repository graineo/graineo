//! Neural denoising in the noise part of the Edit panel (`rawdev::ai_denoise`): a switch with its state beside the name
//! (how far, how long still, what went wrong) and the strength. Off by default; usable once the module is installed
//! (otherwise a button opens Settings → Modules). The computation runs in the background for the photo on screen
//! ([`step`]); the view is rendered again when it is there.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use develop::Settings;
use eframe::egui;
use library::upkeep::{self, Chore};
use rawdev::ai_denoise::Fault;

use crate::activity::{Rank, Task};
use crate::activity_row::Row;
use crate::lr;

/// Hint of the switch (selects the help card).
const HINT: &str = "KI-Rauschminderung auf den RAW-Daten";
/// Hint of the strength slider.
pub const STRENGTH_HINT: &str = "Anteil des KI-entrauschten Bildes";

/// Is the stage offered in the panel? Yes, unless `GRAINEO_AI_DENOISE=0`.
pub fn offered() -> bool {
    engine::env::var_os("GRAINEO_AI_DENOISE").is_none_or(|v| v != "0")
}

/// A manually chosen strength belongs to this photo for the lifetime of the UI session.
fn manual_strength_id(path: &Path) -> egui::Id {
    egui::Id::unique(("ai-denoise-manual-strength", path))
}

fn start_strength(ui: &egui::Ui, path: &Path, iso: Option<f32>) -> f32 {
    ui.ctx().data(|data| data.get_temp::<f32>(manual_strength_id(path)))
        .unwrap_or_else(|| rawdev::ai_denoise::default_strength_for_iso(iso))
}

fn remember_strength(ui: &egui::Ui, path: &Path, strength: f32) {
    ui.ctx().data_mut(|data| data.insert_temp(manual_strength_id(path), strength));
}

/// RAWs graineo decodes itself.
pub fn section(ui: &mut egui::Ui, s: &mut Settings, doc: Option<&rawdev::RawFacts>) {
    if let Some(doc) = doc.filter(|d| d.ai_denoise_applicable()) {
        block(ui, s, &doc.path, doc.iso.map(|v| v as f32), None);
    }
}

/// Sigma photos: the network runs after Sigma's noise reduction (`develop::ai_denoise`), so only with it on and in
/// colour. The base with the stage is computed like any Sigma base (the view shows the previous one until it is there).
pub fn section_sigma(ui: &mut egui::Ui, s: &mut Settings, path: &Path, iso: Option<f32>) {
    let impossible = if s.monochrome {
        Some(crate::tr("KI-Entrauschen gibt es nur in Farbe."))
    } else {
        (!s.denoise).then(|| crate::tr("KI-Entrauschen wirkt nur mit eingeschalteter Rauschminderung."))
    };
    block(ui, s, path, iso, impossible);
}

/// The switch with the state beside its name, below it the strength, or in its place the button that brings the
/// module. The same heights in every state: nothing below ever moves.
fn block(ui: &mut egui::Ui, s: &mut Settings, path: &Path, iso: Option<f32>, impossible: Option<&'static str>) {
    if !offered() {
        return;
    }
    let installed = rawdev::ai_denoise::module_ready();
    let p = rawdev::ai_denoise::percent(s);
    let mut on = p > 0;
    let running = rawdev::ai_denoise::status_for(path);
    if running.is_some() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
    }
    let state = state(running.as_ref(), installed, rawdev::ai_denoise::error_for(path).filter(|_| on && impossible.is_none()), iso);
    let status = lr::Status {
        texts: &state.texts(),
        warn: matches!(state, State::Failed(_)),
        tip: state.tip(),
        click: matches!(state, State::Failed(_)),
        progress: running.as_ref().map(|st| st.fraction()),
    };
    let clicked = lr::locked(ui, impossible.or((!installed && !on).then_some(crate::tr("Modul fehlt"))), |ui| {
        let (changed, clicked) = lr::choice_status(ui, "KI-Entrauschen", &status, &mut on, &[(false, "Aus"), (true, "An")], HINT);
        if changed {
            s.raw.ai_denoise = if on { start_strength(ui, path, iso) } else { 0.0 };
            rawdev::ai_denoise::retry(path);
        }
        clicked
    });
    match state {
        State::Failed(Fault::Module) if clicked => crate::prefs::open_section("Module"),
        State::Failed(_) if clicked => rawdev::ai_denoise::retry(path),
        _ => {}
    }
    if !installed {
        module_button(ui);
        return;
    }
    let lock = impossible.map(str::to_string).or_else(|| (!on).then(|| crate::lock_reason::off("KI-Entrauschen")));
    lr::locked(ui, lock.as_deref(), |ui| {
        let mut v = p as f64;
        let default = (rawdev::ai_denoise::default_strength_for_iso(iso) * 100.0) as f64;
        if crate::slider_registry::at_origin(ui, "noise.ai_strength", |ui| lr::slider_hint(ui, "Stärke", &mut v, 0.0..=100.0, default, 1.0, STRENGTH_HINT)) {
            // 0 % would switch the stage off: the switch does that
            s.raw.ai_denoise = (v as f32 / 100.0).max(0.01);
            remember_strength(ui, path, s.raw.ai_denoise);
        }
    });
}

/// "Modul laden …" in the row of the strength slider.
fn module_button(ui: &mut egui::Ui) {
    let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), lr::SLIDER_ROW_H), egui::Sense::hover());
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::top_down(egui::Align::Min)));
    let r = lr::secondary_button_full(&mut child, None, "Modul laden …");
    lr::hover_tip(ui, &r, crate::tr("Lädt das Modell RawNIND (GPL-3.0, 58 MB) in Einstellungen → Module"));
    if r.clicked() {
        crate::prefs::open_section("Module");
    }
}

/// What stands beside the name of the switch.
#[derive(Clone, Debug, PartialEq)]
enum State {
    /// percent done, seconds still to go once the speed is known
    Computing(u32, Option<u32>),
    /// another photo is computed first
    Waiting,
    Failed(Fault),
    ModuleMissing,
    Rest(Option<u32>),
}

fn state(running: Option<&rawdev::ai_denoise::Status>, installed: bool, failed: Option<Fault>, iso: Option<f32>) -> State {
    match (running, failed) {
        (Some(st), _) if st.running => State::Computing(percent_done(st), st.remaining_secs().map(|r| r.ceil().max(1.0) as u32)),
        (Some(_), _) => State::Waiting,
        (None, _) if !installed => State::ModuleMissing,
        (None, Some(f)) => State::Failed(f),
        (None, None) => State::Rest(iso.filter(|v| *v > 0.0).map(|v| v.round() as u32)),
    }
}

impl State {
    /// The words, the longest version first (`lr::Status::texts`).
    fn texts(&self) -> Vec<String> {
        match self {
            State::Computing(p, left) => {
                let time = left.map(|s| if s >= 90 { crate::trf!("{p} % · {m} min", p = p, m = s.div_ceil(60)) } else { crate::trf!("{p} % · {s} s", p = p, s = s) });
                time.into_iter().chain([format!("{p} %")]).collect()
            }
            State::Waiting => vec![crate::tr("wartet").to_string()],
            State::Failed(_) => vec![crate::tr("Fehlgeschlagen").to_string(), crate::tr("Fehler").to_string()],
            State::ModuleMissing => vec![crate::tr("Modul fehlt").to_string(), String::new()],
            State::Rest(iso) => iso.map(|v| vec![format!("ISO {v}"), String::new()]).unwrap_or_default(),
        }
    }

    fn tip(&self) -> String {
        match self {
            State::Computing(..) | State::Waiting => crate::tr("Vorschau noch ohne KI-Entrauschen").to_string(),
            State::Failed(f) => {
                let click = if *f == Fault::Module { crate::tr("Klick: Einstellungen → Module") } else { crate::tr("Klick: erneut versuchen") };
                format!("{}\n{click}", crate::tr(f.text()))
            }
            State::ModuleMissing | State::Rest(_) => String::new(),
        }
    }
}

/// Percent done, moving on during a long tile (`rawdev::ai_denoise::Status::fraction`).
fn percent_done(st: &rawdev::ai_denoise::Status) -> u32 {
    (st.fraction() * 100.0).floor() as u32
}

/// "noch etwa 9 s" / "noch etwa 2 min" (empty while the speed is not known yet).
fn remaining(st: &rawdev::ai_denoise::Status) -> Option<String> {
    let r = st.remaining_secs()?.ceil().max(1.0) as u32;
    Some(if r >= 90 { crate::trf!("noch etwa {m} min", m = r.div_ceil(60)) } else { crate::trf!("noch etwa {s} s", s = r) })
}

/// The row of the activity list while the network computes (also with the panel closed or scrolled away): the photo
/// somebody waits for with its progress, else the number of photos left before they were complete, which can be paused
/// and cancelled ([`rawdev::ai_denoise::cancel_left`]).
pub fn tasks(current: Option<&Path>) -> Vec<Task> {
    let status = rawdev::ai_denoise::status(current);
    if let Some(st) = status.as_ref().filter(|st| !st.left) {
        let text = match remaining(st) {
            Some(r) => crate::trf!("KI-Entrauschen {p} % · {r}", p = percent_done(st), r = r),
            None => crate::trf!("KI-Entrauschen {p} %", p = percent_done(st)),
        };
        let mut row = Row::new(crate::tr("KI-Entrauschen")).percent(st.fraction());
        row.rest = remaining(st);
        return vec![Task::new(Rank::Photo, text).with_row(row)];
    }
    let n = rawdev::ai_denoise::left();
    // (paused as a whole: the row of `bg_pause::waiting_tasks` says it)
    if n == 0 || crate::bg_pause::paused() {
        return Vec::new();
    }
    let mut row = Row::new(crate::tr("KI-Entrauschen")).left(n);
    if let Some(st) = status {
        row = row.tip(st.path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default());
    }
    vec![Task::new(Rank::Denoise, crate::trf!("KI-Entrauschen: noch {n}", n = n)).with_row(row).of(Chore::Denoise)]
}

/// Photos the user left are computed as background work of the library's planner; call once at program start.
pub fn install() {
    rawdev::ai_denoise::set_background(rawdev::ai_denoise::Background {
        turn: |need| upkeep::may_run(Chore::Denoise).is_ok() && need.is_none_or(|n| engine::mem_budget::room_ahead("neural denoising of a photo left", n)),
        open: |n| {
            upkeep::report_open(Chore::Denoise, n);
            if n == 0 {
                upkeep::done(Chore::Denoise);
            }
        },
    });
}

/// A picture of this photo lacks the denoising its settings ask for (`DisplayRender::lacks_ai`): is its image still to
/// come? (Not when the module is missing or the computation failed: then the picture is as good as it gets.)
pub fn follows(path: &Path) -> bool {
    offered() && rawdev::ai_denoise::module_ready() && rawdev::ai_denoise::error_for(path).is_none()
}

/// What one step of the develop view brings.
pub struct Step {
    /// the image of the photo on screen is there: render again
    pub rerender: bool,
    /// the short success for the title bar when the photo on screen got its image
    pub done: Option<engine::text::Text>,
}

/// Arrivals known when the results of this frame were taken over ([`before_results`]).
static ARRIVALS: AtomicU64 = AtomicU64::new(0);

/// Call before the frame takes over the engine's results: a picture made without an image was sent before its arrival
/// was counted, so it is taken over before [`step`] drops what lacks the image.
pub fn before_results() {
    ARRIVALS.store(rawdev::ai_denoise::arrivals(), Ordering::Relaxed);
}

/// One step of the develop view: tell the engine what the settings of the photo on screen ask for (`Job::AiDenoise`, at
/// most once per [`AskKey`]; it starts, takes over or ends the computation), and whether its image has arrived.
/// `lacks`: the picture on screen was made without it.
pub fn step(worker: &engine::jobs::Worker<crate::photo_display::Received>, id: engine::DocId, path: &Path, facts: Option<&rawdev::RawFacts>, s: &Settings, lacks: bool) -> Step {
    static SEEN: AtomicU64 = AtomicU64::new(0);
    static SEEN_PRESENT: AtomicU64 = AtomicU64::new(0);
    static SEEN_DONE: AtomicU64 = AtomicU64::new(0);
    static ASKED: std::sync::Mutex<Option<AskKey>> = std::sync::Mutex::new(None);
    let applicable = facts.is_none_or(|f| f.ai_denoise_applicable());
    let wanted = applicable && offered() && rawdev::ai_denoise::wanted(s, applicable, path);
    let key = AskKey { id: id.get(), releases: rawdev::ai_denoise::releases(), generation: rawdev::ai_denoise::generation(), wanted };
    if applicable && ask(&mut ASKED.lock().unwrap_or_else(|e| e.into_inner()), key) {
        match facts {
            Some(_) => worker.send(engine::jobs::Job::AiDenoise { id, settings: s.clone() }),
            // (a Sigma base is asked for as such, `Job::Spp`)
            // (switched off; after a failure the stage stays asked for, and the failure is kept)
            None if rawdev::ai_denoise::percent(&s.effective()) == 0 => rawdev::ai_denoise::withdraw(path),
            None => {}
        }
    }
    let arrived = ARRIVALS.load(Ordering::Relaxed);
    let present = rawdev::ai_denoise::present();
    let rerender = (SEEN.swap(arrived, Ordering::Relaxed) != arrived) | (SEEN_PRESENT.swap(present, Ordering::Relaxed) != present && lacks);
    let done = rawdev::ai_denoise::last_finished()
        .filter(|f| SEEN_DONE.swap(f.seq, Ordering::Relaxed) != f.seq && f.complete && f.path == path)
        .map(|f| engine::text!("KI-Entrauschen fertig · {s} s", s = f.seconds.round().max(1.0) as u32));
    Step { rerender, done }
}

/// What the engine was last told ([`step`]): the photo, the releases (a release drops the image, ask again), the
/// computations that ended (one ended: ask again, nothing happens when the image is there) and whether the stage is on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AskKey {
    pub id: u64,
    pub releases: u64,
    pub generation: u64,
    pub wanted: bool,
}

/// Debounce of [`step`]: true once per key; a photo that never asked for the stage says nothing.
fn ask(last: &mut Option<AskKey>, key: AskKey) -> bool {
    let news = match *last {
        Some(l) if l == key => false,
        Some(l) => key.wanted || (l.id == key.id && l.wanted),
        None => key.wanted,
    };
    *last = Some(key);
    news
}

impl crate::App {
    /// Pictures put off until the denoised image of their photo was there ([`crate::large_preview::DENOISE_NOT_READY`],
    /// tiles after an edit) are made now. A photo that is not in the list on screen has its turn when it is.
    pub(crate) fn denoised_previews(&mut self) {
        static SINCE: AtomicU64 = AtomicU64::new(0);
        static WAITING: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
        let mut since = SINCE.load(Ordering::Relaxed);
        let new = rawdev::ai_denoise::completed_since(&mut since);
        SINCE.store(since, Ordering::Relaxed);
        for p in &new {
            crate::large_preview::denoised(p);
            self.lib.develop_again(p);
        }
        let mut waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner());
        waiting.retain(|p| !new.contains(p));
        waiting.extend(new);
        if waiting.is_empty() {
            return;
        }
        let mut due = Vec::new();
        waiting.retain(|p| {
            let before = due.len();
            due.extend(self.entries.iter().enumerate().filter(|(_, e)| e.path == *p).map(|(i, _)| i));
            due.len() == before
        });
        let over = waiting.len().saturating_sub(256);
        waiting.drain(..over);
        drop(waiting);
        if due.is_empty() {
            return;
        }
        for i in due {
            // the photo on screen renews its tile with its own render
            if self.current.as_ref().is_some_and(|c| c.index == i) {
                continue;
            }
            self.ensure_entry(i);
            let e = &self.entries[i];
            let expected = crate::browse::expected(&e.settings, e.stored, &e.path, e.copy.as_deref());
            if rawdev::ai_denoise::percent(&e.settings) > 0 && crate::browse::developed(e.image, crate::browse::owner(&e.path, e.copy.as_deref())) != Some(expected) {
                self.queue_thumbnail(i);
            }
        }
        self.compute_thumbnails();
    }
}

#[cfg(test)]
mod ask_tests {
    use super::*;

    #[test]
    fn manual_strength_is_kept_for_the_same_photo() {
        let ctx = egui::Context::default();
        let input = egui::RawInput::default();
        let mut settings = Settings::default();
        settings.raw.ai_denoise = 0.8;
        let photo = std::path::Path::new("photo.raw");
        let other = std::path::Path::new("other.raw");
        let _ = crate::ui_test::run(&ctx, input, |ui| {
            assert_eq!(settings.raw.ai_denoise, 0.8);
            remember_strength(ui, photo, settings.raw.ai_denoise);
            settings.raw.ai_denoise = 0.0;
            settings.raw.ai_denoise = start_strength(ui, photo, Some(100.0));
            assert_eq!(settings.raw.ai_denoise, 0.8);
            assert_eq!(start_strength(ui, other, Some(100.0)), 0.35);
        });
    }

    #[test]
    fn asks_once_per_state_and_again_after_a_release() {
        let k = AskKey { id: 1, releases: 0, generation: 0, wanted: true };
        let off = AskKey { wanted: false, ..k };
        let mut last = None;
        assert!(!ask(&mut last, off), "never on: nothing to say");
        assert!(ask(&mut last, k));
        assert!(!ask(&mut last, k), "same state: no second job");
        assert!(ask(&mut last, AskKey { releases: 1, ..k }), "after a release");
        assert!(ask(&mut last, AskKey { id: 2, ..k }), "another photo");
        assert!(ask(&mut last, AskKey { id: 2, ..off }), "switched off: the computation ends");
        assert!(!ask(&mut last, AskKey { id: 2, ..off }));
        assert!(ask(&mut last, AskKey { id: 2, ..k }), "wanted again (switch turned on)");
        assert!(!ask(&mut last, off), "left for a photo without the stage: that one goes on");
    }

    /// The words beside the switch: nothing technical, the time first left out, no state without a way on.
    #[test]
    fn states_say_what_is_going_on() {
        let st = |running| rawdev::ai_denoise::Status { path: "a".into(), done: 42, total: 100, started: sysdirs::clock::Instant::now(), tile_started: sysdirs::clock::Instant::now(), per_tile: None, running, left: false };
        assert_eq!(state(Some(&st(true)), true, None, Some(160.0)).texts(), ["42 %"]);
        assert_eq!(state(Some(&st(false)), true, None, Some(160.0)), State::Waiting);
        assert_eq!(State::Computing(42, Some(9)).texts(), ["42 % · 9 s", "42 %"]);
        assert_eq!(State::Computing(42, Some(100)).texts(), ["42 % · 2 min", "42 %"]);
        assert_eq!(state(None, true, None, Some(160.0)).texts(), ["ISO 160", ""]);
        assert!(state(None, true, None, None).texts().is_empty());
        assert_eq!(state(None, false, Some(Fault::Module), None), State::ModuleMissing);
        let failed = state(None, true, Some(Fault::Module), Some(160.0));
        assert_eq!(failed.texts()[0], "Fehlgeschlagen");
        assert_eq!(failed.tip(), "Das Modul für KI-Entrauschen ist beschädigt.\nKlick: Einstellungen → Module");
        assert_eq!(State::Failed(Fault::Other).tip(), "KI-Entrauschen ist unerwartet abgebrochen.\nKlick: erneut versuchen");
    }

    /// "Modul laden …" takes the room of the strength slider: what follows does not move.
    #[test]
    fn the_module_button_is_as_high_as_the_slider() {
        let ctx = egui::Context::default();
        let _ = crate::ui_test::run(&ctx, egui::RawInput::default(), |ui| {
            let top = ui.cursor().top();
            let mut v = 1.0;
            lr::slider_hint(ui, "Stärke", &mut v, 0.0..=100.0, 1.0, 1.0, STRENGTH_HINT);
            let slider = ui.cursor().top() - top;
            let top = ui.cursor().top();
            module_button(ui);
            assert_eq!(ui.cursor().top() - top, slider);
        });
    }
}
