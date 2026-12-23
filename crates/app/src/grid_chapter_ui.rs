//! Chapters and "Beiseite" of the own sequence: the writes (one ⌘Z step each, `Undo::Sequence` carries the whole
//! sequence) and the heading of a chapter in the grid (double click renames, right click offers "Umbenennen" and
//! "Kapitel auflösen"). The logic of what a chapter or a place is lives in `library::collection_sequence`
//! and `grid_sequence.rs`; this file only asks and shows. Submodule of `library_ui`.

use std::collections::HashSet;

use library::collection_sequence as seq;

use super::*;
use library_manage::Undo;

/// A chapter title being edited in its heading or in its row of the fach.
pub(super) type Edit = lr::RenameField;

/// A write of the sequence that waits for the one on its way: the collection it is for and what starts it.
pub(super) type Waiting = (i64, Box<dyn FnOnce(&mut LibraryView) + Send>);

impl LibraryView {
    /// One write of the sequence of the collection shown as one ⌘Z step. `work` returns the old state (`None`: nothing
    /// changed); `after` runs with it in the UI thread once the write is through.
    pub(super) fn sequence_write<T: Send + 'static>(&mut self, label: &str, work: impl FnOnce(&Db, i64) -> Result<Option<(seq::State, T)>, String> + Send + 'static, after: impl FnOnce(&mut LibraryView, T) + Send + 'static) {
        self.sequence_write_joining(label, None, work, after);
    }

    /// [`Self::sequence_write`] that belongs to the ⌘Z step made at `joins` while that one is still the newest of this
    /// collection (the first title of a chapter just begun): no step of its own, ⌘Z takes both back.
    ///
    /// While another write is on its way this one waits for it (in the order asked for) instead of being lost: the
    /// writers work on IDs, not on places of the shown list, so they stay right after the write before them.
    pub(super) fn sequence_write_joining<T: Send + 'static>(
        &mut self,
        label: &str,
        joins: Option<u64>,
        work: impl FnOnce(&Db, i64) -> Result<Option<(seq::State, T)>, String> + Send + 'static,
        after: impl FnOnce(&mut LibraryView, T) + Send + 'static,
    ) {
        let Some(collection) = self.own_order_collection() else { return };
        if !self.reorder_writable() {
            return;
        }
        let label = label.to_string();
        if self.reorder.busy {
            self.reorder.waiting.push_back((collection, Box::new(move |b: &mut LibraryView| b.sequence_write_joining(&label, joins, work, after))));
            return;
        }
        self.reorder.busy = true;
        let ok = self.in_background(
            move |db| work(db, collection),
            move |b, actions, r| {
                b.reorder.busy = false;
                match r {
                    Ok(None) => {}
                    Ok(Some((old, extra))) => {
                        let joined = joins.is_some() && b.manage.undo_at.last().copied() == joins && matches!(b.manage.undo.last(), Some(Undo::Sequence { collection: c, .. }) if *c == collection);
                        if !joined {
                            b.manage.push(Undo::Sequence { label, collection, before: old });
                        }
                        b.refilter = true;
                        after(b, extra);
                    }
                    Err(e) => {
                        engine::log(&format!("collection sequence: {e}"));
                        actions.push(Action::Status(crate::tr("Reihenfolge nicht gespeichert").to_string()));
                    }
                }
                b.next_sequence_write();
            },
        );
        if !ok {
            self.reorder.busy = false;
        }
    }

    /// A write of the sequence is through: the next one that waited starts (those for another collection are dropped).
    pub(super) fn next_sequence_write(&mut self) {
        while let Some((collection, start)) = self.reorder.waiting.pop_front() {
            if self.own_order_collection() == Some(collection) {
                start(self);
                return;
            }
        }
    }

    /// The first picture (in the order of the collection) of the tile `image` stands for.
    fn first_member(&self, image: i64) -> i64 {
        let members: HashSet<i64> = self.tile_members(image).into_iter().collect();
        self.sequence().and_then(|s| s.state.photos.iter().find(|p| members.contains(&p.0)).map(|p| p.0)).unwrap_or(image)
    }

    /// The last picture (in the order of the collection) of the tile `image` stands for.
    fn last_member(&self, image: i64) -> i64 {
        let members: HashSet<i64> = self.tile_members(image).into_iter().collect();
        self.sequence().and_then(|s| s.state.photos.iter().rev().find(|p| members.contains(&p.0)).map(|p| p.0)).unwrap_or(image)
    }

    /// Can a chapter begin at this tile (no heading stands above it, the photo is not aside)? In the view turned by the
    /// arrow the same words mean the same thing: the heading goes above the tile (see `library::collection_sequence`).
    pub(super) fn chapter_can_begin(&self, image: i64) -> bool {
        let Some(s) = self.sequence() else { return false };
        if self.sort_reversed {
            seq::plan_chapter_ending_at(&s.state, self.last_member(image), [i64::MAX - 1, i64::MAX]).is_some()
        } else {
            seq::plan_chapter(&s.state, self.first_member(image), i64::MAX).is_some()
        }
    }

    /// "Kapitel hier beginnen": a chapter starts in front of this tile and asks for its title where it was asked for:
    /// in its heading in the grid, or (`in_tray`) in its row of the fach ORDNEN, the grid rolling to it. The title
    /// typed there is part of the same ⌘Z step.
    pub(super) fn begin_chapter_before(&mut self, image: i64, in_tray: bool) {
        if !self.chapter_can_begin(image) {
            return;
        }
        let reversed = self.sort_reversed;
        let tile = if reversed { self.last_member(image) } else { self.first_member(image) };
        self.sequence_write(
            crate::tr("Kapitel beginnen"),
            move |db, c| if reversed { seq::begin_chapter_ending_at(db, c, tile) } else { seq::begin_chapter(db, c, tile) },
            move |b, id| {
                // the effect has to be visible: the headings are shown, the new chapter asks for its title
                b.group_dividers = true;
                let edit = Edit::new(id, "").joining(b.manage.undo_at.last().copied());
                if in_tray {
                    b.reorder.panel.edit = Some(edit);
                    b.reorder.panel.jump = Some(id);
                } else {
                    b.reorder.chapter_edit = Some(edit);
                }
            },
        );
    }

    /// Give a chapter its title (`joins`: see [`Self::sequence_write_joining`]).
    pub(super) fn rename_chapter(&mut self, id: i64, title: String, joins: Option<u64>) {
        let title = title.trim().to_string();
        self.sequence_write_joining(crate::tr("Kapitel umbenennen"), joins, move |db, c| Ok(seq::rename_chapter(db, c, id, &title)?.map(|o| (o, ()))), |_, _| {});
    }

    /// The title field of a chapter ended with its text kept: written when it differs from the title `was`.
    pub(super) fn keep_chapter_title(&mut self, edit: Edit, was: &str) {
        if edit.text.trim() != was.trim() {
            self.rename_chapter(edit.id, edit.text, edit.joins);
        }
    }

    /// Dissolve a chapter: its photos join the group above its heading, nothing is moved (in the turned view that is the
    /// next chapter of the sequence).
    pub(super) fn dissolve_chapter(&mut self, id: i64) {
        let reversed = self.sort_reversed;
        self.sequence_write(
            crate::tr("Kapitel auflösen"),
            move |db, c| Ok(if reversed { seq::dissolve_chapter_into_next(db, c, id)? } else { seq::dissolve_chapter(db, c, id)? }.map(|o| (o, ()))),
            |_, _| {},
        );
    }

    /// Set photos aside / bring them back (the tiles the photo menu acts on).
    pub(super) fn set_aside_tiles(&mut self, tiles: &HashSet<i64>, aside: bool) {
        let shown = self.shown_images();
        let images: Vec<i64> = shown.into_iter().filter(|b| tiles.contains(b)).flat_map(|b| self.tile_members(b)).collect();
        if images.is_empty() {
            return;
        }
        let label = if aside { crate::tr("Beiseitelegen") } else { crate::tr("Zurücklegen") };
        self.sequence_write(label, move |db, c| Ok(seq::set_aside(db, c, &images, aside)?.map(|o| (o, ()))), move |b, _| {
            if aside {
                b.group_dividers = true;
            }
        });
    }

    /// The tiles of the photo menu: the selection when it holds this tile, else this tile.
    pub(super) fn menu_tiles(&self, image: i64) -> HashSet<i64> {
        let shown: HashSet<i64> = self.shown_images().into_iter().collect();
        let block: HashSet<i64> = if self.selection.len() > 1 && self.selection.contains(&image) { self.selection.clone() } else { std::iter::once(image).collect() };
        block.into_iter().filter(|b| shown.contains(b)).collect()
    }

    /// Does "Beiseitelegen" (`Some(false)`) or "Zurücklegen" (`Some(true)`) apply to these tiles (`None`: neither, a mix
    /// of both counts as "Beiseitelegen")?
    pub(super) fn aside_choice(&self, tiles: &HashSet<i64>) -> Option<bool> {
        let s = self.sequence()?;
        if tiles.is_empty() {
            return None;
        }
        Some(tiles.iter().all(|b| s.is_aside(*b)))
    }

    /// The heading of a chapter row: double click and the "Umbenennen" entry open the title for editing, "Kapitel
    /// auflösen" ends the chapter. Returns true when the heading draws the title field itself (the caller skips the text).
    pub(super) fn chapter_heading(&mut self, ui: &mut egui::Ui, row: egui::Rect, resp: &egui::Response, id: i64, title: &str, text_at: egui::Pos2) -> bool {
        if !self.reorder_writable() {
            return false;
        }
        if resp.double_clicked() {
            self.reorder.chapter_edit = Some(Edit::new(id, title));
        }
        let mut rename = false;
        let mut dissolve = false;
        resp.context_menu(|ui| {
            if lr::menu_item(ui, crate::tr("Umbenennen"), "", true) {
                rename = true;
                ui.close();
            }
            if lr::menu_item(ui, crate::tr("Kapitel auflösen"), "", true) {
                dissolve = true;
                ui.close();
            }
        });
        if rename {
            self.reorder.chapter_edit = Some(Edit::new(id, title));
        }
        if dissolve {
            self.dissolve_chapter(id);
        }
        let editing = self.reorder.chapter_edit.as_ref().is_some_and(|e| e.id == id);
        if !editing {
            return false;
        }
        let Some(mut e) = self.reorder.chapter_edit.take() else { return false };
        if e.stale(ui.ctx()) {
            // the heading was out of sight meanwhile: the field does not come back, what was typed is kept
            self.keep_chapter_title(e, title);
            return false;
        }
        let field_id = egui::Id::new(("chapter-title", id));
        let field = egui::Rect::from_min_size(egui::pos2(text_at.x - 4.0, row.bottom() - 8.0 - 22.0), egui::vec2(260.0_f32.min(row.width() - 24.0), 22.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(field).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let r = lr::edit_field(&mut child, egui::TextEdit::singleline(&mut e.text).desired_width(field.width()).id(field_id));
        match e.step(ui, field_id, &r) {
            lr::RenameStep::Editing => self.reorder.chapter_edit = Some(e),
            lr::RenameStep::Commit => self.keep_chapter_title(e, title),
            lr::RenameStep::Cancel => {}
        }
        true
    }
}
