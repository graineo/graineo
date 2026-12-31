//! The window of a smart collection: create, edit, and save the filters of the view. One condition per row (field,
//! comparison, value) with the number of photos it finds alone; several rows can form a group of which one is enough;
//! below, the photos the whole rule finds. The rows are `library::rule_rows`, the numbers come from
//! `smart_rule_count.rs`, the words from `smart_rule_words.rs`.
//!
//! Drawing only reads the state and returns what the user did ([`Act`]); [`Window::act`] is the one place that changes
//! it, so every step can be taken back with ⌘Z. Submodule of `library_ui`.

use std::collections::HashMap;

use eframe::egui;
use library::rule_rows::{self as rows, Op, Row, Rule, Shape, Written};
use library::rule_values::Named;
use library::{manage, search};

use super::smart_rule_count::{Counter, Hits, Place, Wish};
use super::{smart_rule_words as words, Dialog, LibraryView, Source};
use crate::dialog::{Answer, Buttons, Part};
use crate::lr::{self, Icon};

/// Width of the window's content; below [`NARROW`] the value of a row stands under its field.
const WIDTH: f32 = 718.0;
const NARROW: f32 = 640.0;
/// Columns of a row: joining word, field and comparison, number, ×; the value takes the rest.
const JOIN_W: f32 = 44.0;
const FIELD_W: f32 = 138.0;
const COUNT_W: f32 = 46.0;
const REMOVE_W: f32 = 26.0;
const GAP: f32 = 6.0;
const ROW_H: f32 = 34.0;
/// The rows scroll inside a fixed height, so nothing in the window moves while rows come and go.
const ROWS_H: f32 = 262.0;
/// Everything of the window but the rows.
const AROUND: f32 = 400.0;
const PICTURE: egui::Vec2 = egui::vec2(84.0, 58.0);
const FOOTER_H: f32 = 88.0;
/// Steps ⌘Z remembers.
const STEPS: usize = 200;

/// What the window edits; ⌘Z goes back from one to the one before.
#[derive(Clone, Debug, PartialEq)]
struct State {
    name: String,
    /// the name follows the rule until it is typed
    follows: bool,
    parent: Option<i64>,
    rule: Rule,
    /// the whole rule as a search expression instead of rows
    expression: Option<String>,
}

/// The collection as it was when the window opened.
struct Edited {
    id: i64,
    name: String,
    parent: Option<i64>,
    /// `None`: its rule could not be translated
    search: Option<String>,
    rule: Rule,
}

pub(super) struct Window {
    edited: Option<Edited>,
    state: State,
    past: Vec<State>,
    future: Vec<State>,
    /// text field being typed in: one step for ⌘Z
    typing: Option<Field>,
    counter: Counter,
    /// number per row as shown last
    numbers: HashMap<u32, usize>,
    /// a row was added: show the end of the list
    to_end: bool,
    saving: bool,
}

/// A text field of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Name,
    Expression,
    Value(u32, usize),
}

/// What the user did in one frame.
#[derive(Clone, Debug)]
enum Act {
    Any(bool),
    /// a new row at the end
    Add(&'static str),
    Group,
    /// a new row in this clause
    AddTo(usize, &'static str),
    Remove(usize, usize),
    Field(usize, usize, &'static str),
    Op(usize, usize, Op),
    Values(usize, usize, Vec<String>),
    Unit(usize, usize, char),
    Type(usize, usize, usize, String),
    Parent(Option<i64>),
    Name(String),
    Expression(String),
    /// rows ↔ search expression
    Switch,
    Undo,
    Redo,
}

fn first_row() -> Vec<Vec<Row>> {
    vec![vec![Row::new("rating")]]
}

impl Window {
    fn new(edited: Option<Edited>, name: String, parent: Option<i64>, rule: Rule) -> Window {
        let follows = edited.is_none() && name.is_empty();
        let mut state = State { name, follows, parent, rule, expression: None };
        if state.rule.clauses.is_empty() {
            state.rule.clauses = first_row();
        }
        if follows {
            state.name = words::proposal(&state.rule);
        }
        Window { edited, state, past: Vec::new(), future: Vec::new(), typing: None, counter: Counter::default(), numbers: HashMap::new(), to_end: false, saving: false }
    }

    /// The rule as text; `None`: something in it is not understood.
    fn text(&self) -> Option<String> {
        match &self.state.expression {
            Some(e) => Some(e.trim().to_string()),
            None => self.state.rule.write(),
        }
    }

    /// Is the rule still the one of the collection? Then its text stays untouched.
    fn unchanged(&self) -> bool {
        self.edited.as_ref().is_some_and(|e| match &self.state.expression {
            Some(t) => Some(t.trim()) == e.search.as_deref().map(str::trim),
            None => self.state.rule == e.rule || (e.search.is_none() && self.text().is_some_and(|t| t.is_empty())),
        })
    }

    /// Everything entered, so that it can be saved?
    fn complete(&self) -> bool {
        !self.saving && !self.state.name.trim().is_empty() && (self.unchanged() || self.text().is_some_and(|t| !search::parse(&t).clauses.is_empty()))
    }

    /// One step back (or forward again).
    pub(super) fn step(&mut self, forward: bool) {
        self.act(if forward { Act::Redo } else { Act::Undo });
    }

    fn act(&mut self, act: Act) {
        let typed = match &act {
            Act::Name(_) => Some(Field::Name),
            Act::Expression(_) => Some(Field::Expression),
            Act::Type(c, r, i, _) => self.state.rule.clauses.get(*c).and_then(|c| c.get(*r)).map(|r| Field::Value(r.id, *i)),
            _ => None,
        };
        if matches!(act, Act::Undo | Act::Redo) {
            self.typing = None;
            let (from, to) = if matches!(act, Act::Undo) { (&mut self.past, &mut self.future) } else { (&mut self.future, &mut self.past) };
            if let Some(s) = from.pop() {
                to.push(std::mem::replace(&mut self.state, s));
            }
            return;
        }
        let before = self.state.clone();
        self.to_end |= matches!(act, Act::Add(_) | Act::Group);
        self.change(act);
        if self.state == before {
            // (a click on what is chosen, a refused choice)
            return;
        }
        if self.state.follows {
            self.state.name = words::proposal(&self.state.rule);
        }
        if typed.is_none() || typed != self.typing {
            self.past.push(before);
            if self.past.len() > STEPS {
                self.past.remove(0);
            }
        }
        self.typing = typed;
        self.future.clear();
    }

    fn change(&mut self, act: Act) {
        let s = &mut self.state;
        let in_or = |s: &State, c: usize| s.rule.in_or(c);
        let row = |s: &mut State, c: usize, r: usize, f: &mut dyn FnMut(&mut Row)| {
            if let Some(row) = s.rule.clauses.get_mut(c).and_then(|c| c.get_mut(r)) {
                f(row);
            }
        };
        match act {
            Act::Any(any) if !any || s.rule.not_any().is_none() => s.rule.any = any,
            Act::Any(_) => {}
            Act::Add(f) => s.rule.clauses.push(vec![Row::new(f)]),
            Act::Group if !s.rule.any => s.rule.clauses.push(vec![Row::new("rating"), Row::new("label")]),
            Act::Group => {}
            Act::AddTo(c, f) => {
                if let Some(c) = s.rule.clauses.get_mut(c) {
                    c.push(Row::new(f));
                }
            }
            Act::Remove(c, r) => s.rule.remove(c, r),
            Act::Field(c, r, f) => row(s, c, r, &mut |row| {
                if row.field != f {
                    let id = row.id;
                    *row = Row::new(f);
                    row.id = id;
                }
            }),
            Act::Op(c, r, op) => {
                let field = s.rule.clauses.get(c).and_then(|c| c.get(r)).map_or("", |r| r.field);
                let names = self.counter.names(field);
                let known = |v: &str| names.as_ref().is_some_and(|n| n.iter().any(|n| same(&n.name, v)));
                row(s, c, r, &mut |row| row.set_op(op, known));
            }
            Act::Values(c, r, mut v) => {
                // joined by "or", a row that needs an "and" of its own takes one value: the last one chosen
                let or = in_or(s, c);
                row(s, c, r, &mut |row| {
                    if or && v.len() > 1 && (row.op == Op::Not || row.field == "has") {
                        v = v.split_off(v.len() - 1);
                    }
                    row.values = v.clone();
                });
            }
            Act::Unit(c, r, u) => row(s, c, r, &mut |row| row.unit = u),
            Act::Type(c, r, i, t) => row(s, c, r, &mut |row| {
                if let Some(v) = row.values.get_mut(i) {
                    *v = t.clone();
                }
            }),
            Act::Parent(p) => s.parent = p,
            Act::Name(n) => {
                s.name = n;
                s.follows = false;
            }
            Act::Expression(e) => s.expression = Some(e),
            Act::Switch => match s.expression.take() {
                Some(e) => {
                    // the same text again: the rows as they were, empty ones included
                    if s.rule.write().as_deref() != Some(e.trim()) {
                        s.rule = Rule::read(&e);
                    }
                    if s.rule.clauses.is_empty() {
                        s.rule.clauses = first_row();
                    }
                }
                // (rows not understood keep the window in rows: nothing entered is dropped silently)
                None => s.expression = s.rule.write(),
            },
            Act::Undo | Act::Redo => {}
        }
    }

    /// What has to be counted and read for the rows as they stand.
    fn wish(&self) -> Wish {
        let rule = self.text().filter(|t| !search::parse(t).clauses.is_empty());
        if self.state.expression.is_some() {
            return Wish { rule, ..Wish::default() };
        }
        let mut fields: Vec<&'static str> = self.state.rule.rows().filter(|r| listed(r.field)).map(|r| r.field).collect();
        fields.sort_unstable();
        fields.dedup();
        Wish { rule, rows: self.state.rule.rows().filter_map(Row::alone).collect(), fields }
    }
}

/// Fields whose values are chosen from a list with numbers.
fn listed(field: &str) -> bool {
    matches!(field, "date" | "keyword" | "person" | "place" | "country" | "region" | "city" | "camera" | "lens" | "album" | "folder" | "name" | "format") || rows::words(field).len() > 6
}

// ───────────────────────────────────────────── Drawing

/// Everything a row needs besides itself.
struct Shown<'a> {
    counter: &'a Counter,
    numbers: &'a HashMap<u32, usize>,
    narrow: bool,
}

/// A part of `ui` at a fixed place, content centred on the line.
fn cell(ui: &mut egui::Ui, rect: egui::Rect) -> egui::Ui {
    let mut cell = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt((rect.left() as i32, "cell")).layout(egui::Layout::left_to_right(egui::Align::Center)));
    // combo boxes as high as the text fields beside them
    cell.spacing_mut().interact_size.y = lr::CONTROL_H - 2.0;
    cell
}

fn soft(ui: &mut egui::Ui, rect: egui::Rect, text: &str, align: egui::Align2, strong: bool) {
    let at = align.pos_in_rect(&rect);
    ui.painter().text(at, align, text, egui::FontId::proportional(lr::UI_SIZE), if strong { lr::TEXT_STRONG() } else { lr::TEXT_DIM() });
}

/// All fields by group in two columns; the one chosen.
fn field_menu(ui: &mut egui::Ui, current: Option<&str>) -> Option<&'static str> {
    let mut chosen = None;
    ui.horizontal_top(|ui| {
        for groups in [&rows::FIELDS[..2], &rows::FIELDS[2..]] {
            ui.vertical(|ui| {
                ui.set_width(150.0);
                for (g, fields) in groups {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(words::group(g)).small().color(lr::TEXT_DIM()));
                    for f in fields.iter().copied() {
                        if ui.selectable_label(current == Some(f), words::field(f)).clicked() {
                            chosen = Some(f);
                            ui.close();
                        }
                    }
                }
            });
        }
    });
    chosen
}

/// A combo box of a row: never wider than its column, the full text as tooltip when it is cut.
fn row_combo(ui: &mut egui::Ui, salt: (&str, u32), text: &str, width: f32, menu: impl FnOnce(&mut egui::Ui)) {
    let r = lr::combo(salt).selected_text(text).width(width).truncate().height(f32::INFINITY).show_ui(ui, menu).response;
    let needed = ui.painter().layout_no_wrap(text.to_string(), egui::TextStyle::Button.resolve(ui.style()), lr::TEXT()).size().x;
    if needed > width - 30.0 {
        lr::hover_tip(ui, &r, text);
    }
}

fn row_ui(ui: &mut egui::Ui, (c, r): (usize, usize), row: &Row, join: &str, (grouped, in_or): (bool, bool), s: &Shown, acts: &mut Vec<Act>) {
    let written = row.written();
    let w = ui.available_width();
    let h = if s.narrow { ROW_H + 30.0 } else { ROW_H };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
    let line = |x0: f32, x1: f32, n: f32| egui::Rect::from_min_max(egui::pos2(x0, rect.top() + n * 30.0), egui::pos2(x1, rect.top() + n * 30.0 + ROW_H));
    let left = rect.left() + JOIN_W + GAP;
    let count_x = rect.right() - REMOVE_W - COUNT_W;
    // (inside a group clear of the edge of its ground)
    soft(ui, line(rect.left() + if grouped { GAP } else { 0.0 }, left, 0.0), join, egui::Align2::LEFT_CENTER, false);
    // field and comparison side by side; in a narrow window they share the line and the value goes below
    let col = if s.narrow { ((count_x - GAP - left - GAP) / 2.0).max(60.0) } else { FIELD_W };
    let value_x = if s.narrow { left } else { left + if row.is_raw() { FIELD_W + GAP } else { 2.0 * (FIELD_W + GAP) } };
    let value = if s.narrow { line(value_x, rect.right(), 1.0) } else { line(value_x, count_x - GAP, 0.0) };
    if row.is_raw() {
        soft(ui, line(left + 8.0, left + FIELD_W, 0.0), words::field(rows::RAW), egui::Align2::LEFT_CENTER, false);
    } else {
        let mut ui1 = cell(ui, line(left, left + col, 0.0));
        row_combo(&mut ui1, ("rule-field", row.id), words::field(row.field), col, |ui| {
            if let Some(f) = field_menu(ui, Some(row.field)) {
                acts.push(Act::Field(c, r, f));
            }
        });
        let mut ui2 = cell(ui, line(left + col + GAP, left + 2.0 * col + GAP, 0.0));
        row_combo(&mut ui2, ("rule-op", row.id), words::op(row.field, row.op), col, |ui| {
            for op in rows::ops(row.field, in_or).iter().copied() {
                // joined by "or", "is not" takes one value
                let locked = in_or && op == Op::Not && row.op != Op::Not && matches!(row.shape(), Shape::Words | Shape::Names) && row.values.len() > 1;
                let name = words::op(row.field, op);
                if locked {
                    lr::menu_item_why(ui, name, "", false, words::not_any(rows::NotAny::Not));
                } else if ui.selectable_label(op == row.op, name).clicked() && op != row.op {
                    acts.push(Act::Op(c, r, op));
                }
            }
        });
    }
    value_ui(&mut cell(ui, value), (c, r), row, written == Written::Invalid, s, acts);
    if let Some(n) = s.numbers.get(&row.id).filter(|_| matches!(written, Written::Clauses(_))) {
        let at = line(count_x, rect.right() - REMOVE_W - 4.0, 0.0);
        soft(ui, at, &crate::dialog::number(*n), egui::Align2::RIGHT_CENTER, *n == 0);
        let over = ui.interact(at, ui.scope_id().with(("rule-count", row.id)), egui::Sense::hover());
        lr::hover_tip(ui, &over, crate::tr("Fotos mit dieser Bedingung"));
    }
    let mut end = cell(ui, line(rect.right() - REMOVE_W, rect.right(), 0.0));
    if lr::icon_button_sized(&mut end, Icon::X, false, crate::tr("Bedingung entfernen"), egui::vec2(REMOVE_W, lr::CONTROL_H), 11.0) {
        acts.push(Act::Remove(c, r));
    }
}

/// A text field of a row: framed red with the reason as tooltip while the search does not understand it.
fn text_ui(ui: &mut egui::Ui, id: egui::Id, text: &str, width: f32, invalid: bool, tip: &str) -> Option<String> {
    let mut t = text.to_string();
    let r = lr::edit_field(ui, egui::TextEdit::singleline(&mut t).id(id).desired_width(width));
    if invalid && !r.has_focus() {
        ui.painter().rect_stroke(r.rect, lr::RADIUS_INNER, egui::Stroke::new(1.0, lr::STATE_ERROR()), egui::StrokeKind::Inside);
    }
    lr::hover_tip(ui, &r, if invalid { crate::tr("Diese Eingabe versteht die Suche nicht") } else { tip });
    r.changed().then_some(t)
}

fn value_ui(ui: &mut egui::Ui, (c, r): (usize, usize), row: &Row, invalid: bool, s: &Shown, acts: &mut Vec<Act>) {
    ui.spacing_mut().item_spacing.x = GAP;
    let id = |i: usize| egui::Id::unique(("rule-value", row.id, i));
    let full = ui.available_width();
    let v = |i: usize| row.values.get(i).map_or("", String::as_str);
    match row.shape() {
        Shape::Raw | Shape::Text => {
            if let Some(t) = text_ui(ui, id(0), v(0), full, invalid, "") {
                acts.push(Act::Type(c, r, 0, t));
            }
        }
        Shape::Stars => {
            let set = v(0).parse::<usize>().unwrap_or(0);
            ui.spacing_mut().item_spacing.x = 0.0;
            for n in 1..=5usize {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(24.0, lr::CONTROL_H), egui::Sense::click());
                lr::paint_rating_star(ui.painter(), rect.center(), 15.0, set >= n, resp.hovered());
                if resp.clicked() {
                    // the star that is set: none
                    acts.push(Act::Values(c, r, vec![if set == n { 0 } else { n }.to_string()]));
                }
            }
        }
        Shape::Number => {
            for i in 0..row.values.len() {
                if i > 0 {
                    ui.label(egui::RichText::new(crate::tr("und")).color(lr::TEXT_DIM()));
                }
                if let Some(t) = text_ui(ui, id(i), v(i), 84.0, invalid, "") {
                    acts.push(Act::Type(c, r, i, t));
                }
            }
        }
        Shape::Date => {
            for i in 0..row.values.len() {
                if i > 0 {
                    ui.label(egui::RichText::new(crate::tr("und")).color(lr::TEXT_DIM()));
                }
                // while it is typed the field shows what was typed, afterwards the day in the format of the language
                let (id, kept) = (id(i), id(i).with("typed"));
                let typing = ui.memory(|m| m.has_focus(id));
                let typed: Option<String> = if typing { ui.data(|d| d.get_temp(kept)) } else { ui.data_mut(|d| d.remove_temp::<String>(kept)).and(None) };
                let wrong = invalid && !rows::is_day(v(i));
                if let Some(t) = text_ui(ui, id, &typed.unwrap_or_else(|| words::day_shown(v(i))), 104.0, wrong, crate::tr("TT.MM.JJJJ")) {
                    acts.push(Act::Type(c, r, i, words::day_typed(&t)));
                    ui.data_mut(|d| d.insert_temp(kept, t));
                }
            }
        }
        Shape::Age => {
            if let Some(t) = text_ui(ui, id(0), v(0), 64.0, invalid, "") {
                acts.push(Act::Type(c, r, 0, t));
            }
            row_combo(ui, ("rule-unit", row.id), words::unit(row.unit), 110.0, |ui| {
                for u in ['d', 'w', 'm', 'y'].into_iter().chain((row.unit == 'h').then_some('h')) {
                    if ui.selectable_label(u == row.unit, words::unit(u)).clicked() {
                        acts.push(Act::Unit(c, r, u));
                    }
                }
            });
        }
        Shape::Words if rows::words(row.field).len() <= 6 => {
            let all = rows::words(row.field);
            let names: Vec<String> = all.iter().map(|w| words::value(row.field, w)).collect();
            let font = egui::FontId::proportional(lr::UI_SIZE);
            let colours = row.field == "label";
            let cells: Vec<(lr::Cell, bool, &str)> = all
                .iter()
                .zip(&names)
                .map(|(w, name)| {
                    let on = row.values.iter().any(|v| v == w);
                    match words::label_number(w) {
                        n @ 1..=5 if colours => (lr::Cell::Color(lr::LABEL(n)), on, name.as_str()),
                        _ if colours => (lr::Cell::Symbol(Icon::CircleDashed, lr::TEXT_DIM()), on, name.as_str()),
                        _ => (lr::Cell::Text(name, lr::UI_SIZE, lr::TEXT_DIM()), on, ""),
                    }
                })
                .collect();
            let widths: Vec<f32> = names.iter().map(|n| if colours { lr::CONTROL_H } else { ui.painter().layout_no_wrap(n.clone(), font.clone(), lr::TEXT()).size().x + 18.0 }).collect();
            if let Some(i) = lr::seg_cells(ui, &format!("rule-words-{}", row.id), &cells, &widths, lr::CONTROL_H) {
                acts.push(Act::Values(c, r, toggled(&row.values, all[i])));
            }
        }
        Shape::Words | Shape::Names => names_ui(ui, (c, r), row, full, s, acts),
    }
}

/// The same name for the search: "SIGMA DP3 Merrill" typed, "Sigma DP3 Merrill" in the list.
fn same(a: &str, b: &str) -> bool {
    a == b || search::fold_text(a) == search::fold_text(b)
}

fn toggled(values: &[String], v: &str) -> Vec<String> {
    let mut out: Vec<String> = values.iter().filter(|x| !same(x, v)).cloned().collect();
    if out.len() == values.len() {
        out.push(v.to_string());
    }
    out
}

/// The chosen names in a field; a click opens the list with the number of photos of each.
fn names_ui(ui: &mut egui::Ui, (c, r): (usize, usize), row: &Row, width: f32, s: &Shown, acts: &mut Vec<Act>) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, lr::CONTROL_H), egui::Sense::click());
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
    let frame = if open || resp.has_focus() { lr::FIELD_FOCUS() } else { lr::FIELD_FRAME() };
    painter.rect(rect, lr::RADIUS_INNER, lr::FIELD_FILL(), egui::Stroke::new(1.0, frame), egui::StrokeKind::Inside);
    let caret = egui::Rect::from_center_size(egui::pos2(rect.right() - 13.0, rect.center().y), egui::vec2(11.0, 11.0));
    lr::paint_icon(&painter, caret, if open { Icon::CaretUp } else { Icon::CaretDown }, if resp.hovered() || open { lr::TEXT_STRONG() } else { lr::TEXT_DIM() });
    let font = egui::FontId::proportional(lr::UI_SIZE);
    let join = if row.op == Op::Not { crate::tr("und") } else { crate::tr("oder") };
    let (mut x, end) = (rect.left() + 4.0, caret.left() - 6.0);
    let mut all_shown = true;
    for (i, v) in row.values.iter().enumerate() {
        if i > 0 {
            let g = painter.layout_no_wrap(join.to_string(), font.clone(), lr::TEXT_DIM());
            if x + g.size().x + 40.0 > end {
                painter.text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, format!("+{}", row.values.len() - i), font.clone(), lr::TEXT_DIM());
                all_shown = false;
                break;
            }
            let w = g.size().x;
            painter.galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, lr::TEXT_DIM());
            x += w + 5.0;
        }
        let name = words::value(row.field, v);
        // (the last names keep room for "+3")
        let room = (end - x - 12.0 - if i + 1 < row.values.len() { 24.0 } else { 0.0 }).max(12.0);
        let g = lr::elided_line(&painter, &name, font.clone(), lr::TEXT_STRONG(), room);
        all_shown &= !g.elided;
        let chip = egui::Rect::from_min_size(egui::pos2(x, rect.top() + 3.0), egui::vec2(g.size().x + 12.0, rect.height() - 6.0));
        painter.rect_filled(chip, 2.0, lr::HOVER_FILL());
        painter.galley(egui::pos2(chip.left() + 6.0, rect.center().y - g.size().y / 2.0), g, lr::TEXT_STRONG());
        x = chip.right() + 5.0;
    }
    if !all_shown && !open {
        lr::hover_tip(ui, &resp, &row.values.iter().map(|v| words::value(row.field, v)).collect::<Vec<_>>().join("\n"));
    }
    egui::Popup::menu(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        let w = width.clamp(260.0, 420.0);
        ui.set_width(w);
        let known = s.counter.names(row.field);
        // chosen names without photos stay in the list, or they could not be taken out again
        let missing = row.values.iter().filter(|v| known.as_ref().is_some_and(|k| !k.iter().any(|n| same(&n.name, v)))).map(|v| Named { name: v.clone(), photos: 0 });
        let list: Vec<Named> = missing.chain(known.iter().flat_map(|k| k.iter().cloned())).collect();
        lr::list_menu(ui, ("rule-values", row.id), if rows::words(row.field).is_empty() { list.len() } else { 0 }, |ui, f| {
            let mut any = false;
            for n in &list {
                let shown = words::value(row.field, &n.name);
                if !f.shows(&shown) {
                    continue;
                }
                any = true;
                if name_row(ui, w, &shown, n.photos, row.values.iter().any(|v| same(v, &n.name))) || f.take_enter() {
                    acts.push(Act::Values(c, r, toggled(&row.values, &n.name)));
                }
            }
            if !any && known.is_some() {
                ui.label(egui::RichText::new(crate::tr("Keine Treffer")).color(lr::TEXT_DIM()));
            }
        });
    });
}

/// One name of the list: tick, name (cut in the middle), number of photos. Rows out of sight are only their height.
fn name_row(ui: &mut egui::Ui, width: f32, name: &str, photos: usize, on: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width.min(ui.available_width()), 24.0), egui::Sense::click());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(rect, lr::RADIUS_INNER, lr::HOVER_FILL());
    }
    if on {
        lr::paint_icon(painter, egui::Rect::from_center_size(egui::pos2(rect.left() + 11.0, rect.center().y), egui::vec2(12.0, 12.0)), Icon::Check, lr::TEXT_STRONG());
    }
    let font = egui::FontId::proportional(lr::UI_SIZE);
    let count = painter.layout_no_wrap(crate::dialog::number(photos), font.clone(), lr::TEXT_DIM());
    let room = rect.width() - 24.0 - count.size().x - 20.0;
    let shown = super::folder_tree::elide_path(name, |t| painter.layout_no_wrap(t.to_string(), font.clone(), lr::TEXT()).size().x <= room);
    painter.text(egui::pos2(rect.left() + 24.0, rect.center().y), egui::Align2::LEFT_CENTER, &shown, font, if on || resp.hovered() { lr::TEXT_STRONG() } else { lr::TEXT() });
    painter.galley(egui::pos2(rect.right() - 8.0 - count.size().x, rect.center().y - count.size().y / 2.0), count, lr::TEXT_DIM());
    if shown != name {
        lr::hover_tip(ui, &resp, name);
    }
    resp.clicked()
}

/// The choice all / one, the rows and the buttons below them.
fn rows_ui(ui: &mut egui::Ui, rule: &Rule, to_end: bool, s: &Shown, acts: &mut Vec<Act>) {
    let mut any = rule.any;
    let why = rule.not_any().map_or("", words::not_any);
    if lr::segmented_dimmed(ui, &mut any, &[(false, "Alle müssen zutreffen"), (true, "Eine genügt")], &["", if rule.any { "" } else { why }]) {
        acts.push(Act::Any(any));
    }
    ui.add_space(2.0);
    let join = if rule.any { crate::tr("oder") } else { crate::tr("und") };
    let height = ui.available_height();
    egui::ScrollArea::vertical().id_salt("rule-rows").max_height(height).min_scrolled_height(height).auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        // room for the scroll bar, so that nothing moves when it appears
        ui.set_max_width(ui.available_width() - 10.0);
        for (c, clause) in rule.clauses.iter().enumerate() {
            let first = if c == 0 { "" } else { join };
            if clause.len() < 2 {
                for (r, row) in clause.iter().enumerate() {
                    row_ui(ui, (c, r), row, first, (false, rule.in_or(c)), s, acts);
                }
                continue;
            }
            ui.add_space(4.0);
            let ground = ui.painter().add(egui::Shape::Noop);
            let top = ui.cursor().min;
            let (head, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::hover());
            soft(ui, head.with_min_x(head.left() + GAP), first, egui::Align2::LEFT_CENTER, false);
            ui.painter().text(egui::pos2(head.left() + JOIN_W + GAP, head.center().y), egui::Align2::LEFT_CENTER, crate::tr("Eine davon genügt"), egui::FontId::proportional(lr::UI_SIZE), lr::TEXT());
            for (r, row) in clause.iter().enumerate() {
                row_ui(ui, (c, r), row, if r == 0 { "" } else { crate::tr("oder") }, (true, true), s, acts);
            }
            ui.horizontal(|ui| {
                ui.add_space(JOIN_W + GAP);
                add_button(ui, |f| acts.push(Act::AddTo(c, f)));
            });
            ui.add_space(6.0);
            let block = egui::Rect::from_min_max(top, egui::pos2(head.right(), ui.cursor().top()));
            ui.painter().set(ground, egui::Shape::rect_filled(block, lr::RADIUS_INNER, lr::PANEL()));
            ui.add_space(4.0);
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            add_button(ui, |f| acts.push(Act::Add(f)));
            if !rule.any && lr::secondary_button(ui, Some(Icon::Plus), &capital(crate::tr("Gruppe"))).clicked() {
                acts.push(Act::Group);
            }
        });
        if to_end {
            ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
        }
    });
}

/// (the word is translated as it stands after a number: "2 groups")
fn capital(word: &str) -> String {
    let mut c = word.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

/// "+ Bedingung" with the menu of the fields.
fn add_button(ui: &mut egui::Ui, mut add: impl FnMut(&'static str)) {
    let resp = lr::secondary_button(ui, Some(Icon::Plus), "Bedingung");
    egui::Popup::menu(&resp).show(|ui| {
        if let Some(f) = field_menu(ui, None) {
            add(f);
        }
    });
}

/// Undo, redo and the menu in the title line (drawn from the right).
fn header_ui(ui: &mut egui::Ui, w: &Window, acts: &mut Vec<Act>) {
    ui.spacing_mut().item_spacing.x = 2.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(26.0, 24.0), egui::Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, lr::RADIUS_INNER, lr::HOVER_FILL());
    }
    lr::paint_icon(ui.painter(), egui::Rect::from_center_size(rect.center(), egui::vec2(16.0, 16.0)), Icon::DotsThreeVertical, lr::TEXT());
    lr::hover_tip(ui, &resp, crate::tr("Weitere Befehle"));
    egui::Popup::menu(&resp).show(|ui| {
        let text = if w.state.expression.is_none() { crate::tr("Als Suchausdruck bearbeiten") } else { crate::tr("Als Bedingungen bearbeiten") };
        // rows with something the search does not understand have no text yet
        if lr::menu_item_why(ui, text, "", w.text().is_some(), crate::tr("Erst die rot umrandete Eingabe berichtigen")) {
            acts.push(Act::Switch);
        }
    });
    for (icon, tip, key, on, act) in [(Icon::ArrowArcRight, crate::tr("Wiederholen"), "redo", !w.future.is_empty(), Act::Redo), (Icon::ArrowArcLeft, crate::tr("Rückgängig"), "undo", !w.past.is_empty(), Act::Undo)] {
        if ui.add_enabled_ui(on, |ui| lr::icon_button_hint(ui, icon, false, &lr::with_shortcut(tip, key))).inner {
            acts.push(act);
        }
    }
}

/// Photos found and the newest of them.
fn footer_ui(ui: &mut egui::Ui, hits: Option<&Hits>, pictures: &[Option<egui::TextureHandle>]) {
    let text = hits.map_or("–".to_string(), |h| crate::dialog::count(h.photos, "Foto", "Fotos"));
    ui.label(egui::RichText::new(text).font(lr::semibold(13.0)).color(lr::TEXT_STRONG()));
    let (strip, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), PICTURE.y), egui::Sense::hover());
    let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(strip));
    for (i, t) in pictures.iter().enumerate() {
        let r = egui::Rect::from_min_size(egui::pos2(strip.left() + i as f32 * (PICTURE.x + 4.0), strip.top()), PICTURE);
        if r.left() >= strip.right() {
            break;
        }
        match t {
            Some(t) => {
                // filled, the middle of the photo
                let size = t.size_vec2();
                let k = (r.width() / size.x.max(1.0)).max(r.height() / size.y.max(1.0));
                let part = r.size() / (size * k);
                painter.image(t.id(), r, egui::Rect::from_center_size(egui::pos2(0.5, 0.5), part), egui::Color32::WHITE);
            }
            None => {
                painter.rect_filled(r, 0.0, lr::PANEL());
            }
        }
    }
}

// ───────────────────────────────────────────── The library

impl LibraryView {
    /// Create a smart collection in this set, with this rule (empty: the first row waits for a value).
    pub(super) fn new_smart_rule(&mut self, parent: Option<i64>, rule: &str) {
        self.smart_rule = Some(Window::new(None, String::new(), parent, Rule::read(rule)));
    }

    /// Edit a smart collection. One whose Lightroom rule could not be translated starts with an empty row.
    pub(super) fn edit_smart_rule(&mut self, id: i64) {
        let Some(c) = self.collections.iter().find(|c| c.id == id && c.kind == 2 && !c.duplicates) else { return };
        let rule = Rule::read(c.search.as_deref().unwrap_or_default());
        let edited = Edited { id, name: c.name.clone(), parent: c.parent, search: c.search.clone(), rule: rule.clone() };
        self.smart_rule = Some(Window::new(Some(edited), c.name.clone(), c.parent, rule));
    }

    /// test switch: the open window as search expression
    pub(super) fn smart_rule_as_text(&mut self) {
        if let Some(w) = &mut self.smart_rule {
            w.act(Act::Switch);
        }
    }

    /// ⌘Z / ⇧⌘Z while the window is open: a step inside it. `false`: the window is closed.
    pub(crate) fn smart_rule_step(&mut self, forward: bool) -> bool {
        match &mut self.smart_rule {
            Some(w) => {
                w.step(forward);
                true
            }
            None => false,
        }
    }

    pub(super) fn smart_rule_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut w) = self.smart_rule.take() else { return };
        let mut acts: Vec<Act> = Vec::new();
        // before the text fields see it: ⌘Z means the whole window, a run of typing being one step
        for (mods, act) in [(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Act::Redo), (egui::Modifiers::COMMAND, Act::Undo)] {
            if ctx.input_mut(|i| i.consume_key(mods, egui::Key::Z)) {
                acts.push(act);
            }
        }
        if let Some(db) = &self.db {
            w.counter.frame(ctx, Place { path: db.path.clone(), shown: crate::apple_photos_ui::shown(), aesthetic: self.best.choice, together: self.stack }, w.wish());
        }
        for r in w.state.rule.rows() {
            if let Some(n) = r.alone().and_then(|t| w.counter.row(&t)) {
                w.numbers.insert(r.id, n);
            }
        }
        let hits = w.counter.hits.clone();
        let newest = hits.as_ref().map(|h| h.newest.clone()).unwrap_or_default();
        let pictures: Vec<Option<egui::TextureHandle>> = newest.iter().map(|i| self.thumbnail_of_image(*i)).collect();
        let missing: Vec<i64> = newest.iter().zip(&pictures).filter(|(_, t)| t.is_none()).map(|(i, _)| *i).collect();
        if !missing.is_empty() {
            self.request_thumbnails(&missing);
        }
        let sets = self.set_choices();
        let (title, primary) = if w.edited.is_some() { ("Smart-Sammlung bearbeiten", "Sichern") } else { ("Smart-Sammlung erstellen", "Erstellen") };
        let complete = w.complete();
        let untranslated = w.edited.as_ref().is_some_and(|e| e.search.is_none());
        let width = crate::dialog::fit_width(ctx, WIDTH);
        let rows_h = (ctx.content_rect().height() - AROUND - if untranslated { 24.0 } else { 0.0 }).clamp(110.0, ROWS_H);
        let to_end = std::mem::take(&mut w.to_end);
        let answer = crate::dialog::show_scrolling_closing(
            ctx,
            "smart-rule",
            title,
            WIDTH,
            FOOTER_H,
            |ui, part| match part {
                Part::Header => header_ui(ui, &w, &mut acts),
                Part::Footer => footer_ui(ui, hits.as_ref(), &pictures),
                Part::Body => {
                    let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 46.0), egui::Sense::hover());
                    let set_w = 200.0f32.min(line.width() * 0.4);
                    let mut left = ui.new_child(egui::UiBuilder::new().max_rect(line.with_max_x(line.right() - set_w - 12.0)).layout(egui::Layout::top_down(egui::Align::Min)));
                    left.label(egui::RichText::new(crate::tr("Name")).small().color(lr::TEXT_DIM()));
                    let mut name = w.state.name.clone();
                    let field = egui::TextEdit::singleline(&mut name).id(egui::Id::unique("rule-name")).desired_width(left.available_width());
                    if lr::edit_field(&mut left, field).changed() {
                        acts.push(Act::Name(name));
                    }
                    let mut right = ui.new_child(egui::UiBuilder::new().max_rect(line.with_min_x(line.right() - set_w)).layout(egui::Layout::top_down(egui::Align::Min)));
                    right.spacing_mut().interact_size.y = lr::CONTROL_H - 2.0;
                    let mut parent = w.state.parent;
                    Self::set_choice(&mut right, "smart-collection-set", &sets, &mut parent);
                    if parent != w.state.parent {
                        acts.push(Act::Parent(parent));
                    }
                    if untranslated {
                        ui.label(egui::RichText::new(crate::tr("Regel aus Lightroom nicht übersetzt")).color(lr::TEXT_DIM()));
                    }
                    ui.add_space(4.0);
                    // the same area for the rows and the expression, so that the window keeps its size
                    let (area, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), rows_h + 40.0), egui::Sense::hover());
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
                    match &w.state.expression {
                        Some(e) => {
                            let mut e = e.clone();
                            let edit = egui::TextEdit::multiline(&mut e).id(egui::Id::unique("rule-expression")).desired_width(area.width()).min_size(area.size() - egui::vec2(0.0, 8.0));
                            if lr::edit_field(&mut child, edit).changed() {
                                acts.push(Act::Expression(e.replace('\n', " ")));
                            }
                        }
                        None => rows_ui(&mut child, &w.state.rule, to_end, &Shown { counter: &w.counter, numbers: &w.numbers, narrow: width < NARROW }, &mut acts),
                    }
                }
            },
            Buttons::confirm(primary, complete),
            // (a rule half entered is not lost to a click beside the window)
            crate::dialog::Closing::EscOnly,
        );
        for a in acts {
            w.act(a);
        }
        match answer {
            Answer::Primary if w.complete() => {
                // nothing changed: just close
                if w.edited.as_ref().is_some_and(|e| w.unchanged() && w.state.name.trim() == e.name && w.state.parent == e.parent) {
                    return;
                }
                self.save_smart_rule(&mut w);
            }
            Answer::Cancel => return,
            _ => {}
        }
        self.smart_rule = Some(w);
    }

    /// Save on the writing thread; the window closes when it is done, and stays with everything in it if it failed.
    fn save_smart_rule(&mut self, w: &mut Window) {
        let (name, parent) = (w.state.name.trim().to_string(), w.state.parent);
        let rule = if w.unchanged() { None } else { w.text() };
        let failed = |b: &mut LibraryView, e: String| {
            if let Some(w) = &mut b.smart_rule {
                w.saving = false;
            }
            b.dialog = Some(Dialog::Error(e));
        };
        let copy = |db: &library::db::Db| {
            // optional copy in the root folder (only with "write sidecars"); the library is the main store
            if let Err(e) = library::collection_file::write_if_enabled(db) {
                engine::log(&format!("smart collections not written to their file: {e}"));
            }
        };
        w.saving = if let Some(e) = &w.edited {
            let (id, label) = (e.id, crate::trf!("„{a}“ geändert", a = name));
            self.in_background(
                move |db| {
                    let snap = manage::change_smart(db, id, &name, parent, rule.as_deref())?;
                    copy(db);
                    Ok(snap)
                },
                move |b, _, r| match r {
                    Ok(snap) => {
                        b.smart_rule = None;
                        b.after_collections_changed();
                        b.refilter = true;
                        b.manage.push(super::library_manage::Undo::Snap { label, snap, keywords: false, smart: true });
                        b.ops += 1;
                    }
                    Err(e) => failed(b, e),
                },
            )
        } else {
            let rule = rule.unwrap_or_default();
            self.in_background(
                move |db| {
                    // (a taken name gets " (2)": an existing smart collection is never replaced)
                    let (id, _) = db.save_smart_new(&name, &rule).map_err(|e| e.to_string())?;
                    if parent.is_some() {
                        library::collection_order::place(db, id, parent, None)?;
                    }
                    copy(db);
                    Ok(id)
                },
                move |b, _, r| match r {
                    Ok(id) => {
                        b.smart_rule = None;
                        b.after_collections_changed();
                        b.open_parents_of(id);
                        b.collection_drag.scroll_to = Some(id);
                        b.collection_drag.flash(id);
                        // the filters are now the rule
                        b.clear_filters();
                        b.set_source(Source::Smart(id));
                    }
                    Err(e) => failed(b, e),
                },
            )
        };
    }
}

#[cfg(test)]
#[path = "smart_rule_ui_test.rs"]
mod tests;
