//! An import interrupted by a crash or quit (journal without end, see `library::import_journal`): offered once after the
//! start – "Rest importieren" opens the import window with the same source and settings and only the missing photos
//! checked; files already copied are recognised as being in the library (or found in the target by their checksum).

use std::sync::Mutex;

use super::*;
use library::import_journal::{self as journal, Unfinished};

enum State {
    /// not looked yet
    Fresh,
    /// reading the journals in the background
    Looking,
    Found(Unfinished),
    Done,
}

static STATE: Mutex<State> = Mutex::new(State::Fresh);

impl LibraryView {
    /// Look for an interrupted import (once per start, in the background) and offer its rest.
    pub(super) fn import_resume(&mut self, ctx: &egui::Context) {
        let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
        match &*g {
            State::Fresh => {
                // test runs only when asked for (screenshots of other views must not get this window)
                // imports go into the catalogue: without it (browser) there is no journal to resume
                if !library::db::CATALOG || engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var_os("GRAINEO_IMPORT_RESUME").is_none() {
                    *g = State::Done;
                    return;
                }
                *g = State::Looking;
                let ctx = ctx.clone();
                sysdirs::thread::Builder::new()
                    .name("import-journal".into())
                    .spawn(move || {
                        let found = journal::unfinished().into_iter().next();
                        *STATE.lock().unwrap_or_else(|e| e.into_inner()) = match found {
                            Some(u) => State::Found(u),
                            None => State::Done,
                        };
                        ctx.request_repaint();
                    })
                    .ok();
            }
            State::Looking | State::Done => {}
            State::Found(u) => {
                let u = u.clone();
                drop(g);
                self.resume_dialog(ctx, u);
            }
        }
    }

    fn resume_dialog(&mut self, ctx: &egui::Context, u: Unfinished) {
        let rest: Vec<PathBuf> = u.rest().into_iter().map(|p| p.path).collect();
        let opt = ci::Options::from_json(&u.settings);
        // a camera: the window waits for it (it is opened as soon as it is connected)
        let from_camera = opt.source.as_deref().is_some_and(library::import_source::is_camera);
        let source_there = from_camera || opt.source.as_deref().is_some_and(crate::path_check::folder_exists);
        let photos = |n: usize| dialog::count(n, crate::tr("Datei"), crate::tr("Dateien"));
        let answer = dialog::show(
            ctx,
            "import-unterbrochen",
            "Import unterbrochen",
            dialog::WIDTH,
            |ui| {
                dialog::text(ui, &crate::trf!("Der letzte Import wurde unterbrochen: {a} von {b} fertig.", a = dialog::number(u.finished()), b = photos(u.planned.len())));
                if from_camera {
                    dialog::hint(ui, crate::tr("Quelle: Kamera – bitte anschließen und einschalten, das Import-Fenster wartet auf sie."));
                } else if let Some(q) = &opt.source {
                    dialog::hint(ui, &crate::trf!("Quelle: {q}", q = q.display()));
                }
                if !source_there {
                    dialog::warning(ui, crate::tr("Die Quelle ist nicht verbunden."));
                }
            },
            Buttons { cancel: "Verwerfen", primary: Some(("Rest importieren", dialog::Style::Normal, source_there)), enter: crate::dialog::Enter::Auto },
        );
        match answer {
            Answer::Open => {
                if !source_there {
                    ctx.request_repaint_after(std::time::Duration::from_secs(2));
                }
            }
            Answer::Cancel => {
                journal::dismiss(&u);
                *STATE.lock().unwrap_or_else(|e| e.into_inner()) = State::Done;
            }
            Answer::Primary => {
                journal::dismiss(&u);
                *STATE.lock().unwrap_or_else(|e| e.into_inner()) = State::Done;
                self.import_open_with(ctx, opt.source.clone(), Some(rest.into_iter().collect()));
                if let Some(imp) = self.import.window_mut() {
                    imp.mode = opt.mode;
                    imp.mode_automatic = false;
                    imp.target = opt.target.clone().or(imp.target.take());
                    imp.target_missing = None;
                    imp.by_date = opt.by_date;
                    imp.folder_pattern = opt.folder_pattern.clone();
                    imp.names = crate::name_pattern_ui::Names::new(&opt.name_pattern, opt.name_start);
                    imp.backup = opt.backup.clone();
                    imp.keywords = opt.keywords.join(", ");
                    imp.stars = opt.stars;
                    imp.label = opt.label;
                    imp.copyright = opt.copyright.clone();
                    imp.creator = opt.creator.clone();
                    imp.metadata = opt.metadata.as_ref().map(|t| t.id.clone()).unwrap_or_default();
                    match &opt.collection {
                        CollectionTarget::Nothing => imp.collection = Choice::Nothing,
                        CollectionTarget::Existing(id) => imp.collection = Choice::Existing(*id),
                        CollectionTarget::New(n) => {
                            // the collection may exist by now (created at the end of the interrupted run)
                            match self.collections.iter().find(|c| c.kind == 0 && c.name == *n) {
                                Some(c) => imp.collection = Choice::Existing(c.id),
                                None => {
                                    imp.collection = Choice::New;
                                    imp.new_collection = n.clone();
                                    imp.name_prefilled = true;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
