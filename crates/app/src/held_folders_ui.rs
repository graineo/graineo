//! The question for new folders the sync held back (`library::held_folders`): new folders in Lightroom root folders
//! before the one-time decision, and large new folders. One window with a tick per folder ("Auswahl hinzufügen" /
//! "Später"), a line in FOLDERS while folders wait.
//!
//! Submodule of `library_ui` (accesses its fields).

use super::*;
use crate::dialog;
use library::held_folders::Held;

/// The answer handed to the job "held" (`start_job`): offered folders and the paths to take in.
static ANSWER: Mutex<Option<(Vec<Held>, HashSet<String>)>> = Mutex::new(None);

/// State of the question.
#[derive(Default)]
pub(super) struct HeldAsk {
    /// folders waiting (as of the last sync or answer)
    pub waiting: Vec<Held>,
    /// the window: the folders shown and their ticks
    asking: Option<Vec<(Held, bool)>>,
    /// read once at the start
    loaded: bool,
    /// an answer given while another job of the library ran: carried out as soon as it is over (in [`ANSWER`])
    queued: bool,
}

/// The job "held": carry out the answer (in the job thread).
pub(super) fn run_answer(db: &Db, report: &dyn Fn(&str)) -> Result<serde_json::Value, String> {
    let (offered, take) = ANSWER.lock().unwrap_or_else(|e| e.into_inner()).take().ok_or("no answer")?;
    let a = library::held_folders::apply(db, &offered, &take, report)?;
    Ok(serde_json::json!({"kind": "held", "added": a.added, "left_out": a.left_out, "run": a.run}))
}

/// Name shown in the list: the root folder's name and the path below it ("Fotos/2024/Urlaub"); the full path is in
/// the tooltip.
fn shown_name(h: &Held) -> String {
    let root = h.path.strip_suffix(h.rel.as_str()).unwrap_or(&h.path).trim_end_matches('/');
    let root_name = root.rsplit('/').next().unwrap_or(root);
    format!("{root_name}/{}", h.rel.trim_end_matches('/'))
}

impl LibraryView {
    /// Read the waiting folders again (cheap: one `info` row).
    pub(super) fn held_refresh(&mut self) {
        if let Some(db) = self.db.as_ref() {
            self.held.waiting = library::held_folders::held(db);
        }
    }

    /// After a sync: something new waits → the window opens by itself (once per folder).
    pub(super) fn held_after_sync(&mut self, v: &serde_json::Value) {
        self.held_refresh();
        if v["sync"]["held_unseen"].as_bool() == Some(true) && !self.held.waiting.is_empty() {
            self.held_open();
        }
    }

    /// Open the window with the waiting folders; folders that usually hold no own photos start unticked.
    pub(super) fn held_open(&mut self) {
        self.held_refresh();
        if self.held.waiting.is_empty() {
            return;
        }
        self.held.asking = Some(self.held.waiting.iter().map(|h| (h.clone(), !h.suggest_off())).collect());
    }

    /// The line in FOLDERS while folders wait: click opens the window.
    pub(super) fn held_row(&mut self, ui: &mut egui::Ui) {
        if self.held.waiting.is_empty() {
            return;
        }
        let photos: usize = self.held.waiting.iter().map(|h| h.images).sum();
        let (click, _, resp) = Self::special_row(ui, lr::Icon::FolderDashed, crate::tr("Neue Ordner"), Some(photos), self.held.asking.is_some(), false);
        lr::hover_tip(ui, &resp, &crate::trf!("Noch nicht hinzugefügt: {a} in {b}", a = dialog::count(photos, crate::tr("Foto"), crate::tr("Fotos")), b = dialog::count(self.held.waiting.len(), crate::tr("Ordner"), crate::tr("Ordnern"))));
        if click {
            self.held_open();
        }
    }

    /// Per frame: the window, and its answer.
    pub(super) fn held_poll(&mut self, ctx: &egui::Context) {
        // an answer that waited for another job: started once the library is free (like a queued "+")
        if self.held.queued && !self.work.lock().unwrap_or_else(|e| e.into_inner()).running {
            self.held.queued = false;
            engine::log("held folders: queued answer starts");
            self.start_job(ctx, "held", None);
        }
        if !self.held.loaded && self.db.is_some() {
            self.held.loaded = true;
            self.held_refresh();
            // something waiting that was never shown (e.g. the app quit before the answer): ask again
            if self.db.as_ref().is_some_and(library::held_folders::unseen) {
                self.held_open();
            }
        }
        // GRAINEO_HELD_OPEN=1 (with GRAINEO_DATA_DIR): opens the window at the start, as the line in FOLDERS does
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var("GRAINEO_HELD_OPEN").is_ok_and(|v| v == "1") {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| self.held_open());
        }
        let Some(list) = self.held.asking.as_mut() else { return };
        let photos: usize = list.iter().map(|(h, _)| h.images).sum();
        let lightroom = only_lightroom(list.iter().map(|(h, _)| h.reason));
        let chosen = list.iter().filter(|(_, on)| *on).count();
        let text = if lightroom {
            crate::trf!("In deinen Lightroom-Ordnern liegen {photos} in {folders}, die noch nicht in der Bibliothek sind. Welche hinzufügen?", photos = dialog::count(photos, crate::tr("Foto"), crate::tr("Fotos")), folders = dialog::count(list.len(), crate::tr("Ordner"), crate::tr("Ordnern")))
        } else {
            crate::trf!("In deinen Ordnern sind {photos} in {folders} neu dazugekommen. Welche hinzufügen?", photos = dialog::count(photos, crate::tr("Foto"), crate::tr("Fotos")), folders = dialog::count(list.len(), crate::tr("neuen Ordner"), crate::tr("neuen Ordnern")))
        };
        let buttons = dialog::Buttons { cancel: "Später", primary: Some(("Auswahl hinzufügen", dialog::Style::Normal, true)), enter: dialog::Enter::Auto };
        let answer = dialog::show_scrolling(
            ctx,
            "held-folders",
            "Neue Ordner hinzufügen?",
            dialog::WIDTH + 120.0,
            18.0,
            |ui, part| match part {
                dialog::Part::Body => {
                    dialog::text(ui, &text);
                    ui.add_space(4.0);
                    for (h, on) in list.iter_mut() {
                        ui.horizontal(|ui| {
                            let r = lr::checkbox(ui, on, "");
                            lr::hover_tip(ui, &r, &h.path);
                            let more = if h.images >= library::held_folders::COUNT_CAP { "+" } else { "" };
                            let number = format!("{}{more}", dialog::number(h.images));
                            // name left (shortened at its end), number right-aligned in a fixed column
                            let name_w = (ui.available_width() - 80.0).max(60.0);
                            ui.allocate_ui_with_layout(egui::vec2(name_w, ui.spacing().interact_size.y), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                let l = ui.add(egui::Label::new(egui::RichText::new(shown_name(h)).color(lr::TEXT())).truncate());
                                lr::hover_tip(ui, &l, &h.path);
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(egui::RichText::new(number).color(lr::TEXT_DIM()));
                            });
                        });
                    }
                }
                dialog::Part::Footer => {
                    dialog::hint(ui, &crate::trf!("Nicht gewählte Ordner bleiben dauerhaft draußen. Gewählt: {n}", n = chosen));
                }
                dialog::Part::Header => {}
            },
            buttons,
        );
        // GRAINEO_HELD_ANSWER=take|later (with GRAINEO_DATA_DIR): answers like the buttons (window tests, screenshots)
        let answer = match (answer, engine::env::var_os("GRAINEO_DATA_DIR").is_some().then(|| engine::env::var("GRAINEO_HELD_ANSWER").ok()).flatten().as_deref()) {
            (dialog::Answer::Open, Some("take")) => dialog::Answer::Primary,
            (dialog::Answer::Open, Some("later")) => dialog::Answer::Cancel,
            (a, _) => a,
        };
        match answer {
            dialog::Answer::Open => {}
            dialog::Answer::Primary => {
                let list = self.held.asking.take().unwrap_or_default();
                self.held_answer(ctx, list);
            }
            dialog::Answer::Cancel => self.held_later(),
        }
    }

    /// "Später": the folders keep waiting, the line stays, the window does not come again by itself.
    pub(super) fn held_later(&mut self) {
        self.held.asking = None;
        // a write: never on the UI thread, and soon – the answer must not be lost
        crate::ui_threads::spawn(engine::threads::Lane::Ahead, || {
            let _user = library::conn::as_user();
            if let Ok(db) = Db::standard() {
                let _ = library::held_folders::later(&db);
            }
        });
    }

    /// "Auswahl hinzufügen": the ticked folders as one import, the others left out for good (a job of the library).
    pub(super) fn held_answer(&mut self, ctx: &egui::Context, list: Vec<(Held, bool)>) {
        let take: HashSet<String> = list.iter().filter(|(_, on)| *on).map(|(h, _)| h.path.clone()).collect();
        let offered: Vec<Held> = list.into_iter().map(|(h, _)| h).collect();
        *ANSWER.lock().unwrap_or_else(|e| e.into_inner()) = Some((offered, take));
        self.held.waiting.clear();
        // another job runs (the sync at the start, a "+"): `start_job` would refuse it silently and the answer would be
        // lost; it waits instead and starts in `held_poll`
        if self.work.lock().unwrap_or_else(|e| e.into_inner()).running {
            engine::log("held folders: answer waits for the running job");
            self.held.queued = true;
        } else {
            self.start_job(ctx, "held", None);
        }
    }

    /// Is an answer waiting for the running job (window tests)?
    #[cfg(test)]
    pub(super) fn held_answer_queued(&self) -> bool {
        self.held.queued
    }

    /// The window's list with its ticks (window tests).
    #[cfg(test)]
    pub(super) fn held_question(&self) -> Option<Vec<(Held, bool)>> {
        self.held.asking.clone()
    }

    /// Change a tick as a click does (window tests).
    #[cfg(test)]
    pub(super) fn held_tick(&mut self, path: &str, on: bool) {
        if let Some(l) = self.held.asking.as_mut() {
            for (h, t) in l.iter_mut().filter(|(h, _)| h.path == path) {
                let _ = h;
                *t = on;
            }
        }
    }

    /// Answer as the buttons do (window tests).
    #[cfg(test)]
    pub(super) fn held_press(&mut self, ctx: &egui::Context, take: bool) {
        if take {
            let list = self.held.asking.take().unwrap_or_default();
            self.held_answer(ctx, list);
        } else {
            self.held_later();
        }
    }
}

/// Do all the waiting folders lie in Lightroom root folders? Only then the question speaks of "deinen
/// Lightroom-Ordnern"; a large new folder in an own root folder in the same list gets the general text.
fn only_lightroom(mut reasons: impl Iterator<Item = library::held_folders::Reason>) -> bool {
    let mut any = false;
    reasons.all(|r| {
        any = true;
        r == library::held_folders::Reason::Lightroom
    }) && any
}

#[cfg(test)]
mod intro_tests {
    use library::held_folders::Reason;

    #[test]
    fn lightroom_text_only_when_all_folders_are_lightroom() {
        assert!(super::only_lightroom([Reason::Lightroom, Reason::Lightroom].into_iter()));
        assert!(!super::only_lightroom([Reason::Lightroom, Reason::Large].into_iter()), "a large own folder in the list: general text");
        assert!(!super::only_lightroom(std::iter::empty()));
    }
}
