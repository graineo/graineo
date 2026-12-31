//! Choosing photos in the grid for a focus stack or HDR (`merge_add.rs`): the bar at the foot of the grid says for which,
//! what cannot be a frame stands pale with the reason, and what was chosen stays when another folder is shown.

use std::cell::RefCell;

use super::*;
use crate::hdr_ui::SourceRow;
use crate::merge_add::Target;

const BAR_H: f32 = 52.0;

pub(crate) struct Picking {
    pub target: Target,
    /// photos chosen that the view does not show now
    away: Vec<i64>,
    /// the selection as it was last looked at
    last: Vec<i64>,
    /// and what the view was then
    view: Option<(Source, u64)>,
    /// image → why it does not fit, looked up once
    why: RefCell<HashMap<i64, Option<String>>>,
}

impl Picking {
    pub fn new(target: Target) -> Picking {
        Picking { target, away: Vec::new(), last: Vec::new(), view: None, why: Default::default() }
    }
}

impl LibraryView {
    pub(crate) fn pick_begin(&mut self, p: Picking, chosen: Vec<i64>) {
        self.clear_selection();
        self.picking = Some(Picking { away: chosen, ..p });
    }

    /// The ordinary photos selected together with `image`.
    pub(crate) fn selected_beside(&self, image: i64) -> Vec<i64> {
        let ids = self.selected_ids();
        if !ids.contains(&image) {
            return Vec::new();
        }
        ids.into_iter().filter(|i| *i != image && !self.is_merged_image(*i)).collect()
    }

    /// The choice is over: nothing is selected for it any more.
    pub(crate) fn pick_take(&mut self) -> Option<Picking> {
        let mut p = self.picking.take()?;
        p.away.extend(self.selected_ids());
        self.clear_selection();
        Some(p)
    }

    pub(crate) fn pick_rows(&self, p: &Picking) -> Vec<SourceRow> {
        let fits: Vec<i64> = p.away.iter().copied().filter(|i| self.pick_refused(p, *i).is_none()).collect();
        let mut rows = self.hdr_candidates_of(&fits);
        rows.sort_by_key(|r| r.file);
        rows.dedup_by_key(|r| r.file);
        rows
    }

    /// Why the photo `image` cannot be a frame.
    fn pick_refused(&self, p: &Picking, image: i64) -> Option<String> {
        p.why
            .borrow_mut()
            .entry(image)
            .or_insert_with(|| {
                let Some(row) = self.hdr_candidates_of(&[image]).pop() else { return Some(crate::tr("Dieses Foto kann keine Aufnahme sein.").to_string()) };
                if p.target.files.contains(&row.file) {
                    return Some(if p.target.kind == Kind::Focus { crate::tr("Schon im Fokus-Stapel") } else { crate::tr("Schon im HDR") }.to_string());
                }
                let of = p.target.rows.first()?.clone();
                crate::hdr_ui::mismatch(&[of, row], usize::MAX, p.target.kind)
            })
            .clone()
    }

    /// Over the drawn tile: pale when the photo does not fit.
    pub(super) fn pick_veil(&self, ui: &egui::Ui, rect: egui::Rect, resp: &egui::Response, image: i64) {
        let Some(why) = self.picking.as_ref().and_then(|p| self.pick_refused(p, image)) else { return };
        ui.painter().rect_filled(rect, 0.0, lr::IMAGE_BG().gamma_multiply(0.65));
        if resp.contains_pointer() {
            lr::hover_tip(ui, resp, &why);
        }
    }

    /// The box in the head of a tile, in place of the quick collection's circle: ticked = chosen. True when clicked.
    pub(super) fn pick_box(&self, ui: &egui::Ui, middle: egui::Pos2, image: i64, lit: bool) -> bool {
        let fits = self.picking.as_ref().is_some_and(|p| self.pick_refused(p, image).is_none());
        let resp = ui.interact(egui::Rect::from_center_size(middle, egui::vec2(20.0, 20.0)), egui::Id::unique(("merge-pick-box", image)), egui::Sense::click());
        let chosen = fits && !self.nothing_selected && (self.selection.contains(&image) || self.selection.is_empty() && self.active == Some(image));
        let r = egui::Rect::from_center_size(middle, egui::Vec2::splat(14.0));
        if chosen {
            crate::merge_add::paint_tick(ui.painter(), r);
        } else {
            let c = if resp.hovered() && fits { lr::TEXT_STRONG() } else if lit { lr::TEXT_DIM() } else { lr::DIMMED() };
            ui.painter().rect_stroke(r, 2.0, egui::Stroke::new(1.0, c), egui::StrokeKind::Inside);
        }
        fits && resp.clicked()
    }

    /// Each frame before the grid is drawn: what was chosen elsewhere is kept, and selected again where it is shown.
    pub(super) fn pick_step(&mut self) {
        let Some(mut p) = self.picking.take() else { return };
        let view = (self.source.clone(), self.visible_gen);
        if p.view.as_ref() != Some(&view) {
            let shown: HashSet<i64> = self.visible.iter().map(|&i| self.rows[i].image).collect();
            // (selected but not shown now: the next click would drop it)
            let last = std::mem::take(&mut p.last);
            p.away.extend(last);
            p.away.sort_unstable();
            p.away.dedup();
            let (here, away): (Vec<i64>, Vec<i64>) = p.away.iter().copied().partition(|i| shown.contains(i));
            // (what the new view made active by itself is not chosen)
            match self.active.filter(|a| here.contains(a)).or(here.last().copied()) {
                Some(active) => self.set_selection(active, &here),
                None => self.clear_selection(),
            }
            (p.away, p.view) = (away, Some(view));
        }
        p.last = self.selected_ids().into_iter().collect();
        self.picking = Some(p);
    }

    /// The bar over the foot of the grid `area`.
    pub(super) fn pick_bar(&mut self, ui: &mut egui::Ui, area: egui::Rect, actions: &mut Vec<Action>) {
        let Some(p) = &self.picking else { return };
        let chosen = self.selected_ids();
        let n = chosen.iter().chain(p.away.iter().filter(|i| !chosen.contains(i))).filter(|i| self.pick_refused(p, **i).is_none()).count();
        let (kind, name, frames, picture) = (p.target.kind, p.target.name.clone(), p.target.files.len(), p.target.picture);
        let size = egui::vec2(620.0_f32.min(area.width() - 24.0), BAR_H);
        let r = egui::Rect::from_min_size(egui::pos2((area.center().x - size.x / 2.0).round(), (area.bottom() - size.y - 12.0).round()), size);
        let tex = self.thumbnail_of_image(picture);
        if tex.is_none() {
            self.request_thumbnails(&[picture]);
        }
        egui::Area::new(egui::Id::new("merge-pick-bar")).order(egui::Order::Middle).fixed_pos(r.min).constrain(false).show(ui.ctx(), |ui| {
            ui.set_clip_rect(area);
            // (no click falls through to the tile below)
            ui.interact(r, egui::Id::new("merge-pick-bar-ground"), egui::Sense::click_and_drag());
            let p = ui.painter();
            p.add(ui.visuals().popup_shadow.as_shape(r, lr::RADIUS_INNER));
            p.rect_filled(r, lr::RADIUS_INNER, lr::PANEL_FLOAT().to_opaque());
            p.rect_stroke(r, lr::RADIUS_INNER, egui::Stroke::new(1.0, lr::FIELD_STROKE()), egui::StrokeKind::Inside);
            let th = egui::Rect::from_min_size(r.min + egui::vec2(10.0, 8.0), egui::vec2(54.0, 36.0));
            crate::bracket::thumb(p, th, tex.as_ref(), true);
            let buttons = 90.0 + 8.0 + 150.0;
            let (left, room) = (th.right() + 12.0, r.right() - 10.0 - buttons - 12.0 - th.right() - 12.0);
            let title = match kind {
                Kind::Focus => crate::tr("Zum Fokus-Stapel hinzufügen"),
                Kind::Hdr => crate::tr("Zum HDR hinzufügen"),
            };
            let (font, small) = (egui::FontId::proportional(lr::UI_SIZE), egui::FontId::proportional(lr::SMALL_SIZE));
            p.text(egui::pos2(left, r.top() + 18.0), egui::Align2::LEFT_CENTER, lr::middle_ellipsis_font(p, title, &font, room), font, lr::TEXT_STRONG());
            let count = crate::dialog::count(frames, crate::tr("Aufnahme"), crate::tr("Aufnahmen"));
            p.text(egui::pos2(left, r.top() + 35.0), egui::Align2::LEFT_CENTER, lr::middle_ellipsis_font(p, &format!("{name} · {count}"), &small, room), small, lr::TEXT_DIM());
            let at = egui::Rect::from_min_size(egui::pos2(r.right() - 10.0 - buttons, r.center().y - 12.0), egui::vec2(buttons, 24.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(at).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let cancel = lr::secondary_button_min(ui, None, "Abbrechen", 90.0);
                lr::hover_tip(ui, &cancel, "Esc");
                if cancel.clicked() {
                    actions.push(Action::PickEnd { take: false });
                }
                let text = if n == 0 { crate::tr("Hinzufügen").to_string() } else { crate::trf!("{n} hinzufügen", n = n) };
                if lr::main_button_min(ui, &text, n > 0, 150.0).clicked() && n > 0 {
                    actions.push(Action::PickEnd { take: true });
                }
            });
        });
    }
}
