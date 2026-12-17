//! "Hintergrundarbeit anhalten / fortsetzen" (1.9.3): the user's switch for all background work.
//!
//! The state has one owner, `library::upkeep` ([`library::upkeep::set_paused`]); every kind of background work asks
//! its gate before the next piece, the piece in progress finishes. Not persistent: the next start runs again. Work the
//! user started or is looking at (import, export, moving, "+", visible tiles, the opened photo) and the aesthetic
//! scoring with its own button keep running.
//!
//! This module is the app's side: the symbol button in the head of the activity list, its paused rows, the entry of the Window menu, the calm
//! line in the title bar and the test aid `GRAINEO_BG_PAUSE="pause@<s>;resume@<s>"` (with `GRAINEO_DATA_DIR`).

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

/// The row of other gated work (picture styles, refreshed previews): shown paused while the user paused all.
pub fn mark(task: Task) -> Task {
    if !paused() {
        return task;
    }
    let row = task.list_row().paused();
    task.with_row(row)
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

/// Test aid `GRAINEO_BG_PAUSE="pause@<s>;resume@<s>"` (with `GRAINEO_DATA_DIR`): pauses / resumes like the button,
/// seconds after the start of the app. Called every frame.
pub fn test_tick(ctx: &egui::Context) {
    use std::sync::Mutex;
    static PLAN: Mutex<Option<Vec<(bool, f64)>>> = Mutex::new(None);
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
    while let Some(&(pause, at)) = steps.first() {
        if now < at {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((at - now).max(0.05)));
            break;
        }
        steps.remove(0);
        if pause != paused() {
            toggle();
        }
        eprintln!("bg-pause test: {} at {now:.1} s", if pause { "pause" } else { "resume" });
    }
}

/// "pause@5;resume@20" → [(true, 5.0), (false, 20.0)], ordered by time.
fn parse_plan(v: &str) -> Vec<(bool, f64)> {
    let mut steps: Vec<(bool, f64)> = v
        .split(';')
        .filter_map(|s| {
            let (what, at) = s.trim().split_once('@')?;
            let at: f64 = at.trim().parse().ok()?;
            match what.trim() {
                "pause" => Some((true, at)),
                "resume" => Some((false, at)),
                _ => None,
            }
        })
        .collect();
    steps.sort_by(|a, b| a.1.total_cmp(&b.1));
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_of_the_test_aid() {
        assert_eq!(parse_plan("resume@20; pause@5;bogus@3;pause@x"), vec![(true, 5.0), (false, 20.0)]);
        assert!(parse_plan("").is_empty());
    }
}
