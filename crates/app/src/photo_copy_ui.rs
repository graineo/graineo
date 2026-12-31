//! "Kopieren nach …" for the chosen photos: folder dialog, the copy on a thread of its own (the library's writer stays
//! free for ratings), a row with progress and cancel in the activity list. The copy itself is `library::photo_copy`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui;

use super::{Action, Dialog, LibraryView};
use crate::activity::{Rank, Task};

/// Identity of the folder dialog.
const DIALOG: &str = "bib-kopieren";

/// Result of a finished copy: the operation, or why nothing was copied.
type Outcome = Result<library::relocate::Operation, String>;

/// A copy under way.
struct Run {
    cancel: Arc<AtomicBool>,
    done: Arc<AtomicU64>,
    total: Arc<AtomicU64>,
    outcome: Arc<Mutex<Option<Outcome>>>,
    photos: usize,
    target: String,
}

#[derive(Default)]
pub struct State {
    run: Option<Run>,
}

impl State {
    pub(crate) fn busy(&self) -> bool {
        self.run.is_some()
    }

    /// The row of the activity list while a copy runs.
    pub(super) fn activity(&self) -> Option<Task> {
        let run = self.run.as_ref()?;
        let (done, total) = (run.done.load(Ordering::Relaxed), run.total.load(Ordering::Relaxed));
        let mut row = crate::activity_row::Row::new(title());
        if total > 0 {
            row.count = Some(format!("{} / {}", crate::dialog::size(done.min(total)), crate::dialog::size(total)));
            row.fraction = Some(done.min(total) as f32 / total as f32);
        }
        Some(Task::new(Rank::Move, title().to_string()).with_row(row))
    }

    fn cancel(&self) {
        if let Some(r) = &self.run {
            r.cancel.store(true, Ordering::SeqCst);
        }
    }
}

fn title() -> &'static str {
    crate::tr("Fotos werden kopiert")
}

/// Is this row of the activity list the copy (its cancel button is drawn here)?
pub fn is_ours(t: &Task) -> bool {
    t.rank == Rank::Move && t.text == title()
}

impl LibraryView {
    pub(crate) fn photo_copy_row(&self, ui: &mut egui::Ui, t: &Task) {
        if crate::activity_row::show(ui, &t.list_row(), &[(crate::lr::Icon::X, crate::tr("Abbrechen"))]).is_some() {
            self.photo_copy.cancel();
        }
    }

    /// "Kopieren nach …": choose the target folder (the copy follows when the dialog answers).
    pub(super) fn menu_copy(&mut self, ctx: &egui::Context) {
        self.ask_photo_target(ctx, DIALOG);
    }

    /// Every frame: the answer of the folder dialog, and the end of a running copy.
    pub(super) fn photo_copy_frame(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if let Some(target) = crate::file_dialog::fetch_one(DIALOG) {
            let (files, merged) = self.files_of_target();
            if merged > 0 {
                let n = crate::dialog::count(merged, crate::tr("zusammengefügtes Foto"), crate::tr("zusammengefügte Fotos"));
                actions.push(Action::Status(if files.is_empty() { crate::trf!("{a} ohne eigene Datei – nichts zu kopieren", a = n) } else { crate::trf!("{a} ohne eigene Datei ausgelassen", a = n) }));
            }
            if !files.is_empty() && !self.photo_copy.busy() {
                self.copy_photos(ctx, files, target);
            }
        }
        let finished = self.photo_copy.run.as_ref().and_then(|r| r.outcome.lock().unwrap_or_else(|e| e.into_inner()).take());
        let Some(outcome) = finished else { return };
        self.photo_copy.run = None;
        match outcome {
            Ok(op) => {
                actions.push(Action::ActivityDone { text: op.title.clone().into(), target: None });
                self.last_was_rating = false;
                self.moves.push((crate::undo_order::tick(), op.id.clone()));
                if !op.changes.is_empty() {
                    self.duplicates_stale();
                    self.reload();
                }
            }
            Err(e) if e == library::relocate::CANCELLED => actions.push(Action::Status(crate::tr("Kopieren abgebrochen").to_string())),
            Err(e) => self.dialog = Some(Dialog::Error(e)),
        }
    }

    fn copy_photos(&mut self, ctx: &egui::Context, files: Vec<i64>, target: PathBuf) {
        let Some(db) = self.db.as_ref().map(|d| d.path.clone()) else { return };
        // a pair counts as one photo, as in the grid
        let photos = self.pair_scope(&self.target(), super::library_pair_view::PairAction::Move).pictures().min(files.len());
        let name = target.file_name().map_or_else(|| target.display().to_string(), |n| n.to_string_lossy().into_owned());
        let run = Run { cancel: Default::default(), done: Default::default(), total: Default::default(), outcome: Default::default(), photos, target: name };
        let title = crate::trf!("{a} nach „{b}“ kopiert", a = crate::dialog::count(run.photos, crate::tr("Foto"), crate::tr("Fotos")), b = run.target);
        let (cancel, done, total, outcome, ctx) = (run.cancel.clone(), run.done.clone(), run.total.clone(), run.outcome.clone(), ctx.clone());
        self.photo_copy.run = Some(run);
        self.ops += 1;
        let _ = sysdirs::thread::Builder::new().name("photo-copy".into()).spawn(move || {
            let _job = library::conn::as_job();
            let _awake = library::platform::KeepAwake::new();
            let result = copy(&db, &files, &target, title, &cancel, &done, &total, &|| ctx.request_repaint());
            *outcome.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
            ctx.request_repaint();
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn copy(db: &Path, files: &[i64], target: &Path, title: String, cancel: &AtomicBool, done: &AtomicU64, total: &AtomicU64, repaint: &dyn Fn()) -> Outcome {
    // develop settings still on their way into the library belong to the copy
    library::store::flush(std::time::Duration::from_secs(5));
    let db = library::db::Db::open(db).map_err(|e| e.to_string())?;
    let mut op = library::photo_copy::plan(&db, files, target, title)?;
    total.store(op.steps.iter().filter_map(|s| s.size).sum(), Ordering::Relaxed);
    let mut progress = |_: usize, bytes: u64| {
        done.store(bytes, Ordering::Relaxed);
        repaint();
    };
    library::relocate::execute_with(&db, &mut op, Some(cancel), &mut progress, &crate::move_folder_ui::dispose)?;
    let images: Vec<i64> = library::photo_copy::entered(&db, &op).into_iter().map(|c| c.1).collect();
    if !images.is_empty() {
        if let Err(e) = library::search::update_images(&db, &images) {
            engine::log(&format!("photo copy: search index: {e}"));
        }
        library::upkeep::wake(false);
    }
    Ok(op)
}
