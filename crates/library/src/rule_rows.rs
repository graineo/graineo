//! The rule of a smart collection as rows (field, comparison, values) and back to text, without any interface.
//!
//! The text stays what is stored and searched ([`crate::search::parse`]); rows are only a way to edit it. Three promises,
//! all tested against `parse` itself:
//! - Reading and writing a rule gives the same query. A row nobody touched keeps its wording ([`Row`] remembers it).
//! - What has no row (`time:>=20`, `iso:<100`, unknown words …) stays word for word as a row "search expression".
//! - If a rule could not be read back faithfully for any reason, all of it is one search expression.
//!
//! Clauses are joined by "and"; several rows in one clause ("one of these is enough") by "or". A rule that is one such
//! clause alone is read as [`Rule::any`]. `parse` knows no deeper nesting, so neither do the rows.

use std::sync::atomic::{AtomicU32, Ordering};

use crate::search::{self, Cmp, Kind, Query, Term, EXACT_FIELDS};
use crate::search_fields;

/// Pseudo field of a row that holds a search expression word for word.
pub const RAW: &str = "";
/// Pseudo field of a free search word.
pub const TEXT: &str = "text";

/// Comparison of a row. Which ones a field knows: [`ops`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    /// one of the values (text fields: exactly)
    Is,
    /// none of the values
    Not,
    Has,
    HasNot,
    AtLeast,
    Equal,
    AtMost,
    Between,
    /// capture date: in one of these years
    InYear,
    /// younger than an age
    InLast,
    /// older than an age
    Before,
}

/// What the values of a row are, and so how they are entered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Raw,
    /// 0–5, one value
    Stars,
    /// one number, two for [`Op::Between`]
    Number,
    /// one day "2026-12-28", two for [`Op::Between`]
    Date,
    /// a number and a unit (`h`, `d`, `w`, `m`, `y`)
    Age,
    /// any number of the field's own fixed words ([`words`])
    Words,
    /// any number of names from the library
    Names,
    /// one typed text
    Text,
}

/// Fields offered for a new row, in groups (the group is only for the menu).
pub const FIELDS: [(&str, &[&str]); 5] = [
    ("rating", &["rating", "flag", "label", "aesthetic", "ai"]),
    ("time", &["date", "month", "weekday", "time", "imported", "edited"]),
    ("content", &["keyword", "person", "place", "country", "region", "city", TEXT, "has"]),
    ("camera", &["camera", "lens", "iso", "aperture", "focal", "shutter"]),
    ("place", &["album", "folder", "name", "format"]),
];

const NUMBER_FIELDS: [&str; 6] = ["iso", "aperture", "focal", "shutter", "day", "year"];

fn is_number(field: &str) -> bool {
    NUMBER_FIELDS.contains(&field) || field.starts_with("aesthetic")
}

/// Fixed words of a field, as they are written.
pub fn words(field: &str) -> &'static [&'static str] {
    match field {
        "flag" => &["picked", "none", "rejected"],
        "label" => &["red", "yellow", "green", "blue", "purple", "none"],
        "ai" => &["good", "medium", "reject"],
        "month" => &["1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12"],
        "weekday" => &["1", "2", "3", "4", "5", "6", "7"],
        "time" => &["morning", "day", "evening", "night"],
        "has" => &["keyword", "person"],
        _ => &[],
    }
}

/// Comparisons of a field. `in_or`: the row is joined with others by "or"; then a date knows no "between" (it would
/// need an "and").
pub fn ops(field: &str, in_or: bool) -> &'static [Op] {
    use Op::*;
    match field {
        RAW => &[],
        TEXT => &[Has, HasNot],
        "rating" => &[AtLeast, Equal, AtMost],
        "date" if in_or => &[InYear, AtLeast, AtMost, Equal, InLast, Before],
        "date" => &[InYear, AtLeast, AtMost, Between, Equal, InLast, Before],
        "imported" | "edited" => &[InLast, Before],
        f if is_number(f) => &[AtLeast, Equal, AtMost, Between],
        f if !words(f).is_empty() => &[Is, Not],
        _ => &[Is, Not, Has, HasNot],
    }
}

/// One condition. Values are texts as they are written in a rule; an empty value is one not entered yet.
#[derive(Clone, Debug)]
pub struct Row {
    /// tells the row apart from others for as long as it exists (numbers, input fields); means nothing else
    pub id: u32,
    pub field: &'static str,
    pub op: Op,
    pub values: Vec<String>,
    /// unit of an age
    pub unit: char,
    /// wording it was read from; counts as long as the row still says the same
    read: Option<Box<Read>>,
}

#[derive(Clone, Debug)]
struct Read {
    field: &'static str,
    op: Op,
    values: Vec<String>,
    unit: char,
    clauses: Vec<String>,
}

/// Two rows are equal when they say the same.
impl PartialEq for Row {
    fn eq(&self, o: &Row) -> bool {
        self.field == o.field && self.op == o.op && self.values == o.values && (self.unit == o.unit || self.shape() != Shape::Age)
    }
}

/// A row as text.
#[derive(Clone, Debug, PartialEq)]
pub enum Written {
    /// nothing entered yet: no condition
    Empty,
    /// something entered that the search would not understand
    Invalid,
    /// clauses joined by "and" (most rows have one)
    Clauses(Vec<String>),
}

fn next_id() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Is this token the word "or"?
fn is_or(t: &str) -> bool {
    matches!(t, "|" | "OR" | "ODER")
}

/// Quotes around a value where `parse` needs them.
fn quoted(v: &str) -> String {
    if v.contains(|c: char| c.is_whitespace() || c == '|') { format!("\"{v}\"") } else { v.to_string() }
}

/// A free word: quoted whenever it could be read as something else.
fn free_word(v: &str) -> String {
    if v.contains(|c: char| c.is_whitespace() || matches!(c, '|' | ':' | '：')) || v.starts_with('-') || is_or(v) { format!("\"{v}\"") } else { v.to_string() }
}

/// The only term of a text, if it is just one.
fn single(text: &str) -> Option<Term> {
    let mut q = search::parse(text);
    if q.clauses.len() == 1 && q.clauses[0].len() == 1 { q.clauses.pop()?.pop() } else { None }
}

/// "2026-12-28", a day that exists.
pub fn is_day(v: &str) -> bool {
    let b = v.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' || !b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit()) {
        return false;
    }
    let n = |a: usize, e: usize| v[a..e].parse::<u32>().unwrap_or(0);
    let (y, m, d) = (n(0, 4), n(5, 7), n(8, 10));
    let days = match m {
        4 | 6 | 9 | 11 => 30,
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        1..=12 => 31,
        _ => 0,
    };
    (1..=days).contains(&d)
}

impl Row {
    /// A new row of a field with its first comparison and nothing entered.
    pub fn new(field: &'static str) -> Row {
        let op = match field {
            // whole paths and file names are rarely known by heart
            "folder" | "name" => Op::Has,
            _ => ops(field, false).first().copied().unwrap_or(Op::Is),
        };
        let mut r = Row { id: next_id(), field, op, values: Vec::new(), unit: 'd', read: None };
        r.values = r.blank();
        r
    }

    pub fn raw(text: &str) -> Row {
        Row { id: next_id(), field: RAW, op: Op::Is, values: vec![text.to_string()], unit: 'd', read: None }
    }

    pub fn is_raw(&self) -> bool {
        self.field == RAW
    }

    pub fn shape(&self) -> Shape {
        shape(self.field, self.op)
    }

    /// Values of a row with nothing entered.
    fn blank(&self) -> Vec<String> {
        match self.shape() {
            Shape::Words | Shape::Names => Vec::new(),
            Shape::Age => vec!["30".into()],
            _ if self.op == Op::Between => vec![String::new(); 2],
            _ => vec![String::new()],
        }
    }

    /// Another comparison. The values stay where they still mean something; `known`: is this text one of the names
    /// of the field (a typed part of a name is none)?
    pub fn set_op(&mut self, op: Op, known: impl Fn(&str) -> bool) {
        let (was, old) = (self.shape(), std::mem::take(&mut self.values));
        self.op = op;
        let blank = self.blank();
        self.values = match (was, self.shape()) {
            (Shape::Names, Shape::Text) => vec![old.into_iter().next().unwrap_or_default()],
            (Shape::Text, Shape::Names) => old.into_iter().filter(|v| known(v)).collect(),
            (a, b) if a == b => {
                let mut v = old;
                if !matches!(b, Shape::Names | Shape::Words) {
                    v.resize(blank.len(), String::new());
                }
                v
            }
            _ => blank,
        };
    }

    /// Would the row need an "and" of its own? Then it cannot be joined with others by "or".
    pub fn needs_and(&self) -> bool {
        match self.shape() {
            Shape::Raw => matches!(self.written(), Written::Clauses(_)) && search::parse(&self.values[0]).clauses.len() > 1,
            Shape::Date => self.op == Op::Between,
            Shape::Words if self.field == "has" => self.values.len() > 1,
            Shape::Words | Shape::Names => self.op == Op::Not && self.values.len() > 1,
            _ => false,
        }
    }

    /// The row as text; its own wording while nobody changed it.
    pub fn written(&self) -> Written {
        if let Some(r) = self.read.as_ref().filter(|r| r.field == self.field && r.op == self.op && r.values == self.values && r.unit == self.unit) {
            return Written::Clauses(r.clauses.clone());
        }
        let value = |i: usize| self.values.get(i).map_or("", |v| v.trim());
        // each term must be read back as what the row says
        let one = |text: String, ok: &dyn Fn(&Term) -> bool| if single(&text).is_some_and(|t| ok(&t)) { Written::Clauses(vec![text]) } else { Written::Invalid };
        let field_is = |t: &Term, not: bool, cmp: &dyn Fn(&Cmp) -> bool| t.negated == not && matches!(&t.kind, Kind::Field(f, c) if f == self.field && cmp(c));
        let sign = match self.op {
            Op::AtLeast => ">=",
            Op::AtMost => "<=",
            _ => "",
        };
        match self.shape() {
            Shape::Raw => {
                let t = value(0);
                let tokens: Vec<&str> = search_fields::tokens_with_gaps(t).into_iter().filter(|(_, token)| *token).map(|(t, _)| t).collect();
                if t.is_empty() {
                    Written::Empty
                } else if t.matches('"').count() % 2 != 0 || tokens.first().is_some_and(|t| is_or(t)) || tokens.last().is_some_and(|t| is_or(t)) || search::parse(t).clauses.is_empty() {
                    // open quotes or an "or" at the end would swallow the next row
                    Written::Invalid
                } else {
                    Written::Clauses(vec![t.to_string()])
                }
            }
            Shape::Stars | Shape::Number => {
                if value(0).is_empty() || (self.op == Op::Between && value(1).is_empty()) {
                    return Written::Empty;
                }
                if self.op == Op::Between {
                    one(format!("{}:{}-{}", self.field, value(0), value(1)), &|t| field_is(t, false, &|c| matches!(c, Cmp::Between(..))))
                } else {
                    let want = if sign.is_empty() { "=" } else { sign };
                    one(format!("{}:{sign}{}", self.field, value(0)), &|t| field_is(t, false, &|c| matches!(c, Cmp::Number(op, _) if *op == want)))
                }
            }
            Shape::Date => {
                if value(0).is_empty() || (self.op == Op::Between && value(1).is_empty()) {
                    return Written::Empty;
                }
                if !is_day(value(0)) || (self.op == Op::Between && !is_day(value(1))) {
                    return Written::Invalid;
                }
                if self.op == Op::Between {
                    let (a, b) = (value(0).min(value(1)), value(0).max(value(1)));
                    Written::Clauses(vec![format!("date:>={a}"), format!("date:<={b}")])
                } else {
                    Written::Clauses(vec![format!("date:{sign}{}", value(0))])
                }
            }
            Shape::Age => {
                let n = value(0);
                if n.is_empty() {
                    Written::Empty
                } else if n.len() > 6 || !n.bytes().all(|b| b.is_ascii_digit()) {
                    Written::Invalid
                } else {
                    Written::Clauses(vec![format!("{}:{}{n}{}", self.field, if self.op == Op::InLast { "<" } else { ">" }, self.unit)])
                }
            }
            Shape::Text => {
                let v = value(0);
                let not = self.op == Op::HasNot;
                let minus = if not { "-" } else { "" };
                if v.is_empty() {
                    Written::Empty
                } else if v.contains('"') {
                    Written::Invalid
                } else if self.field == TEXT {
                    let text = v.trim_end_matches('*');
                    one(format!("{minus}{}", free_word(v)), &|t| t.negated == not && matches!(&t.kind, Kind::Word { text: w, .. } if w == text))
                } else {
                    one(format!("{minus}{}:{}", self.field, quoted(v)), &|t| field_is(t, not, &|c| *c == Cmp::Text(search::fold_text(v))))
                }
            }
            Shape::Words | Shape::Names => {
                if self.values.is_empty() {
                    return Written::Empty;
                }
                let has = self.field == "has";
                let term = |v: &String| match self.shape() {
                    _ if self.op == Op::InYear => format!("year:{v}"),
                    Shape::Names => format!("{}:=\"{v}\"", self.field),
                    _ if has && self.op == Op::Not => format!("no:{v}"),
                    _ => format!("{}:{v}", self.field),
                };
                if self.values.iter().any(|v| v.trim().is_empty() || v.contains('"')) {
                    return Written::Invalid;
                }
                let terms = self.values.iter().map(term);
                Written::Clauses(if has {
                    terms.collect()
                } else if self.op == Op::Not {
                    terms.map(|t| format!("-{t}")).collect()
                } else {
                    vec![terms.collect::<Vec<_>>().join(" | ")]
                })
            }
        }
    }

    /// The row alone as a rule (for its own number of photos).
    pub fn alone(&self) -> Option<String> {
        match self.written() {
            Written::Clauses(c) => Some(c.join(" ")),
            _ => None,
        }
    }

    /// Remember the wording the row was read from.
    fn read_from(mut self, clauses: Vec<String>) -> Row {
        self.read = Some(Box::new(Read { field: self.field, op: self.op, values: self.values.clone(), unit: self.unit, clauses }));
        self
    }

    /// Wording the row was read from (reading only: nothing is changed yet).
    fn wording(&mut self) -> &mut Vec<String> {
        &mut self.read.get_or_insert_with(|| Box::new(Read { field: self.field, op: self.op, values: self.values.clone(), unit: self.unit, clauses: Vec::new() })).clauses
    }
}

fn shape(field: &str, op: Op) -> Shape {
    match (field, op) {
        (RAW, _) => Shape::Raw,
        (TEXT, _) | (_, Op::Has | Op::HasNot) => Shape::Text,
        ("rating", _) => Shape::Stars,
        (_, Op::InLast | Op::Before) => Shape::Age,
        (_, Op::InYear) => Shape::Names,
        ("date", _) => Shape::Date,
        (f, _) if !words(f).is_empty() => Shape::Words,
        (f, _) if is_number(f) => Shape::Number,
        _ => Shape::Names,
    }
}

/// Why "one is enough" cannot be chosen now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotAny {
    Groups,
    /// a date "between"
    Between,
    /// "is not" with several values
    Not,
    /// "present" with several values
    Has,
    /// a search expression of several conditions
    Expression,
}

/// A whole rule. Never empty clauses; several rows in one clause are a group ("one of these is enough").
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rule {
    /// one condition is enough (then every clause has one row)
    pub any: bool,
    pub clauses: Vec<Vec<Row>>,
}

impl Rule {
    pub fn rows(&self) -> impl Iterator<Item = &Row> {
        self.clauses.iter().flatten()
    }

    /// Is row(s) of this clause joined with others by "or"?
    pub fn in_or(&self, clause: usize) -> bool {
        self.any || self.clauses.get(clause).is_some_and(|c| c.len() > 1)
    }

    pub fn not_any(&self) -> Option<NotAny> {
        if self.clauses.iter().any(|c| c.len() > 1) {
            return Some(NotAny::Groups);
        }
        self.rows().find(|r| r.needs_and()).map(|r| match (r.shape(), r.field) {
            (Shape::Raw, _) => NotAny::Expression,
            (Shape::Date, _) => NotAny::Between,
            (_, "has") => NotAny::Has,
            _ => NotAny::Not,
        })
    }

    /// Remove a row; its clause goes with the last one.
    pub fn remove(&mut self, clause: usize, row: usize) {
        if self.clauses.get(clause).is_some_and(|c| row < c.len()) {
            self.clauses[clause].remove(row);
            if self.clauses[clause].is_empty() {
                self.clauses.remove(clause);
            }
        }
    }

    /// The rule as text. Empty rows count for nothing; `None`: a row holds something the search does not understand.
    pub fn write(&self) -> Option<String> {
        let mut clauses: Vec<String> = Vec::new();
        let mut any: Vec<String> = Vec::new();
        for clause in &self.clauses {
            let mut rows: Vec<Vec<String>> = Vec::new();
            for r in clause {
                match r.written() {
                    Written::Empty => {}
                    Written::Invalid => return None,
                    Written::Clauses(_) if self.in_or_with(clause) && r.needs_and() => return None,
                    Written::Clauses(c) => rows.push(c),
                }
            }
            if self.any {
                any.extend(rows.into_iter().flatten());
            } else if clause.len() > 1 && rows.len() > 1 {
                clauses.push(rows.concat().join(" | "));
            } else {
                clauses.extend(rows.into_iter().flatten());
            }
        }
        Some(if self.any { any.join(" | ") } else { clauses.join(" ") })
    }

    fn in_or_with(&self, clause: &[Row]) -> bool {
        self.any || clause.len() > 1
    }

    /// Read a rule. Always succeeds: what has no row becomes a search expression.
    pub fn read(text: &str) -> Rule {
        let query = search::parse(text);
        let rule = read_rows(text);
        if rule.write().is_some_and(|w| search::parse(&w) == query) {
            return rule;
        }
        let text = text.trim();
        Rule { any: false, clauses: if text.is_empty() { Vec::new() } else { vec![vec![Row::raw(text).read_from(vec![text.to_string()])]] } }
    }
}

/// The single terms of a rule in their own wording, grouped into clauses exactly as `parse` does.
fn split(text: &str) -> Vec<Vec<String>> {
    let mut clauses: Vec<Vec<String>> = Vec::new();
    let mut or_follows = false;
    for (token, _) in search_fields::tokens_with_gaps(text).into_iter().filter(|(_, is_token)| *is_token) {
        if is_or(token) {
            or_follows = true;
            continue;
        }
        let terms: Vec<String> = if token.contains('"') {
            // quotes left open: closed here, so that nothing behind them is swallowed
            let close = if token.matches('"').count() % 2 != 0 { "\"" } else { "" };
            vec![format!("{token}{close}")]
        } else {
            // a|b without spaces; a minus before it belongs to every part
            let (not, rest) = token.strip_prefix('-').filter(|r| !r.is_empty()).map_or(("", token), |r| ("-", r));
            rest.split('|').filter(|p| !p.is_empty()).map(|p| format!("{not}{p}")).collect()
        };
        // `camera:` without a value is no condition
        let terms: Vec<String> = terms.into_iter().filter(|t| !search::parse(t).clauses.is_empty()).collect();
        if terms.is_empty() {
            continue;
        }
        match clauses.last_mut().filter(|_| or_follows) {
            Some(last) => last.extend(terms),
            None => clauses.push(terms),
        }
        or_follows = false;
    }
    clauses
}

fn read_rows(text: &str) -> Rule {
    let mut clauses: Vec<Vec<Row>> = Vec::new();
    for terms in split(text) {
        let mut rows: Vec<Row> = Vec::new();
        for t in terms {
            let mut row = read_term(&t).unwrap_or_else(|| Row::raw(&t)).read_from(vec![t.clone()]);
            // neighbours that say one thing together: "is" with several values, a search expression
            if let Some(last) = rows.last_mut().filter(|l| l.field == row.field && l.op == row.op) {
                let joined = match row.shape() {
                    Shape::Raw => {
                        last.values[0] = format!("{} | {t}", last.values[0]);
                        true
                    }
                    Shape::Words | Shape::Names if row.op != Op::Not && row.field != "has" && !last.values.contains(&row.values[0]) => {
                        last.values.append(&mut row.values);
                        true
                    }
                    _ => false,
                };
                if joined {
                    let wording = std::mem::take(last.wording());
                    let values = last.values.clone();
                    let mut all = Row { read: None, values, ..last.clone() };
                    all = all.read_from(vec![format!("{} | {t}", wording.join(" "))]);
                    *last = all;
                    continue;
                }
            }
            rows.push(row);
        }
        // neighbouring clauses that say one thing together: "is not" with several values, a date between
        if let (Some([last]), [row]) = (clauses.last_mut().map(Vec::as_mut_slice), rows.as_slice()) {
            let joined = if last.field == row.field && last.op == row.op && (row.op == Op::Not || row.field == "has") && matches!(row.shape(), Shape::Words | Shape::Names) && !last.values.contains(&row.values[0]) {
                Some((row.op, [last.values.clone(), row.values.clone()].concat()))
            } else if last.field == "date" && row.field == "date" && (last.op, row.op) == (Op::AtLeast, Op::AtMost) && last.values[0] <= row.values[0] {
                Some((Op::Between, vec![last.values[0].clone(), row.values[0].clone()]))
            } else {
                None
            };
            if let Some((op, values)) = joined {
                let mut wording = std::mem::take(last.wording());
                wording.extend(row.read.iter().flat_map(|r| r.clauses.clone()));
                *last = Row { op, values, read: None, ..last.clone() }.read_from(wording);
                continue;
            }
        }
        clauses.push(rows);
    }
    if clauses.len() == 1 && clauses[0].len() > 1 {
        return Rule { any: true, clauses: clauses.remove(0).into_iter().map(|r| vec![r]).collect() };
    }
    Rule { any: false, clauses }
}

/// One term as a row; `None`: it has none.
fn read_term(text: &str) -> Option<Row> {
    let term = single(text)?;
    let not = term.negated;
    let row = |field: &'static str, op: Op, values: Vec<String>| Some(Row { id: next_id(), field, op, values, unit: 'd', read: None });
    let (id, cmp) = match &term.kind {
        // spaces at the ends of a phrase count for the search, a field would lose them
        Kind::Word { text, .. } if text.trim() != text => return None,
        Kind::Word { text, prefix, .. } => {
            let star = if *prefix { "*" } else { "" };
            return row(TEXT, if not { Op::HasNot } else { Op::Has }, vec![format!("{text}{star}")]);
        }
        Kind::Field(f, cmp) => (search_fields::field_def(f)?.id, cmp),
    };
    // an unknown word silently means "none" to the search: shown as it stands, never as a choice
    if !search::value_understood(id, cmp) {
        return None;
    }
    // the value as it was typed
    let typed = {
        let t = text.strip_prefix('-').unwrap_or(text);
        let (at, colon) = t.char_indices().find(|(_, c)| matches!(c, ':' | '：'))?;
        t[at + colon.len_utf8()..].replace('"', "").replace('：', ":").trim().to_string()
    };
    let positive = |r: Option<Row>| r.filter(|_| !not);
    let is = if not { Op::Not } else { Op::Is };
    if EXACT_FIELDS.contains(&id) {
        return match cmp {
            Cmp::Exact(_) => row(id, is, vec![typed.strip_prefix('=')?.trim().to_string()]).filter(|r| !r.values[0].is_empty()),
            _ => row(id, if not { Op::HasNot } else { Op::Has }, vec![typed]),
        };
    }
    match (id, cmp) {
        ("has" | "no", Cmp::Text(t)) => {
            let what = match search_fields::field_id(t) {
                Some("keyword") => "keyword",
                Some("person") => "person",
                _ => return None,
            };
            positive(row("has", if id == "has" { Op::Is } else { Op::Not }, vec![what.into()]))
        }
        ("flag", Cmp::Text(t)) => row(id, is, vec![["rejected", "none", "picked"][(search::flag_value(t)? + 1) as usize].into()]),
        ("label", Cmp::Text(t)) => row(id, is, vec![["none", "red", "yellow", "green", "blue", "purple"].get(search::label_value(t)? as usize)?.to_string()]),
        ("ai", Cmp::Text(t)) => row(id, is, vec![["reject", "medium", "good"].get(crate::ai::quality(t)? as usize)?.to_string()]),
        ("time", Cmp::Text(t)) => row(id, is, vec![search_fields::TIME_OF_DAY[search_fields::time_of_day_named(t)? as usize].into()]),
        ("month" | "weekday", Cmp::Number("=", n)) => {
            let v = format!("{n}");
            row(id, is, vec![words(id).iter().find(|w| **w == v)?.to_string()])
        }
        ("year", Cmp::Number("=", n)) if !not && *n >= 1000.0 && *n <= 9999.0 && n.fract() == 0.0 => row("date", Op::InYear, vec![format!("{n}")]),
        ("edited" | "imported" | "date", Cmp::Text(t)) if search::holds_age(&Query { clauses: vec![vec![term.clone()]] }) => {
            let (op, rest) = if let Some(r) = t.strip_prefix('<') { (Op::InLast, r) } else { (Op::Before, t.strip_prefix('>')?) };
            let unit = rest.chars().last().filter(|c| matches!(c, 'h' | 'd' | 'w' | 'm' | 'y'))?;
            let n = &rest[..rest.len() - 1];
            if not || n.is_empty() || n.len() > 6 || !n.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            row(id, op, vec![n.into()]).map(|r| Row { unit, ..r })
        }
        ("date", Cmp::Text(t)) => {
            let (op, day) = if let Some(d) = t.strip_prefix(">=") {
                (Op::AtLeast, d)
            } else if let Some(d) = t.strip_prefix("<=") {
                (Op::AtMost, d)
            } else {
                (Op::Equal, t.as_str())
            };
            positive(row(id, op, vec![day.into()])).filter(|_| is_day(day))
        }
        ("rating", Cmp::Number(op, n)) if (0.0..=5.0).contains(n) && n.fract() == 0.0 => positive(row(id, number_op(op)?, vec![format!("{n}")])),
        (_, Cmp::Number(op, _)) if is_number(id) => positive(row(id, number_op(op)?, vec![typed.trim_start_matches(['<', '>', '=']).trim().to_string()])),
        (_, Cmp::Between(..)) if is_number(id) => {
            let (a, b) = typed.split_once('-')?;
            positive(row(id, Op::Between, vec![a.trim().into(), b.trim().into()]))
        }
        _ => None,
    }
}

fn number_op(op: &str) -> Option<Op> {
    Some(match op {
        ">=" => Op::AtLeast,
        "<=" => Op::AtMost,
        "=" => Op::Equal,
        _ => return None,
    })
}

#[cfg(test)]
#[path = "rule_rows_test.rs"]
mod tests;
