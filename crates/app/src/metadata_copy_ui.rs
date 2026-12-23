//! "Metadaten kopieren … / Metadaten einfügen" (`library::metadata_copy`): the descriptive metadata of the active
//! photo onto the selection, by groups. Same handling as "Einstellungen kopieren … / einfügen": copying opens a dialog
//! with a check per group (remembered in `settings.json`, `metadataCopy`), pasting writes onto the selection without
//! asking again – in the library the selected photos, in Develop the open photo and the filmstrip selection.
//!
//! One owner: [`State`] in the library view holds the dialog and the copied metadata. Ways in: two icon buttons in the
//! header of the tray INFO (as copy/paste of the settings in the header of BEARBEITEN), the photo's context menu, the
//! menu bar (Bearbeiten) and ⌥⌘C / ⌥⌘V. The ⋮ menu of STICHWÖRTER copies just the keywords without a dialog; it draws through a plain `fn` and leaves a request the
//! view takes in its next frame. Every way pastes through the same "Metadaten einfügen"; its tooltip names what the
//! clip carries.
//!
//! The paste runs on the background writer in one transaction; one ⌘Z puts every target back
//! (`library_manage::Undo::Metadata`). Photos of a viewed folder have no library entry: their metadata is copied from
//! and pasted into their XMP sidecars (`view_folder_meta.rs`); a paste onto a mix of both is refused with the reason.

use super::*;
use library::metadata_copy::{self as mc, Choice, Clip, KeywordMode, Part, Scope};
use std::sync::atomic::{AtomicU8, Ordering};

/// The open dialog: the photo copied from, the choice being made, the values per part of that photo.
pub(super) struct Open {
    source: i64,
    choice: Choice,
    counts: Vec<(Part, usize)>,
}

#[derive(Default)]
pub(super) struct State {
    dialog: Option<Open>,
    clip: Option<Clip>,
    test: TestDone,
    /// pastes handed to the writer and not finished: the writer works in order and may wait for the library (an
    /// import or sync writing), so a paste can take a while; it shows as running work meanwhile
    pending: usize,
    /// since when `pending` is above 0
    pending_since: Option<sysdirs::clock::Instant>,
}

impl State {
    /// The running activity while a paste is under way (shown after half a second: a quick one does not flicker).
    pub(super) fn activity(&self) -> Option<crate::activity::Task> {
        let long = self.pending_since.is_some_and(|t| t.elapsed() >= std::time::Duration::from_millis(500));
        (self.pending > 0 && long).then(|| crate::activity::Task::new(crate::activity::Rank::Started, crate::tr("Metadaten werden eingefügt …").to_string()))
    }

    /// A paste into viewed photos (`view_folder_meta.rs`) is handed over / finished.
    pub(super) fn paste_started(&mut self) {
        if self.pending == 0 {
            self.pending_since = Some(sysdirs::clock::Instant::now());
        }
        self.pending += 1;
    }

    pub(super) fn paste_finished(&mut self) {
        self.pending = self.pending.saturating_sub(1);
        if self.pending == 0 {
            self.pending_since = None;
        }
    }

    pub(super) fn has_clip(&self) -> bool {
        self.clip.is_some()
    }

    /// What the clip carries, short ("Stichwörter, ergänzen" / "Titel, Beschreibung, Urheber …").
    pub(super) fn clip_summary(&self) -> Option<String> {
        let c = self.clip.as_ref()?;
        let names: Vec<&str> = c.scope.summary().into_iter().map(crate::tr).collect();
        Some(if names.len() > 4 { format!("{} …", names[..4].join(", ")) } else { names.join(", ") })
    }
}

/// Request of the ⋮ menu of STICHWÖRTER: 1 keywords (add), 2 keywords (replace).
static REQUEST: AtomicU8 = AtomicU8::new(0);

/// ⋮ of STICHWÖRTER: the keywords alone into the metadata clip. Two entries rather than a mode to set: the usual case
/// (add) is one click, "replace" is named where it is chosen.
pub fn keywords_menu(ui: &mut egui::Ui) {
    if lr::menu_item(ui, crate::tr("Stichwörter kopieren"), "", true) {
        REQUEST.store(1, Ordering::Relaxed);
        ui.close();
    }
    if lr::menu_item(ui, crate::tr("Stichwörter kopieren (ersetzen)"), "", true) {
        REQUEST.store(2, Ordering::Relaxed);
        ui.close();
    }
}

/// The fields of a part as shown under its check ("Titel, Überschrift, Beschreibung").
fn part_fields(p: Part) -> String {
    match p {
        Part::Keywords => String::new(),
        Part::Rating => format!("{}, {}", crate::tr("Sterne"), crate::tr("Farbetikett")),
        _ => p.fields().into_iter().map(|id| crate::tr(library::meta_fields::def(id).label).to_string()).collect::<Vec<_>>().join(", "),
    }
}

impl LibraryView {
    /// "Metadaten kopieren …" for `image`: the dialog with the remembered choice.
    pub fn copy_metadata(&mut self, image: i64) -> Option<String> {
        let counts = if view_folder_guard::viewed(image) {
            let all = Choice { parts: Part::ALL.into_iter().collect(), keywords: KeywordMode::Add };
            let c = self.capture_viewed(image, &Scope::of_choice(&all))?;
            mc::counts_of(&c)
        } else {
            mc::counts(self.db.as_ref()?, image).unwrap_or_default()
        };
        self.meta_copy.dialog = Some(Open { source: image, choice: Choice::load(), counts });
        None
    }

    /// "Metadaten einfügen" onto `targets` (the source itself is left out). Returns a line for the status: the reason
    /// nothing happens. A paste under way is a running activity (`State::pending`).
    pub fn paste_metadata(&mut self, targets: Vec<i64>) -> Option<String> {
        let Some(clip) = self.meta_copy.clip.clone() else {
            return Some(crate::tr("Keine Metadaten kopiert").to_string());
        };
        let targets: Vec<i64> = targets.into_iter().filter(|&b| b != clip.source).collect();
        if targets.is_empty() {
            return Some(crate::tr("Keine anderen Fotos ausgewählt.").to_string());
        }
        let n = targets.len();
        let label = crate::trf!("Metadaten in {a} eingefügt", a = crate::dialog::count(n, crate::tr("Foto"), crate::tr("Fotos")));
        match self.viewed_targets(&targets) {
            Err(why) => return Some(why),
            Ok(Some(sidecars)) => {
                self.paste_viewed(clip, targets, sidecars, label);
                return None;
            }
            Ok(None) => {}
        }
        let sidecars = library::store::write_sidecars();
        self.meta_copy.paste_started();
        let queued = self.in_background(
            move |db| mc::paste(db, &clip, &targets, sidecars),
            move |b, actions, r| {
                b.meta_copy.paste_finished();
                match r {
                Ok(o) => {
                    b.after_metadata_change(&o.rated, actions);
                    let line = if o.changed.is_empty() {
                        crate::tr("Metadaten eingefügt – nichts geändert").to_string()
                    } else {
                        label.to_string()
                    };
                    if !o.undo.is_empty() {
                        b.manage.push(library_manage::Undo::Metadata { label: label.clone(), undo: o.undo });
                        b.last_was_rating = false;
                    }
                    actions.push(Action::Status(line));
                }
                Err(e) => actions.push(Action::Status(crate::trf!("Nicht gespeichert: {e}", e = e))),
                }
            },
        );
        if !queued {
            self.meta_copy.paste_finished();
        }
        None
    }

    /// ⌘Z of a paste (`library_manage::Undo::Metadata`).
    pub(super) fn undo_metadata_paste(&mut self, label: String, undo: mc::Undo) {
        let sidecars = library::store::write_sidecars();
        let before = undo.ratings_before();
        self.in_background(
            move |db| mc::undo(db, &undo, sidecars),
            move |b, actions, r| match r {
                Ok(_) => {
                    b.after_metadata_change(&before, actions);
                    actions.push(Action::Status(crate::trf!("Rückgängig: {a}", a = label)));
                }
                Err(e) => actions.push(Action::Status(crate::trf!("Nicht gespeichert: {e}", e = e))),
            },
        );
    }

    /// The library wrote metadata: the grid, the keyword list, METADATEN and the filmstrip follow.
    fn after_metadata_change(&mut self, rated: &[(i64, i64, i64)], actions: &mut Vec<Action>) {
        let mut values = Vec::new();
        for &(b, stars, label) in rated {
            // the grid's rows follow with the reload below; the filmstrip takes the values at once
            if let Some(&i) = self.index.get(&b) {
                values.push((b, stars as u8, self.rows[i].flag, label as u8));
            }
        }
        if !values.is_empty() {
            actions.push(Action::Rated(values));
        }
        self.text_generation += 1;
        self.file_meta.forget_all();
        self.reload();
        self.reload_keywords();
    }

    /// Copy one block without the dialog (⋮ of STICHWÖRTER).
    fn copy_block(&mut self, scope: Scope) -> String {
        let Some(image) = self.active else { return String::new() };
        let captured = if view_folder_guard::viewed(image) {
            self.capture_viewed(image, &scope).ok_or_else(String::new)
        } else {
            let Some(db) = self.db.as_ref() else { return String::new() };
            mc::capture(db, image, &scope)
        };
        match captured {
            Ok(clip) => {
                self.meta_copy.clip = Some(clip);
                crate::trf!("Kopiert: {a}", a = self.meta_copy.clip_summary().unwrap_or_default())
            }
            Err(e) => crate::trf!("Nicht kopiert: {e}", e = e),
        }
    }

    /// Per frame (`after`): the request of the ⋮ menu, the test hook, the dialog.
    pub(super) fn metadata_copy_frame(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let scope = match REQUEST.swap(0, Ordering::Relaxed) {
            1 => Some(Scope::keywords(KeywordMode::Add)),
            2 => Some(Scope::keywords(KeywordMode::Replace)),
            _ => None,
        };
        if let Some(scope) = scope {
            let t = self.copy_block(scope);
            if !t.is_empty() {
                actions.push(Action::Status(t));
            }
        }
        self.metadata_copy_test(ctx, actions);
        self.metadata_copy_dialog(ctx);
    }

    fn metadata_copy_dialog(&mut self, ctx: &egui::Context) {
        let Some(open) = self.meta_copy.dialog.as_mut() else { return };
        let chosen = open.choice.parts.len();
        let title = crate::trf!("Metadaten kopieren · {n} von {N} Gruppen", n = chosen, N = Part::ALL.len());
        let press = std::mem::take(&mut self.meta_copy.test.press);
        let answer = crate::dialog::show(
            ctx,
            "metadaten-kopieren",
            &title,
            crate::dialog::WIDTH,
            |ui| {
                crate::dialog::options(ui, |ui| {
                    for p in Part::ALL {
                        let mut on = open.choice.parts.contains(&p);
                        let n = open.counts.iter().find(|c| c.0 == p).map_or(0, |c| c.1);
                        ui.horizontal(|ui| {
                            if lr::checkbox(ui, &mut on, crate::tr(p.label())).changed() {
                                if on {
                                    open.choice.parts.insert(p);
                                } else {
                                    open.choice.parts.remove(&p);
                                }
                            }
                            if p == Part::Keywords {
                                ui.add_space(lr::ITEM_GAP);
                                ui.add_enabled_ui(on, |ui| {
                                    lr::segmented(ui, &mut open.choice.keywords, &[(KeywordMode::Replace, crate::tr("ersetzen")), (KeywordMode::Add, crate::tr("ergänzen"))]);
                                });
                            }
                        });
                        let values = if n == 0 { crate::tr("leer").to_string() } else { crate::dialog::count(n, crate::tr("Wert"), crate::tr("Werte")) };
                        let fields = part_fields(p);
                        let line = if fields.is_empty() { values } else { format!("{fields} · {values}") };
                        ui.horizontal(|ui| {
                            ui.add_space(22.0);
                            ui.add(egui::Label::new(egui::RichText::new(line).small().color(lr::TEXT_DIM())).wrap());
                        });
                    }
                });
                crate::dialog::hint(ui, crate::tr("Leere Felder werden übersprungen: das Ziel behält dann seinen Wert."));
            },
            crate::dialog::Buttons::confirm(crate::tr("Kopieren"), chosen > 0),
        );
        let answer = match press {
            Some(true) if chosen > 0 => crate::dialog::Answer::Primary,
            Some(false) => crate::dialog::Answer::Cancel,
            _ => answer,
        };
        match answer {
            crate::dialog::Answer::Open => {}
            crate::dialog::Answer::Cancel => self.meta_copy.dialog = None,
            crate::dialog::Answer::Primary => {
                let Some(open) = self.meta_copy.dialog.take() else { return };
                open.choice.save();
                let scope = Scope::of_choice(&open.choice);
                if view_folder_guard::viewed(open.source) {
                    self.meta_copy.clip = self.capture_viewed(open.source, &scope);
                } else if let Some(db) = self.db.as_ref() {
                    match mc::capture(db, open.source, &scope) {
                        Ok(clip) => self.meta_copy.clip = Some(clip),
                        Err(e) => self.dialog = Some(Dialog::Error(e)),
                    }
                }
            }
        }
    }
}

impl crate::App {
    /// The photo metadata is copied from: the active photo of the grid, in Develop the open one.
    fn metadata_source(&self) -> Option<i64> {
        if self.in_grid() {
            self.lib.active
        } else {
            self.current.as_ref().map(|c| self.entries[c.index].image)
        }
    }

    /// ⌥⌘C, menu bar, INFO header.
    pub(crate) fn copy_metadata_command(&mut self) {
        let Some(image) = self.metadata_source() else { return };
        if let Some(t) = self.lib.copy_metadata(image) {
            self.status = t;
        }
    }

    /// ⌥⌘V, menu bar, INFO header: onto the selection (grid: the selected photos; Develop: the open photo and the
    /// filmstrip selection), as "Einstellungen einfügen".
    pub(crate) fn paste_metadata_command(&mut self) {
        let targets: Vec<i64> = self.selection().into_iter().filter_map(|i| self.entries.get(i).map(|e| e.image)).collect();
        if let Some(t) = self.lib.paste_metadata(targets) {
            self.status = t;
        }
    }

    /// The two icon buttons in the header of INFO, laid out right to left like those of BEARBEITEN
    /// (`edit_footer.rs`): paste, then copy.
    pub(crate) fn metadata_head_buttons(&mut self, ui: &mut egui::Ui) {
        let source = self.metadata_source();
        let can_copy = source.is_some();
        let has_clip = self.lib.meta_copy.has_clip();
        ui.spacing_mut().item_spacing.x = 0.0;
        let e = lr::ghost_icon_button(ui, lr::Icon::Clipboard, lr::ICON_BUTTON, 15.0, false, has_clip);
        let tip = match self.lib.meta_copy.clip_summary() {
            Some(what) => format!("{} · {what}", lr::with_shortcut("Metadaten einfügen", "paste_metadata")),
            None => format!("{} – {}", lr::with_shortcut("Metadaten einfügen", "paste_metadata"), crate::tr("erst Metadaten kopieren")),
        };
        lr::hover_tip(ui, &e, &tip);
        let k = lr::ghost_icon_button(ui, lr::Icon::Copy, lr::ICON_BUTTON, 15.0, false, can_copy);
        lr::hover_tip(ui, &k, &lr::with_shortcut("Metadaten kopieren …", "copy_metadata"));
        if e.clicked() && has_clip {
            self.paste_metadata_command();
        }
        if k.clicked() && can_copy {
            self.copy_metadata_command();
        }
    }
}

// ───────────────────────────────────────────── test hook

/// `GRAINEO_METADATA_COPY="open@3;copy@6;selectall@7;paste@8;undo@12"` (own data folder only): opens the dialog for
/// the active photo, presses "Kopieren" (`cancel@s`: "Abbrechen"), selects every photo shown, pastes and presses ⌘Z,
/// each once at its second – the same ways as the menu and the keys.
#[derive(Default)]
pub(super) struct TestDone {
    done: Vec<&'static str>,
    /// a press for the open dialog: `true` "Kopieren", `false` "Abbrechen"
    press: Option<bool>,
}

fn test_plan() -> Vec<(&'static str, f64)> {
    if std::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return Vec::new();
    }
    let Ok(spec) = engine::env::var("GRAINEO_METADATA_COPY") else { return Vec::new() };
    spec.split(';')
        .filter_map(|step| {
            let (what, at) = step.split_once('@')?;
            let what = ["open", "copy", "cancel", "selectall", "paste", "undo"].into_iter().find(|w| *w == what.trim())?;
            Some((what, at.trim().parse().ok()?))
        })
        .collect()
}

impl LibraryView {
    fn metadata_copy_test(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let plan = test_plan();
        if plan.is_empty() {
            return;
        }
        let now = ctx.input(|i| i.time);
        for (what, at) in plan {
            if now < at || self.meta_copy.test.done.contains(&what) {
                continue;
            }
            self.meta_copy.test.done.push(what);
            crate::log(&format!("metadata-copy test: {what}"));
            match what {
                "open" => {
                    if let Some(t) = self.active.and_then(|a| self.copy_metadata(a)) {
                        actions.push(Action::Status(t));
                    }
                }
                "copy" => self.meta_copy.test.press = Some(true),
                "cancel" => self.meta_copy.test.press = Some(false),
                "selectall" => self.select_all(),
                "paste" => {
                    if let Some(t) = self.paste_metadata(self.target()) {
                        actions.push(Action::Status(t));
                    }
                }
                "undo" => {
                    self.manage_undo();
                }
                _ => {}
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_part_names_its_fields() {
        for p in Part::ALL {
            assert_eq!(part_fields(p).is_empty(), p == Part::Keywords, "{p:?}");
        }
        assert!(part_fields(Part::Location).contains(crate::tr("Stadt")));
    }
}
