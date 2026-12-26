//! The folder model in the interface (`library::folder_model`): the question before a folder only partly in the
//! library is taken in as a whole (F10), "Zeigen" for photos whose content is in the library at another place (F5),
//! the one-line notice for new files in a selection (F4), and expanding the folder just added (F2).
//!
//! Submodule of `library_ui` (accesses its fields).

use super::*;
use crate::dialog;
use library::folder_model::Preview;

type Counted = Arc<Mutex<Option<(PathBuf, Result<Preview, String>)>>>;

/// State of "Ganzen Ordner hinzufügen" and of the reveal after adding.
#[derive(Default)]
pub(super) struct WholeAsk {
    /// counting what taking in the folder would add (in the background)
    counting: Option<(PathBuf, Counted)>,
    /// the question shown: folder and what it adds
    asking: Option<(PathBuf, Preview)>,
    /// folder to expand once the library is loaded again (import in place)
    reveal: Option<PathBuf>,
    /// photos of the last "+" whose content is elsewhere in the library too, with those (for "Zeigen" in the result)
    pub twins: Vec<i64>,
}

impl LibraryView {
    /// "+" in FOLDERS, "Ganzen Ordner hinzufügen", the same on a group: a folder only partly in the library (a selection,
    /// or with something excluded at or below it) or a group (`ask`) is counted first and taken in only after the
    /// question with the numbers; any other folder at once.
    pub(super) fn ask_whole_folder(&mut self, ctx: &egui::Context, dir: PathBuf) {
        let partly = self.db.as_ref().is_some_and(|db| library::folder_model::partly_in(db, &dir));
        let group = self.nodes.iter().any(|k| k.group && Path::new(k.path.trim_end_matches('/')) == dir.as_path());
        if !partly && !group {
            self.queue_add_folder(dir);
            return;
        }
        let slot: Counted = Arc::new(Mutex::new(None));
        let (out, at, c) = (slot.clone(), dir.clone(), ctx.clone());
        // (the click waits for the question; with the lowest priority it did not come for minutes on a busy computer)
        crate::ui_threads::spawn(engine::threads::Lane::Front, move || {
            let r = Db::read_only(&library::db_path()).map_err(|e| e.to_string()).and_then(|db| library::folder_model::whole_folder_preview(&db, &at));
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some((at, r));
            c.request_repaint();
        });
        self.whole.counting = Some((dir, slot));
    }

    /// Per frame: the count finished → the question (nothing to add: at once); the question answered.
    pub(super) fn whole_folder_poll(&mut self, ctx: &egui::Context) {
        let done = self.whole.counting.as_ref().and_then(|(_, s)| s.lock().unwrap_or_else(|e| e.into_inner()).take());
        if let Some((dir, r)) = done {
            self.whole.counting = None;
            match r {
                Ok(p) if p.photos == 0 => self.queue_add_folder(dir),
                Ok(p) => self.whole.asking = Some((dir, p)),
                Err(e) => self.dialog = Some(Dialog::Error(crate::trf!("Ordner nicht hinzugefügt: {e}", e = crate::menu::i18n::tr_msg(&e)))),
            }
        }
        let Some((dir, p)) = self.whole.asking.clone() else { return };
        let name = dir.file_name().map_or_else(|| dir.display().to_string(), |n| n.to_string_lossy().into_owned());
        let title = crate::trf!("„{name}“ ganz hinzufügen?", name = name);
        let photos = dialog::count(p.photos, crate::tr("weiteres Foto"), crate::tr("weitere Fotos"));
        let folders = dialog::count(p.folders, crate::tr("Ordner"), crate::tr("Ordnern"));
        let answer = dialog::show(
            ctx,
            "ganzer-ordner",
            &title,
            dialog::WIDTH,
            |ui| {
                dialog::text(ui, &crate::trf!("{photos} in {folders} kommen dazu.", photos = photos, folders = folders));
                dialog::hint(ui, crate::tr("Bisher sind nur ausgewählte Fotos dieses Ordners in der Bibliothek. Danach gehört der ganze Ordner dazu, auch neue Unterordner."));
            },
            dialog::Buttons::confirm(crate::tr("Hinzufügen"), true),
        );
        // GRAINEO_WHOLE_YES=1 (with GRAINEO_DATA_DIR): answers the question like the button (screenshots, window tests)
        let answer = if answer == dialog::Answer::Open && engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var("GRAINEO_WHOLE_YES").is_ok_and(|v| v == "1") { dialog::Answer::Primary } else { answer };
        match answer {
            dialog::Answer::Open => {}
            dialog::Answer::Primary => {
                self.whole.asking = None;
                self.queue_add_folder(dir);
            }
            _ => self.whole.asking = None,
        }
    }

    /// The question waiting for an answer (window tests).
    #[cfg(test)]
    pub(super) fn whole_question(&self) -> Option<(PathBuf, Preview)> {
        self.whole.asking.clone()
    }

    /// Is the count before the question still running (window tests: what a missing question waits for)?
    #[cfg(test)]
    pub(super) fn whole_counting(&self) -> bool {
        self.whole.counting.is_some()
    }

    /// Answer the question as the buttons do (window tests).
    #[cfg(test)]
    pub(super) fn answer_whole(&mut self, yes: bool) {
        if let Some((dir, _)) = self.whole.asking.take() {
            if yes {
                self.queue_add_folder(dir);
            }
        }
    }

    /// Expand and select folder `dir` once the library is loaded again (after an import in place).
    pub(super) fn reveal_after_reload(&mut self, dir: PathBuf) {
        if !self.reveal_dir(&dir) {
            self.whole.reveal = Some(dir);
        }
    }

    /// After a rebuild of the tree: a folder waiting to be revealed.
    pub(super) fn reveal_waiting_dir(&mut self) {
        if let Some(d) = self.whole.reveal.clone() {
            if self.reveal_dir(&d) {
                self.whole.reveal = None;
            }
        }
    }

    /// The duplicate search is out of date after new photos came in: the next look at "Duplikate" searches again.
    pub(super) fn duplicates_stale(&mut self) {
        if self.source == Source::Duplicates {
            return;
        }
        *self.dup.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.dup_running = false;
    }

    /// "Zeigen": the duplicates view, searched anew, only with the groups of these photos.
    pub(super) fn show_twins(&mut self, images: Vec<i64>) {
        self.import.close_window();
        self.dialog = None;
        self.dupes_only(Some(images.into_iter().collect()));
        *self.dup.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.dup_running = false;
        self.show_duplicates();
    }
}

/// One line for new files in selections a sync found (each change once, `library::folder_model::selection_notice`).
pub(super) fn selection_notice(v: &serde_json::Value) -> Option<String> {
    let m = v["sync"]["selection_notice"].as_object().filter(|m| !m.is_empty())?;
    let total: u64 = m.values().filter_map(|n| n.as_u64()).sum();
    let photos = dialog::count(total as usize, crate::tr("neues Foto"), crate::tr("neue Fotos"));
    Some(if m.len() == 1 {
        let path = m.keys().next().map(String::as_str).unwrap_or("");
        let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or(path);
        crate::trf!("{photos} in „{name}“ nicht hinzugefügt – nur ausgewählte Fotos (Kontextmenü: Ganzen Ordner hinzufügen)", photos = photos, name = name)
    } else {
        crate::trf!("{photos} in {n} Ordnern mit Auswahl nicht hinzugefügt", photos = photos, n = m.len())
    })
}
