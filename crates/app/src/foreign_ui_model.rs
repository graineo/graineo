//! Model of the foreign-label interface (pure functions, no drawing): which values of another program map to which
//! graineo label, what is still open, which labels combine two foreign values, the one-line summaries of a scan and
//! of a takeover. The drawing lives in `foreign_ui_mapping.rs` (questions and the table "Alle Zuordnungen"),
//! `foreign_ui_catalog.rs` (catalog window), `foreign_ui_banner.rs` (notice band) and `foreign_ui_prefs.rs`.
//!
//! Rules (decisions of 13.12.2026): a value without a clear match is never mapped silently – without an answer it
//! stays open (raw value kept, no label); a suggestion is only shown, never applied; answers are remembered per
//! program (`library::foreign_label_map`).

use library::foreign_label_map::{self, Mapping, Program, Reason};
use library::foreign_questions::Choice;
use library::label_names::LabelNames;

/// What a foreign value becomes in graineo (the choice shown in a row).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// no answer yet: the raw value is kept, no label
    Open,
    Label(u8),
    Keyword,
    RememberOnly,
    Ignore,
}

impl Target {
    pub fn of(choice: Option<Choice>) -> Target {
        match choice {
            None => Target::Open,
            Some(Choice::Label(n)) => Target::Label(n),
            Some(Choice::Keyword) => Target::Keyword,
            Some(Choice::RememberOnly) => Target::RememberOnly,
            Some(Choice::Ignore) => Target::Ignore,
        }
    }

    pub fn choice(self) -> Option<Choice> {
        match self {
            Target::Open => None,
            Target::Label(n) => Some(Choice::Label(n)),
            Target::Keyword => Some(Choice::Keyword),
            Target::RememberOnly => Some(Choice::RememberOnly),
            Target::Ignore => Some(Choice::Ignore),
        }
    }

    /// The choices of the target menu, in this order.
    pub const MENU: [Target; 8] = [Target::Label(1), Target::Label(2), Target::Label(3), Target::Label(4), Target::Label(5), Target::Keyword, Target::RememberOnly, Target::Ignore];
}

/// Why a row has its target (column "Regel").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// one of graineo's colours or an own name: no question
    Table,
    /// the user answered (remembered for the program)
    Answered,
    /// waits for an answer
    Open,
}

/// One foreign value of a program with its photos.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub program: Program,
    /// the value as the program stores it ("6", "Pink", "3")
    pub native: String,
    /// shown name ("Pink", "Magenta", "Etikett 3" is never needed: Nikon digits have colours)
    pub name: String,
    /// canonical colour key ("pink"), for the dot
    pub colour: Option<String>,
    pub count: usize,
    pub target: Target,
    pub rule: Rule,
    /// what the value maps to without a remembered answer: `Some(n)` direct, `None` = asked
    pub direct: Option<u8>,
    /// graineo labels nearest first, for the suggestion (asked values only)
    pub candidates: Vec<u8>,
}

impl Row {
    pub fn is_open(&self) -> bool {
        self.target == Target::Open
    }
}

/// A value of one program as a scan or the library counts it: (raw value, photos).
pub type Count = (String, usize);

/// The rows for `program` from its counted values; `saved` gives the remembered answer for a raw value. Empty values
/// and "none" are not rows (photos without a label are "ohne" in the summaries). Most photos first.
pub fn rows(program: Program, values: &[Count], saved: impl Fn(&str) -> Option<Choice>, names: &LabelNames) -> Vec<Row> {
    let mut out: Vec<Row> = Vec::new();
    for (native, n) in values {
        let key = foreign_label_map::saved_key(native);
        if key.is_empty() {
            continue;
        }
        // one row per value, whatever its spelling
        if let Some(r) = out.iter_mut().find(|r| foreign_label_map::saved_key(&r.native) == key) {
            r.count += n;
            continue;
        }
        let m = foreign_label_map::map(program, native, None, names);
        if matches!(m, Mapping::Mapped { reason: Reason::NoLabel, .. }) {
            continue;
        }
        let (direct, candidates) = match &m {
            Mapping::Mapped { label, .. } => (Some(*label), Vec::new()),
            Mapping::Ambiguous { candidates } => (None, candidates.clone()),
            Mapping::Unmapped => (None, Vec::new()),
        };
        let (target, rule) = match saved(native) {
            Some(c) => (Target::of(Some(c)), Rule::Answered),
            None => match direct {
                Some(l) => (Target::Label(l), Rule::Table),
                None => (Target::Open, Rule::Open),
            },
        };
        out.push(Row {
            program,
            native: native.clone(),
            name: display_name(program, native),
            colour: foreign_label_map::canonical(program, native).map(|c| c.key().to_string()).filter(|c| c != "none"),
            count: *n,
            target,
            rule,
            direct,
            candidates,
        });
    }
    out.sort_by(|a, b| b.count.cmp(&a.count).then(a.name.cmp(&b.name)));
    out
}

/// German key of a canonical colour ("pink" → "Pink"), translated at the place it shows.
pub fn colour_word(key: &str) -> &'static str {
    match key {
        "red" => "Rot",
        "orange" => "Orange",
        "yellow" => "Gelb",
        "green" => "Grün",
        "blue" => "Blau",
        "pink" => "Pink",
        "purple" => "Lila",
        "cyan" => "Cyan",
        "brown" => "Braun",
        "gray" => "Grau",
        "magenta" => "Magenta",
        _ => "",
    }
}

/// Shown name of a foreign value: a stored number (Capture One, Nikon) by its colour, in the interface language
/// ("Orange", Nikon 8 "Magenta"); a text as the program wrote it ("Pink", "Kunde").
pub fn display_name(program: Program, native: &str) -> String {
    let t = native.trim();
    if t.parse::<u8>().is_err() {
        return t.to_string();
    }
    let key = if program == Program::Nikon && t == "8" { Some("magenta".to_string()) } else { foreign_label_map::canonical(program, t).map(|c| c.key().to_string()) };
    match key.as_deref().map(colour_word).filter(|w| !w.is_empty()) {
        Some(w) => crate::tr(w).to_string(),
        None => t.to_string(),
    }
}

/// (values mapped or answered, values open).
pub fn tally(rows: &[Row]) -> (usize, usize) {
    let open = rows.iter().filter(|r| r.is_open()).count();
    (rows.len() - open, open)
}

/// The suggestion for an open row: the nearest graineo colour, never applied by itself.
pub fn suggestion(row: &Row) -> Option<u8> {
    row.candidates.first().copied().filter(|_| row.is_open())
}

/// Names of the other values that already lead to label `label` (for "Gelb fasst Orange und Gelb zusammen").
pub fn others_on(rows: &[Row], label: u8, except: &str) -> Vec<String> {
    rows.iter().filter(|r| r.target == Target::Label(label) && r.native != except).map(|r| r.name.clone()).collect()
}

/// Labels that combine two or more foreign values: (label, their names).
pub fn combined(rows: &[Row]) -> Vec<(u8, Vec<String>)> {
    (1..=5u8)
        .filter_map(|l| {
            let names: Vec<String> = rows.iter().filter(|r| r.target == Target::Label(l)).map(|r| r.name.clone()).collect();
            (names.len() >= 2).then_some((l, names))
        })
        .collect()
}

/// Own names for the label set "Eigene" after the program (label n → the names leading to it, "/"-joined); `None`
/// when that would only repeat colour words (then the action is not offered).
pub fn names_after(rows: &[Row]) -> Option<[String; 5]> {
    let mut out: [String; 5] = Default::default();
    let mut any_own = false;
    for l in 1..=5u8 {
        let names: Vec<&Row> = rows.iter().filter(|r| r.target == Target::Label(l)).collect();
        any_own |= names.iter().any(|r| r.colour.is_none());
        out[l as usize - 1] = names.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(" / ");
    }
    any_own.then_some(out)
}

/// Shown name of a program (proper names, not translated).
pub fn program_name(p: Program) -> &'static str {
    library::foreign_import::program_name(p)
}

/// German key of a graineo label target for the menu ("Gelb", "Stichwort", "Nur merken", "Ignorieren", "offen").
pub fn target_key(t: Target) -> &'static str {
    match t {
        Target::Open => "offen",
        Target::Label(n) => library::label_names::COLOR_WORDS[(n as usize).min(5)],
        Target::Keyword => "Stichwort",
        Target::RememberOnly => "Nur merken",
        Target::Ignore => "Ignorieren",
    }
}

/// "1 Farbe" / "3 Farben".
/// Own keys for the count: the bare word "Farben" is also a row heading, which other languages capitalise.
pub fn colours(n: usize) -> String {
    let num = crate::dialog::number(n);
    if n == 1 { crate::trf!("{n} Farbe", n = num) } else { crate::trf!("{n} Farben", n = num) }
}

/// The one line above the questions: "7 Farben erkannt, zugeordnet" when nothing is open, otherwise
/// "2 Farben ohne Entsprechung · 5 zugeordnet".
pub fn summary_line(rows: &[Row]) -> String {
    let (done, open) = tally(rows);
    if open == 0 {
        crate::trf!("{a} erkannt, zugeordnet", a = colours(done))
    } else {
        let head = if open == 1 { crate::tr("1 Farbe ohne Entsprechung").to_string() } else { crate::trf!("{n} Farben ohne Entsprechung", n = crate::dialog::number(open)) };
        crate::trf!("{a} · {b} zugeordnet", a = head, b = crate::dialog::number(done))
    }
}

/// The notice band: "3 Etiketten brauchen eine Zuordnung · 412 Fotos".
pub fn banner_line(values: usize, photos: usize) -> String {
    let head = if values == 1 { crate::tr("1 Etikett braucht eine Zuordnung").to_string() } else { crate::trf!("{n} Etiketten brauchen eine Zuordnung", n = crate::dialog::number(values)) };
    format!("{head} · {}", crate::dialog::count(photos, "Foto", "Fotos"))
}

/// Should the band show? Not while nothing is open, nor after it was closed for exactly this state (it comes back
/// when more photos wait than when it was closed).
pub fn banner_visible(open: (usize, usize), dismissed_at: Option<usize>) -> bool {
    open.1 > 0 && dismissed_at.is_none_or(|d| open.1 > d)
}

/// One line of the result of a takeover: "18 392 Fotos aus Capture One · 312 virtuelle Kopien · 38 Sammlungen ·
/// 20 nicht gefunden". The numbers come from the report and add up (`Counts::adds_up`).
pub fn result_line(r: &library::foreign_import::Report) -> String {
    crate::show_text(&result_text(r))
}

pub(crate) fn result_text(r: &library::foreign_import::Report) -> engine::text::Text {
    use engine::text::Text;
    let program = Program::from_key(&r.program).map(program_name).unwrap_or("?");
    let count = crate::activity_done::count;
    let mut parts = vec![engine::text!("{a} aus {p}", a = count(r.photos.added + r.photos.present, "Foto", "Fotos"), p = program)];
    let copies = r.copies.added + r.copies.present;
    if copies > 0 { parts.push(count(copies, "virtuelle Kopie", "virtuelle Kopien")); }
    if r.collections_created > 0 { parts.push(count(r.collections_created, "Sammlung", "Sammlungen")); }
    if r.photos.not_found > 0 { parts.push(engine::text!("{n} nicht gefunden", n = crate::dialog::number(r.photos.not_found))); }
    if r.conflict_count > 0 { parts.push(count(r.conflict_count, "Konflikt", "Konflikte")); }
    if r.open_labels > 0 { parts.push(count(r.open_labels, "Foto mit offenem Etikett", "Fotos mit offenem Etikett")); }
    if r.cancelled { parts.push(Text::of("abgebrochen")); }
    let mut joined = Vec::new();
    for (i, part) in parts.into_iter().enumerate() {
        if i > 0 { joined.push(Text::Verbatim(" · ".to_string())); }
        joined.push(part);
    }
    Text::Parts(joined)
}

/// The lines under "Details": each kind with its parts, so the numbers can be checked (they add up to the total).
pub fn detail_lines(r: &library::foreign_import::Report) -> Vec<String> {
    let counts = |head: &str, c: &library::foreign_import::Counts| {
        let mut parts = vec![crate::trf!("{n} neu", n = crate::dialog::number(c.added)), crate::trf!("{n} schon da", n = crate::dialog::number(c.present))];
        for (n, key) in [(c.not_found, "{n} nicht gefunden"), (c.skipped, "{n} ausgelassen"), (c.failed, "{n} fehlgeschlagen"), (c.left, "{n} nicht erreicht")] {
            if n > 0 {
                parts.push(crate::menu::i18n::fill(crate::tr(key), &[("n", &crate::dialog::number(n))]));
            }
        }
        format!("{}: {} = {}", crate::tr(head), crate::dialog::number(c.total), parts.join(" + "))
    };
    let mut v = vec![counts("Fotos", &r.photos)];
    if r.copies.total > 0 {
        v.push(counts("Virtuelle Kopien", &r.copies));
    }
    if !r.smart_albums.is_empty() {
        v.push(crate::trf!("Smart-Alben nicht übernommen: {a}", a = r.smart_albums.join(", ")));
    }
    for c in r.conflicts.iter().take(20) {
        v.push(crate::trf!("Konflikt: {a} ({b})", a = c.name, b = c.fields.iter().map(|f| field_name(f)).collect::<Vec<_>>().join(", ")));
    }
    if r.conflict_count > 20 {
        v.push(crate::trf!("… und {n} weitere Konflikte", n = crate::dialog::number(r.conflict_count - 20)));
    }
    for m in r.missing.iter().take(10) {
        // a file name only (no paths in messages)
        // also a path recorded on another system ("D:\\Fotos\\x.ORF")
        let name = m.rsplit(['/', '\\']).next().unwrap_or(m).to_string();
        v.push(crate::trf!("Nicht gefunden: {a}", a = name));
    }
    if r.missing.len() > 10 {
        v.push(crate::trf!("… und {n} weitere nicht gefunden", n = crate::dialog::number(r.missing.len() - 10)));
    }
    v
}

fn field_name(key: &str) -> String {
    crate::tr(match key {
        "stars" => "Sterne",
        "flag" => "Markierung",
        "label" => "Etikett",
        "keywords" => "Stichwörter",
        "title" => "Titel",
        "caption" => "Beschreibung",
        _ => "?",
    })
    .to_string()
}

/// Counted values of a scan for one program: the raw values seen per colour with their photos (the scan counts per
/// colour; one raw value per colour is the rule, the first stands for all).
pub fn scan_counts(scan: &foreign_catalog::ForeignScan) -> Vec<Count> {
    scan.labels.iter().filter_map(|(_, (natives, n))| natives.iter().next().map(|v| (v.clone(), *n))).collect()
}

/// Compact summary lines of a scan: (head, text).
pub fn scan_lines(scan: &foreign_catalog::ForeignScan) -> Vec<(&'static str, String)> {
    let n = crate::dialog::number;
    let mut v = Vec::new();
    let originals = scan.photos - scan.virtual_copies;
    // "27 Fotos + 2 virtuelle Kopien": the rows below (stars, colours, files) count both
    let mut photos = crate::dialog::count(originals, "Foto", "Fotos");
    if scan.virtual_copies > 0 {
        photos += &format!(" + {}", crate::dialog::count(scan.virtual_copies, "virtuelle Kopie", "virtuelle Kopien"));
    }
    if scan.trashed_skipped > 0 {
        photos += &format!(" · {}", crate::trf!("{a} im Papierkorb, nicht gezählt", a = n(scan.trashed_skipped)));
    }
    v.push(("Fotos", photos));
    // variants that are not virtual copies are not taken over (and not counted above)
    if scan.other_variants_skipped > 0 {
        v.push(("Varianten", crate::trf!("{a} weitere ausgelassen", a = n(scan.other_variants_skipped))));
    }
    let stars: Vec<String> = (1..=5).filter(|s| scan.ratings[*s] > 0).map(|s| format!("{s}★ {}", n(scan.ratings[s]))).collect();
    let unrated = scan.unrated + scan.ratings[0];
    v.push(("Sterne", format!("{} · {}", if stars.is_empty() { "–".to_string() } else { stars.join(" · ") }, crate::trf!("ohne {a}", a = n(unrated)))));
    let labelled: usize = scan.labels.values().map(|(_, c)| c).sum();
    v.push(("Farben", format!("{} · {}", colours(scan.labels.len()), crate::trf!("{a} mit Farbe, {b} ohne", a = n(labelled), b = n(scan.without_label)))));
    if scan.albums + scan.smart_albums > 0 {
        let mut t = crate::dialog::count(scan.albums, "Album", "Alben");
        if scan.smart_albums > 0 {
            t += &format!(" · {}", crate::trf!("{a} Smart-Alben werden nur genannt", a = n(scan.smart_albums)));
        }
        v.push(("Alben", t));
    }
    if scan.keywords > 0 {
        v.push(("Stichwörter", n(scan.keywords)));
    }
    let mut places = vec![crate::trf!("{a} referenziert", a = n(scan.referenced))];
    if scan.managed > 0 {
        places.push(crate::trf!("{a} im Katalog verwaltet", a = n(scan.managed)));
    }
    if scan.offline > 0 {
        places.push(crate::trf!("{a} nicht am alten Ort", a = n(scan.offline)));
    }
    v.push(("Dateien", places.join(" · ")));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> LabelNames {
        LabelNames::default()
    }

    fn c1(v: &[(&str, usize)]) -> Vec<Count> {
        v.iter().map(|(a, n)| (a.to_string(), *n)).collect()
    }

    #[test]
    fn capture_one_colours_open_and_mapped() {
        // C1 indices: 1 red, 2 orange, 3 yellow, 4 green, 5 blue, 6 pink, 7 purple; 0 none
        let r = rows(Program::CaptureOne, &c1(&[("1", 812), ("2", 240), ("3", 506), ("4", 1930), ("5", 77), ("6", 14), ("7", 63), ("0", 14770)]), |_| None, &names());
        assert_eq!(r.len(), 7, "none is no row");
        assert_eq!(tally(&r), (5, 2));
        let orange = r.iter().find(|x| x.native == "2").unwrap();
        assert_eq!((orange.name.as_str(), orange.target, orange.rule), ("Orange", Target::Open, Rule::Open));
        assert_eq!(suggestion(orange), Some(2), "nearest is yellow, only suggested");
        assert_eq!(r[0].native, "4", "most photos first");
        assert_eq!(summary_line(&r), "2 Farben ohne Entsprechung · 5 zugeordnet");
        assert!(combined(&r).is_empty());
    }

    #[test]
    fn answered_values_and_combined_labels() {
        let saved = |v: &str| match v {
            "2" => Some(Choice::Label(2)),
            "6" => Some(Choice::Keyword),
            _ => None,
        };
        let r = rows(Program::CaptureOne, &c1(&[("2", 10), ("3", 5), ("6", 1)]), saved, &names());
        assert_eq!(tally(&r), (3, 0));
        assert_eq!(summary_line(&r), "3 Farben erkannt, zugeordnet");
        assert_eq!(combined(&r), vec![(2, vec!["Orange".to_string(), "Gelb".to_string()])]);
        assert_eq!(others_on(&r, 2, "2").len(), 1);
        assert_eq!(r.iter().find(|x| x.native == "6").unwrap().rule, Rule::Answered);
        // a suggestion is never shown for an answered row
        assert!(r.iter().all(|x| suggestion(x).is_none()));
    }

    #[test]
    fn spellings_are_one_row_and_one_colour() {
        let r = rows(Program::DxO, &c1(&[("Pink", 3), ("pink ", 2), ("", 9), ("None", 4)]), |_| None, &names());
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].count, 5);
        assert_eq!(summary_line(&r), "1 Farbe ohne Entsprechung · 0 zugeordnet");
    }

    #[test]
    fn nikon_digits_follow_the_decision() {
        // 1 red, 3 yellow, 4 green, 6 blue, 7 purple map; 2 orange, 5 cyan, 8 magenta, 9 pink are asked
        let v: Vec<Count> = (1..=9).map(|d| (d.to_string(), 1)).collect();
        let r = rows(Program::Nikon, &v, |_| None, &names());
        let open: Vec<&str> = {
            let mut o: Vec<&str> = r.iter().filter(|x| x.is_open()).map(|x| x.native.as_str()).collect();
            o.sort();
            o
        };
        assert_eq!(open, vec!["2", "5", "8", "9"]);
        assert_eq!(r.iter().find(|x| x.native == "8").unwrap().name, "Magenta");
    }

    #[test]
    fn names_after_only_for_own_words() {
        // colour words: nothing to rename
        let r = rows(Program::CaptureOne, &c1(&[("1", 1), ("3", 1)]), |_| None, &names());
        assert_eq!(names_after(&r), None);
        // an own text answered as label 3
        let r = rows(Program::Xmp, &c1(&[("Kunde", 2)]), |_| Some(Choice::Label(3)), &names());
        let n = names_after(&r).unwrap();
        assert_eq!(n[2], "Kunde");
    }

    #[test]
    fn banner_comes_back_only_with_more() {
        assert!(!banner_visible((0, 0), None));
        assert!(banner_visible((2, 10), None));
        assert!(!banner_visible((2, 10), Some(10)));
        assert!(banner_visible((3, 12), Some(10)));
        assert_eq!(banner_line(1, 1), "1 Etikett braucht eine Zuordnung · 1 Foto");
        assert_eq!(banner_line(3, 412), "3 Etiketten brauchen eine Zuordnung · 412 Fotos");
    }

    #[test]
    fn result_line_adds_up() {
        use library::foreign_import::{Counts, Report};
        let r = Report {
            program: "capture_one".into(),
            photos: Counts { total: 10, added: 6, present: 2, not_found: 2, ..Default::default() },
            copies: Counts { total: 3, added: 3, ..Default::default() },
            collections_created: 4,
            open_labels: 1,
            ..Default::default()
        };
        assert_eq!(result_line(&r), "8 Fotos aus Capture One · 3 virtuelle Kopien · 4 Sammlungen · 2 nicht gefunden · 1 Foto mit offenem Etikett");
        let d = detail_lines(&r);
        assert_eq!(d[0], "Fotos: 10 = 6 neu + 2 schon da + 2 nicht gefunden");
        assert_eq!(d[1], "Virtuelle Kopien: 3 = 3 neu + 0 schon da");
    }

    /// The artificial Capture One catalog of the fixtures (`GRAINEO_FOREIGN_FIXTURES=<…/fremdformate-fixtures/out>`):
    /// the scan's colours become rows; orange and pink wait for an answer, the five others map.
    #[test]
    fn fixture_catalog_rows() {
        let Some(dir) = std::env::var_os("GRAINEO_FOREIGN_FIXTURES") else { return };
        let path = std::path::Path::new(&dir).join("c1/Test.cocatalog");
        let opts = foreign_catalog::ReadOptions { all_variants: true, ..Default::default() };
        let src = foreign_catalog::read(&path, foreign_catalog::SourceKind::CaptureOneCatalog, &opts).unwrap();
        let scan = foreign_catalog::ForeignScan::of(&src);
        let r = rows(Program::CaptureOne, &scan_counts(&scan), |_| None, &names());
        let open: Vec<&str> = r.iter().filter(|x| x.is_open()).map(|x| x.name.as_str()).collect();
        assert_eq!(tally(&r).1, 2, "{open:?}");
        assert!(open.contains(&"Orange") && open.contains(&"Pink"), "{open:?}");
        let lines = scan_lines(&scan);
        assert_eq!(lines[0].0, "Fotos");
        // the photo line counts what the rows below count (originals + virtual copies)
        assert!(lines[0].1.starts_with(&format!("{} Fotos + {} virtuelle Kopien", scan.photos - scan.virtual_copies, scan.virtual_copies)), "{}", lines[0].1);
        let labelled: usize = r.iter().map(|x| x.count).sum();
        assert_eq!(labelled + scan.without_label, scan.photos, "colours add up to the photos");
    }
}
