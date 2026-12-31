//! Adding photos to the focus stack or HDR at hand: the "+" beside its frames with the photos shot around it, and the
//! way over the grid (`library_merge_pick.rs`). Both end in [`App::merge_add`], which changes a merged photo, or a series
//! not merged yet, in one step.

use eframe::egui::{self, Rect};

use crate::hdr_ui::SourceRow;
use crate::library_ui::library_merge_pick::Picking;
use crate::merge_back::Back;
use crate::merge_kind::Kind;
use crate::merge_series::Series;
use crate::{lr, App};

/// Photos on either side of the series.
const SIDE: usize = 3;
/// Others from around it.
const NEAR: usize = 6;
/// Photos of its folder shot this long before or after it (seconds).
const AROUND: i64 = 1800;
const TILE: egui::Vec2 = egui::vec2(78.0, 52.0);
const GAP: f32 = 8.0;
/// Between the photos before and those after.
const PARTING: f32 = 17.0;

/// What photos are added to.
#[derive(Clone)]
pub(crate) struct Target {
    pub kind: Kind,
    pub name: String,
    /// image that stands for it
    pub picture: i64,
    /// its frames (of an HDR also those not used now)
    pub files: Vec<i64>,
    /// those that count for what fits
    pub rows: Vec<SourceRow>,
    to: To,
}

#[derive(Clone)]
enum To {
    /// a merged photo (image)
    Merged(i64),
    /// not merged yet
    Open(Box<Series>),
}

impl Target {
    /// The merged photo `m`; `rows`: its frames.
    pub fn merged(m: &crate::library_ui::library_merges::Merge, rows: Vec<SourceRow>) -> Target {
        Target { kind: m.kind, name: m.name.clone(), picture: m.image, files: m.sources.clone(), rows, to: To::Merged(m.image) }
    }
}

struct Offer {
    row: SourceRow,
    /// why it cannot be a frame
    why: Option<String>,
}

/// The open field of "+".
struct Field {
    target: Target,
    before: Vec<Offer>,
    after: Vec<Offer>,
    near: Vec<Offer>,
    /// files clicked
    chosen: Vec<i64>,
}

#[derive(Default)]
pub(crate) struct Adding {
    field: Option<Field>,
    /// frames an HDR gets as soon as it is on screen (image, files)
    due: Option<(i64, Vec<i64>)>,
    /// where the area was entered from, while photos are chosen in the grid
    pub back: Option<Back>,
}

/// The photos around `rows` (in the order they were taken): just before, just after, the others nearest in time.
fn around(rows: &[SourceRow], mut photos: Vec<SourceRow>) -> [Vec<SourceRow>; 3] {
    // (a burst may carry one time for all: then the names tell the order, as in `in_order`)
    fn at(r: &SourceRow) -> ((i64, Option<u32>), &str) {
        (r.moment(), &r.name)
    }
    let (Some(first), Some(last)) = (rows.iter().map(at).min(), rows.iter().map(at).max()) else { return Default::default() };
    crate::hdr_ui::in_order(&mut photos);
    let split = photos.partition_point(|r| at(r) < first);
    let mut rest = photos.split_off(split);
    let before = photos.split_off(photos.len().saturating_sub(SIDE));
    let from = rest.partition_point(|r| at(r) <= last);
    let mut later = rest.split_off(from);
    let farther = later.split_off(later.len().min(SIDE));
    let mut near: Vec<SourceRow> = photos.into_iter().chain(rest).chain(farther).collect();
    let apart = |r: &SourceRow| (first.0 .0 - r.moment().0).max(r.moment().0 - last.0 .0).max(0);
    near.sort_by_key(apart);
    near.truncate(NEAR);
    crate::hdr_ui::in_order(&mut near);
    [before, later, near]
}

impl App {
    /// The stack or series at hand, as photos can be added to it.
    fn merge_add_target(&self) -> Option<Target> {
        if let Some(s) = self.merge_area.series.current().filter(|s| s.open()) {
            return Some(Target { kind: s.kind, name: s.name.clone(), picture: s.image(), files: s.rows.iter().map(|r| r.file).collect(), rows: s.used_rows(), to: To::Open(Box::new(s.clone())) });
        }
        let picture = self.active_photo()?;
        let (kind, name, files, used) = if let Some(b) = self.bracket() {
            (Kind::Hdr, b.info.name.clone(), b.shots.iter().map(|s| s.file).collect::<Vec<_>>(), b.shots.iter().filter(|s| s.used && !s.lost).map(|s| s.file).collect())
        } else {
            let s = self.merge_stack()?;
            (Kind::Focus, s.info.name.clone(), s.info.source_files.clone(), s.info.source_files.clone())
        };
        Some(Target { kind, name, picture, rows: self.lib.hdr_rows_of_files(&used), files, to: To::Merged(picture) })
    }

    /// Why nothing can be added now.
    fn merge_add_locked(&self) -> Option<String> {
        if let Some(b) = self.bracket() {
            return b.frames_locked();
        }
        self.merge_stack().filter(|s| s.locked()).map(|_| crate::tr("Quellfotos fehlen").to_string())
    }

    /// "+" beside the frames, with its field.
    pub(crate) fn merge_add_button(&mut self, ui: &mut egui::Ui) {
        let why = self.merge_add_locked();
        let plus = lr::ghost_icon_button(ui, lr::Icon::Plus, 24.0, 14.0, self.merge_area.adding.field.is_some(), why.is_none());
        lr::hover_tip(ui, &plus, why.as_deref().unwrap_or(crate::tr("Fotos hinzufügen")));
        let popup = egui::Popup::from_toggle_button_response(&plus).align(egui::RectAlign::RIGHT_START).gap(12.0).frame(egui::Frame::popup(ui.style()).inner_margin(14.0)).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        let mut to_grid = false;
        let shown = popup.show(|ui| {
            if self.merge_area.adding.field.is_none() {
                // (looked up once per opening: nothing changes its place under the pointer)
                self.merge_area.adding.field = self.merge_add_target().map(|t| self.merge_add_field(t));
            }
            let Some(mut field) = self.merge_area.adding.field.take() else { return };
            to_grid = self.merge_add_show(ui, &mut field);
            self.merge_area.adding.field = Some(field);
        });
        if to_grid {
            egui::Popup::close_all(ui.ctx());
            if let Some(f) = self.merge_area.adding.field.take() {
                self.merge_pick_begin(f.target, f.chosen);
            }
            return;
        }
        if shown.is_some() {
            return;
        }
        let Some(f) = self.merge_area.adding.field.take().filter(|f| !f.chosen.is_empty()) else { return };
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            return;
        }
        let rows = [f.before, f.after, f.near].into_iter().flatten().map(|o| o.row).filter(|r| f.chosen.contains(&r.file)).collect();
        self.merge_add(f.target, rows);
    }

    fn merge_add_field(&self, target: Target) -> Field {
        let mut photos: Vec<SourceRow> = Vec::new();
        for r in target.rows.first().into_iter().chain(target.rows.last()) {
            for n in self.lib.around(r.image, AROUND).unwrap_or_default() {
                if !target.files.contains(&n.file) && !photos.iter().any(|p| p.file == n.file) && self.lib.pair_raw(n.image).is_none() {
                    photos.push(n);
                }
            }
        }
        let offer = |rows: Vec<SourceRow>| {
            rows.into_iter()
                .map(|row| {
                    let all: Vec<SourceRow> = target.rows.iter().cloned().chain([row.clone()]).collect();
                    Offer { why: crate::hdr_ui::refusal_of(target.kind, &all), row }
                })
                .collect()
        };
        let [before, after, near] = around(&target.rows, photos).map(offer);
        Field { target, before, after, near, chosen: Vec::new() }
    }

    /// Returns whether to go on in the grid.
    fn merge_add_show(&mut self, ui: &mut egui::Ui, f: &mut Field) -> bool {
        let side = SIDE as f32 * TILE.x + (SIDE - 1) as f32 * GAP;
        ui.set_width(2.0 * side + PARTING);
        ui.spacing_mut().item_spacing = egui::vec2(GAP, 6.0);
        let caps = |ui: &mut egui::Ui, text: &str| {
            let g = lr::caps(ui.painter(), crate::tr(text), egui::FontId::proportional(lr::SMALL_SIZE), lr::TEXT_DIM());
            let (r, _) = ui.allocate_exact_size(egui::vec2(side, 16.0), egui::Sense::hover());
            ui.painter().galley(egui::pos2(r.left(), r.center().y - g.size().y / 2.0), g, lr::TEXT_DIM());
        };
        crate::merge_area_panels::heading(ui, "Fotos hinzufügen", "");
        let mut missing = Vec::new();
        let chosen = &mut f.chosen;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (k, (title, offers)) in [("Davor", &f.before), ("Danach", &f.after)].into_iter().enumerate() {
                if k == 1 {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(PARTING, 16.0 + 6.0 + TILE.y + 18.0), egui::Sense::hover());
                    ui.painter().vline(r.center().x, r.y_range(), egui::Stroke::new(1.0, lr::FIELD_STROKE()));
                }
                ui.vertical(|ui| {
                    ui.set_width(side);
                    caps(ui, title);
                    self.merge_add_row(ui, offers, chosen, &mut missing);
                });
            }
        });
        if !f.near.is_empty() {
            caps(ui, "In der Nähe");
            self.merge_add_row(ui, &f.near, chosen, &mut missing);
        }
        ui.add_space(4.0);
        let grid = ui.allocate_ui_with_layout(egui::vec2(2.0 * side + PARTING, 24.0), egui::Layout::right_to_left(egui::Align::Center), |ui| lr::secondary_button(ui, None, "Im Raster wählen …").clicked()).inner;
        self.lib.request_thumbnails(&missing);
        grid
    }

    fn merge_add_row(&mut self, ui: &mut egui::Ui, offers: &[Offer], chosen: &mut Vec<i64>, missing: &mut Vec<i64>) {
        if offers.is_empty() {
            let (r, _) = ui.allocate_exact_size(egui::vec2(TILE.x, TILE.y + 18.0), egui::Sense::hover());
            ui.painter().text(r.left_top() + egui::vec2(0.0, TILE.y / 2.0), egui::Align2::LEFT_CENTER, crate::tr("Keine"), egui::FontId::proportional(lr::UI_SIZE), lr::TEXT_DIM());
            return;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for o in offers {
                let fits = o.why.is_none();
                let on = chosen.contains(&o.row.file);
                let (all, resp) = ui.allocate_exact_size(TILE + egui::vec2(0.0, 18.0), if fits { egui::Sense::click() } else { egui::Sense::hover() });
                let r = Rect::from_min_size(all.min, TILE);
                let tex = self.lib.thumbnail_or_note(o.row.file, missing);
                crate::bracket::thumb(ui.painter(), r, tex.as_ref(), fits);
                if on {
                    ui.painter().rect_stroke(r, 0.0, egui::Stroke::new(2.0, lr::TEXT_STRONG()), egui::StrokeKind::Inside);
                    let tick = Rect::from_min_size(r.right_bottom() - egui::vec2(18.0, 18.0), egui::vec2(16.0, 16.0));
                    paint_tick(ui.painter(), tick);
                } else if fits && resp.hovered() {
                    ui.painter().rect_stroke(r, 0.0, egui::Stroke::new(1.0, lr::TEXT_DIM()), egui::StrokeKind::Inside);
                }
                let font = egui::FontId::proportional(lr::SMALL_SIZE);
                let stem = o.row.name.rsplit_once('.').map_or(o.row.name.as_str(), |(a, _)| a);
                let name = crate::merge_finder::tail_ellipsis(ui.painter(), stem, &font, TILE.x);
                ui.painter().text(egui::pos2(r.left(), all.bottom() - 7.0), egui::Align2::LEFT_CENTER, name, font, if !fits { lr::TEXT_DIM().gamma_multiply(0.5) } else if on { lr::TEXT_STRONG() } else { lr::TEXT_DIM() });
                match &o.why {
                    Some(why) => lr::hover_tip(ui, &resp, &format!("{}\n{why}", o.row.name)),
                    None => lr::hover_tip(ui, &resp, &o.row.name),
                }
                if resp.clicked() {
                    if on { chosen.retain(|f| *f != o.row.file) } else { chosen.push(o.row.file) }
                }
            }
        });
    }

    /// These photos become frames of `target`.
    fn merge_add(&mut self, target: Target, rows: Vec<SourceRow>) {
        let mut all = target.rows.clone();
        all.extend(rows.iter().filter(|r| !target.files.contains(&r.file)).cloned());
        if all.len() == target.rows.len() {
            return;
        }
        if let Some(why) = crate::hdr_ui::refusal_of(target.kind, &all) {
            return crate::hdr_ui::ask_question(crate::hdr_ui::Question::Refused(target.kind, why));
        }
        match target.to {
            To::Merged(image) if target.kind == Kind::Focus => self.lib.add_to_stack(image, rows),
            To::Merged(image) => self.merge_area.adding.due = Some((image, rows.iter().map(|r| r.file).collect())),
            To::Open(s) => {
                let k = self.merge_area.series.add_photos(*s, &rows);
                self.merge_series_show(k);
            }
        }
    }

    /// Frames the HDR on screen is to get now that its tool is ready.
    pub(crate) fn merge_add_due(&mut self, info: &crate::hdr_paint::Info) -> Option<Vec<i64>> {
        if !info.in_step || !info.missing.is_empty() {
            return None;
        }
        let shown = self.active_photo();
        self.merge_area.adding.due.take_if(|d| Some(d.0) == shown).map(|d| d.1)
    }

    /// "Im Raster wählen …": to the photos beside the stack.
    fn merge_pick_begin(&mut self, target: Target, chosen: Vec<i64>) {
        let back = self.merge_area.back.take();
        self.show_photos(false);
        self.merge_area.back = None;
        self.lib.show_folder(target.rows.first().map_or(target.picture, |r| r.image));
        self.merge_pick_start(target, chosen, back);
    }

    fn merge_pick_start(&mut self, target: Target, chosen: Vec<i64>, back: Option<Back>) {
        self.merge_area.adding.back = back;
        let chosen: Vec<i64> = self.lib.hdr_rows_of_files(&chosen).iter().map(|r| r.image).collect();
        self.lib.pick_begin(Picking::new(target), chosen);
    }

    /// "Fotos hinzufügen …" in the menu of a merged photo; what is selected with it is chosen already.
    pub(crate) fn merge_pick_for(&mut self, image: i64) {
        let Some(m) = self.lib.merges.get(image).cloned() else { return };
        let target = Target::merged(&m, self.lib.hdr_rows_of_files(&m.sources));
        let grid = self.in_grid();
        let selected = if grid { self.lib.selected_beside(image) } else { Vec::new() };
        let back = self.merge_back_note();
        if !grid {
            self.show_photos(false);
        }
        self.merge_pick_start(target, selected, Some(back));
    }

    /// The choice in the grid ends: back into the stack, with the photos chosen or as it was.
    pub(crate) fn merge_pick_end(&mut self, take: bool) {
        let Some(p) = self.lib.pick_take() else { return };
        let rows = if take { self.lib.pick_rows(&p) } else { Vec::new() };
        let target = p.target;
        // (as if the area had not been left: the library shows again what it showed, the list names that place)
        if let Some(b) = self.merge_area.adding.back.take() {
            self.lib.return_to(b.place.clone());
            self.merge_area.ahead = Some(b);
        }
        match &target.to {
            To::Merged(image) => self.look_into_merged(*image, None),
            To::Open(s) => {
                if !self.switch_area(crate::area_nav::Area::Merge) {
                    return;
                }
                let k = self.merge_area.series.place_of((**s).clone());
                self.merge_series_show(k);
            }
        }
        if !rows.is_empty() {
            self.merge_add(target, rows);
        }
    }
}

/// A ticked box: this photo is chosen.
pub(crate) fn paint_tick(p: &egui::Painter, r: Rect) {
    p.rect_filled(r, 2.0, lr::BLUE());
    lr::paint_icon(p, r.shrink(2.5), lr::Icon::Check, lr::ON_BLUE());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(file: i64, at: i64) -> SourceRow {
        SourceRow { file, image: file, path: format!("/x/{file}.arw").into(), name: format!("{file}.arw"), format: "ARW".into(), camera: None, time: None, iso: None, aperture: None, focal: None, capture: Some(at), nanos: None, width: None, height: None }
    }

    #[test]
    fn neighbours_stand_beside_the_series_and_the_others_apart() {
        let of = |v: &[i64]| v.iter().map(|t| row(*t, *t)).collect::<Vec<_>>();
        let files = |v: &[SourceRow]| v.iter().map(|r| r.file).collect::<Vec<_>>();
        let [before, after, near] = around(&of(&[50, 52, 54]), of(&[90, 49, 48, 47, 46, 53, 55, 56, 57, 58]));
        assert_eq!((files(&before), files(&after)), (vec![47, 48, 49], vec![55, 56, 57]));
        assert_eq!(files(&near), [46, 53, 58, 90]);
        let [before, after, near] = around(&of(&[50]), Vec::new());
        assert!(before.is_empty() && after.is_empty() && near.is_empty());
        // one time for all
        let burst = |v: &[i64]| v.iter().map(|f| row(*f, 7)).collect::<Vec<_>>();
        let [before, after, near] = around(&burst(&[14, 15]), burst(&[11, 12, 16, 13, 10]));
        assert_eq!((files(&before), files(&after), files(&near)), (vec![11, 12, 13], vec![16], vec![10]));
    }
}
