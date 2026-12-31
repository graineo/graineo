//! Placeholder editor, shared by the import subfolders, the names of an import or a batch rename and the export file name / folder (concept import/export,
//! section 7). Shown as a sheet by its window (steps 4 and 6); this module only draws it into a given `Ui`.
//!
//! - the pattern as one field: typed text in frameless text edits (cursor, selection, copy and input methods work as
//!   in every field), placeholders as tinted marks ([`lr::token`]) between them. ⌫ at the start of a text removes the
//!   mark before it, ←/→ at the edge of a text jump over a mark. A click on a mark opens its menu ("Ersetzen durch …",
//!   digits of a number, "Entfernen"); no dragging.
//! - a searchable palette, grouped, each entry with its value at the first photo; a click inserts at the cursor.
//! - the result at up to three photos, then the check line ([`pattern::check`]).
//! - "Als Text bearbeiten": the stored format as one plain field, as a way out (e.g. an input method the mark field
//!   cannot take).
//!
//! The stored format stays the pattern text (`{YYYY}/{YYYY}-{MM}-{DD}`, `{name}_{n:3}`); the logic is in [`pattern`].

pub mod pattern;

use crate::lr;
use pattern::{Issue, Kind, Pattern, Sample};

/// What the user asked for this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// keep editing
    Open,
    /// "Fertig": the stored pattern
    Done(String),
}

/// State of one open editor (owned by the sheet that shows it).
pub struct TokenEditor {
    kind: Kind,
    id: egui::Id,
    pattern: Pattern,
    /// the pattern a reset goes back to (the template's)
    template: String,
    /// plain text mode and its text
    as_text: Option<String>,
    search: String,
    /// where an inserted mark goes: (text index, character)
    caret: (usize, usize),
    /// focus wanted in the next frame: (text index, character)
    focus: Option<(usize, usize)>,
}

impl TokenEditor {
    /// An editor for `stored`; `template` is what "Zurücksetzen" restores. `salt` keeps several editors apart.
    pub fn new(kind: Kind, salt: &str, stored: &str, template: &str) -> TokenEditor {
        let pattern = Pattern::parse(kind, stored);
        let caret = (pattern.texts.len() - 1, pattern.texts.last().map(|t| t.chars().count()).unwrap_or(0));
        TokenEditor { kind, id: egui::Id::unique(("token-editor", salt)), pattern, template: template.to_string(), as_text: None, search: String::new(), caret, focus: None }
    }

    /// The pattern as stored.
    pub fn stored(&self) -> String {
        self.as_text.clone().unwrap_or_else(|| self.pattern.join())
    }

    /// Insert the mark `code` at the cursor.
    pub fn insert(&mut self, code: &str) {
        if let Some(t) = &mut self.as_text {
            t.push_str(code);
            return;
        }
        let (t, c) = self.caret;
        let at = self.pattern.insert(t, c, code);
        self.caret = at;
        self.focus = Some(at);
    }

    /// Draw the editor over the available width. `samples`: photos of the source (first, last and an unusual one
    /// are shown); `ext`: the ending shown behind export names, with its dot (".jpg", "_linear.tif").
    pub fn show(&mut self, ui: &mut egui::Ui, samples: &[Sample], ext: Option<&str>) -> Outcome {
        self.show_numbered(ui, samples, ext, &[])
    }

    /// Like [`TokenEditor::show`]; `numbers`: the running number of each sample (missing: its place in `samples`).
    pub fn show_numbered(&mut self, ui: &mut egui::Ui, samples: &[Sample], ext: Option<&str>, numbers: &[u32]) -> Outcome {
        let w = ui.available_width();
        ui.spacing_mut().item_spacing.y = 6.0;
        if self.as_text.is_some() {
            self.text_field(ui, w);
        } else {
            self.mark_field(ui, w);
        }
        ui.add_space(2.0);
        self.palette(ui, w, samples.first());
        let stored = self.stored();
        let head = ui.allocate_exact_size(egui::vec2(w, 16.0), egui::Sense::hover()).0;
        lr::subheading_paint_ex(ui.painter(), head, &crate::tr("Ergebnis").to_uppercase(), lr::SUBHEAD_LABEL(), true);
        for (i, (s, why)) in pattern::examples(self.kind, &stored, samples).into_iter().enumerate() {
            let at = samples.iter().position(|x| std::ptr::eq(x, s)).unwrap_or(i);
            let number = numbers.get(at).copied().unwrap_or(at as u32 + 1);
            let parts = self.result_parts(&stored, s, number, ext);
            lr::path_preview(ui, &parts, w);
            if let Some(why) = why {
                ui.label(egui::RichText::new(format!("⚠ {} – {}", s.file, crate::tr(why))).small().color(lr::STATE_WARN()));
            }
        }
        let issues = pattern::check(self.kind, &stored, samples);
        for issue in &issues {
            let (text, warn) = issue_text(issue);
            ui.label(egui::RichText::new(text).small().color(if warn { lr::STATE_WARN() } else { lr::TEXT_DIM() }));
        }
        self.footer(ui, w, issues.iter().any(Issue::blocks))
    }

    /// The result of one photo as a path: generated parts strong, fixed parts dim.
    fn result_parts(&self, stored: &str, s: &Sample, number: u32, ext: Option<&str>) -> Vec<lr::PathPart> {
        let r = pattern::resolve(self.kind, stored, s, number);
        match self.kind {
            Kind::ImportFolder => match r.strip_suffix(&s.file) {
                Some(folder) => vec![lr::PathPart::fixed("…/"), lr::PathPart::generated(folder), lr::PathPart::fixed(s.file.clone())],
                None => vec![lr::PathPart::fixed(r)],
            },
            Kind::PhotoName => vec![lr::PathPart::generated(r), lr::PathPart::fixed(library::stem_index::split(&s.file).1)],
            Kind::Watermark => vec![lr::PathPart::generated(r)],
            Kind::ExportName => {
                let mut v = vec![lr::PathPart::generated(r)];
                if let Some(e) = ext {
                    v.push(lr::PathPart::fixed(e.to_string()));
                }
                v
            }
            Kind::ExportFolder => vec![lr::PathPart::fixed("…/"), lr::PathPart::generated(r), lr::PathPart::fixed("/")],
        }
    }

    /// The plain text field of "Als Text bearbeiten".
    fn text_field(&mut self, ui: &mut egui::Ui, w: f32) {
        let Some(text) = &mut self.as_text else { return };
        let edit = egui::TextEdit::singleline(text).id(self.id.with("plain")).font(egui::FontId::monospace(11.0)).desired_width(w - 8.0);
        lr::text_field(ui, edit);
    }

    /// The field with marks.
    fn mark_field(&mut self, ui: &mut egui::Ui, w: f32) {
        let frame = egui::Frame::NONE.fill(lr::FIELD_FILL()).stroke(egui::Stroke::new(1.0, lr::FIELD_STROKE())).inner_margin(egui::Margin::symmetric(5, 4)).corner_radius(lr::RADIUS_INNER);
        let font = lr::token_font();
        let mut action: Option<Action> = None;
        frame.show(ui, |ui| {
            ui.set_width(w - 12.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(2.0, 3.0);
                let last = self.pattern.texts.len() - 1;
                for i in 0..=last {
                    let id = self.id.with(("text", i));
                    let len = self.pattern.texts[i].chars().count();
                    if let Some((t, at)) = self.focus.filter(|f| f.0 == i) {
                        let _ = t;
                        let mut st = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                        st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(at.min(len)))));
                        st.store(ui.ctx(), id);
                        ui.memory_mut(|m| m.request_focus(id));
                        self.focus = None;
                    }
                    // keys at the edge of a text, before the text edit sees them
                    if ui.memory(|m| m.has_focus(id)) && action.is_none() {
                        let cur = egui::TextEdit::load_state(ui.ctx(), id).and_then(|s| s.cursor.char_range());
                        let at = cur.filter(|r| r.is_empty()).map(|r| r.primary.index.0);
                        let key = |ui: &mut egui::Ui, k: egui::Key| ui.input_mut(|inp| inp.consume_key(egui::Modifiers::NONE, k));
                        if at == Some(0) && i > 0 && key(ui, egui::Key::Backspace) {
                            action = Some(Action::Remove(i - 1));
                        } else if at == Some(0) && i > 0 && key(ui, egui::Key::ArrowLeft) {
                            action = Some(Action::Focus(i - 1, self.pattern.texts[i - 1].chars().count()));
                        } else if at == Some(len) && i < last && key(ui, egui::Key::ArrowRight) {
                            action = Some(Action::Focus(i + 1, 0));
                        } else if at == Some(len) && i < last && key(ui, egui::Key::Delete) {
                            action = Some(Action::Remove(i));
                        }
                    }
                    let tw = ui.painter().layout_no_wrap(self.pattern.texts[i].clone(), font.clone(), lr::TEXT()).size().x;
                    let width = tw + if i == last { 8.0 } else { 4.0 };
                    let r = ui.add(egui::TextEdit::singleline(&mut self.pattern.texts[i]).id(id).frame(egui::Frame::NONE).font(font.clone()).text_color(lr::TEXT_STRONG()).desired_width(width).margin(egui::Margin::ZERO));
                    if r.has_focus() {
                        let c = egui::TextEdit::load_state(ui.ctx(), id).and_then(|s| s.cursor.char_range()).map(|r| r.primary.index.0).unwrap_or(len);
                        self.caret = (i, c);
                    }
                    if i < last {
                        let code = self.pattern.marks[i].clone();
                        let (label, group) = pattern::describe(self.kind, &code);
                        let menu_id = self.id.with(("menu", i));
                        let open = egui::Popup::is_id_open(ui.ctx(), menu_id);
                        let resp = lr::token(ui, label, group, open);
                        lr::hover_tip(ui, &resp, &code);
                        if resp.has_focus() && ui.input_mut(|inp| inp.consume_key(egui::Modifiers::NONE, egui::Key::Backspace) || inp.consume_key(egui::Modifiers::NONE, egui::Key::Delete)) {
                            action = Some(Action::Remove(i));
                        }
                        egui::Popup::menu(&resp).id(menu_id).show(|ui| {
                            if let Some(a) = self.mark_menu(ui, i, &code) {
                                action = Some(a);
                            }
                        });
                    }
                }
            });
        });
        match action {
            Some(Action::Remove(i)) => {
                let at = self.pattern.remove(i);
                self.caret = at;
                self.focus = Some(at);
            }
            Some(Action::Replace(i, code)) => self.pattern.replace(i, &code),
            Some(Action::Focus(t, c)) => self.focus = Some((t, c)),
            None => {}
        }
    }

    /// Menu of mark `i`.
    fn mark_menu(&self, ui: &mut egui::Ui, i: usize, code: &str) -> Option<Action> {
        let mut out = None;
        if let Some(digits) = pattern::number_digits(code) {
            ui.label(egui::RichText::new(crate::tr("Stellen").to_uppercase()).small().color(lr::SUBHEAD_LABEL()));
            for d in 1..=5 {
                let example = format!("{:0d$}", 1, d = d);
                if lr::menu_item_check(ui, &example, d == digits) {
                    out = Some(Action::Replace(i, pattern::with_digits(d)));
                    ui.close();
                }
            }
        } else {
            let alts = pattern::alternatives(self.kind, code);
            if !alts.is_empty() {
                ui.label(egui::RichText::new(crate::tr("Ersetzen durch").to_uppercase()).small().color(lr::SUBHEAD_LABEL()));
                for p in alts {
                    if lr::menu_item(ui, crate::tr(p.label), "", true) {
                        out = Some(Action::Replace(i, p.code.to_string()));
                    }
                }
            }
        }
        ui.separator();
        if lr::menu_item(ui, crate::tr("Entfernen"), "⌫", true) {
            out = Some(Action::Remove(i));
        }
        out
    }

    /// Search field and the grouped placeholders with their value at the first photo.
    fn palette(&mut self, ui: &mut egui::Ui, w: f32, first: Option<&Sample>) {
        lr::search_field(ui, &mut self.search, &format!("token-search-{:?}", self.id), crate::tr("Platzhalter suchen"), w);
        let q = self.search.trim().to_lowercase();
        let mut chosen = None;
        for group in lr::TokenGroup::ALL {
            let entries: Vec<_> = pattern::catalog(self.kind).iter().filter(|p| p.group == group).filter(|p| !pattern::is_chapter_placeholder(p.code) || pattern::chapters_offered()).filter(|p| q.is_empty() || crate::tr(p.label).to_lowercase().contains(&q) || p.code.to_lowercase().contains(&q)).collect();
            if entries.is_empty() {
                continue;
            }
            ui.label(egui::RichText::new(crate::tr(group.title()).to_uppercase()).small().color(lr::SUBHEAD_LABEL()));
            ui.horizontal_wrapped(|ui| {
                ui.set_max_width(w);
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 4.0);
                for p in entries {
                    let value = first.map(|s| pattern::value_of(self.kind, p.code, s)).unwrap_or_default();
                    // a palette entry is mark + value as one element, hovered as a row – never a framed button
                    let r = palette_entry(ui, p, &value, self.id.with(("palette", p.code)));
                    lr::hover_tip(ui, &r, &crate::trf!("{p} einfügen", p = crate::tr(p.label)));
                    if r.clicked() {
                        chosen = Some(p.code);
                    }
                }
            });
        }
        if let Some(code) = chosen {
            self.insert(code);
        }
    }

    /// "Als Text bearbeiten" / "Mit Platzhaltern bearbeiten", "Zurücksetzen", "Fertig" (no gold: the gold belongs to the
    /// window).
    fn footer(&mut self, ui: &mut egui::Ui, w: f32, blocked: bool) -> Outcome {
        let mut out = Outcome::Open;
        ui.add_space(4.0);
        let link = if self.as_text.is_some() { "Mit Platzhaltern bearbeiten" } else { "Als Text bearbeiten" };
        if lr::link_text(ui, egui::RichText::new(crate::tr(link)).small(), lr::BLUE_TEXT()).clicked() {
            match self.as_text.take() {
                Some(t) => self.pattern = Pattern::parse(self.kind, &t),
                None => self.as_text = Some(self.pattern.join()),
            }
        }
        ui.allocate_ui_with_layout(egui::vec2(w, 24.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = lr::ITEM_GAP;
            let done = ui.add_enabled_ui(!blocked, |ui| lr::secondary_button(ui, None, "Fertig")).inner;
            if blocked {
                lr::hover_tip(ui, &done, "Muster ist leer");
            }
            if done.clicked() {
                out = Outcome::Done(self.stored());
            }
            let same = self.stored() == self.template;
            let reset = ui.add_enabled_ui(!same, |ui| lr::secondary_button(ui, None, "Zurücksetzen")).inner;
            lr::hover_tip(ui, &reset, &crate::trf!("Zurück auf {p}", p = self.template));
            if reset.clicked() {
                self.pattern = Pattern::parse(self.kind, &self.template);
                if self.as_text.is_some() {
                    self.as_text = Some(self.template.clone());
                }
            }
        });
        out
    }
}

/// One palette entry: the mark and its value at the first photo, drawn as one element (hover = row ground).
fn palette_entry(ui: &mut egui::Ui, p: &pattern::Placeholder, value: &str, id: egui::Id) -> egui::Response {
    let label = crate::tr(p.label);
    let font = egui::FontId::monospace(10.5);
    let painter = ui.painter().clone();
    let mark = lr::token_size(ui, &label);
    let vg = painter.layout_no_wrap(value.to_string(), font, lr::TEXT_DIM());
    let gap = if value.is_empty() { 0.0 } else { 5.0 };
    let size = egui::vec2(mark.x + gap + vg.size().x + 4.0, mark.y + 2.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let r = ui.interact(rect, id, egui::Sense::click());
    if r.hovered() {
        painter.rect_filled(rect, lr::RADIUS_INNER, lr::HOVER_FILL());
    }
    let mrect = egui::Rect::from_min_size(rect.min + egui::vec2(1.0, 1.0), mark);
    let (fill, fg) = lr::token_colors(p.group);
    painter.rect_filled(mrect, mrect.height() / 2.0, fill);
    let g = painter.layout_no_wrap(label.to_string(), lr::token_font(), fg);
    painter.galley(mrect.center() - g.size() / 2.0, g, fg);
    painter.galley(egui::pos2(mrect.right() + gap, rect.center().y - vg.size().y / 2.0), vg, lr::TEXT_DIM());
    r
}

enum Action {
    Remove(usize),
    Replace(usize, String),
    Focus(usize, usize),
}

/// Text of a finding (translated) and whether it is a warning.
pub fn issue_text(issue: &Issue) -> (String, bool) {
    match issue {
        Issue::Empty => (crate::tr("Muster ist leer").to_string(), true),
        Issue::SameNames(n) => (crate::trf!("{n} Fotos bekämen denselben Namen → Nummer wird angehängt", n = n + 1), true),
        Issue::Replaced(c) => {
            let list: String = c.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(" ");
            (crate::trf!("{c} werden durch _ ersetzt", c = list), false)
        }
        Issue::Unknown(w) => (crate::trf!("Kein Platzhalter: {w}", w = w.join(" ")), true),
    }
}
