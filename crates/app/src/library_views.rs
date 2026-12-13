//! Which view the centre of the library shows, and that the user can always see it and leave it:
//! - exactly one entry of the left panel is marked: the source, or one of the views that replace the grid (People,
//!   RAW+JPEG twice) – never several at once;
//! - restrictions that are not a normal source ("Similar photos", "Duplicates") appear as a chip with × in the filter
//!   bar, Esc and "Reset all filters" leave them;
//! - "+" in the header of the FOLDERS section adds a folder to the library;
//! - switching to Develop with nothing selected opens the photo in view, not one far away.

use eframe::egui::{self, Color32};
use std::cell::RefCell;
use std::path::PathBuf;

use super::{Filter, LibraryView, Source};
use crate::lr;

thread_local! {
    /// Source before "Similar photos" / "Duplicates" (× and Esc go back to it).
    static BEFORE: RefCell<Option<Source>> = const { RefCell::new(None) };
}

/// File dialog of "Add folder".
pub(super) const ADD_FOLDER: &str = "bib-ordner-hinzufuegen";

/// Is this source a restriction of its own kind (shown as a chip)?
fn special(q: &Source) -> bool {
    matches!(q, Source::Similar(_) | Source::Duplicates | Source::Series | Source::Best)
}

impl LibraryView {
    /// A view that replaces the grid (People, RAW+JPEG twice) is open: no source row is marked then.
    pub(super) fn grid_replaced(&self) -> bool {
        self.pairs.open || crate::people_ui::is_open()
    }

    /// Is the row of this source the marked one?
    pub(super) fn source_marked(&self, q: &Source) -> bool {
        self.source == *q && !self.grid_replaced()
    }

    /// Open the People view: the other views close, the source stays (and is marked again afterwards).
    pub(super) fn open_people(&mut self, tab: crate::people_ui::ToolTab) {
        self.pairs.open = false;
        self.loupe = false;
        crate::people_ui::open_at(tab);
    }

    /// Before "Similar photos" or "Duplicates": remember where we came from, close the views that replace the grid.
    pub(super) fn enter_special_source(&mut self) {
        crate::people_ui::close();
        self.pairs.open = false;
        if !special(&self.source) {
            let before = self.source.clone();
            BEFORE.with(|b| *b.borrow_mut() = Some(before));
        }
    }

    /// Leave "Similar photos" / "Duplicates": back to the source before (or All photos). `false`: not in such a view.
    pub(super) fn leave_special_source(&mut self) -> bool {
        if !special(&self.source) {
            return false;
        }
        let back = BEFORE.with(|b| b.borrow_mut().take()).filter(|q| !special(q)).unwrap_or(Source::All);
        self.set_source(back);
        self.refilter = true;
        true
    }

    /// Chip for a special source: text (`None`: nothing to show).
    pub(super) fn source_chip(&self) -> Option<String> {
        match &self.source {
            Source::Similar(file) => {
                let name = self.rows.iter().find(|z| z.file == *file).map(|z| z.name.clone()).unwrap_or_default();
                Some(crate::trf!("Ähnlich zu: {a}", a = name))
            }
            Source::Duplicates => Some(crate::tr("Duplikate").to_string()),
            Source::Series => Some(crate::tr("Serien").to_string()),
            Source::Best => Some(crate::trf!("Beste Fotos · {a}", a = self.best_scope_label())),
            _ => None,
        }
    }

    /// "Reset all filters": search, flags, stars, labels, metadata and a special source.
    pub(super) fn reset_all_filters(&mut self) {
        self.filter = Filter::default();
        if let Some(f) = &mut self.facets {
            f.reset();
        }
        self.leave_special_source();
        self.refilter = true;
    }

    /// Draw the chip of the special source at `x` in the chip row; returns its right edge and whether × was clicked.
    pub(super) fn paint_source_chip(&self, ui: &mut egui::Ui, region: egui::Rect, x: f32, id: egui::Id) -> Option<(f32, bool)> {
        let text = self.source_chip()?;
        let clip = ui.painter().with_clip_rect(region);
        let g = clip.layout_no_wrap(text.clone(), egui::FontId::proportional(11.0), crate::lr::TEXT_STRONG());
        let r = egui::Rect::from_min_size(egui::pos2(x, region.top() + 1.0), egui::vec2(g.size().x + 28.0, 20.0));
        clip.rect_filled(r, 0.0, crate::lr::ui_rgb(0x3c, 0x4a, 0x3a));
        clip.galley(r.left_center() + egui::vec2(9.0, -g.size().y / 2.0), g, crate::lr::TEXT_STRONG());
        let cross = egui::Rect::from_center_size(egui::pos2(r.right() - 10.0, r.center().y), egui::vec2(14.0, 14.0));
        let resp = ui.interact(cross.intersect(region), id.with("quelle-chip"), egui::Sense::click());
        clip.text(cross.center(), egui::Align2::CENTER_CENTER, "×", egui::FontId::proportional(12.0), if resp.hovered() { crate::lr::TEXT_STRONG() } else { crate::lr::gray(0xc4) });
        lr::tip_key(ui, &resp, "Ansicht verlassen", "grid_esc");
        Some((r.right() + 5.0, resp.clicked()))
    }

    // ───────────────────────────────────────────── Folders: "+"

    /// "+" in a section header at the right (Collections, Folders): returns the response.
    pub(super) fn header_plus(ui: &mut egui::Ui, header_top: f32, header_right: f32, id: &str, tip: &str) -> egui::Response {
        let plus = egui::Rect::from_center_size(egui::pos2(header_right - 14.0, header_top + 14.0), egui::vec2(22.0, 22.0));
        let resp = ui.interact(plus, egui::Id::unique(id), egui::Sense::click());
        let c = plus.center();
        if resp.hovered() {
            ui.painter().rect_filled(plus, 0.0, crate::lr::gray(0x36));
        }
        let stroke = egui::Stroke::new(1.4, if resp.hovered() { crate::lr::TEXT_STRONG() } else { lr::TEXT_DIM() });
        ui.painter().line_segment([c - egui::vec2(5.0, 0.0), c + egui::vec2(5.0, 0.0)], stroke);
        ui.painter().line_segment([c - egui::vec2(0.0, 5.0), c + egui::vec2(0.0, 5.0)], stroke);
        lr::hover_tip(ui, &resp, tip);
        resp
    }

    /// "+" of the FOLDERS section: choose a folder (system dialog off the UI thread); [`Self::take_added_folders`] picks
    /// up the choice every frame and adds it in the background.
    pub(super) fn add_folder_button(&mut self, ui: &mut egui::Ui, header_top: f32, header_right: f32) {
        if Self::header_plus(ui, header_top, header_right, "bib-ordner-plus", "Ordner zur Bibliothek hinzufügen").clicked() {
            crate::file_dialog::folder(ui.ctx(), ADD_FOLDER, |d| d.set_title(crate::tr("Ordner zur Bibliothek hinzufügen")));
        }
    }

    /// Per frame (also while the left panel is not drawn): the folder chosen with "+" goes into the queue, and the next
    /// queued folder starts as soon as no other job of the library runs. Report 1.8.0-test.4: a folder chosen while a
    /// job ran (the sync at the start, a sync after changes in a watched folder such as Downloads) was refused with
    /// only a status line, which the next status overwrote at once – nothing was added and no window came.
    pub(super) fn take_added_folders(&mut self, ctx: &egui::Context) {
        if let Some(folder) = crate::file_dialog::fetch_one(ADD_FOLDER) {
            // a folder only partly in the library is taken in as a whole only after a question (folder model F10)
            self.ask_whole_folder(ctx, folder);
        }
        self.whole_folder_poll(ctx);
        self.held_poll(ctx);
        self.tree_volumes_changed();
        if self.queued_folders.is_empty() {
            return;
        }
        // an automatic sync gives way to adding a folder (E9): `start_job` stops it and starts this after it
        let running = self.running_blocking().is_some() || self.pending_job.is_some();
        if !running {
            let folder = self.queued_folders.remove(0);
            engine::log(&format!("add folder: start job for {}", folder.display()));
            self.start_job(ctx, "folder", Some(folder));
        }
    }

    /// Add a folder after the job running now (at once when none runs). The same folder, or one inside a folder that is
    /// being added or waits for it, joins that job ("schon in Arbeit", report 1.9.3-test.1: a second "+" of the same
    /// folder walked it again); a waiting folder inside the new one goes into the new job.
    pub(super) fn queue_add_folder(&mut self, folder: PathBuf) {
        let (job, adding) = {
            let w = self.work.lock().unwrap_or_else(|e| e.into_inner());
            (w.running.then_some(w.kind), w.folder.clone().filter(|_| w.running && w.kind == "folder"))
        };
        let pending = match &self.pending_job {
            Some(("folder", Some(f))) => Some(f.clone()),
            _ => None,
        };
        let name = folder.file_name().map_or_else(|| folder.display().to_string(), |n| n.to_string_lossy().into_owned());
        match merge_folder_job(adding.iter().chain(pending.iter()), &mut self.queued_folders, &folder) {
            FolderJob::Joined => {
                engine::log(&format!("add folder: chosen {} (already being added)", folder.display()));
                self.queued_notice = Some(crate::trf!("„{name}“ wird schon hinzugefügt", name = name));
                return;
            }
            FolderJob::Queued => {}
        }
        engine::log(&format!("add folder: chosen {}{}", folder.display(), job.map(|k| format!(" (waits for job {k})")).unwrap_or_default()));
        // said once in the status line as well; the activity list keeps it while it waits
        if job.is_some() {
            self.queued_notice = Some(crate::trf!("„{name}“ wird hinzugefügt, sobald der laufende Vorgang fertig ist", name = name));
        }
    }

    // ───────────────────────────────────────────── To Develop

    /// Before switching to Develop: with nothing selected and the active photo out of view (or filtered out), the first
    /// photo in view becomes the active one – Develop opens what the user is looking at.
    pub fn prepare_develop(&mut self) {
        let active_shown = self.active.is_some_and(|a| self.visible.iter().any(|&i| self.rows[i].image == a));
        if !self.nothing_selected && active_shown {
            return;
        }
        if active_shown && !self.active_outside_view() {
            return;
        }
        if let Some(image) = self.first_image_in_view() {
            self.active = Some(image);
        }
    }

    /// The photo in the top left of the visible part of the grid.
    fn first_image_in_view(&self) -> Option<i64> {
        if self.grid_cell <= 0.0 || self.grid_view_h <= 0.0 || self.columns == 0 {
            return self.visible.first().map(|&i| self.rows[i].image);
        }
        let first = self.sem_from.unwrap_or(self.visible.len());
        let layout = crate::grid_jump::Rows::new(first, self.columns, self.sem_from.is_some(), self.grid_cell, 2.0);
        let pos = crate::grid_jump::first_in_view(self.visible.len(), self.columns, first, &layout, self.grid_cell - 2.0, self.grid_y, self.grid_view_h)?;
        self.visible.get(pos).map(|&i| self.rows[i].image)
    }
}

/// What "+" does with a chosen folder ([`merge_folder_job`]).
#[derive(Debug, PartialEq, Eq)]
pub(super) enum FolderJob {
    /// the folder (or one containing it) is being added or waits already: nothing new
    Joined,
    /// the folder waits in the queue (folders inside it that waited went into it)
    Queued,
}

/// Merge the chosen folder `folder` with the folders being added (`running`) and the queue: the same folder or one
/// inside a running or waiting folder joins it; waiting folders inside the chosen one are taken over by it. Pure (tests).
pub(super) fn merge_folder_job<'a>(running: impl IntoIterator<Item = &'a PathBuf>, queue: &mut Vec<PathBuf>, folder: &std::path::Path) -> FolderJob {
    let covers = |outer: &std::path::Path| folder.starts_with(outer);
    if running.into_iter().any(|r| covers(r)) || queue.iter().any(|q| covers(q)) {
        return FolderJob::Joined;
    }
    queue.retain(|q| !q.starts_with(folder));
    queue.push(folder.to_path_buf());
    FolderJob::Queued
}

#[cfg(test)]
mod folder_job_tests {
    use super::*;

    #[test]
    fn same_or_inner_folder_joins_the_running_or_waiting_job() {
        let p = |s: &str| PathBuf::from(s);
        let mut q = Vec::new();
        assert_eq!(merge_folder_job([&p("/a/b")], &mut q, &p("/a/b")), FolderJob::Joined, "second + of the running folder");
        assert_eq!(merge_folder_job([&p("/a/b")], &mut q, &p("/a/b/c")), FolderJob::Joined, "inside the running folder");
        assert!(q.is_empty());
        assert_eq!(merge_folder_job([&p("/a/b")], &mut q, &p("/a/bc")), FolderJob::Queued, "a sibling with the same prefix is another folder");
        assert_eq!(merge_folder_job([], &mut q, &p("/a/bc")), FolderJob::Joined, "waits already");
        assert_eq!(merge_folder_job([], &mut q, &p("/x/y/z")), FolderJob::Queued);
        assert_eq!(merge_folder_job([], &mut q, &p("/x")), FolderJob::Queued, "the outer folder takes the inner one over");
        assert_eq!(q, [p("/a/bc"), p("/x")]);
    }
}
