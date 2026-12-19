//! Sorting the library by a text field of the catalogue (1.9.1, `library::meta_fields`): the part of the sort menus
//! (filter block and filmstrip) below the fixed orders, the small chooser "Weiteres Feld …", the values from the
//! library (`library::text_fields::sort_keys`, never from the files) and the order itself.
//!
//! The menu stays short: the sortable fields of the Info panel's set (in its order, at most [`SET_MAX`]), up to
//! [`RECENT_MAX`] recently used fields not already listed, and "Weiteres Feld …" with a search over every sortable
//! field (the same search as the field chooser). Order: the field's value ignoring case and accents, photos without a
//! value at the end in both directions; a tie by capture time (newest first), then file name.

use std::collections::HashMap;

use library::meta_fields::{self, FieldId};
use library::text_fields::{self, SortKey};

use super::{LibraryView, SortOrder};
use crate::lr;

/// Most fields of the set listed in the menu.
const SET_MAX: usize = 8;
/// Most recently used fields listed besides them.
const RECENT_MAX: usize = 3;
/// `settings.json`: the fields last sorted by, newest first.
const RECENT_KEY: &str = "librarySortFields";

/// The values of one field for the order, as last read from the library.
#[derive(Default)]
pub(super) struct FieldSortCache {
    /// field, generation of the stored texts, values per image
    keys: Option<(FieldId, u64, HashMap<i64, SortKey>)>,
    /// the chooser "Weiteres Feld …" is open: who opened it (menu of the filter block or of the filmstrip) and its search
    picker: Option<(&'static str, String)>,
    /// files still waiting for their texts (asked at most every few seconds)
    pending: Option<(sysdirs::clock::Instant, bool)>,
    /// test hook (`GRAINEO_LIBRARY_TEST` `sortmenu=1`): open the filter block's sort menu once
    pub(super) open_menu: bool,
}

/// The sortable fields, each once.
pub(crate) fn sortable() -> impl Iterator<Item = &'static meta_fields::FieldDef> {
    meta_fields::FIELDS.iter().filter(|d| d.sortable())
}

/// The fields of the menu: those of the Info panel's set, then the recently used ones not listed yet.
pub(crate) fn menu_fields(set: &[FieldId], recent: &[FieldId]) -> (Vec<FieldId>, Vec<FieldId>) {
    let shown: Vec<FieldId> = set.iter().copied().filter(|id| meta_fields::def(*id).sortable()).take(SET_MAX).collect();
    let more: Vec<FieldId> = recent.iter().copied().filter(|id| meta_fields::def(*id).sortable() && !shown.contains(id)).take(RECENT_MAX).collect();
    (shown, more)
}

/// The recently used fields (settings), newest first.
fn recent() -> Vec<FieldId> {
    library::settings::value(RECENT_KEY).as_array().map(|a| a.iter().filter_map(|k| k.as_str()).filter_map(meta_fields::by_key).collect()).unwrap_or_default()
}

/// Remember `id` as the most recently used field.
fn note_recent(id: FieldId) {
    let mut list = recent();
    list.retain(|f| *f != id);
    list.insert(0, id);
    list.truncate(RECENT_MAX + SET_MAX);
    let keys: Vec<&str> = list.iter().map(|f| meta_fields::def(*f).key).collect();
    sysdirs::thread::spawn(move || library::settings::set(RECENT_KEY, serde_json::json!(keys)));
}

impl LibraryView {
    /// Sort by `id` (from a menu, the chooser or a test hook).
    pub(crate) fn sort_by_field(&mut self, id: FieldId) {
        self.sort_order = SortOrder::Field(id);
        self.view_sort_chosen = true;
        self.refilter = true;
        note_recent(id);
    }

    /// The entries of a sort menu below the fixed orders: a rule, the fields of the set and the recent ones, and
    /// "Weiteres Feld …" (opens the chooser of `owner`). Returns: something was chosen (the menu closes).
    pub(crate) fn sort_field_entries(&mut self, ui: &mut egui::Ui, owner: &'static str) -> bool {
        if matches!(self.source, super::Source::Browse(_)) {
            return false;
        }
        let set = crate::info_fields::choice().fields();
        let (shown, more) = menu_fields(&set, &recent());
        let current = match self.sort_shown() {
            SortOrder::Field(id) => Some(id),
            _ => None,
        };
        ui.separator();
        let mut chosen = false;
        for id in shown.iter().chain(&more) {
            let d = meta_fields::def(*id);
            let r = ui.selectable_label(current == Some(*id), crate::tr(d.label));
            lr::hover_tip(ui, &r, &d.tooltip());
            if r.clicked() {
                self.sort_by_field(*id);
                chosen = true;
            }
        }
        // the field sorted by when it is in neither list (chosen through "Weiteres Feld …" long ago)
        if let Some(id) = current.filter(|id| !shown.contains(id) && !more.contains(id)) {
            let _ = ui.selectable_label(true, crate::tr(meta_fields::def(id).label));
        }
        if ui.selectable_label(false, crate::tr("Weiteres Feld …")).clicked() {
            self.field_sort.picker = Some((owner, String::new()));
            chosen = true;
        }
        chosen
    }

    /// Test hook `sortpick=<search>`: the chooser of the filter block open with this search.
    pub(super) fn open_sort_picker(&mut self, search: &str) {
        self.field_sort.picker = Some(("filter-bar", search.to_string()));
    }

    /// Test hook `sortmenu=1`: open the sort menu of the filter block (asked by its drop-down, once).
    pub(crate) fn take_open_sort_menu(&mut self) -> bool {
        std::mem::take(&mut self.field_sort.open_menu)
    }

    /// The chooser "Weiteres Feld …" opened from `owner`'s menu, below `anchor`: a search and the matching fields;
    /// a click sorts at once and closes it, as do Esc and a click outside.
    pub(crate) fn sort_field_picker(&mut self, ctx: &egui::Context, owner: &'static str, anchor: egui::Rect) {
        let Some((who, mut needle)) = self.field_sort.picker.take() else { return };
        if who != owner {
            self.field_sort.picker = Some((who, needle));
            return;
        }
        let mut keep = true;
        let mut pick = None;
        let area = egui::Area::new(egui::Id::new(("sort-field-picker", owner))).order(egui::Order::Foreground).fixed_pos(anchor.left_bottom() + egui::vec2(0.0, 4.0)).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).inner_margin(egui::Margin::same(8)).stroke(egui::Stroke::new(1.0, lr::RULE())).show(ui, |ui| {
                ui.set_width(260.0);
                let r = lr::search_field_h(ui, &mut needle, "sort-field-search", crate::tr("Feld suchen …"), 260.0, 24.0);
                r.request_focus();
                ui.add_space(4.0);
                let n = needle.trim().to_lowercase();
                let hits: Vec<&meta_fields::FieldDef> = sortable().filter(|d| d.matches(&crate::tr(d.label).to_lowercase(), &n)).collect();
                egui::ScrollArea::vertical().id_salt(("sort-field-list", owner)).max_height(260.0).show(ui, |ui| {
                    ui.set_width(250.0);
                    for d in &hits {
                        let r = ui.selectable_label(false, crate::tr(d.label));
                        lr::hover_tip(ui, &r, &d.tooltip());
                        if r.clicked() {
                            pick = Some(d.id);
                        }
                    }
                    if hits.is_empty() {
                        ui.label(egui::RichText::new(crate::tr("Kein Feld gefunden")).color(lr::TEXT_DIM()));
                    }
                });
                // Enter takes the first hit
                if !n.is_empty() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    pick = hits.first().map(|d| d.id);
                }
            });
        });
        // closes on a press outside, not on a click: the release of the click on "Weiteres Feld …" that opened it
        // arrives in the frame it first shows, outside its area (in the menu, which has just closed) – a click
        // outside (`clicked_elsewhere`) closed it again at once (1.9.1). The press of that click came before it existed.
        let pressed_outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p)));
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) || pressed_outside {
            keep = false;
        }
        if let Some(id) = pick {
            self.sort_by_field(id);
            keep = false;
        }
        if keep {
            self.field_sort.picker = Some((who, needle));
        }
    }

    /// Order `v` (indexes into the rows) by the field: values from the library, read again only when a stored text
    /// changed since. `descending` turns the values round; photos without a value stay at the end.
    pub(super) fn order_by_field(&mut self, id: FieldId, v: &mut [usize]) {
        let generation = text_fields::generation();
        let fresh = self.field_sort.keys.as_ref().is_some_and(|(f, g, _)| *f == id && *g == generation);
        if !fresh {
            let keys = self.db.as_ref().and_then(|db| text_fields::sort_keys(&db.conn, id).map_err(|e| crate::log(&format!("sort by field: {e}"))).ok()).unwrap_or_default();
            self.field_sort.keys = Some((id, generation, keys));
        }
        let keys = &self.field_sort.keys.as_ref().expect("filled above").2;
        let rank = self.search_job.capture_rank(&self.rows);
        let rows = &self.rows;
        let descending = self.sort_reversed;
        v.sort_by(|&a, &b| text_fields::cmp_keys(keys.get(&rows[a].image), keys.get(&rows[b].image), descending).then_with(|| rank[a].cmp(&rank[b])));
    }

    /// Group keys of the visible photos sorted by `id` (the jump bar and the dividers): the value of each photo from the
    /// values the order was made from; photos without a value form the last group "—".
    pub(super) fn field_group_keys(&self, id: FieldId) -> Vec<crate::grid_groups::GroupKey> {
        let keys = self.field_sort.keys.as_ref().filter(|(f, ..)| *f == id).map(|(_, _, k)| k);
        self.visible
            .iter()
            .map(|&i| match keys.and_then(|k| k.get(&self.rows[i].image)) {
                Some(k) => crate::grid_groups::value_key(k.folded(), k.text()),
                None => crate::grid_groups::GroupKey::Empty,
            })
            .collect()
    }

    /// While the library still reads the texts of its files and the view is sorted by a field: one line saying the
    /// order is not complete yet (asked from the library every few seconds).
    pub(super) fn field_sort_notice(&mut self, ui: &mut egui::Ui) {
        if !matches!(self.sort_shown(), SortOrder::Field(_)) {
            return;
        }
        let now = sysdirs::clock::Instant::now();
        let stale = self.field_sort.pending.is_none_or(|(t, _)| now.duration_since(t).as_secs() >= 3);
        if stale {
            let p = self.db.as_ref().is_some_and(|db| text_fields::reading_pending(&db.conn));
            self.field_sort.pending = Some((now, p));
        }
        if self.field_sort.pending.is_some_and(|(_, p)| p) {
            ui.add_space(2.0);
            ui.label(egui::RichText::new(crate::tr("Die Bibliothek liest noch die Angaben der Fotos ein – die Sortierung wird vervollständigt.")).size(lr::SMALL_SIZE).color(lr::TEXT_DIM()));
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(3));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_lists_the_set_then_recent_ones() {
        use FieldId as F;
        let set = library::meta_fields::Preset::Iptc.fields();
        let (shown, _) = menu_fields(&set, &[]);
        assert!(shown.len() <= SET_MAX && !shown.is_empty());
        assert!(shown.iter().all(|f| library::meta_fields::def(*f).sortable()));
        assert!(!shown.contains(&F::Description), "several lines: not sortable");
        assert_eq!(shown[0], F::Headline, "in the order of the set");
        assert!(!shown.contains(&F::City), "beyond the first eight of the set");
        let (_, more) = menu_fields(&set, &[F::Headline, F::City, F::CameraSerial, F::Description, F::Software, F::Gps, F::Country]);
        assert_eq!(more, vec![F::City, F::CameraSerial, F::Software], "recent ones not listed above, at most three, sortable only");
        // the short default set: only what it has (the title), no endless list
        let (shown, _) = menu_fields(&library::meta_fields::Preset::Compact.fields(), &[]);
        assert_eq!(shown, vec![F::Title, F::Copyright]);
    }
}

impl LibraryView {
    /// The filmstrip's field above the funnel: a drop-down "Nach Feld" with the same entries as the filter block's
    /// menu, and its chooser.
    pub(crate) fn strip_sort_fields(&mut self, ui: &mut egui::Ui, height: f32) {
        if matches!(self.source, super::Source::Browse(_)) {
            return;
        }
        let current = match self.sort_shown() {
            SortOrder::Field(id) => crate::tr(meta_fields::def(id).label).to_string(),
            _ => crate::tr("Textfeld …").to_string(),
        };
        let mut rect = egui::Rect::NOTHING;
        ui.horizontal(|ui| {
            lr::field_label(ui, "Nach Feld");
            ui.spacing_mut().interact_size.y = height;
            let c = lr::combo("strip-sort-field").selected_text(current).width(180.0).height(640.0).show_ui(ui, |ui| {
                ui.set_min_width(180.0);
                if self.sort_field_entries(ui, "strip") {
                    ui.close();
                }
            });
            rect = c.response.rect;
        });
        self.sort_field_picker(ui.ctx(), "strip", rect);
    }
}
