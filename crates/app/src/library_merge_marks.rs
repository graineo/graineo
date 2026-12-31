//! What a photo says about merging: on its tile the badge of a merged photo and the mark of a frame, in the Info panel
//! the section "Teil von". One click opens the merged photo; it selects nothing. Who belongs to whom comes from
//! `library_merges.rs`, looked up in memory.

use super::*;
use crate::merge_series::{stand_of, Stand};

/// Which merged photo to open, at the frame made of which file.
pub(super) type Open = (i64, Option<i64>);

/// Under this width of the photo a tile has only room for one of its badges below.
const NARROW: f32 = 76.0;

impl LibraryView {
    /// The badge or mark at the bottom left of the photo `r` on its tile; a click returns what to open. `beside`: width
    /// of the RAW+JPEG badge that stands there already.
    pub(super) fn merge_mark(&self, ui: &egui::Ui, r: egui::Rect, z: &Row, beside: f32) -> Option<Open> {
        if z.status as i64 == library::merge::STATUS_VIRTUAL {
            return self.merged_badge(ui, r, z);
        }
        let of = self.merges_of(self.pair_raw(z.image).unwrap_or(z.image));
        if of.is_empty() || r.width() < NARROW && self.series.marks.contains_key(&z.image) {
            return None;
        }
        let p = ui.painter();
        let number = (of.len() > 1).then(|| p.layout_no_wrap(of.len().to_string(), egui::FontId::proportional(10.0), lr::TEXT_STRONG()));
        let w = 18.0 + number.as_ref().map_or(0.0, |g| (g.size().x + 5.0).round());
        let at = egui::Rect::from_min_size(r.left_bottom() + egui::vec2(4.0 + beside, -20.0), egui::vec2(w, 16.0));
        let resp = ui.interact(at, egui::Id::unique(("merge-mark", z.image)), egui::Sense::click());
        p.rect_filled(at, 2.0, if resp.hovered() { lr::HOVER_FILL() } else { lr::PANEL_FLOAT() });
        if resp.hovered() {
            p.rect_stroke(at, 2.0, egui::Stroke::new(1.0, lr::FIELD_STROKE()), egui::StrokeKind::Outside);
        }
        lr::paint_icon(p, egui::Rect::from_center_size(egui::pos2(at.left() + 9.0, at.center().y), egui::vec2(11.0, 11.0)), lr::Icon::Stack, lr::TEXT_STRONG());
        if let Some(g) = number {
            p.galley(egui::pos2(at.left() + 18.0, at.center().y - g.size().y / 2.0), g, lr::TEXT_STRONG());
        }
        lr::hover_tip(ui, &resp, &part_of_text(&of));
        let to = |image: i64| (image, Some(self.frame_file(image, z)));
        if let [one] = of[..] {
            return resp.clicked().then(|| to(one.image));
        }
        let mut chosen = None;
        egui::Popup::menu(&resp).show(|ui| {
            for m in &of {
                if lr::menu_item(ui, &m.name, "", true) {
                    chosen = Some(to(m.image));
                }
            }
        });
        chosen
    }

    /// "FOKUS", "HDR 45 %"; a dot when a photo it is made of is not there.
    fn merged_badge(&self, ui: &egui::Ui, r: egui::Rect, z: &Row) -> Option<Open> {
        let kind = Kind::of_name(&z.name);
        let text = match stand_of(z.file) {
            Stand::Running(f) => format!("{} {} %", kind.mark(), (f * 100.0).floor() as u32),
            _ => kind.mark().to_string(),
        };
        let m = self.merges.get(z.image);
        let missing = m.map_or(0, |m| m.missing);
        let p = ui.painter();
        let g = p.layout_no_wrap(text, egui::FontId::proportional(10.0), lr::TEXT_STRONG());
        let dot = if missing > 0 { 9.0 } else { 0.0 };
        let at = egui::Rect::from_min_size(r.left_bottom() + egui::vec2(4.0, -20.0), egui::vec2((g.size().x + 10.0 + dot).round(), 16.0));
        let resp = ui.interact(at, egui::Id::unique(("merge-mark", z.image)), egui::Sense::click());
        p.rect_filled(at, 2.0, if resp.hovered() { lr::HOVER_FILL() } else { lr::PANEL_FLOAT() });
        if resp.hovered() {
            p.rect_stroke(at, 2.0, egui::Stroke::new(1.0, lr::FIELD_STROKE()), egui::StrokeKind::Outside);
        }
        if missing > 0 {
            p.circle_filled(egui::pos2(at.right() - 8.0, at.center().y), 2.5, lr::STATE_WARN());
        }
        p.galley(egui::pos2(at.left() + 5.0, at.center().y - g.size().y / 2.0), g, lr::TEXT_STRONG());
        let mut tip = kind.open().to_string();
        if let Some(m) = m {
            tip = format!("{tip}\n{}", frames_text(m.frames()));
        }
        if missing > 0 {
            tip = format!("{tip}\n{}", missing_text(missing));
        }
        lr::hover_tip(ui, &resp, &tip);
        // (the original stands for its virtual copies)
        resp.clicked().then(|| (m.map_or_else(|| self.image_of_file(z.file).unwrap_or(z.image), |m| m.image), None))
    }

    /// Is there anything to say in "Teil von"?
    pub(super) fn has_part_of(&self, z: &Row) -> bool {
        self.merges.get(z.image).is_some() || !self.merges_of(z.image).is_empty()
    }

    /// Section "Teil von" of the Info panel: the merged photos this one is a frame of; for a merged photo what it is.
    pub(super) fn part_of_section(&mut self, ui: &mut egui::Ui, z: &Row, actions: &mut Vec<Action>) {
        let own = self.merges.get(z.image).cloned();
        let list: Vec<library_merges::Merge> = match &own {
            Some(m) => vec![m.clone()],
            None => self.merges_of(z.image).into_iter().cloned().collect(),
        };
        let mut open = None;
        Section::new(if own.is_some() { "Zusammengefügt" } else { "Teil von" }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let mut pictures = Vec::new();
            for m in &list {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(lr::visible_width(ui), 44.0), egui::Sense::click());
                let p = ui.painter();
                if resp.hovered() {
                    p.rect_filled(rect, lr::RADIUS_INNER, lr::HOVER_FILL());
                }
                let th = egui::Rect::from_min_size(egui::pos2(rect.left() + 4.0, rect.center().y - 14.0), egui::vec2(42.0, 28.0));
                p.rect_filled(th, 0.0, lr::gray(0x0c));
                match self.texture(m.image, preview::small()) {
                    Some(t) => {
                        ui.painter().image(t.id(), th, crate::merge_area_panels::filling(&t, th), Color32::WHITE);
                    }
                    None => pictures.push(m.image),
                }
                let p = ui.painter();
                lr::paint_icon(p, egui::Rect::from_center_size(egui::pos2(rect.right() - 11.0, rect.center().y), egui::vec2(12.0, 12.0)), lr::Icon::CaretRight, lr::TEXT_DIM());
                let (left, room) = (th.right() + 8.0, rect.right() - 24.0 - th.right() - 8.0);
                let font = egui::FontId::proportional(lr::UI_SIZE);
                let small = egui::FontId::proportional(lr::SMALL_SIZE);
                let name = crate::merge_finder::tail_ellipsis(p, &m.name, &font, room);
                if name != m.name {
                    lr::hover_tip(ui, &resp, &m.name);
                }
                p.text(egui::pos2(left, rect.top() + 14.0), egui::Align2::LEFT_CENTER, name, font, lr::TEXT_STRONG());
                let (state, warn) = match stand_of(m.file) {
                    _ if m.missing > 0 => (missing_text(m.missing), true),
                    Stand::Running(f) => (format!("{} %", (f * 100.0).floor() as u32), false),
                    Stand::Waiting => (crate::tr("wartet").to_string(), false),
                    _ => (frames_text(m.frames()), false),
                };
                let second = lr::middle_ellipsis_font(p, &format!("{} · {state}", m.kind.name()), &small, room);
                p.text(egui::pos2(left, rect.top() + 31.0), egui::Align2::LEFT_CENTER, second, small, if warn { lr::STATE_WARN() } else { lr::TEXT_DIM() });
                if resp.clicked() {
                    open = Some(m.image);
                }
            }
            self.request_thumbnails(&pictures);
        });
        if let Some(image) = open {
            actions.push(Action::OpenMerged { image, frame: own.is_none().then(|| self.frame_file(image, z)) });
        }
    }
}

fn frames_text(n: usize) -> String {
    crate::dialog::count(n, crate::tr("Aufnahme"), crate::tr("Aufnahmen"))
}

fn missing_text(n: usize) -> String {
    if n == 1 { crate::tr("Aufnahme fehlt").to_string() } else { crate::trf!("{n} Aufnahmen fehlen", n = n) }
}

/// "In AWP04925-Focus", "In 2 Fokus-Stapeln"
fn part_of_text(of: &[&library_merges::Merge]) -> String {
    match of {
        [one] => crate::trf!("In „{a}“", a = one.name),
        all if all.iter().all(|m| m.kind == Kind::Focus) => crate::trf!("In {n} Fokus-Stapeln", n = all.len()),
        all if all.iter().all(|m| m.kind == Kind::Hdr) => crate::trf!("In {n} HDR-Fotos", n = all.len()),
        all => crate::trf!("In {n} zusammengefügten Fotos", n = all.len()),
    }
}
