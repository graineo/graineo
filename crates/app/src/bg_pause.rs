//! "Hintergrundarbeit anhalten / fortsetzen" (1.9.3): the user's switch for all background work.
//!
//! The state has one owner, `library::upkeep` ([`library::upkeep::set_paused`]); every kind of background work asks
//! its gate before the next piece, the piece in progress finishes. Not persistent: the next start runs again. Work the
//! user started or is looking at (import, export, moving, "+", visible tiles, the opened photo) and the aesthetic
//! scoring with its own button keep running.
//!
//! This module is the app's side: the symbol button in the head of the activity list, its paused rows, the entry of the Window menu, the calm
//! line in the title bar and the test aid `GRAINEO_BG_PAUSE="pause@<s>;resume@<s>;pause=Series@<s>"` (with `GRAINEO_DATA_DIR`).

use eframe::egui;

use crate::activity::{Rank, Task};
use crate::activity_row::Row;
use crate::lr;

/// Is the background work paused by the user?
pub fn paused() -> bool {
    library::upkeep::paused()
}

/// Pause or resume (button, menu, test aid).
pub fn toggle() {
    let on = !paused();
    library::upkeep::set_paused(on);
    engine::log(if on { "background work: paused by the user" } else { "background work: resumed" });
}

/// The calm line of the title bar and the list while paused (the strongest reason: it hides the quiet line).
pub fn task() -> Option<Task> {
    paused().then(|| Task::new(Rank::BackgroundPaused, crate::tr("Hintergrundarbeit pausiert").to_string()))
}

/// While paused: one row per kind of background work with open work, "Vorschauen · 3 000 · Pausiert" (in place of
/// the rows the kinds show while they run). The series search names what it still has to look at when known
/// ([`crate::series_job::open_count`]); the search index has no number (one step).
pub fn waiting_tasks() -> Vec<Task> {
    use library::upkeep::{open, Chore};
    if !paused() {
        return Vec::new();
    }
    let n = crate::library_ui::thousands;
    let task = |rank: Rank, name: &str, count: Option<String>| {
        let mut row = Row::new(name).paused();
        row.count = count;
        Task::new(rank, crate::trf!("{w}: pausiert", w = name)).with_row(row)
    };
    let mut v = Vec::new();
    for (chore, rank, name) in [
        (Chore::Raster, Rank::Previews, crate::tr("Vorschauen")),
        (Chore::Offline, Rank::Previews, crate::tr("Offline-Kopien")),
        (Chore::Header, Rank::Library, crate::tr("Aufnahmedaten")),
        (Chore::Lens, Rank::Library, crate::tr("Objektivnamen lesen")),
        (Chore::Faces, Rank::Faces, crate::tr("Gesichter")),
        (Chore::Vectors, Rank::Vectors, crate::tr("Suchvektoren")),
        (Chore::Denoise, Rank::Denoise, crate::tr("KI-Entrauschen")),
    ] {
        let c = open(chore);
        if c > 0 {
            v.push(task(rank, name, Some(n(c))));
        }
    }
    if open(Chore::Index) > 0 {
        v.push(task(Rank::Library, crate::tr("Suchindex"), None));
    }
    if let Some(c) = crate::series_job::open_count() {
        v.push(task(Rank::Series, crate::tr("Serien"), Some(c)));
    }
    v
}

/// The state of the planner in the rows: paused (all, or this chore), or waiting with its reason. A chore paused alone
/// keeps a row as long as it is paused, also without open work: the way to resume it.
pub fn with_state(tasks: Vec<Task>) -> Vec<Task> {
    use library::upkeep::{chore_paused, open, waiting_for, Chore, Wait};
    let state = |t: Task| {
        let Some(c) = t.chore else { return t };
        let row = t.list_row();
        let row = if paused() || chore_paused(c) {
            row.paused()
        } else {
            match waiting_for(c) {
                Some(w) if w != Wait::User => row.waiting(crate::trf!("Wartet auf {w}", w = crate::upkeep::wait_text(w))),
                _ => row,
            }
        };
        t.with_row(row)
    };
    let mut v: Vec<Task> = tasks.into_iter().map(state).collect();
    if !paused() {
        for c in Chore::all().filter(|c| chore_paused(*c)) {
            if !v.iter().any(|t| t.chore == Some(c)) {
                let name = crate::upkeep::chore_name(c);
                let mut row = Row::new(name).paused();
                if open(c) > 0 && c != Chore::Index {
                    row = row.left(open(c));
                }
                v.push(Task::new(rank_of(c), crate::trf!("{w}: pausiert", w = name)).with_row(row).of(c));
            }
        }
    }
    v
}

fn rank_of(c: library::upkeep::Chore) -> Rank {
    use library::upkeep::Chore;
    match c {
        Chore::Raster | Chore::Offline | Chore::Developed => Rank::Previews,
        Chore::Faces => Rank::Faces,
        Chore::Series => Rank::Series,
        Chore::Vectors => Rank::Vectors,
        Chore::Masks => Rank::Masks,
        Chore::Denoise => Rank::Denoise,
        _ => Rank::Library,
    }
}

/// The settings row that switches a chore off for good.
fn setting_of(c: library::upkeep::Chore) -> Option<(&'static str, &'static str)> {
    use library::upkeep::Chore;
    match c {
        Chore::Series => Some(("Bibliothek", "Serien automatisch erkennen")),
        Chore::Faces => Some(("Entwickeln", "Gesichter automatisch erkennen")),
        Chore::Raster => Some(("Bibliothek", "Im Hintergrund vorbereiten")),
        Chore::Offline => Some(("Bibliothek", "Offline-Kopie, andere Laufwerke")),
        Chore::Vectors => Some(("Suche", "Neue Fotos im Hintergrund")),
        Chore::ApplePhotos => Some(("Bibliothek", "Bibliothek von Apple Fotos verbinden")),
        _ => None,
    }
}

/// A row of the activity list with "pause / resume" of its chore after `buttons` and "⋮" to its setting. Returns the
/// clicked one of `buttons`.
pub fn chore_row(ui: &mut egui::Ui, task: &Task, row: &Row, buttons: &[(lr::Icon, &str)]) -> Option<usize> {
    let Some(c) = task.chore.filter(|c| c.pausable()) else { return crate::activity_row::show(ui, row, buttons) };
    let mut all = buttons.to_vec();
    // (while all is paused its own button resumes)
    let own = !paused();
    let on = library::upkeep::chore_paused(c);
    if own {
        all.push(if on { (lr::Icon::Play, crate::tr("Fortsetzen")) } else { (lr::Icon::Pause, crate::tr("Pausieren")) });
    }
    let setting = setting_of(c).filter(|_| !crate::browser::ACTIVE);
    let i = crate::activity_row::show_with_menu(ui, row, &all, setting.map(|_| crate::tr("Einstellungen …")))?;
    if i < buttons.len() {
        return Some(i);
    }
    if own && i == buttons.len() {
        library::upkeep::set_chore_paused(c, !on);
        engine::log(&format!("background work: {c:?} {}", if on { "resumed" } else { "paused by the user" }));
        ui.ctx().request_repaint();
    } else if let Some((section, name)) = setting {
        crate::prefs::open_row(section, crate::tr(name));
    }
    None
}

/// The head of the activity list: its title and one symbol button for all background work (pause / resume). No total:
/// the kinds count different things; each row carries its own number.
pub fn list_head(ui: &mut egui::Ui) {
    let on = paused();
    let (_, clicked) = lr::subheading_with(ui, crate::tr("Aktivitäten"), 24.0, |ui| {
        let (icon, tip) = if on {
            (lr::Icon::Play, crate::tr("Hintergrundarbeit fortsetzen"))
        } else {
            (lr::Icon::Pause, crate::tr("Hintergrundarbeit anhalten – Importe, Export und was du ansiehst laufen weiter"))
        };
        lr::icon_button_sized(ui, icon, false, tip, egui::vec2(22.0, 20.0), 13.0)
    });
    if clicked {
        toggle();
    }
}

/// Test aid `GRAINEO_BG_PAUSE="pause@<s>;resume@<s>;pause=Series@<s>;resume=Series@<s>"` (with `GRAINEO_DATA_DIR`):
/// pauses / resumes like the button (with `=<chore>` the one of its row), seconds after the start of the app. Called
/// every frame.
pub fn test_tick(ctx: &egui::Context) {
    use std::sync::Mutex;
    static PLAN: Mutex<Option<Vec<Step>>> = Mutex::new(None);
    let mut plan = PLAN.lock().unwrap_or_else(|e| e.into_inner());
    let steps = plan.get_or_insert_with(|| {
        if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
            return Vec::new();
        }
        engine::env::var("GRAINEO_BG_PAUSE").map(|v| parse_plan(&v)).unwrap_or_default()
    });
    if steps.is_empty() {
        return;
    }
    let now = ctx.input(|i| i.time);
    while let Some(&(pause, chore, at)) = steps.first() {
        if now < at {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((at - now).max(0.05)));
            break;
        }
        steps.remove(0);
        match chore {
            Some(c) => library::upkeep::set_chore_paused(c, pause),
            None if pause != paused() => toggle(),
            None => {}
        }
        eprintln!("bg-pause test: {}{} at {now:.1} s", if pause { "pause" } else { "resume" }, chore.map(|c| format!(" {c:?}")).unwrap_or_default());
    }
}

/// Pause or resume, all or one chore, when.
type Step = (bool, Option<library::upkeep::Chore>, f64);

/// "pause@5;resume=Series@20" → [(true, None, 5.0), (false, Some(Series), 20.0)], ordered by time.
fn parse_plan(v: &str) -> Vec<Step> {
    let mut steps: Vec<Step> = v
        .split(';')
        .filter_map(|s| {
            let (what, at) = s.trim().split_once('@')?;
            let at: f64 = at.trim().parse().ok()?;
            let (what, chore) = match what.trim().split_once('=') {
                Some((what, name)) => (what, Some(library::upkeep::Chore::all().find(|c| format!("{c:?}") == name)?)),
                None => (what.trim(), None),
            };
            match what {
                "pause" => Some((true, chore, at)),
                "resume" => Some((false, chore, at)),
                _ => None,
            }
        })
        .collect();
    steps.sort_by(|a, b| a.2.total_cmp(&b.2));
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chore paused alone keeps its row, with the way to resume it; a row without a chore stays as it is.
    #[test]
    fn a_paused_chore_keeps_its_row() {
        use library::upkeep::{set_chore_paused, Chore};
        set_chore_paused(Chore::Styles, true);
        let v = with_state(vec![Task::new(Rank::Started, "x".into())]);
        set_chore_paused(Chore::Styles, false);
        let rows: Vec<_> = v.iter().filter(|t| t.chore == Some(Chore::Styles)).collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].list_row().state, crate::activity_row::State::Paused);
        assert!(v.iter().any(|t| t.chore.is_none() && t.text == "x"));
        assert!(!with_state(Vec::new()).iter().any(|t| t.chore == Some(Chore::Styles)));
    }

    #[test]
    fn plan_of_the_test_aid() {
        assert_eq!(parse_plan("resume@20; pause@5;bogus@3;pause@x"), vec![(true, None, 5.0), (false, None, 20.0)]);
        assert_eq!(parse_plan("pause=Series@5;pause=Nothing@6"), vec![(true, Some(library::upkeep::Chore::Series), 5.0)]);
        assert!(parse_plan("").is_empty());
    }
}
