//! Rules read as rows and written again mean the same, whatever they hold.

use super::*;
use crate::search::{evaluate, parse, Context};

/// Every rule in the program's own tests, help and older versions, and forms a user could have typed.
const RULES: &[&str] = &[
    "",
    "rating:>=3",
    "camera:=\"SIGMA DP3 Merrill\" | camera:=\"SIGMA DP2 Merrill\" rating:>=3 keyword:=\"Paris\"",
    "rating:5 | label:green | flag:picked keyword:=\"Schwarzweiß\"",
    "sterne:>=3 time:>=20 | time:<=6",
    "kamera:X100V sterne:>=3 -stichwort:Baum",
    "date:<90d rating:>=3",
    "date:>=2020-01-01 date:<=2020-12-31",
    "date:>=2020-12-31 date:<=2020-01-01",
    "date:>2009-07-24",
    "date:2020-05 | date:2021",
    "date:<2020",
    "imported:<30d edited:>1y",
    "edited:<12h",
    "edited:7d",
    "edited:<2j",
    "-edited:<7d",
    "flag:markiert",
    "flag:vielleicht",
    "label:urlaub",
    "label:rot | label:grün",
    "-label:red -label:green",
    "-label:red | -label:green",
    "ki:gut",
    "ai:super",
    "has:keyword has:person",
    "has:keyword | has:person",
    "no:keyword",
    "ohne:stichwort no:person",
    "-has:keyword",
    "has:album",
    "iso:200|iso:400",
    "iso:200|400",
    "-iso:200|iso:400",
    "iso:>800",
    "iso:<=1600 aperture:1.4-2.8 shutter:1/250-1/60 focal:35mm",
    "blende:f/2.8 zeit:0,8",
    "aperture:gross",
    "year:2021 | year:2022",
    "year:2015-2020",
    "-year:2021",
    "month:7 | month:8",
    "month:6-8",
    "weekday:sa | weekday:so",
    "weekday:weekend",
    "weekday:fr-so",
    "tag:15",
    "time:abend | time:nacht",
    "aesthetic:>=80 aesthetic.personal:50-75 ae.all:90",
    "schimmel an der wand",
    "wand*",
    "\"alte wand\" -auto",
    "\"-x\" \"kamera:x\" wand:putz",
    "-\"kamera:x\"",
    "\"baum\"",
    "a | b c ODER d OR e",
    "| a",
    "a |",
    "a | | b",
    "||",
    "|",
    "-",
    "- a",
    "\"",
    "\"\"",
    "camera:",
    "camera: | iso:200",
    "iso:200 | camera: iso:400",
    "iso:200 | camera: | iso:400",
    "camera:\"Canon EOS",
    "camera:=\"\"",
    "camera:=",
    "camera:\"= x\"",
    "カメラ：X100V",
    "keyword:=\"Orte > Paris\" | keyword:=\"Orte > Rom\"",
    "keyword:\"Italien > Rom\"",
    "camera:=X100V | iso:200 | camera:=X100F",
    "camera:=X100V | camera:=X100V",
    "-camera:=X100V -camera:=X100F -camera:canon",
    "folder:=/Fotos/2020/ name:IMG_ format:X3F",
    "no:keyword | rating:0",
    "x\"y z\"w",
    "camera:x\"y z\"",
    "date:<30d | date:>=2026-01-01",
    "date:>=2026-01-01 | date:<=2020-01-01",
];

fn vocabulary() -> Vec<String> {
    let mut v: Vec<String> = RULES.iter().flat_map(|r| split(r)).flatten().collect();
    v.extend(["|", "OR", "ODER", "camera:", "\"", "-", "x:y", "date:<9w", "a|b", "-a|b", "iso:|iso:3", "\"a|b\""].map(String::from));
    v
}

/// Small repeatable random numbers.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// The rows with their remembered wording forgotten: as if the user had set every one by hand.
fn retyped(rule: &Rule) -> Rule {
    Rule { any: rule.any, clauses: rule.clauses.iter().map(|c| c.iter().map(|r| Row { read: None, ..r.clone() }).collect()).collect() }
}

fn check(text: &str) {
    let rule = Rule::read(text);
    let written = rule.write().unwrap_or_else(|| panic!("{text:?}: not writable: {rule:?}"));
    assert_eq!(parse(&written), parse(text), "{text:?} became {written:?}");
    // and once more: stable
    let again = Rule::read(&written);
    assert_eq!(parse(&again.write().unwrap()), parse(text), "{text:?}, second round");
}

#[test]
fn known_rules_keep_their_query() {
    for r in RULES {
        check(r);
    }
    // what Lightroom's rules become
    for (criteria, op, value) in [("rating", ">", "3"), ("pick", "==", "1"), ("pick", "==", "-1"), ("keywords", "any", "Baum Haus"), ("keywords", "noneOf", "Baum Haus"), ("captureTime", ">", "2009-07-24"), ("labelColor", "==", "red"), ("camera", "words", "Canon EOS"), ("touchTime", "inLast", "12"), ("isoSpeedRating", "<=", "800"), ("fileFormat", "==", "DNG")] {
        for combine in ["intersect", "union"] {
            let lua = format!("s = {{ {{ criteria = \"{criteria}\", operation = \"{op}\", value = \"{value}\", }}, {{ criteria = \"rating\", operation = \">=\", value = 4, }}, combine = \"{combine}\", }}");
            check(&search::lightroom_rules(&lua).unwrap_or_else(|| panic!("{lua}")));
        }
    }
}

#[test]
fn random_rules_keep_their_query() {
    let words = vocabulary();
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let mut with_rows = 0;
    for _ in 0..40_000 {
        let n = 1 + dice.roll(7);
        let text = (0..n).map(|_| words[dice.roll(words.len())].as_str()).collect::<Vec<_>>().join([" ", " ", " | ", "  "][dice.roll(4)]);
        check(&text);
        with_rows += Rule::read(&text).rows().any(|r| !r.is_raw()) as usize;
    }
    assert!(with_rows > 30_000, "most rules have rows: {with_rows}");
}

/// Written anew from the rows alone (no remembered wording) a rule finds the same photos.
#[test]
fn rows_set_by_hand_find_the_same_photos() {
    let mut dice = Dice(77);
    let day = |ago: i64| {
        let t = crate::platform::local_time(crate::now() - ago * 86_400);
        format!("{:04}-{:02}-{:02}T{:02}:15:00", t.year, t.month, t.tag, ago % 24)
    };
    let rows: Vec<crate::db::Row> = (0..600)
        .map(|i| crate::db::Row {
            image: i,
            name: format!("IMG_{i}.X3F"),
            format: ["X3F", "JPG", "DNG"][dice.roll(3)].into(),
            camera: [None, Some("X100V"), Some("X100F"), Some("SIGMA DP3 Merrill"), Some("Canon EOS R")][dice.roll(5)].map(String::from),
            lens: Some("35mm F2".into()),
            iso: [Some(200), Some(400), Some(1600), None][dice.roll(4)],
            aperture: [Some(2.8), Some(1.4), None][dice.roll(3)],
            time: [Some(0.8), Some(0.01), Some(0.004)][dice.roll(3)],
            focal: Some(35.0),
            stars: dice.roll(6) as u8,
            label: dice.roll(6) as u8,
            flag: dice.roll(3) as i8 - 1,
            capture: (dice.roll(9) > 0).then(|| day(dice.roll(4000) as i64)),
            changed: Some(crate::now() - dice.roll(900) as i64 * 86_400),
            imported: Some(crate::now() - dice.roll(900) as i64 * 86_400),
            ..Default::default()
        })
        .collect();
    let folders = Default::default();
    let k = Context { db: None, rows: &rows, folder_paths: &folders };
    let words = vocabulary();
    let mut rewritten = 0;
    let mut check = |text: &str| {
        let rule = retyped(&Rule::read(text));
        // (a negated word that looks like a field cannot be typed as a row)
        let Some(written) = rule.write() else {
            assert!(text.contains("-\"kamera:x\"") || text.contains('"'), "{text:?} cannot be written: {rule:?}");
            return;
        };
        rewritten += (written != text) as usize;
        assert!(evaluate(&k, &parse(&written)) == evaluate(&k, &parse(text)), "{text:?} became {written:?}");
    };
    for r in RULES {
        check(r);
    }
    for _ in 0..4_000 {
        let n = 1 + dice.roll(5);
        check(&(0..n).map(|_| words[dice.roll(words.len())].as_str()).collect::<Vec<_>>().join([" ", " | "][dice.roll(2)]));
    }
    assert!(rewritten > 1_000, "{rewritten}");
}

#[test]
fn untouched_rows_keep_their_wording() {
    let mut rule = Rule::read("sterne:>=3 kamera:x100 time:>=20 | time:<=6 zeit:>1/60");
    assert_eq!(rule.write().unwrap(), "sterne:>=3 kamera:x100 time:>=20 | time:<=6 zeit:>1/60");
    rule.clauses[0][0].values[0] = "4".into();
    assert_eq!(rule.write().unwrap(), "rating:>=4 kamera:x100 time:>=20 | time:<=6 zeit:>1/60", "only the changed row is written anew");
    rule.clauses[0][0].values[0] = "3".into();
    assert_eq!(rule.write().unwrap(), "sterne:>=3 kamera:x100 time:>=20 | time:<=6 zeit:>1/60", "and back");
    rule.remove(1, 0);
    assert_eq!(rule.write().unwrap(), "sterne:>=3 time:>=20 | time:<=6 zeit:>1/60");
}

#[test]
fn what_the_rows_look_like() {
    let rule = Rule::read("camera:=\"A b\" | camera:=C rating:>=3 -label:red -label:blue date:>=2020-01-01 date:<=2020-12-31 has:keyword has:person");
    let say: Vec<(&str, Op, Vec<String>)> = rule.rows().map(|r| (r.field, r.op, r.values.clone())).collect();
    let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        say,
        [
            ("camera", Op::Is, v(&["A b", "C"])),
            ("rating", Op::AtLeast, v(&["3"])),
            ("label", Op::Not, v(&["red", "blue"])),
            ("date", Op::Between, v(&["2020-01-01", "2020-12-31"])),
            ("has", Op::Is, v(&["keyword", "person"])),
        ]
    );
    assert!(!rule.any);
    // a group among other rows, a rule that is one group alone
    let rule = Rule::read("rating:5 | label:green | flag:picked keyword:=X");
    assert_eq!(rule.clauses.iter().map(Vec::len).collect::<Vec<_>>(), [3, 1]);
    assert_eq!(rule.not_any(), Some(NotAny::Groups));
    let rule = Rule::read("rating:5 | label:green");
    assert!(rule.any && rule.clauses.len() == 2);
    // no row: word for word
    for t in ["time:>=20 | time:<=6", "label:urlaub", "iso:>800", "date:2020-05", "-rating:3", "weekday:weekend"] {
        let rule = Rule::read(t);
        assert!(rule.clauses.len() == 1 && rule.clauses[0].len() == 1 && rule.clauses[0][0].is_raw(), "{t}: {rule:?}");
        assert_eq!(rule.write().unwrap(), t);
    }
    assert_eq!(Rule::read("date:<30d").clauses[0][0].op, Op::InLast);
}

#[test]
fn entering_a_row() {
    let mut r = Row::new("iso");
    assert_eq!(r.written(), Written::Empty);
    for (typed, ok) in [("800", true), (" 1600 ", true), ("abc", false), (">=3", false), ("200-400", false), ("1 2", false), ("8|9", false)] {
        r.values[0] = typed.into();
        assert_eq!(matches!(r.written(), Written::Clauses(_)), ok, "{typed}: {:?}", r.written());
    }
    let mut r = Row::new("date");
    assert_eq!((r.op, r.shape()), (Op::InYear, Shape::Names));
    r.set_op(Op::Between, |_| false);
    r.values = vec!["2024-12-31".into(), "2024-02-30".into()];
    assert_eq!(r.written(), Written::Invalid, "no 30 February");
    r.values[1] = "2024-02-29".into();
    assert_eq!(r.alone().unwrap(), "date:>=2024-02-29 date:<=2024-12-31");
    r.set_op(Op::InLast, |_| false);
    assert_eq!(r.alone().unwrap(), "date:<30d");
    // names: a typed part is only kept when it is a name
    let mut r = Row::new("camera");
    r.values = vec!["X100V".into(), "X100F".into()];
    r.set_op(Op::Not, |_| false);
    assert_eq!(r.alone().unwrap(), "-camera:=\"X100V\" -camera:=\"X100F\"");
    assert!(r.needs_and());
    r.set_op(Op::Has, |_| false);
    assert_eq!(r.alone().unwrap(), "camera:X100V");
    r.set_op(Op::Is, |n| n == "X100V");
    assert_eq!(r.values, ["X100V"]);
    // search expressions that would swallow the next row
    for (t, ok) in [("time:>=20 | time:<=6", true), ("a |", false), ("OR a", false), ("\"a", false), ("camera:", false)] {
        assert_eq!(matches!(Row::raw(t).written(), Written::Clauses(_)), ok, "{t}");
    }
}

#[test]
fn groups_and_one_is_enough() {
    let mut rule = Rule::read("rating:>=3");
    rule.clauses.push(vec![Row::new("rating"), Row::new("label")]);
    assert_eq!(rule.write().unwrap(), "rating:>=3", "empty rows count for nothing");
    rule.clauses[1][0].values[0] = "5".into();
    assert_eq!(rule.write().unwrap(), "rating:>=3 rating:>=5");
    rule.clauses[1][1].values.push("green".into());
    assert_eq!(rule.write().unwrap(), "rating:>=3 rating:>=5 | label:green");
    rule.remove(1, 0);
    assert_eq!((rule.write().unwrap().as_str(), rule.not_any()), ("rating:>=3 label:green", None));
    rule.any = true;
    assert_eq!(rule.write().unwrap(), "rating:>=3 | label:green");
    for (t, why) in [("date:>=2020-01-01 date:<=2020-12-31", NotAny::Between), ("-label:red -label:blue", NotAny::Not), ("has:keyword has:person", NotAny::Has), ("a | b c", NotAny::Groups)] {
        assert_eq!(Rule::read(t).not_any(), Some(why), "{t}");
    }
    let raw = Rule { any: false, clauses: vec![vec![Row::raw("iso:>800 rating:1")]] };
    assert_eq!(raw.not_any(), Some(NotAny::Expression));
    // every comparison offered can be written
    for (_, fields) in FIELDS {
        for f in fields.iter().copied() {
            for in_or in [false, true] {
                for op in ops(f, in_or) {
                    let mut r = Row::new(f);
                    r.set_op(*op, |_| false);
                    let value = |s: Shape| match s {
                        Shape::Stars | Shape::Number => "3",
                        Shape::Date => "2020-01-01",
                        Shape::Words => words(f)[0],
                        _ => "2020",
                    };
                    r.values = vec![value(r.shape()).to_string(); if *op == Op::Between { 2 } else { 1 }];
                    let text = r.alone().unwrap_or_else(|| panic!("{f} {op:?}: {:?}", r));
                    let back = Rule::read(&text);
                    assert_eq!(back.clauses, [[r]], "{text}");
                    assert!(!in_or || !back.clauses[0][0].needs_and(), "{text}");
                }
            }
        }
    }
}
