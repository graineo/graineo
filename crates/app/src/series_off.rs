//! Switching "Serien automatisch erkennen" off (Einstellungen → Bibliothek): the detection stops; the automatic series
//! nobody touched would stay in the grid, which surprises. So the switch asks once, with their number, whether they are
//! to be dissolved ("Auflösen") or kept ("Behalten"). Series the user reviewed or changed and stacks always stay
//! (`library::series::dissolve_untouched`).
//!
//! The number is read in a background thread; the dissolving itself is the library view's (its writer, one ⌘Z step,
//! `LibraryView::series_off_frame`), asked for through [`take_dissolve`].
//!
//! Test aid (with `GRAINEO_DATA_DIR`): `GRAINEO_SERIES_OFF_TEST="ask=<n>;off@<s>;dissolve@<s>;keep@<s>"`, seconds after
//! the settings page was first drawn: `ask` opens the question with this number at once (screenshots without series),
//! `off` switches the setting off like the switch, `dissolve`/`keep` press the buttons; stderr `series-off test: …`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use eframe::egui;

/// The open question: the number of untouched automatic series.
static QUESTION: Mutex<Option<usize>> = Mutex::new(None);
/// "Auflösen" was answered: the library view takes it from here.
static DISSOLVE: AtomicBool = AtomicBool::new(false);

fn question_slot() -> std::sync::MutexGuard<'static, Option<usize>> {
    QUESTION.lock().unwrap_or_else(|e| e.into_inner())
}

/// The setting was switched off: count the untouched series and ask when there are some.
pub fn switched_off(ctx: &egui::Context) {
    let ctx = ctx.clone();
    sysdirs::thread::background("prefs", move || {
        let n = library::db::Db::standard().ok().and_then(|db| library::series::untouched_count(&db.conn).ok()).unwrap_or(0);
        // switched on again meanwhile: nothing to ask
        if n > 0 && !crate::series_job::enabled() {
            *question_slot() = Some(n);
            ctx.request_repaint();
        }
    });
}

/// The setting was switched on again: an open question or answer is void.
pub fn switched_on() {
    *question_slot() = None;
    DISSOLVE.store(false, Ordering::Relaxed);
}

/// "Auflösen" was answered since the last call (once).
pub fn take_dissolve() -> bool {
    DISSOLVE.swap(false, Ordering::Relaxed)
}

/// Status and ⌘Z text of the dissolving.
pub fn done_label(n: usize) -> String {
    if n == 1 {
        crate::tr("1 Serie aufgelöst").to_string()
    } else {
        crate::trf!("{n} Serien aufgelöst", n = crate::library_ui::thousands(n))
    }
}

fn answer(dissolve: bool) {
    *question_slot() = None;
    if dissolve {
        DISSOLVE.store(true, Ordering::Relaxed);
    }
}

/// The question, while it is open (drawn with the settings page).
pub fn question(ctx: &egui::Context) {
    test::frame(ctx);
    let Some(n) = *question_slot() else { return };
    let title = if n == 1 { crate::tr("1 automatische Serie auflösen?").to_string() } else { crate::trf!("{n} automatische Serien auflösen?", n = crate::library_ui::thousands(n)) };
    let buttons = crate::dialog::Buttons { cancel: crate::tr("Behalten"), primary: Some((crate::tr("Auflösen"), crate::dialog::Style::Normal, true)), enter: crate::dialog::Enter::Auto };
    let a = crate::dialog::show(ctx, "serien-aus", &title, crate::dialog::WIDTH, |ui| crate::dialog::text(ui, crate::tr("Gesichtete und geänderte Serien und Stapel bleiben.")), buttons);
    match a {
        crate::dialog::Answer::Primary => answer(true),
        crate::dialog::Answer::Cancel => answer(false),
        crate::dialog::Answer::Open => {}
    }
}

/// `GRAINEO_SERIES_OFF_TEST` (see the module text).
mod test {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(super) enum Event {
        Ask(usize),
        Off,
        Dissolve,
        Keep,
    }

    /// The events of the variable with their second, in time order (`ask=<n>` at 0).
    pub(super) fn parse(v: &str) -> Vec<(f64, Event)> {
        let mut out: Vec<(f64, Event)> = v
            .split(';')
            .filter_map(|part| {
                let part = part.trim();
                if let Some(n) = part.strip_prefix("ask=") {
                    return Some((0.0, Event::Ask(n.parse().ok()?)));
                }
                let (name, at) = part.split_once('@')?;
                let event = match name {
                    "off" => Event::Off,
                    "dissolve" => Event::Dissolve,
                    "keep" => Event::Keep,
                    _ => return None,
                };
                Some((at.parse().ok()?, event))
            })
            .collect();
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }

    struct Hook {
        start: sysdirs::clock::Instant,
        events: Vec<(f64, Event)>,
    }

    static HOOK: Mutex<Option<Hook>> = Mutex::new(None);
    static LOADED: AtomicBool = AtomicBool::new(false);

    pub(super) fn frame(ctx: &egui::Context) {
        if !LOADED.swap(true, Ordering::Relaxed) && engine::env::var_os("GRAINEO_DATA_DIR").is_some() {
            if let Ok(v) = engine::env::var("GRAINEO_SERIES_OFF_TEST") {
                *HOOK.lock().unwrap_or_else(|e| e.into_inner()) = Some(Hook { start: sysdirs::clock::Instant::now(), events: parse(&v) });
            }
        }
        let mut hook = HOOK.lock().unwrap_or_else(|e| e.into_inner());
        let Some(h) = hook.as_mut().filter(|h| !h.events.is_empty()) else { return };
        let now = h.start.elapsed().as_secs_f64();
        while h.events.first().is_some_and(|e| e.0 <= now) {
            let (_, event) = h.events.remove(0);
            eprintln!("series-off test: {event:?}");
            match event {
                Event::Ask(n) => *question_slot() = Some(n),
                Event::Off => {
                    library::settings::set("seriesDetect", serde_json::json!(false));
                    crate::series_job::cancel();
                    switched_off(ctx);
                }
                Event::Dissolve => answer(true),
                Event::Keep => answer(false),
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::test::{parse, Event};

    #[test]
    fn the_test_variable_gives_its_events_in_time_order() {
        assert_eq!(parse("dissolve@9;ask=12;off@3.5;nonsense;keep@x"), vec![(0.0, Event::Ask(12)), (3.5, Event::Off), (9.0, Event::Dissolve)]);
        assert!(parse("").is_empty());
    }
}
