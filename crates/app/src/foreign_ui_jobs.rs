//! Background work of the foreign-label interface and its rows in the activity list (`activity.rs`):
//! - the takeover of a catalog (`library::foreign_import::start`): progress, pause, cancel; its report stays here until
//!   the catalog window or the notice band shows it,
//! - answers and new mappings (scenario C, `library::foreign_questions`): applied in blocks on a thread, cancellable;
//!   their label changes become one undo step of the library ([`take_undo`], taken over by `LibraryView`),
//! - the numbers of the notice band (`pending_question_count`), read on a thread when asked ([`poke`]).
//!
//! One owner for each piece of state: this module. The window and the band only read snapshots.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use library::foreign_import::{Job, Plan, Report};
use library::foreign_label_map::Program;
use library::foreign_questions::{Change, Choice};

use crate::activity::{Rank, Task};
use crate::lr;

/// A running or finished takeover.
struct Takeover {
    job: Arc<Job>,
    name: String,
    /// the report was taken by the window or the band
    shown: bool,
    activity_reported: bool,
}

/// A running batch of answers.
struct Answers {
    done: usize,
    total: usize,
    stop: Arc<AtomicBool>,
}

/// An undo step waiting for the library view: (text, program, changes).
pub type UndoStep = (String, Program, Vec<Change>);

#[derive(Default)]
struct State {
    takeover: Option<Takeover>,
    /// Completion events waiting for the activity history, independent of the result window.
    activity_reports: std::collections::VecDeque<Result<Report, String>>,
    /// the answers of the window are being remembered, the takeover starts right after
    starting: bool,
    answers: Option<Answers>,
    undo: Vec<UndoStep>,
    /// open questions (values, photos); `None` until read
    open: Option<(usize, usize)>,
    reading: bool,
    /// answers changed: the open views read their rows again
    generation: u64,
}

impl State {
    fn collect_activity_report(&mut self) {
        let Some(t) = self.takeover.as_mut().filter(|t| !t.activity_reported) else { return };
        let Some(result) = t.job.result() else { return };
        t.activity_reported = true;
        self.push_activity_report(result);
    }

    fn push_activity_report(&mut self, result: Result<Report, String>) {
        if self.activity_reports.len() == 20 { self.activity_reports.pop_front(); }
        self.activity_reports.push_back(result);
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(State::default))
}

/// Start a takeover (one at a time; `false` when one runs). `answers`: the window's answers to remember first (the
/// takeover applies them to the photos it brings in).
pub fn start_takeover(plan: Plan, name: String, answers: Vec<(Program, String, Option<Choice>)>) -> bool {
    let ok = with(|s| {
        if s.starting || s.takeover.as_ref().is_some_and(|t| t.job.result().is_none()) {
            return false;
        }
        s.collect_activity_report();
        s.starting = true;
        true
    });
    if !ok {
        return false;
    }
    sysdirs::thread::background("foreign-start", move || {
        let _user = library::conn::as_user();
        if let Ok(db) = library::db::Db::standard() {
            for (p, v, c) in &answers {
                if let Err(e) = library::not_in_catalog::with_retry(|| library::foreign_questions::remember(&db.conn, *p, v, *c)) {
                    crate::log(&format!("foreign labels: {e}"));
                }
            }
        }
        let job = library::foreign_import::start(library::db_path(), plan);
        with(|s| {
            s.starting = false;
            s.takeover = Some(Takeover { job, name, shown: false, activity_reported: false });
        });
    });
    true
}

/// The takeover's state: (done, all, paused) while it runs.
pub fn takeover_progress() -> Option<(usize, usize, bool)> {
    with(|s| if s.starting { Some((0, 0, false)) } else { None }.or_else(|| s.takeover.as_ref().filter(|t| t.job.result().is_none()).map(|t| {
        let (d, n) = t.job.control.progress();
        (d, n, t.job.control.paused())
    })))
}

/// Take the next completed takeover once for the activity history.
pub(crate) fn take_activity_report() -> Option<Result<Report, String>> {
    with(|s| { s.collect_activity_report(); s.activity_reports.pop_front() })
}

/// The report of the last takeover, once it is finished (also after it was shown).
pub fn takeover_report() -> Option<Result<Report, String>> {
    with(|s| s.takeover.as_ref().and_then(|t| t.job.result()))
}

/// The finished report not shown yet (for the notice band after the window was closed); marks it shown.
pub fn take_unshown_report() -> Option<Result<Report, String>> {
    with(|s| {
        let t = s.takeover.as_mut()?;
        let r = t.job.result()?;
        if t.shown {
            return None;
        }
        t.shown = true;
        Some(r)
    })
}

/// The window showed the result: the band need not.
pub fn mark_shown() {
    with(|s| {
        if let Some(t) = s.takeover.as_mut().filter(|t| t.job.result().is_some()) {
            t.shown = true;
        }
    });
}

pub fn pause_takeover(on: bool) {
    with(|s| {
        if let Some(t) = &s.takeover {
            t.job.control.set_paused(on);
        }
    });
}

pub fn cancel_takeover() {
    with(|s| {
        if let Some(t) = &s.takeover {
            t.job.control.cancel();
        }
    });
}

/// Forget the finished takeover (the window starts over).
pub fn clear_takeover() {
    with(|s| {
        if s.takeover.as_ref().is_some_and(|t| t.job.result().is_some()) {
            s.collect_activity_report();
            s.takeover = None;
        }
    });
}

/// Apply answers in the background, one after the other: each `(program, value, choice)` is remembered and applied
/// to the photos with that value (`None` forgets the answer: the value is asked again). One undo step for all of it.
pub fn apply(answers: Vec<(Program, String, Option<Choice>)>, undo_text: String) -> bool {
    let stop = Arc::new(AtomicBool::new(false));
    let ok = with(|s| {
        if s.answers.is_some() {
            return false;
        }
        s.answers = Some(Answers { done: 0, total: answers.len(), stop: stop.clone() });
        true
    });
    if !ok {
        return false;
    }
    sysdirs::thread::background("foreign-answers", move || {
        let _user = library::conn::as_user();
        let mut changes: Vec<(Program, Vec<Change>)> = Vec::new();
        let r = library::db::Db::standard().map_err(|e| e.to_string()).and_then(|db| {
            for (program, native, choice) in &answers {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                library::foreign_questions::remember(&db.conn, *program, native, *choice)?;
                if let Some(c) = choice {
                    let v = library::foreign_questions::remap(&db, *program, native, *c, &|| stop.load(Ordering::Relaxed))?;
                    changes.push((*program, v));
                }
                with(|s| {
                    if let Some(a) = s.answers.as_mut() {
                        a.done += 1;
                    }
                });
            }
            Ok(())
        });
        if let Err(e) = r {
            crate::log(&format!("foreign labels: {e}"));
        }
        with(|s| {
            s.answers = None;
            s.generation += 1;
            for (p, v) in changes.into_iter().filter(|(_, v)| !v.is_empty()) {
                s.undo.push((undo_text.clone(), p, v));
            }
        });
        poke();
    });
    true
}

/// The answers running: (done, all).
pub fn answers_progress() -> Option<(usize, usize)> {
    with(|s| s.answers.as_ref().map(|a| (a.done, a.total)))
}

pub fn cancel_answers() {
    with(|s| {
        if let Some(a) = &s.answers {
            a.stop.store(true, Ordering::Relaxed);
        }
    });
}

/// Undo steps made by answers, for the library's stack (taken once).
pub fn take_undo() -> Vec<UndoStep> {
    with(|s| std::mem::take(&mut s.undo))
}

/// Answers changed since `seen`: read rows again.
pub fn generation() -> u64 {
    with(|s| s.generation)
}

/// Something changed: count the open questions again (on a thread).
pub fn poke() {
    let start = with(|s| {
        s.generation += 1;
        if s.reading {
            return false;
        }
        s.reading = true;
        true
    });
    if !start {
        return;
    }
    sysdirs::thread::background("foreign-open", || {
        let n = library::db::Db::read_only(&library::db_path()).map_err(|e| e.to_string()).and_then(|db| library::foreign_questions::pending_question_count(&db.conn));
        with(|s| {
            s.reading = false;
            s.open = Some(n.unwrap_or((0, 0)));
        });
    });
}

/// Open questions (values, photos), `None` until read once ([`poke`] reads them).
pub fn open_questions() -> Option<(usize, usize)> {
    let v = with(|s| s.open);
    if v.is_none() {
        poke();
    }
    v
}

// ───────────────────────────────────────────── activity list

/// Rows of this work for the activity list.
pub fn tasks() -> Vec<Task> {
    let mut v = Vec::new();
    let take = with(|s| s.takeover.as_ref().filter(|t| t.job.result().is_none()).map(|t| (t.name.clone(), t.job.control.progress(), t.job.control.paused())));
    if let Some((name, (d, n), paused)) = take {
        let text = crate::trf!("Katalog übernehmen: {a} · {d} von {n}", a = name, d = crate::dialog::number(d), n = crate::dialog::number(n));
        let mut row = crate::activity_row::Row::new(crate::tr("Katalog übernehmen")).of(d, n).tip(name);
        if paused {
            row = row.paused();
        }
        v.push(Task::new(Rank::Started, text).with_row(row));
    }
    if let Some((d, n)) = answers_progress() {
        let text = crate::trf!("Etiketten zuordnen: {d} von {n}", d = crate::dialog::number(d), n = crate::dialog::number(n));
        v.push(Task::new(Rank::Started, text).with_row(crate::activity_row::Row::new(crate::tr("Etiketten zuordnen")).of(d, n)));
    }
    v
}

/// Is this a row of this module? (the list draws it with [`list_row`])
pub fn is_ours(t: &Task) -> bool {
    t.rank == Rank::Started && (t.text.starts_with(crate::tr("Katalog übernehmen:")) || t.text.starts_with(crate::tr("Etiketten zuordnen:")))
}

/// A row with its buttons: the takeover pauses/continues and cancels, the answers cancel.
pub fn list_row(ui: &mut eframe::egui::Ui, t: &Task) {
    if t.text.starts_with(crate::tr("Katalog übernehmen:")) {
        let paused = takeover_progress().is_some_and(|p| p.2);
        let pause = if paused { (lr::Icon::Play, crate::tr("Fortsetzen")) } else { (lr::Icon::Pause, crate::tr("Anhalten")) };
        match crate::activity_row::show(ui, &t.list_row(), &[pause, (lr::Icon::X, crate::tr("Abbrechen"))]) {
            Some(0) => pause_takeover(!paused),
            Some(_) => cancel_takeover(),
            None => {}
        }
    } else if crate::activity_row::show(ui, &t.list_row(), &[(lr::Icon::X, crate::tr("Abbrechen"))]).is_some() {
        cancel_answers();
    }
}

#[cfg(test)]
mod activity_tests {
    use super::*;

    #[test]
    fn activity_reports_are_bounded_and_taken_once() {
        let mut state = State::default();
        for n in 0..25 { state.push_activity_report(Err(n.to_string())); }
        assert_eq!(state.activity_reports.len(), 20);
        assert_eq!(state.activity_reports.pop_front().unwrap().unwrap_err(), "5");
        assert_eq!(state.activity_reports.pop_front().unwrap().unwrap_err(), "6");
    }
}
