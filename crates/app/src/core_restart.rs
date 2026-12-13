//! A new computing core after the old one stopped (browser version; the web-version plan, "restart of the
//! computing core").
//!
//! WebAssembly has no unwinding: a panic in a thread of the core aborts that thread and leaves every lock it held
//! taken, and a trap of its main loop ends the core. The page then starts a new core behind the same wire
//! (`crates/web-app/demo/main.js`, `restartEngine`) and tells the interface in two steps:
//! - [`stopped`] (`web_runner::engine_restarted`): the wire forgets the old core ([`engine::wire::Wire::restart`]:
//!   jobs that need nothing of it are sent again, the others end with their terminal result), the banner says
//!   "Rechenkern wird neu gestartet …", and the app opens its photos again after the results of this frame
//!   ([`crate::App::after_core_restart`]: the photo on screen with its edits, which live in the interface and in the
//!   browser's storage – nothing of them was in the core).
//! - [`running`] (`web_runner::engine_running`): the new core runs; the banner says so for a moment and goes.
//!
//! Compiled everywhere (no `cfg` at the callers); on the desktop the core shares the process and nothing here happens.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use eframe::egui;

/// The core stopped; the app opens its photos again in its next frame ([`crate::App::after_core_restart`]).
static REOPEN: AtomicBool = AtomicBool::new(false);

/// What the banner says: since when the core is restarting, or since when the new one runs.
#[derive(Clone, Copy)]
enum Stand {
    Restarting,
    Running(sysdirs::clock::Instant),
}

static STAND: Mutex<Option<Stand>> = Mutex::new(None);

/// How long "neu gestartet" stays after the new core runs (seconds).
const RUNNING_SHOWN_S: f64 = 4.0;

/// The old core stopped and a new one is starting (the wire was already reset by the caller).
pub fn stopped() {
    REOPEN.store(true, Ordering::SeqCst);
    *STAND.lock().unwrap_or_else(|e| e.into_inner()) = Some(Stand::Restarting);
}

/// The new core runs.
pub fn running() {
    let mut s = STAND.lock().unwrap_or_else(|e| e.into_inner());
    if matches!(*s, Some(Stand::Restarting)) {
        *s = Some(Stand::Running(sysdirs::clock::Instant::now()));
    }
}

/// Once after [`stopped`]: open the photos again.
pub fn take_reopen() -> bool {
    REOPEN.swap(false, Ordering::SeqCst)
}

/// The banner text now (`None`: nothing to show).
fn text() -> Option<String> {
    let mut s = STAND.lock().unwrap_or_else(|e| e.into_inner());
    match *s {
        Some(Stand::Restarting) => Some(crate::tr("Rechenkern wird neu gestartet …").to_string()),
        Some(Stand::Running(t)) if t.elapsed().as_secs_f64() < RUNNING_SHOWN_S => Some(crate::tr("Rechenkern neu gestartet – Bearbeitungen sind erhalten").to_string()),
        Some(Stand::Running(_)) => {
            *s = None;
            None
        }
        None => None,
    }
}

/// The banner at the top of the window while the core restarts and shortly after (drawn every frame; nothing when
/// there is nothing to say).
pub fn banner(ctx: &egui::Context) {
    let Some(text) = text() else { return };
    let top = ctx.content_rect().center_top() + egui::vec2(0.0, 48.0);
    egui::Area::new(egui::Id::new("core-restart-banner"))
        .order(egui::Order::Tooltip)
        .fixed_pos(top)
        .pivot(egui::Align2::CENTER_TOP)
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(crate::lr::PANEL())
                .stroke(egui::Stroke::new(1.0, crate::lr::RULE()))
                .corner_radius(6.0)
                .inner_margin(egui::Margin::symmetric(16, 10))
                .show(ui, |ui| {
                    ui.label(egui::RichText::new(text).color(crate::lr::TEXT()));
                });
        });
    // the banner goes by itself: draw again when its time is up
    ctx.request_repaint_after(std::time::Duration::from_millis(500));
}

impl crate::App {
    /// After the results of this frame (the jobs of the old core ended with their terminal results, so no result of
    /// the old core arrives later): drop everything that came from the old core – the photo on screen, the preloaded
    /// neighbours – and open the photo on screen again, keeping zoom and crop. Its edits stay: they live in
    /// `entries` (and in the browser's storage), never in the core.
    pub(crate) fn after_core_restart(&mut self) {
        if !take_reopen() {
            return;
        }
        let shown = self.current.as_ref().map(|c| c.index).or(self.loading);
        engine::log(&format!("core restarted: photos opened again (on screen: {shown:?}, {} preloaded dropped)", self.cache.len()));
        self.save_current();
        self.cancel_prefetches(|_| false);
        if let Some((_, cancel)) = self.spp_prefetching.take() {
            cancel.cancel();
        }
        self.cache.clear();
        self.current = None;
        self.loading = None;
        self.preload_running.clear();
        self.shown_doc.clear();
        if let Some(i) = shown {
            // the exact base the old core was computing ended as "cancelled" (terminal result of its jobs): that was
            // no condition of the photo; the reopened photo asks again and says so itself if it really fails
            if let Some(e) = self.entries.get(i) {
                crate::photo_state::clear(&e.path, crate::photo_state::Kind::SigmaExact);
            }
            self.select(i, true);
        }
        self.egui_ctx.request_repaint();
    }
}
