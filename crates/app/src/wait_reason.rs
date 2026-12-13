//! What the photo on screen waits for – the one place that knows it. With its loading spinner (which by default appears
//! only after a long wait, `work_step::show_after`; with "Rechenanzeige: Immer" after [`SHOW_AFTER`]), a short line next to the spinner names the reason ("Grafikkarte wird vorbereitet …"), with a
//! tooltip saying what runs and why; a wait of more than [`LOG_AFTER`] for the same reason goes to the trace log once
//! (what, since when, which gate or job), so that jams like a 47 s GPU warm-up stand out.
//!
//! The reason is derived, never set by hand: from the GPU setups in progress (`pools::wait`), the memory pressure
//! of the system, the gates (`pools::gate`: a visible waiter behind another job) and the running jobs
//! (`work_step`), in this order; last the dwell of the operating mode (`work_step::waiting`).

use std::sync::Mutex;
use std::time::Duration;
use sysdirs::clock::Instant;

use eframe::egui;

use crate::lr;
use crate::work_step::{Job, Phase};

/// The spinner turns this long before the line appears (short waits stay quiet).
const SHOW_AFTER: Duration = Duration::from_secs(2);
/// A wait for one reason this long is written to the trace log.
const LOG_AFTER: Duration = Duration::from_secs(10);

/// Why the photo waits.
#[derive(Clone, Debug, PartialEq)]
pub enum Reason {
    /// a GPU device with its shaders is being set up (path)
    GpuSetup { path: &'static str, since: Instant },
    /// the system reports memory pressure
    Memory,
    /// a job for the photo waits at a gate that another job holds
    Gate { gate: &'static str, holder: Option<&'static str>, held_for: Duration },
    /// a job for the photo is running
    Job { phase: Phase, kind: &'static str, since: Instant },
    /// the exact view waits for the dwell of the operating mode (text of `work_step::waiting`)
    Dwell(String),
}

/// What the decision looks at (gathered in [`gather`], plain data for the tests).
#[derive(Default)]
pub struct Inputs {
    pub gpu_setups: Vec<(&'static str, Instant)>,
    /// the system reports critical memory pressure (it swaps: every job for the photo waits for memory). "Warn" does
    /// not count – nothing of the photo on screen waits for it (`perf_mode::temporary_cause`, check of 09.12.2026, B2)
    pub memory_critical: bool,
    /// gates with a visible waiter that are held: (name, holding thread, held for)
    pub blocked_gates: Vec<(&'static str, Option<String>, Duration)>,
    pub jobs: Vec<Job>,
    pub dwell: Option<String>,
}

/// The reason, by priority: GPU setup, memory, a gate held by another job, the newest job, the dwell.
pub fn decide(i: &Inputs) -> Option<Reason> {
    if let Some(&(path, since)) = i.gpu_setups.first() {
        return Some(Reason::GpuSetup { path, since });
    }
    if i.memory_critical && !i.jobs.is_empty() {
        return Some(Reason::Memory);
    }
    if let Some((gate, thread, held_for)) = i.blocked_gates.iter().max_by_key(|g| g.2) {
        let holder = thread.as_ref().and_then(|t| i.jobs.iter().find(|j| j.thread.as_ref() == Some(t))).map(|j| j.kind);
        return Some(Reason::Gate { gate, holder, held_for: *held_for });
    }
    if let Some(j) = i.jobs.last() {
        return Some(Reason::Job { phase: j.phase, kind: j.kind, since: j.since });
    }
    i.dwell.clone().map(Reason::Dwell)
}

/// The reason the line beside the photo names (user, 09.12.2026: "ruhig" – nothing that comes and goes): by default
/// only the work the photo waits for (a job, a gate, the GPU setup), never a state of the system such as memory
/// pressure – that one only with "Rechenanzeige: Immer" (⌃⌥I) and in the log.
pub fn shown_reason(i: &Inputs, always: bool) -> Option<Reason> {
    if always || !i.memory_critical {
        return decide(i);
    }
    decide(&Inputs { memory_critical: false, gpu_setups: i.gpu_setups.clone(), blocked_gates: i.blocked_gates.clone(), jobs: i.jobs.clone(), dwell: i.dwell.clone() })
}

/// Translated name of a gate (`pools::gate`).
fn gate_name(gate: &str) -> &'static str {
    match gate {
        "open" => crate::tr("Öffnen"),
        "prefetch" => crate::tr("Vorladen"),
        "region" => crate::tr("Ausschnitt"),
        "full" => crate::tr("Volle Auflösung (ganzes Bild)"),
        "wide" => crate::tr("Rendern (breit)"),
        "spp" => crate::tr("Foveon-Basis rechnen"),
        "film" => crate::tr("Film berechnen"),
        _ => crate::tr("Sonstiges"),
    }
}

impl Reason {
    /// The short line next to the spinner.
    pub fn line(&self) -> String {
        match self {
            Reason::GpuSetup { .. } => crate::tr("Grafikkarte wird vorbereitet …").into(),
            Reason::Memory => crate::tr("Speicher knapp – warte …").into(),
            Reason::Gate { .. } => crate::tr("Warte auf andere Berechnung …").into(),
            Reason::Job { phase: Phase::File, .. } => crate::tr("Datei wird gelesen …").into(),
            Reason::Job { phase: Phase::Base, .. } => crate::tr("Warte auf genaue Basis …").into(),
            Reason::Job { phase: Phase::Preview, .. } => crate::tr("Warte auf Vorschau …").into(),
            Reason::Dwell(_) => crate::tr("Warte auf genaue Ansicht …").into(),
        }
    }

    /// Tooltip of the line: what runs and why.
    pub fn detail(&self) -> String {
        match self {
            Reason::GpuSetup { path, since } => crate::trf!(
                "Erste Nutzung der Grafikkarte: Gerät und Shader werden eingerichtet ({p}, seit {n} s). Das geschieht einmal je Programmstart.",
                p = path,
                n = since.elapsed().as_secs()
            ),
            Reason::Memory => crate::tr("Das System meldet Speicherdruck: Vorausarbeit ruht, die Berechnung des Fotos läuft langsamer.").into(),
            Reason::Gate { gate, holder, held_for } => crate::trf!(
                "Die Berechnung für dieses Foto wartet am Tor „{g}“, das gerade belegt ist: {h} (seit {n} s).",
                g = gate_name(gate),
                h = holder.unwrap_or(crate::tr("andere Berechnung")),
                n = held_for.as_secs()
            ),
            Reason::Job { kind, since, .. } => crate::trf!("Läuft: {k} (seit {n} s).", k = kind, n = since.elapsed().as_secs()),
            Reason::Dwell(text) => text.clone(),
        }
    }

    /// Kind of the reason; a change of kind starts the time of the trace-log entry anew.
    fn key(&self) -> String {
        match self {
            Reason::GpuSetup { path, .. } => format!("gpu setup {path}"),
            Reason::Memory => "memory pressure".into(),
            Reason::Gate { gate, holder, .. } => format!("gate {gate} held by {}", holder.unwrap_or("?")),
            Reason::Job { phase, .. } => format!("job {phase:?}"),
            Reason::Dwell(_) => "dwell".into(),
        }
    }

    /// The trace-log entry (English, for developers).
    fn log_line(&self, waited: Duration) -> String {
        let what = match self {
            Reason::GpuSetup { path, since } => format!("GPU setup of {path} (since {} s)", since.elapsed().as_secs()),
            Reason::Memory => "memory pressure".into(),
            Reason::Gate { gate, holder, held_for } => format!("gate {gate}, held by job {:?} for {} s", holder.unwrap_or("?"), held_for.as_secs()),
            Reason::Job { phase, kind, since } => format!("job {kind:?} ({phase:?}, running {} s)", since.elapsed().as_secs()),
            Reason::Dwell(_) => "dwell of the operating mode".into(),
        };
        format!("wait: photo on screen waits {} s for {what}", waited.as_secs())
    }
}

/// Gathers the inputs of [`decide`] from the app's state holders.
fn gather() -> Inputs {
    let gpu_setups = pools::wait::active()
        .into_iter()
        .map(|a| match a.wait {
            pools::wait::Wait::GpuSetup(p) => (p, a.since),
        })
        .collect();
    let blocked_gates = pools::all()
        .iter()
        .map(|g| g.snapshot())
        .filter(|s| s.held && s.waiting[pools::Intent::Visible as usize] > 0)
        .map(|s| (s.name, s.held_by, Duration::from_millis(s.held_for_ms)))
        .collect();
    Inputs { gpu_setups, memory_critical: memory_critical(), blocked_gates, jobs: crate::work_step::jobs(), dwell: crate::work_step::waiting() }
}

/// Critical memory pressure, asked of the system at most every 2 s.
fn memory_critical() -> bool {
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    match *last {
        Some((t, v)) if t.elapsed() < Duration::from_secs(2) => v,
        _ => {
            let v = pools::platform::memory_pressure() == pools::platform::Pressure::Critical;
            *last = Some((Instant::now(), v));
            v
        }
    }
}

/// How long the spinner has been turning and the reason being timed for the trace log.
struct Watch {
    pass: u64,
    since: Instant,
    reason: Option<(String, Instant, bool)>,
}

static WATCH: Mutex<Option<Watch>> = Mutex::new(None);

/// Test hook (only with `GRAINEO_DATA_DIR`): `GRAINEO_WAIT_LINE=0` shows the line at once instead of after 2 s.
fn show_after() -> Duration {
    // by default the spinner itself appears only after a long wait (`work_step::show_after`): the line with it
    if engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var("GRAINEO_WAIT_LINE").is_ok_and(|v| v == "0") || crate::work_step::indicator() == crate::work_step::Indicator::Long {
        Duration::ZERO
    } else {
        SHOW_AFTER
    }
}

/// Called every frame the loading spinner shows (`spinner` = its rect): times the wait, logs a long one, and after
/// [`SHOW_AFTER`] draws the line right of the spinner (a floating surface like the info bar, fixed place).
pub fn line(ui: &egui::Ui, spinner: egui::Rect) {
    let ctx = ui.ctx();
    let pass = ctx.cumulative_pass_nr();
    let inputs = gather();
    let reason = decide(&inputs);
    // what the line beside the photo may say (the log above keeps the full reason)
    let shown = shown_reason(&inputs, crate::work_step::indicator() == crate::work_step::Indicator::Always);
    let now = Instant::now();
    let waited = {
        let mut w = WATCH.lock().unwrap_or_else(|e| e.into_inner());
        // a frame without spinner in between: a new wait
        let w = match w.as_mut() {
            Some(x) if pass <= x.pass + 1 => x,
            _ => w.insert(Watch { pass, since: now, reason: None }),
        };
        w.pass = pass;
        match &reason {
            Some(r) => {
                let key = r.key();
                if w.reason.as_ref().is_none_or(|(k, _, _)| *k != key) {
                    w.reason = Some((key, now, false));
                }
                if let Some((_, since, logged)) = w.reason.as_mut() {
                    if !*logged && since.elapsed() >= LOG_AFTER {
                        *logged = true;
                        crate::log(&r.log_line(since.elapsed()));
                    }
                }
            }
            None => w.reason = None,
        }
        w.since.elapsed()
    };
    let Some(reason) = shown.filter(|_| waited >= show_after()) else {
        ctx.request_repaint_after(Duration::from_millis(250));
        return;
    };
    let font = egui::FontId::proportional(lr::UI_SIZE - 1.0);
    let pad = egui::vec2(8.0, 4.0);
    // never past the photo's area (a narrow centre, a large UI size): shortened with "…", the tooltip says it all
    let room = (ui.clip_rect().right() - spinner.right() - lr::GAP - 2.0 * pad.x - 4.0).max(40.0);
    let mut job = egui::text::LayoutJob::simple_singleline(reason.line(), font, lr::TEXT());
    job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = ctx.fonts_mut(|f| f.layout_job(job));
    let size = galley.size() + 2.0 * pad;
    let rect = egui::Rect::from_min_size(egui::pos2(spinner.right() + lr::GAP, spinner.center().y - size.y / 2.0), size);
    let p = ui.painter();
    crate::float_backdrop::paint(p, rect, lr::RADIUS_SURFACE);
    p.galley(rect.min + pad, galley, lr::TEXT());
    let resp = ui.interact(rect, egui::Id::new("wait-reason-line"), egui::Sense::hover());
    lr::hover_tip(ui, &resp, &reason.detail());
    ctx.request_repaint_after(Duration::from_millis(500));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(phase: Phase, kind: &'static str, thread: &str) -> Job {
        Job { kind, phase, thread: Some(thread.into()), since: Instant::now() }
    }

    #[test]
    fn nothing_running_no_reason() {
        assert_eq!(decide(&Inputs::default()), None);
    }

    #[test]
    fn gpu_setup_comes_first() {
        let i = Inputs { gpu_setups: vec![("rawdev", Instant::now())], jobs: vec![job(Phase::Preview, "Rendern", "w1")], memory_critical: true, ..Default::default() };
        assert!(matches!(decide(&i), Some(Reason::GpuSetup { path: "rawdev", .. })));
    }

    #[test]
    fn gate_names_the_holding_job() {
        let i = Inputs {
            jobs: vec![job(Phase::Base, "Foveon-Basis rechnen", "spp-1"), job(Phase::Preview, "Rendern", "w2")],
            blocked_gates: vec![("spp", Some("spp-1".into()), Duration::from_secs(12))],
            ..Default::default()
        };
        assert!(matches!(decide(&i), Some(Reason::Gate { gate: "spp", holder: Some("Foveon-Basis rechnen"), .. })));
    }

    #[test]
    fn newest_job_gives_the_phase() {
        let i = Inputs { jobs: vec![job(Phase::Base, "a", "x"), job(Phase::File, "b", "y")], ..Default::default() };
        assert!(matches!(decide(&i), Some(Reason::Job { phase: Phase::File, .. })));
        let d = Inputs { dwell: Some("Sparen".into()), ..Default::default() };
        assert_eq!(decide(&d), Some(Reason::Dwell("Sparen".into())));
    }

    /// Check of 09.12.2026 (B2): pressure "Warn" and the base running – the line names the base, not memory.
    #[test]
    fn warn_pressure_names_the_running_job() {
        let i = Inputs { memory_critical: false, jobs: vec![job(Phase::Base, "Foveon-Basis rechnen", "spp-1")], ..Default::default() };
        assert!(matches!(decide(&i), Some(Reason::Job { phase: Phase::Base, .. })));
        let c = Inputs { memory_critical: true, jobs: vec![job(Phase::Base, "Foveon-Basis rechnen", "spp-1")], ..Default::default() };
        assert_eq!(decide(&c), Some(Reason::Memory));
    }

    /// User 09.12.2026: memory never shows beside the photo by default, only with "Rechenanzeige: Immer".
    #[test]
    fn memory_only_in_the_indicator_on_request() {
        let i = Inputs { memory_critical: true, jobs: vec![job(Phase::Base, "Foveon-Basis rechnen", "spp-1")], ..Default::default() };
        assert!(matches!(shown_reason(&i, false), Some(Reason::Job { phase: Phase::Base, .. })));
        assert_eq!(shown_reason(&i, true), Some(Reason::Memory));
    }

    #[test]
    fn memory_only_while_something_runs() {
        let i = Inputs { memory_critical: true, ..Default::default() };
        assert_eq!(decide(&i), None);
    }
}
