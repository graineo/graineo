//! "Neu berechnen" in Settings → Search → Bildvektoren: removes the derived image vectors of the active search
//! model and lets the background round compute them again (logic: `library::image_vectors::reset`).
//! Photos and description vectors stay untouched.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use sysdirs::clock::Instant;

use library::image_vectors::VectorModel;

/// The confirmation is open.
static ASKING: AtomicBool = AtomicBool::new(false);
/// A request is being carried out (second clicks do nothing).
static BUSY: AtomicBool = AtomicBool::new(false);
/// Last reset: the counts in the row are refreshed every few seconds while the vectors grow back.
static LAST: Mutex<Option<Instant>> = Mutex::new(None);
/// Calm sentence of a failed reset (shown under the row).
static ERROR: Mutex<Option<String>> = Mutex::new(None);

/// Can the model of the active search stage be used (is it installed)? Without it nothing could be computed again.
pub(crate) fn available() -> bool {
    VectorModel::active().folder().is_some()
}

/// The button of the row (right to left layout: call before the value).
pub(crate) fn button(ui: &mut egui::Ui) {
    let ok = available();
    let busy = BUSY.load(Ordering::Relaxed) || library::image_vectors::resetting();
    let reason = if !ok {
        Some(crate::tr("Modell fehlt"))
    } else if busy {
        Some(crate::tr("Wird neu berechnet …"))
    } else {
        None
    };
    let r = crate::lr::locked(ui, reason, |ui| crate::lr::secondary_button(ui, None, "Neu berechnen"));
    if reason.is_none() {
        crate::lr::hover_tip(ui, &r, "Bildvektoren des aktiven Suchmodells löschen und neu berechnen");
    }
    if r.clicked() && reason.is_none() {
        ASKING.store(true, Ordering::Relaxed);
    }
}

/// Sentence under the row after a failed reset.
pub(crate) fn error_line(ui: &mut egui::Ui) {
    if let Some(e) = ERROR.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        ui.label(egui::RichText::new(e).small().color(crate::lr::STATE_ERROR()));
    }
}

/// Test aid: `GRAINEO_VECTORS_RESET=<s>` (own data folder only) asks and confirms once after s seconds like the
/// button and its question; `GRAINEO_VECTORS_RESET=ask` only opens the question (screenshots).
fn hook(ctx: &egui::Context) -> Option<bool> {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    static DONE: AtomicBool = AtomicBool::new(false);
    engine::env::var_os("GRAINEO_DATA_DIR")?;
    let v = engine::env::var("GRAINEO_VECTORS_RESET").ok()?;
    if DONE.load(Ordering::Relaxed) {
        return None;
    }
    let t = START.get_or_init(Instant::now).elapsed().as_secs_f32();
    if v == "ask" {
        ASKING.store(true, Ordering::Relaxed);
        return None;
    }
    let at: f32 = v.parse().ok()?;
    if t < at {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
        return None;
    }
    DONE.store(true, Ordering::Relaxed);
    ASKING.store(true, Ordering::Relaxed);
    Some(true)
}

/// The question and its answer; call once per frame of the page.
pub(crate) fn dialog(ctx: &egui::Context, total: i64) {
    let auto = hook(ctx);
    if !ASKING.load(Ordering::Relaxed) {
        return;
    }
    let a = if auto == Some(true) {
        crate::dialog::Answer::Primary
    } else {
        crate::dialog::show(
            ctx,
            "vektoren-neu",
            crate::tr("Bildvektoren neu berechnen?"),
            crate::dialog::WIDTH,
            |ui| {
                crate::dialog::text(ui, &crate::trf!("Die Vektoren von {a} Fotos werden gelöscht und im Hintergrund neu berechnet.", a = crate::dialog::number(total.max(0) as usize)));
            },
            crate::dialog::Buttons::confirm(crate::tr("Neu berechnen"), true),
        )
    };
    match a {
        crate::dialog::Answer::Open => {}
        crate::dialog::Answer::Cancel => ASKING.store(false, Ordering::Relaxed),
        crate::dialog::Answer::Primary => {
            ASKING.store(false, Ordering::Relaxed);
            start(ctx.clone());
        }
    }
}

fn start(ctx: egui::Context) {
    if !available() || BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    *ERROR.lock().unwrap_or_else(|e| e.into_inner()) = None;
    sysdirs::thread::background("vectors-reset", move || {
        let _job = library::conn::as_job();
        let model = VectorModel::active();
        match library::db::Db::standard() {
            Ok(db) => {
                let n = library::image_vectors::reset(&db, model);
                engine::log(&format!("vectors: reset by the user: {n:?} removed ({})", model.key()));
            }
            Err(e) => {
                engine::log(&format!("vectors: reset failed: {e}"));
                *ERROR.lock().unwrap_or_else(|e| e.into_inner()) = Some(crate::tr("Bildvektoren konnten nicht zurückgesetzt werden.").to_string());
            }
        }
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        crate::prefs::refresh_state();
        BUSY.store(false, Ordering::SeqCst);
        ctx.request_repaint();
    });
}

/// While the vectors grow back after a reset, the counts of the row are read again every few seconds.
pub(crate) fn follow(ui: &egui::Ui, complete: bool) {
    let mut l = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let Some(t) = *l else { return };
    if complete && t.elapsed().as_secs() > 5 {
        *l = None;
        return;
    }
    if t.elapsed().as_secs() >= 5 && !BUSY.load(Ordering::Relaxed) {
        *l = Some(Instant::now());
        crate::prefs::refresh_state();
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_secs(5));
}
