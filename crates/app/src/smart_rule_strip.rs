//! The rule of a smart collection where one looks at it: in words above the photos of the one shown, with the button to
//! change it, and as a card over its name in the list. Submodule of `library_ui`.

use eframe::egui;
use library::rule_rows::Rule;

use super::{smart_rule_words as words, LibraryView, Source};
use crate::lr::{self, Icon};

const CHIP_H: f32 = 24.0;
const GAP: f32 = 5.0;
/// Lines of conditions; the rest stands behind "+2".
const LINES: usize = 3;

/// A piece of the strip: a condition, or the word that joins two.
struct Piece {
    galley: std::sync::Arc<egui::Galley>,
    chip: bool,
    at: egui::Pos2,
    size: egui::Vec2,
}

/// The conditions as pieces of one line each, placed from the top left of an area `width` wide. Returns the pieces, how
/// many conditions are left out, and the lines.
fn place(painter: &egui::Painter, rule: &Rule, width: f32) -> (Vec<Piece>, usize, usize) {
    let font = egui::FontId::proportional(lr::UI_SIZE);
    let or = format!(" {} ", crate::tr("oder"));
    let join = if rule.any { crate::tr("oder") } else { crate::tr("und") };
    let parts = words::parts(rule);
    let more = |n: usize| painter.layout_no_wrap(format!("+{n}"), font.clone(), lr::TEXT_STRONG());
    let (mut out, mut x, mut line): (Vec<Piece>, f32, usize) = (Vec::new(), 0.0, 0);
    let all = parts.len();
    for (i, part) in parts.into_iter().enumerate() {
        let mut job = egui::text::LayoutJob::default();
        let mut add = |t: &str, c| job.append(t, 0.0, egui::TextFormat { font_id: font.clone(), color: c, ..Default::default() });
        for (k, (head, value)) in part.iter().enumerate() {
            if k > 0 {
                add(&or, lr::TEXT_DIM());
            }
            if !head.is_empty() {
                add(&format!("{head} "), lr::TEXT_DIM());
            }
            add(value, lr::TEXT_STRONG());
        }
        job.wrap = egui::text::TextWrapping { max_width: (width - 16.0).max(20.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let galley = painter.layout_job(job);
        let word = (i > 0).then(|| painter.layout_no_wrap(join.to_string(), font.clone(), lr::TEXT_DIM()));
        let word_w = word.as_ref().map_or(0.0, |w| w.size().x + GAP);
        let w = galley.size().x + 16.0;
        // the last line keeps room for "+3"
        let tail = if line + 1 == LINES && i + 1 < all { more(all - i - 1).size().x + 16.0 + GAP } else { 0.0 };
        if x > 0.0 && x + word_w + w + tail > width {
            if line + 1 == LINES {
                let g = more(all - i);
                let size = egui::vec2(g.size().x + 16.0, CHIP_H);
                out.push(Piece { galley: g, chip: true, at: egui::pos2(x.min(width - size.x).max(0.0), line as f32 * (CHIP_H + 4.0)), size });
                return (out, all - i, line + 1);
            }
            line += 1;
            x = 0.0;
        }
        let y = line as f32 * (CHIP_H + 4.0);
        if let Some(word) = word {
            let size = egui::vec2(word.size().x, CHIP_H);
            out.push(Piece { galley: word, chip: false, at: egui::pos2(x, y), size });
            x += word_w;
        }
        let w = w.min(width - x);
        out.push(Piece { galley, chip: true, at: egui::pos2(x, y), size: egui::vec2(w, CHIP_H) });
        x += w + GAP;
    }
    (out, 0, line + 1)
}

/// Name and rule of a smart collection over its row in the list.
pub(super) fn card(ui: &egui::Ui, resp: &egui::Response, c: &library::db::Collection) {
    if !resp.hovered() && !resp.contains_pointer() {
        // (the tooltip forgets its start only when it is asked)
        lr::hover_tip(ui, resp, " ");
        return;
    }
    let rule = match &c.search {
        Some(r) => words::lines(&Rule::read(r)),
        None => crate::tr("Regel aus Lightroom nicht übersetzt").to_string(),
    };
    lr::hover_tip(ui, resp, &format!("{}\n{rule}", c.name));
}

impl LibraryView {
    /// The strip between the filters and the photos, whenever a smart collection is shown.
    pub(super) fn smart_rule_strip(&mut self, ui: &mut egui::Ui) {
        let Source::Smart(id) = self.source else { return };
        let Some(c) = self.collections.iter().find(|c| c.id == id && !c.duplicates).cloned() else { return };
        let mut edit = false;
        lr::surface(egui::Margin { bottom: lr::GAP_I, ..Default::default() }, egui::Margin::symmetric(8, 6)).show(ui, |ui| {
            let width = ui.available_width();
            let caption = "Bearbeiten …";
            let caption_w = ui.painter().layout_no_wrap(crate::tr(caption).to_string(), egui::TextStyle::Button.resolve(ui.style()), lr::TEXT()).size().x + 20.0;
            let captioned = width > 480.0;
            let button_w = if captioned { caption_w } else { 32.0 };
            let room = (width - 20.0 - 12.0 - button_w).max(60.0);
            let rule = c.search.as_deref().map(Rule::read);
            let (pieces, left_out, lines) = rule.as_ref().map_or((Vec::new(), 0, 1), |r| place(ui.painter(), r, room));
            let (rect, _) = ui.allocate_exact_size(egui::vec2(width, lines as f32 * (CHIP_H + 4.0) - 4.0), egui::Sense::hover());
            ui.painter().text(egui::pos2(rect.left(), rect.top() + CHIP_H / 2.0), egui::Align2::LEFT_CENTER, "⚙", egui::FontId::proportional(14.0), lr::TEXT_DIM());
            let origin = rect.left_top() + egui::vec2(20.0, 0.0);
            if rule.is_none() {
                ui.painter().text(origin + egui::vec2(0.0, CHIP_H / 2.0), egui::Align2::LEFT_CENTER, crate::tr("Regel aus Lightroom nicht übersetzt"), egui::FontId::proportional(lr::UI_SIZE), lr::TEXT_DIM());
            }
            let mut cut = left_out > 0;
            for p in pieces {
                let r = egui::Rect::from_min_size(origin + p.at.to_vec2(), p.size);
                if p.chip {
                    ui.painter().rect_filled(r, lr::RADIUS_INNER, lr::WINDOW());
                }
                cut |= p.galley.elided;
                let x = if p.chip { r.left() + 8.0 } else { r.left() };
                ui.painter().with_clip_rect(ui.clip_rect().intersect(r)).galley(egui::pos2(x, r.center().y - p.galley.size().y / 2.0), p.galley, lr::TEXT());
            }
            if let Some(rule) = rule.as_ref().filter(|_| cut) {
                // not all of it fits: the whole rule over the strip
                let over = ui.interact(egui::Rect::from_min_size(origin, egui::vec2(room, rect.height())), ui.scope_id().with("smart-rule-strip"), egui::Sense::hover());
                lr::hover_tip(ui, &over, &words::lines(rule));
            }
            let at = egui::Rect::from_min_size(egui::pos2(rect.right() - button_w, rect.top()), egui::vec2(button_w, CHIP_H));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(at).layout(egui::Layout::left_to_right(egui::Align::Center)));
            let resp = lr::secondary_button_sized(&mut child, (!captioned).then_some(Icon::Pencil), if captioned { caption } else { "" }, button_w, CHIP_H);
            lr::hover_tip(ui, &resp, crate::tr("Regel bearbeiten"));
            edit = resp.clicked();
        });
        if edit {
            self.edit_smart_rule(id);
        }
    }
}
