//! The fach ORDNEN of the library: the controls of the own sequence of a collection in one place. KAPITEL lists the
//! chapters (click jumps to one in the grid, a drag orders them, a photo dropped on a row goes to the end of that
//! chapter), BEISEITE holds the photos set aside (drop a photo on the field to set it aside, a click or a drag back
//! into the grid puts it back), ERZÄHLBAND switches the story band.
//!
//! The miniatures are the grid's textures: one the fach cannot draw is reported ([`Panel::missing`]) and the grid asks for
//! it with its own tiles. The field BEISEITE shows tiles as the grid does (a RAW+JPEG pair, a collapsed series: one).
//!
//! Nothing is decided here that `grid_chapter_ui.rs`, `grid_sequence.rs` and `library::collection_sequence` do not
//! already know: every write is one of their writers and one ⌘Z step. Submodule of `library_ui`.

use library::collection_sequence as seq;
use library::collection_sequence::{Group, Place};

use super::*;
use library_manage::PhotoDrag;

/// Height of a chapter row with and without the miniature.
const ROW_H: f32 = 36.0;
const ROW_H_SLIM: f32 = 26.0;
/// Size of a miniature in a chapter row and in the field BEISEITE.
const THUMB: egui::Vec2 = egui::vec2(40.0, 28.0);
const ASIDE_THUMB: egui::Vec2 = egui::vec2(46.0, 34.0);
const GAP: f32 = 4.0;
/// A chapter row is dropped only this near to the list; further away the drag is given up.
const DROP_MARGIN: f32 = 12.0;

/// What the fach keeps between frames.
#[derive(Default)]
pub(super) struct Panel {
    /// a chapter title being edited in its row
    pub(super) edit: Option<grid_chapter_ui::Edit>,
    /// the chapter row being dragged
    drag: Option<i64>,
    /// the rows without miniatures
    slim: bool,
    /// the chapter the grid rolls to once the list shows it (a chapter just begun from the fach)
    pub(super) jump: Option<i64>,
    /// photos whose miniature was not there when the fach drew it: the grid asks for them (`take_order_minis`)
    missing: Vec<i64>,
    /// `GRAINEO_REORDER_TRACE`: the places of the controls drawn this frame / written last
    trace_now: Vec<String>,
    trace_last: Vec<String>,
}

/// A row of the list KAPITEL.
struct ChapterRow {
    id: i64,
    text: String,
    title: String,
    count: usize,
    cover: Option<i64>,
}

/// What a drop at displayed slot `slot` (0 = above the first row) of the list means for the chapter `dragged`: the
/// chapter it goes in front of in the sequence (`None`: behind the last). `forward`: the chapters in the order of the
/// sequence; `reversed`: the list shows them turned round like the grid does.
pub fn chapter_drop_target(forward: &[i64], dragged: i64, slot: usize, reversed: bool) -> Option<i64> {
    let shown: Vec<i64> = if reversed { forward.iter().rev().copied().collect() } else { forward.to_vec() };
    // the rows that stay, and how many of them are above the slot
    let above = shown.iter().take(slot).filter(|c| **c != dragged).count();
    let rest: Vec<i64> = shown.into_iter().filter(|c| *c != dragged).collect();
    if reversed {
        // shown above = later in the sequence: it goes behind the row below the line, in front of the row above it
        above.checked_sub(1).map(|k| rest[k])
    } else {
        rest.get(above).copied()
    }
}

/// The slot (0 = above the first row) whose line is nearest to the pointer at `y`, for rows at `rects`.
fn slot_at(rects: &[egui::Rect], y: f32) -> usize {
    rects.iter().filter(|r| r.center().y < y).count()
}

impl LibraryView {
    /// Is the fach offered: the view shows the own sequence of a collection that can be ordered here?
    pub(crate) fn order_available(&self) -> bool {
        self.reorder_writable() && self.sequence().is_some()
    }

    /// The tiles set aside now in the order of the sequence. A tile stands for its members as in the grid (the other
    /// half of a RAW+JPEG pair, the photos of a collapsed series); a photo the filter hides stands for itself.
    pub(super) fn aside_tiles(&self) -> Vec<i64> {
        let aside: Vec<i64> = self.sequence().map(|s| s.state.photos.iter().filter(|p| p.2).map(|p| p.0).collect()).unwrap_or_default();
        if aside.is_empty() {
            return aside;
        }
        let shown: HashSet<i64> = self.shown_images().into_iter().collect();
        let mut covered: HashSet<i64> = aside.iter().filter(|b| shown.contains(b)).flat_map(|&b| self.tile_members(b)).collect();
        let mut tiles = Vec::new();
        for b in aside {
            if shown.contains(&b) {
                tiles.push(b);
            } else if covered.insert(b) {
                covered.extend(self.tile_members(b));
                tiles.push(b);
            }
        }
        tiles
    }

    /// The rows of the photos whose miniature the fach missed since the last call (the grid's thumbnail request).
    pub(super) fn take_order_minis(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.reorder.panel.missing).into_iter().filter_map(|b| self.index.get(&b).copied()).collect()
    }

    /// The rows of the list KAPITEL in the order the grid shows them.
    fn chapter_rows(&self) -> Vec<ChapterRow> {
        let Some(s) = self.sequence() else { return Vec::new() };
        let groups = s.state.groups();
        let mut rows: Vec<ChapterRow> = s
            .state
            .chapters
            .iter()
            .enumerate()
            .map(|(k, c)| {
                let photos = groups.iter().find(|(g, _)| *g == Group::Chapter(c.id)).map(|g| g.1.as_slice()).unwrap_or(&[]);
                let text = crate::grid_groups::GroupKey::Chapter { id: Some(c.id), number: k as u32 + 1, title: c.title.clone() }.text(false);
                ChapterRow { id: c.id, text, title: c.title.clone(), count: photos.len(), cover: photos.first().copied() }
            })
            .collect();
        if self.sort_reversed {
            rows.reverse();
        }
        rows
    }

    /// Scroll the grid to the first photo of a chapter.
    pub(super) fn jump_to_chapter(&mut self, id: i64) {
        let Some(s) = self.sequence() else { return };
        let pos = self.visible.iter().position(|&i| self.rows.get(i).is_some_and(|z| s.group(z.image) == Group::Chapter(id)));
        // the heading of the chapter exactly at the top of the view (a point lower the heading before it would show)
        let rows = self.grid_rows_now();
        if let Some(top) = pos.and_then(|p| rows.top_of_pos(p)) {
            self.reorder.scroll = Some((top - rows.head_cover()).max(0.0));
        }
    }

    /// Move a chapter (mark and photos) in front of chapter `before` (`None`: to the end); one ⌘Z step.
    pub(super) fn move_chapter(&mut self, chapter: i64, before: Option<i64>) {
        self.sequence_write(crate::tr("Kapitel verschieben"), move |db, c| Ok(seq::move_chapter(db, c, chapter, before)?.map(|o| (o, ()))), |_, _| {});
    }

    /// The photos (tiles) go to the end of a chapter; one ⌘Z step. `said`: the status line once it is written.
    pub(super) fn place_in_chapter(&mut self, images: Vec<i64>, chapter: i64, said: Option<String>) {
        let images: Vec<i64> = images.into_iter().flat_map(|b| self.tile_members(b)).collect();
        self.sequence_write(
            crate::tr("Reihenfolge ändern"),
            move |db, c| Ok(seq::place_block(db, c, &images, &Place { group: Group::Chapter(chapter), before: None })?.map(|o| (o, ()))),
            move |b, _| b.queued_notice = said.or(b.queued_notice.take()),
        );
    }

    /// Set photos aside (`true`) or put them back; the tiles stand for their members.
    pub(super) fn set_aside_images(&mut self, images: Vec<i64>, aside: bool) {
        let images: Vec<i64> = images.into_iter().flat_map(|b| self.tile_members(b)).collect();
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

    /// The photos of the collection that are rejected and not aside yet.
    pub(super) fn rejected_images(&self) -> Vec<i64> {
        let Some(s) = self.sequence() else { return Vec::new() };
        s.state.photos.iter().filter(|p| !p.2).map(|p| p.0).filter(|b| self.index.get(b).is_some_and(|&i| self.rows[i].flag < 0)).collect()
    }

    /// "Neues Kapitel": in front of the first selected tile, else in front of the last photo of the sequence.
    fn new_chapter_at_selection(&mut self) {
        let shown = self.shown_images();
        let block = self.reorder_block(&shown);
        let at = shown.iter().copied().find(|b| block.contains(b) && self.chapter_can_begin(*b)).or_else(|| shown.iter().rev().copied().find(|b| self.chapter_can_begin(*b)));
        if let Some(image) = at {
            self.begin_chapter_before(image, true);
        }
    }

    /// The grid rolls to a chapter begun from the fach as soon as the list holds it.
    fn follow_new_chapter(&mut self) {
        let Some(id) = self.reorder.panel.jump else { return };
        if !self.sequence_settled() {
            return;
        }
        self.reorder.panel.jump = None;
        self.jump_to_chapter(id);
    }

    /// A miniature of a photo in `rect` on the dark ground (turned as the grid shows it).
    fn paint_mini(&mut self, ui: &egui::Ui, rect: egui::Rect, image: i64) {
        ui.painter().rect_filled(rect, 0.0, lr::IMAGE_BG());
        if let Some(t) = self.texture(image, preview::small()) {
            let quarters = self.turned.quarters(image);
            let s = crate::library_turn::turned_size(t.size_vec2(), quarters);
            let k = (rect.width() / s.x).min(rect.height() / s.y);
            crate::library_turn::paint_image(ui.painter(), t.id(), egui::Rect::from_center_size(rect.center(), s * k), quarters, Color32::WHITE);
        } else if !self.reorder.panel.missing.contains(&image) {
            self.reorder.panel.missing.push(image);
        }
    }

    /// The cards of the fach.
    pub(crate) fn order_cards(&mut self, ui: &mut egui::Ui) {
        if !self.order_available() {
            return;
        }
        self.reorder.panel.trace_now.clear();
        self.follow_new_chapter();
        self.order_chapters_card(ui);
        self.order_aside_card(ui);
        self.order_band_card(ui);
        // test aid: where the rows and fields stand, for real drags with `GRAINEO_INPUT`
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var_os("GRAINEO_REORDER_TRACE").is_some() && self.reorder.panel.trace_now != self.reorder.panel.trace_last {
            for l in &self.reorder.panel.trace_now {
                eprintln!("{l}");
            }
            self.reorder.panel.trace_last = std::mem::take(&mut self.reorder.panel.trace_now);
        }
    }

    /// Remember a control of the fach for the trace (centre in points).
    fn trace_order(&mut self, what: &str, rect: egui::Rect) {
        self.reorder.panel.trace_now.push(format!("order-{what} @{:.0},{:.0}", rect.center().x, rect.center().y));
    }

    fn order_chapters_card(&mut self, ui: &mut egui::Ui) {
        let rows = self.chapter_rows();
        let slim = self.reorder.panel.slim;
        let menu: &[&'static str] = if slim { &["Miniaturen zeigen"] } else { &["Miniaturen ausblenden"] };
        let section = crate::sections::Section::local("order-chapters", "Kapitel").card().action_icon(lr::Icon::Plus, crate::tr("Neues Kapitel")).menu_entries(menu);
        let mut jump = None;
        let mut renamed: Option<(grid_chapter_ui::Edit, String)> = None;
        let mut dissolve = None;
        let mut moved = None;
        let mut into = None;
        let mut drag_slot: Option<usize> = None;
        let response = section.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let h = if slim { ROW_H_SLIM } else { ROW_H };
            let mut rects = Vec::with_capacity(rows.len());
            for row in &rows {
                let width = ui.available_width();
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, h), egui::Sense::click_and_drag());
                rects.push(rect);
                self.trace_order(&format!("chapter {}", row.id), rect);
                let editing = self.reorder.panel.edit.as_ref().is_some_and(|e| e.id == row.id);
                let dragged = self.reorder.panel.drag == Some(row.id);
                let hot = resp.hovered() || resp.context_menu_opened();
                if hot && !dragged {
                    ui.painter().rect_filled(rect, 0.0, lr::gray(0x26));
                }
                let mut x = rect.left() + 4.0;
                if !slim {
                    let thumb = egui::Rect::from_min_size(egui::pos2(x, rect.center().y - THUMB.y / 2.0), THUMB);
                    match row.cover {
                        Some(image) => self.paint_mini(ui, thumb, image),
                        None => {
                            ui.painter().rect_filled(thumb, 0.0, lr::IMAGE_BG());
                        }
                    }
                    x = thumb.right() + 8.0;
                }
                let color = if dragged { lr::TEXT_DIM() } else if hot { lr::TEXT_STRONG() } else { lr::TEXT() };
                let count = ui.painter().layout_no_wrap(row.count.to_string(), egui::TextStyle::Body.resolve(ui.style()), lr::TEXT_DIM());
                let count_x = rect.right() - 6.0 - count.size().x;
                let field = egui::Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(count_x - 6.0, rect.bottom()));
                // a field that was out of sight meanwhile (the fach closed) does not come back: what was typed is kept
                let stale = editing && self.reorder.panel.edit.as_ref().is_some_and(|e| e.stale(ui.ctx()));
                if stale {
                    renamed = self.reorder.panel.edit.take().map(|e| (e, row.title.clone()));
                }
                let editing = editing && !stale;
                if editing {
                    if let Some(mut e) = self.reorder.panel.edit.take() {
                        let field_id = egui::Id::new(("order-chapter-title", row.id));
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(field.shrink2(egui::vec2(0.0, 2.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
                        let r = lr::edit_field(&mut child, egui::TextEdit::singleline(&mut e.text).desired_width(field.width()).id(field_id));
                        match e.step(ui, field_id, &r) {
                            lr::RenameStep::Editing => self.reorder.panel.edit = Some(e),
                            lr::RenameStep::Commit => renamed = Some((e, row.title.clone())),
                            lr::RenameStep::Cancel => {}
                        }
                    }
                } else {
                    let mut job = egui::text::LayoutJob::simple_singleline(row.text.clone(), egui::TextStyle::Body.resolve(ui.style()), color);
                    job.wrap = egui::text::TextWrapping { max_width: field.width(), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                    let g = ui.painter().layout_job(job);
                    ui.painter().galley(egui::pos2(field.left(), rect.center().y - g.size().y / 2.0), g, color);
                    ui.painter().galley(egui::pos2(count_x, rect.center().y - count.size().y / 2.0), count, lr::TEXT_DIM());
                }
                resp.context_menu(|ui| {
                    if lr::menu_item(ui, crate::tr("Umbenennen"), "", true) {
                        self.reorder.panel.edit = Some(grid_chapter_ui::Edit::new(row.id, row.title.clone()));
                        ui.close();
                    }
                    if lr::menu_item(ui, crate::tr("Kapitel auflösen"), "", true) {
                        dissolve = Some(row.id);
                        ui.close();
                    }
                });
                if resp.double_clicked() {
                    self.reorder.panel.edit = Some(grid_chapter_ui::Edit::new(row.id, row.title.clone()));
                } else if resp.clicked() && !editing {
                    jump = Some(row.id);
                }
                if resp.drag_started() && !editing {
                    self.reorder.panel.drag = Some(row.id);
                }
                if let Some(images) = Self::drop_target(ui, &resp, true) {
                    into = Some((images, row.id));
                }
            }
            // a chapter row dragged: the line where it would land, the drop writes. Only over the list (and a little
            // around it); let go anywhere else the drag is given up.
            if let Some(id) = self.reorder.panel.drag {
                let list = rects.iter().fold(egui::Rect::NOTHING, |all, r| all.union(*r)).expand(DROP_MARGIN);
                let pointer = ui.ctx().pointer_latest_pos();
                if pointer.is_some_and(|p| !list.contains(p)) {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::NoDrop);
                }
                if let Some(p) = pointer.filter(|p| list.contains(*p)) {
                    let slot = slot_at(&rects, p.y);
                    drag_slot = Some(slot);
                    let y = if slot == 0 { rects.first().map(|r| r.top()) } else { rects.get(slot - 1).map(|r| r.bottom()) };
                    if let (Some(y), Some(first)) = (y, rects.first()) {
                        let line = [egui::pos2(first.left(), y), egui::pos2(first.right(), y)];
                        ui.painter().line_segment(line, egui::Stroke::new(5.0, Color32::from_black_alpha(150)));
                        ui.painter().line_segment(line, egui::Stroke::new(2.0, lr::gray(0xc8)));
                    }
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    if ui.input(|i| i.pointer.any_released()) {
                        moved = Some(id);
                    }
                }
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.reorder.panel.drag = None;
                    drag_slot = None;
                }
            }
        });
        if let Some((edit, was)) = renamed {
            self.keep_chapter_title(edit, &was);
        }
        if let Some(id) = dissolve {
            self.dissolve_chapter(id);
        }
        if let Some(id) = jump {
            self.jump_to_chapter(id);
        }
        if let (Some(id), Some(slot)) = (moved, drag_slot) {
            self.reorder.panel.drag = None;
            let forward: Vec<i64> = self.sequence().map(|s| s.state.chapters.iter().map(|c| c.id).collect()).unwrap_or_default();
            let before = chapter_drop_target(&forward, id, slot, self.sort_reversed);
            self.move_chapter(id, before);
        } else if moved.is_some() || !ui.input(|i| i.pointer.any_down()) {
            self.reorder.panel.drag = None;
        }
        if let Some((images, chapter)) = into {
            self.place_in_chapter(images, chapter, None);
        }
        if let Some(p) = response.plus {
            self.trace_order("plus", p.rect);
        }
        if response.plus.is_some_and(|p| p.clicked) {
            self.new_chapter_at_selection();
        }
        if response.menu_entry == Some(0) {
            self.reorder.panel.slim = !slim;
        }
    }

    fn order_aside_card(&mut self, ui: &mut egui::Ui) {
        let aside = self.aside_tiles();
        let rejected = self.rejected_images();
        let title = if aside.is_empty() { crate::tr("Beiseite").to_string() } else { format!("{} · {}", crate::tr("Beiseite"), aside.len()) };
        let section = crate::sections::Section::local("order-aside", &title).card();
        let mut back: Vec<i64> = Vec::new();
        let mut set: Option<Vec<i64>> = None;
        let mut dragging: Option<(i64, i64)> = None;
        section.show(ui, |ui| {
            // the field: photos dropped on it are set aside
            let width = ui.available_width();
            let per_row = (((width - 8.0 + GAP) / (ASIDE_THUMB.x + GAP)).floor() as usize).max(1);
            let rows = aside.len().div_ceil(per_row).max(1);
            let height = 8.0 + rows as f32 * (ASIDE_THUMB.y + GAP) - GAP;
            let (field, resp) = ui.allocate_exact_size(egui::vec2(width, height.max(ASIDE_THUMB.y + 8.0)), egui::Sense::hover());
            self.trace_order("aside-field", field);
            ui.painter().rect_filled(field, 0.0, lr::gray(0x18));
            ui.painter().rect_stroke(field, 0.0, egui::Stroke::new(1.0, lr::gray(0x3a)), egui::StrokeKind::Inside);
            if let Some(images) = Self::drop_target(ui, &resp, true) {
                set = Some(images);
            }
            for (k, &image) in aside.iter().enumerate() {
                let (col, row) = (k % per_row, k / per_row);
                let rect = egui::Rect::from_min_size(field.min + egui::vec2(4.0 + col as f32 * (ASIDE_THUMB.x + GAP), 4.0 + row as f32 * (ASIDE_THUMB.y + GAP)), ASIDE_THUMB);
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                self.trace_order(&format!("aside-photo {image}"), rect);
                let r = ui.interact(rect, egui::Id::new(("order-aside", image)), egui::Sense::click_and_drag());
                self.paint_mini(ui, rect, image);
                if r.hovered() {
                    ui.painter().rect_stroke(rect, 0.0, egui::Stroke::new(1.0, lr::gray(0xe0)), egui::StrokeKind::Outside);
                    let name = self.index.get(&image).map(|&i| self.rows[i].name.clone()).unwrap_or_default();
                    lr::hover_tip(ui, &r, &name);
                }
                if r.drag_started() {
                    let file = self.index.get(&image).map_or(0, |&i| self.rows[i].file);
                    r.dnd_set_drag_payload(PhotoDrag { images: vec![image], file });
                    dragging = Some((image, file));
                }
                if r.clicked() {
                    back.push(image);
                }
            }
            ui.add_space(8.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.add_enabled_ui(!aside.is_empty(), |ui| {
                let all = lr::secondary_button_full(ui, None, "Alle zurück");
                self.trace_order("all-back", all.rect);
                if all.clicked() {
                    back = aside.clone();
                }
            });
            ui.add_enabled_ui(!rejected.is_empty(), |ui| {
                if lr::secondary_button_full(ui, None, "Abgelehnte beiseite").clicked() {
                    set = Some(rejected.clone());
                }
            });
        });
        let _ = dragging;
        if let Some(images) = set {
            self.set_aside_images(images, true);
        }
        if !back.is_empty() {
            self.set_aside_images(back, false);
        }
    }

    /// One switch row, no header: a title over a single element would say the same word twice.
    fn order_band_card(&mut self, ui: &mut egui::Ui) {
        crate::sections::card::card(ui, |ui| {
            let mut on = self.story_band;
            if lr::switch_label(ui, &mut on, &crate::tr("Erzählband")).clicked() {
                self.toggle_story_band();
            }
        });
    }
}

/// The marker of a photo set aside in the grid: a small crossed eye at the lower left of the tile.
pub(super) fn paint_aside_mark(painter: &egui::Painter, tile: egui::Rect) {
    let chip = egui::Rect::from_min_size(egui::pos2(tile.left() + 4.0, tile.bottom() - 4.0 - 16.0), egui::vec2(18.0, 16.0));
    painter.rect_filled(chip, 0.0, Color32::from_black_alpha(150));
    lr::paint_icon(painter, chip.shrink(2.0), lr::Icon::EyeSlash, Color32::from_gray(0xe0));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_chapter_row_goes_in_front_of_the_chapter_below_the_line() {
        let forward = [1, 2, 3, 4];
        // line above the first row: in front of the first one
        assert_eq!(chapter_drop_target(&forward, 3, 0, false), Some(1));
        // line between rows 1 and 2 (slot 2): in front of chapter 3 ... the dragged one itself is skipped
        assert_eq!(chapter_drop_target(&forward, 1, 2, false), Some(3));
        // the line below the dragged row = right where it is: in front of the next one
        assert_eq!(chapter_drop_target(&forward, 2, 2, false), Some(3));
        // under the last row: to the end
        assert_eq!(chapter_drop_target(&forward, 2, 4, false), None);
    }

    #[test]
    fn a_turned_list_mirrors_the_target() {
        let forward = [1, 2, 3, 4];
        // shown 4 3 2 1; line above the first row = behind the last chapter of the sequence
        assert_eq!(chapter_drop_target(&forward, 2, 0, true), None);
        // line between the rows 4 and 3 (slot 1), dragging 1: it stands above chapter 3, so in the sequence behind 3 and
        // in front of 4
        assert_eq!(chapter_drop_target(&forward, 1, 1, true), Some(4));
        // line under the last row = in front of the first chapter of the sequence
        assert_eq!(chapter_drop_target(&forward, 3, 4, true), Some(1));
    }

    #[test]
    fn the_slot_is_counted_in_rows_above_the_pointer() {
        let rects: Vec<egui::Rect> = (0..3).map(|k| egui::Rect::from_min_size(egui::pos2(0.0, k as f32 * 30.0), egui::vec2(100.0, 28.0))).collect();
        assert_eq!(slot_at(&rects, -5.0), 0);
        assert_eq!(slot_at(&rects, 20.0), 1);
        assert_eq!(slot_at(&rects, 200.0), 3);
    }
}
