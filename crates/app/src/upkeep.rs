//! Post-processing after a sync (shooting data, texts, places, search index): its pace, its remaining time and the
//! button "Jetzt fertig rechnen" in the activity list.
//!
//! Pace: quiet by default (QoS background, few reader threads). On mains power and while the
//! app is idle, or after the button, at "utility" with more readers (5× faster in the measurement with 25 000
//! photos); automatically never on battery or in low-power mode, by the button always. Before each block the pass yields briefly to a foreground that
//! really computes ([`library::foreground::Yield`]).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use library::header_pass::Pace;
use pools::platform::Priority;

/// "Jetzt fertig rechnen" was pressed for the running post-processing.
static FAST: AtomicBool = AtomicBool::new(false);

/// The button: the running post-processing goes on at full pace (also on battery: the user asked for it; the
/// automatic switch stays off on battery).
pub fn request_fast() {
    FAST.store(true, Ordering::Relaxed);
}

/// The post-processing ended: the next one starts quiet again.
pub fn end() {
    FAST.store(false, Ordering::Relaxed);
}

pub fn fast_requested() -> bool {
    FAST.load(Ordering::Relaxed)
}

/// Full pace is possible at all (mains power, no low-power mode).
pub fn on_mains() -> bool {
    crate::perf_mode::power() == crate::perf_mode::Power::Mains
}

/// The pace for the next block (see the module comment).
pub fn pace() -> Pace {
    pace_for(on_mains(), fast_requested(), pools::foreground::idle())
}

fn pace_for(mains: bool, requested: bool, idle: bool) -> Pace {
    if requested || (mains && idle) {
        Pace { priority: Priority::Utility, threads: 8 }
    } else if mains {
        Pace { priority: Priority::Background, threads: 4 }
    } else {
        // quiet mode: half the readers
        Pace { priority: Priority::Background, threads: 2 }
    }
}

/// Time still to go (the one formula, [`library::upkeep::remaining`]).
pub fn remaining(fraction: f32, active: Duration) -> Option<Duration> {
    library::upkeep::remaining(fraction, active)
}

// ───────────────────────────────────────────── The app's side of the upkeep thread

/// capture dates or places committed since the last look (the grid reloads at most every 30 s)
static INTERIM: AtomicBool = AtomicBool::new(false);
/// a post-processing with committed capture dates or places ended (one more reload)
static DONE_CHANGED: AtomicBool = AtomicBool::new(false);
static ANY_DATES: AtomicBool = AtomicBool::new(false);

pub fn take_interim() -> bool {
    INTERIM.swap(false, Ordering::Relaxed)
}

pub fn take_done_with_changes() -> bool {
    DONE_CHANGED.swap(false, Ordering::Relaxed)
}

/// What the app decides for `library::upkeep`: pace (the button), and what the views follow.
struct AppPacer {
    ctx: eframe::egui::Context,
}

impl library::upkeep::Pacer for AppPacer {
    fn pace(&self) -> Pace {
        pace()
    }

    fn on_mains(&self) -> bool {
        on_mains()
    }

    fn status_changed(&self) { self.ctx.request_repaint(); }

    fn changed(&self, e: library::upkeep::Event) {
        use library::upkeep::Event;
        match e {
            Event::CaptureDates | Event::Places => {
                INTERIM.store(true, Ordering::Relaxed);
                ANY_DATES.store(true, Ordering::Relaxed);
            }
            Event::IndexBuilt => crate::library_ui::INDEX_MISSING.store(false, Ordering::Relaxed),
            Event::Done => {
                end();
                if ANY_DATES.swap(false, Ordering::Relaxed) {
                    DONE_CHANGED.store(true, Ordering::Relaxed);
                }
            }
        }
        self.ctx.request_repaint();
    }
}

/// Start the upkeep thread (once; the library view calls it when it opens).
pub fn start(ctx: &eframe::egui::Context) {
    library::upkeep::start(Box::new(AppPacer { ctx: ctx.clone() }));
}

/// What a chore waits for, for "Sperre erklären": "Vorschauen", "Aufnahmedaten", "Import" …
pub fn wait_text(w: library::upkeep::Wait) -> &'static str {
    use library::upkeep::{JobKind, Wait};
    match w {
        Wait::Earlier(c) | Wait::Turn(c) => chore_name(c),
        Wait::Job(JobKind::Export) => crate::tr("Export"),
        Wait::Job(JobKind::Import) => crate::tr("Import"),
        Wait::Job(JobKind::Move) => crate::tr("Verschieben"),
        Wait::Job(JobKind::Print) => crate::tr("Drucken"),
        Wait::Job(JobKind::Library) => crate::tr("Bibliothek"),
        Wait::Memory => crate::tr("Arbeitsspeicher"),
        Wait::Quiet => crate::tr("Netzteil"),
        Wait::User => crate::tr("Fortsetzen"),
    }
}

/// The name of a chore in the activity list.
pub fn chore_name(c: library::upkeep::Chore) -> &'static str {
    use library::upkeep::Chore;
    match c {
        Chore::Raster => crate::tr("Vorschauen"),
        Chore::Header => crate::tr("Aufnahmedaten"),
        Chore::Lens => crate::tr("Objektivnamen lesen"),
        Chore::Index => crate::tr("Suchindex"),
        Chore::Faces => crate::tr("Gesichter"),
        Chore::Offline => crate::tr("Offline-Kopien"),
        Chore::Vectors => crate::tr("Suchvektoren"),
        Chore::Series => crate::tr("Serien"),
        Chore::Sync => crate::tr("Abgleich"),
        Chore::Sidecars | Chore::Embed => crate::tr("Begleitdateien"),
        Chore::Pairs => crate::tr("RAW+JPEG doppelt"),
        Chore::NotInCatalog => crate::tr("Nicht in der Bibliothek"),
        Chore::ApplePhotos => crate::tr("Apple Fotos"),
        Chore::Developed => crate::tr("Entwickelte Vorschauen"),
        Chore::Masks => crate::tr("Masken"),
        Chore::Styles => crate::tr("Bildstile lesen"),
        Chore::Scores => crate::tr("Bewertung"),
        Chore::Care => crate::tr("Bibliothek"),
        Chore::Denoise => crate::tr("KI-Entrauschen"),
    }
}

/// The line of the activity list while the upkeep thread works: "Aufnahmedaten, Texte und Orte lesen: 3 200 von
/// 25 000 · 13 % · noch etwa 2 min" or "Suchindex …".
pub fn status_line() -> Option<String> {
    use library::upkeep::Chore;
    let st = library::upkeep::status()?;
    let p = &st.progress;
    let head = match st.chore? {
        Chore::Header => crate::trf!(
            "Aufnahmedaten, Texte und Orte lesen: {a} von {b}",
            a = crate::library_ui::thousands(p.done),
            b = crate::library_ui::thousands(p.total)
        ),
        Chore::Lens => crate::trf!("Objektivnamen lesen · {a} von {b}", a = crate::library_ui::thousands(p.done), b = crate::library_ui::thousands(p.total)),
        Chore::Index => crate::tr("Suchindex ergänzen …").to_string(),
        _ => return None,
    };
    match st.waiting {
        Some(w) => Some(head + &crate::trf!(" · wartet auf {w}", w = wait_text(w))),
        None => Some(head + &progress_tail(p.fraction(), p.active)),
    }
}

/// [`status_line`] as a task of the activity list, with its row: "Aufnahmedaten" with "3 200 / 25 000" and its bar,
/// "Wartet" with the reason as the tooltip; "Suchindex" without a number.
pub fn status_task() -> Option<crate::activity::Task> {
    use crate::activity::{Rank, Task};
    use crate::activity_row::Row;
    use library::upkeep::Chore;
    let text = status_line()?;
    let st = library::upkeep::status()?;
    let p = &st.progress;
    let mut row = match st.chore? {
        Chore::Header => Row::new(crate::tr("Aufnahmedaten")).of(p.done, p.total),
        Chore::Lens => Row::new(crate::tr("Objektivnamen lesen")).of(p.done, p.total),
        _ => Row::new(crate::tr("Suchindex")),
    };
    row = match st.waiting {
        Some(w) => row.waiting(crate::trf!("Wartet auf {w}", w = wait_text(w))),
        None => row.tip(text.clone()),
    };
    Some(Task::new(Rank::Library, text).with_row(row).of(st.chore?))
}

/// The tail of a status line: "· 40 % · noch etwa 3 min" when reliable, else "· läuft seit 12 s".
pub fn progress_tail(fraction: Option<f32>, active: Duration) -> String {
    let f = fraction.filter(|f| *f > 0.0 && *f < 1.0);
    match f.and_then(|f| remaining(f, active).map(|r| (f, r))) {
        Some((f, r)) => crate::trf!(" · {p} % · noch etwa {t}", p = (f * 100.0).floor() as u32, t = crate::dialog::duration(r)),
        None if active >= Duration::from_secs(5) => crate::trf!(" · läuft seit {t}", t = crate::dialog::duration(active)),
        None => String::new(),
    }
}

/// Tooltip of the button "Jetzt fertig rechnen", and whether it can be pressed (`Sperre erklären`).
pub fn button_state() -> (bool, &'static str) {
    if fast_requested() || (on_mains() && pools::foreground::idle()) {
        (false, crate::tr("Läuft schon mit voller Geschwindigkeit"))
    } else {
        (true, crate::tr("Jetzt fertig rechnen (mehr Kerne, Lüfter möglich)"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_only_on_mains() {
        assert_eq!(pace_for(true, false, false).priority, Priority::Background, "user works: quiet");
        assert_eq!(pace_for(true, false, true).priority, Priority::Utility, "idle on mains: fast");
        assert_eq!(pace_for(true, true, false).priority, Priority::Utility, "button: fast");
        assert_eq!(pace_for(false, false, true).priority, Priority::Background, "battery: never fast by itself");
        assert_eq!(pace_for(false, false, true).threads, 2, "quiet mode: half the readers");
        assert_eq!(pace_for(false, true, false).priority, Priority::Utility, "battery: the button still works");
    }

    #[test]
    fn remaining_only_when_reliable() {
        let s = Duration::from_secs;
        assert_eq!(remaining(0.05, s(100)), None, "under 10 %");
        assert_eq!(remaining(0.5, s(20)), None, "under 30 s active");
        assert_eq!(remaining(0.5, s(60)), Some(s(60)));
        assert_eq!(remaining(1.0, s(60)), None);
    }
}

// ───────────────────────────────────────────── Quiet mode and App Nap

thread_local! {
    /// held on the UI thread while mass preview work runs on mains power
    static AWAKE: std::cell::RefCell<Option<library::platform::awake::KeepAwake>> = const { std::cell::RefCell::new(None) };
}

/// Called every frame by the library view: quiet mode follows the power state automatically (battery, low-power
/// mode; no setting), and mass work on mains power keeps a hidden graineo from App Nap (the system may sleep).
/// `faces_open`: photos still without face search; `mass_previews`: the preview backlog is mass work.
/// `faces_runnable`: the face search can start (switched on, its model installed or the download allowed); without
/// that its open work holds nobody back.
pub fn follow_power(faces_open: usize, faces_runnable: bool, mass_previews: bool) {
    let mains = on_mains();
    library::upkeep::set_quiet(!mains);
    library::upkeep::report_open(library::upkeep::Chore::Faces, faces_open);
    library::upkeep::set_available(library::upkeep::Chore::Faces, faces_runnable);
    let want = mains && mass_previews;
    AWAKE.with(|a| {
        let mut a = a.borrow_mut();
        if want && a.is_none() {
            *a = Some(library::platform::awake::KeepAwake::app_only("graineo: previews"));
        } else if !want && a.is_some() {
            *a = None;
        }
    });
}

/// "Ruhig: Massenarbeit pausiert (Akku)" while quiet mode holds back mass work (not while the user paused all of it:
/// that line is the stronger reason, `bg_pause.rs`).
pub fn quiet_line() -> Option<String> {
    (!library::upkeep::paused() && library::upkeep::quiet_pauses()).then(|| crate::tr("Ruhig: Massenarbeit pausiert (Akku)").to_string())
}
