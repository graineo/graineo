//! The rule of a smart collection in words: names of the fields, comparisons and values, the rule as parts for the strip
//! above the photos, as lines for the card in the list, and the name proposed for a new smart collection. Draws nothing.
//! Submodule of `library_ui`.

use library::rule_rows::{self as rows, NotAny, Op, Row, Rule, Shape, Written};

use crate::menu::i18n;

/// Longest proposed name (characters).
const NAME_MAX: usize = 60;

/// Name of a field.
pub(super) fn field(id: &str) -> &'static str {
    match id {
        rows::RAW => crate::tr("Suchausdruck"),
        rows::TEXT => crate::tr("Suchtext"),
        "date" => crate::tr("Aufnahmedatum"),
        "has" => crate::tr("Ist vorhanden"),
        _ => super::search_suggest::field_text(id).0,
    }
}

/// Head of a group of fields in the menu.
pub(super) fn group(id: &str) -> &'static str {
    match id {
        "rating" => crate::tr("BEWERTUNG"),
        "time" => crate::tr("ZEIT"),
        "content" => crate::tr("INHALT"),
        "camera" => crate::tr("KAMERA"),
        _ => crate::tr("ABLAGE"),
    }
}

/// Name of a comparison.
pub(super) fn op(field: &str, op: Op) -> &'static str {
    match (field, op) {
        ("has", Op::Is) => crate::tr("ja"),
        ("has", _) => crate::tr("nein"),
        ("date", Op::AtLeast) => crate::tr("seit"),
        ("date", Op::AtMost) => crate::tr("bis"),
        ("date", Op::Equal) => crate::tr("am"),
        (_, Op::Is) => crate::tr("ist"),
        (_, Op::Not) => crate::tr("ist nicht"),
        (_, Op::Has) => crate::tr("enthält"),
        (_, Op::HasNot) => crate::tr("enthält nicht"),
        (_, Op::AtLeast) => crate::tr("mindestens"),
        (_, Op::Equal) => crate::tr("genau"),
        (_, Op::AtMost) => crate::tr("höchstens"),
        (_, Op::Between) => crate::tr("zwischen"),
        (_, Op::InYear) => crate::tr("im Jahr"),
        (_, Op::InLast) => crate::tr("in den letzten"),
        (_, Op::Before) => crate::tr("vor mehr als"),
    }
}

/// Unit of an age, as it stands after "in the last" and "more than … ago".
pub(super) fn unit(unit: char) -> &'static str {
    match unit {
        'h' => crate::tr("Stunden"),
        'w' => crate::tr("Wochen"),
        'm' => crate::tr("Monaten"),
        'y' => crate::tr("Jahren"),
        _ => crate::tr("Tagen"),
    }
}

/// "30 days", "1 week".
fn age(n: &str, u: char) -> String {
    match (n, u) {
        ("1", 'h') => crate::tr("1 Stunde").into(),
        ("1", 'w') => crate::tr("1 Woche").into(),
        ("1", 'm') => crate::tr("1 Monat").into(),
        ("1", 'y') => crate::tr("1 Jahr").into(),
        ("1", _) => crate::tr("1 Tag").into(),
        _ => format!("{n} {}", unit(u)),
    }
}

/// A value as it is shown: fixed words by name, days in the format of the language, names as they are.
pub(super) fn value(field: &str, v: &str) -> String {
    let number = || v.parse::<u8>().unwrap_or(0);
    match (field, v) {
        ("flag", "picked") => crate::tr("Markiert").into(),
        ("flag", "rejected") => crate::tr("Abgelehnt").into(),
        ("flag", _) => crate::tr("Ohne Markierung").into(),
        ("label", "none") => crate::tr("Ohne Etikett").into(),
        ("label", _) => crate::label_names_ui::name(label_number(v)),
        ("ai", "good") => crate::tr("Gut").into(),
        ("ai", "medium") => crate::tr("Durchschnitt").into(),
        ("ai", _) => crate::tr("Ausschuss").into(),
        ("month", _) => super::month_name(&format!("0000-{:02}", number())),
        ("weekday", _) => crate::library_filter::weekday_name(number()).into(),
        ("time", "morning") => crate::tr("Morgen").into(),
        ("time", "day") => crate::tr("Tagsüber").into(),
        ("time", "evening") => crate::tr("Abend").into(),
        ("time", _) => crate::tr("Nacht").into(),
        ("has", "keyword") => crate::tr("Stichwörter").into(),
        ("has", _) => crate::tr("Personen").into(),
        ("date", _) => day_shown(v),
        _ => v.to_string(),
    }
}

/// Number of a colour label ("red" = 1; "none" = 0).
pub(super) fn label_number(v: &str) -> u8 {
    ["none", "red", "yellow", "green", "blue", "purple"].iter().position(|l| *l == v).unwrap_or(0) as u8
}

/// "2026-12-28" in the format of the language; anything else as it is.
pub(super) fn day_shown(v: &str) -> String {
    if !rows::is_day(v) {
        return v.to_string();
    }
    let n = |a: usize, e: usize| v[a..e].parse::<i32>().unwrap_or(0);
    i18n::format::date(i18n::language(), n(0, 4), n(5, 7) as u8, n(8, 10) as u8).unwrap_or_else(|| v.to_string())
}

/// A typed day as "2026-12-28": year first or, where the language writes it so, last ("28.12.2026", "28/12/26"). What is
/// no day comes back as typed.
pub(super) fn day_typed(typed: &str) -> String {
    let parts: Vec<&str> = typed.trim().split(['.', '/', '-', ' ']).filter(|p| !p.is_empty()).collect();
    let [a, b, c] = parts[..] else { return typed.to_string() };
    let (y, m, d) = if a.len() == 4 { (a, b, c) } else { (c, b, a) };
    let number = |s: &str| s.parse::<u32>().ok().filter(|_| s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit()));
    let (Some(y), Some(m), Some(d)) = (number(y).map(|n| if y.len() == 2 { 2000 + n } else { n }), number(m), number(d)) else { return typed.to_string() };
    let day = format!("{y:04}-{m:02}-{d:02}");
    if rows::is_day(&day) { day } else { typed.to_string() }
}

fn stars(v: &str) -> String {
    match v.trim().parse::<usize>() {
        Ok(n @ 1..=5) => "★".repeat(n),
        _ => v.trim().to_string(),
    }
}

/// The values of a row as one text.
fn values(r: &Row) -> String {
    let of = |i: usize| value(r.field, r.values.get(i).map_or("", |v| v.trim()));
    match r.shape() {
        Shape::Raw => of(0),
        Shape::Stars => stars(&of(0)),
        Shape::Age => age(&of(0), r.unit),
        Shape::Number | Shape::Date if r.op == Op::Between => format!("{} {} {}", of(0), crate::tr("und"), of(1)),
        Shape::Text => format!("„{}“", of(0)),
        Shape::Number | Shape::Date => of(0),
        Shape::Words | Shape::Names => {
            let and = r.op == Op::Not || r.field == "has";
            r.values.iter().map(|v| value(r.field, v)).collect::<Vec<_>>().join(&format!(" {} ", if and { crate::tr("und") } else { crate::tr("oder") }))
        }
    }
}

/// A row in words: (field and comparison, values). The first part is empty for a search expression.
pub(super) fn phrase(r: &Row) -> (String, String) {
    if r.field == "has" {
        // "Stichwörter vorhanden", "Stichwörter und Personen fehlen"
        return (values(r), if r.op == Op::Is { crate::tr("vorhanden") } else { crate::tr("fehlen") }.to_string());
    }
    let head = match r.field {
        rows::RAW => String::new(),
        f => format!("{} {}", field(f), op(f, r.op)),
    };
    (head, values(r))
}

/// The conditions of a rule in words, each with its alternatives; how they are joined: [`Rule::any`]. Rows with nothing
/// entered are left out.
pub(super) fn parts(rule: &Rule) -> Vec<Vec<(String, String)>> {
    rule.clauses.iter().map(|c| c.iter().filter(|r| r.written() != Written::Empty).map(phrase).collect::<Vec<_>>()).filter(|c| !c.is_empty()).collect()
}

/// The rule in words, one condition per line.
pub(super) fn lines(rule: &Rule) -> String {
    let join = if rule.any { crate::tr("oder") } else { crate::tr("und") };
    let or = format!(" {} ", crate::tr("oder"));
    let one = |c: Vec<(String, String)>| c.into_iter().map(|(h, v)| if h.is_empty() { v } else { format!("{h} {v}") }).collect::<Vec<_>>().join(&or);
    parts(rule).into_iter().enumerate().map(|(i, c)| if i == 0 { one(c) } else { format!("{join} {}", one(c)) }).collect::<Vec<_>>().join("\n")
}

/// A short name for the rule: what is asked for, without the comparisons ("SIGMA DP3 Merrill · ★★★ · Paris").
pub(super) fn proposal(rule: &Rule) -> String {
    let short = |r: &Row| {
        let (head, v) = phrase(r);
        match (r.shape(), r.field) {
            (Shape::Number, f) => format!("{} {v}", field(f)),
            (Shape::Age, _) | (_, "has") => format!("{head} {v}"),
            (Shape::Text, _) => r.values[0].trim().to_string(),
            _ => v,
        }
    };
    let name = rule.rows().filter(|r| r.written() != Written::Empty).map(short).collect::<Vec<_>>().join(" · ");
    if name.chars().count() > NAME_MAX { format!("{}…", name.chars().take(NAME_MAX - 1).collect::<String>().trim_end()) } else { name }
}

/// Why "one is enough" cannot be chosen.
pub(super) fn not_any(why: NotAny) -> &'static str {
    match why {
        NotAny::Groups => crate::tr("Geht nicht, solange es Gruppen gibt"),
        NotAny::Between => crate::tr("Geht nicht mit „zwischen“ beim Datum"),
        NotAny::Has => crate::tr("Geht nicht mit zwei Werten bei „Ist vorhanden“"),
        NotAny::Not => crate::tr("Geht nicht mit „ist nicht“ bei mehreren Werten"),
        NotAny::Expression => crate::tr("Geht nicht mit einem Suchausdruck aus mehreren Bedingungen"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_in_words() {
        let rule = Rule::read("camera:=\"SIGMA DP3 Merrill\" | camera:=\"SIGMA DP2 Merrill\" rating:>=3 -label:red -label:blue rating:5 | flag:picked date:<30d has:keyword time:>=20 | time:<=6");
        assert_eq!(
            lines(&rule),
            "Kamera ist SIGMA DP3 Merrill oder SIGMA DP2 Merrill\nund Sterne mindestens ★★★\nund Etikett ist nicht Rot und Blau\nund Sterne genau ★★★★★ oder Markierung ist Markiert\nund Aufnahmedatum in den letzten 30 Tagen\nund Stichwörter vorhanden\nund time:>=20 | time:<=6"
        );
        assert_eq!(proposal(&Rule::read("camera:=X100V rating:>=3 keyword:=Paris iso:>=800 imported:<1w")), "X100V · ★★★ · Paris · ISO 800 · Importiert in den letzten 1…");
        assert!(proposal(&Rule { any: false, clauses: vec![vec![Row::new("rating")]] }).is_empty());
        assert_eq!(lines(&Rule::read("rating:5 | label:green")), "Sterne genau ★★★★★\noder Etikett ist Grün");
    }

    #[test]
    fn typed_days() {
        for (typed, day) in [("28.12.2026", "2026-12-28"), ("1.2.26", "2026-02-01"), ("2026-12-28", "2026-12-28"), ("28/12/2026", "2026-12-28"), ("2026/1/2", "2026-01-02"), ("30.02.2026", "30.02.2026"), ("2026", "2026"), ("1.2.", "1.2."), ("morgen", "morgen")] {
            assert_eq!(day_typed(typed), day);
        }
        assert_eq!(day_shown("2026-12-28"), "28.12.2026");
        assert_eq!(day_typed(&day_shown("2026-12-28")), "2026-12-28");
    }
}
