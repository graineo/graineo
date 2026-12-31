use super::*;
use crate::keywords;

struct Lib {
    db: Db,
    dir: std::path::PathBuf,
}

impl Drop for Lib {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Photos 20…23 (files 10…13), 24 = virtual copy of 20.
fn lib(name: &str) -> Lib {
    let dir = std::env::temp_dir().join(format!("graineo-metacopy-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("library.sqlite")).unwrap();
    db.conn
        .execute_batch(
            "INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/fotos/', 'fotos', 'own');
             INSERT INTO folder(id, root, path) VALUES(1, 1, '');
             INSERT INTO file(id, folder, name, format) VALUES(10, 1, 'a.jpg', 'JPG'), (11, 1, 'b.jpg', 'JPG'), (12, 1, 'c.jpg', 'JPG'), (13, 1, 'd.jpg', 'JPG');
             INSERT INTO image(id, file) VALUES(20, 10), (21, 11), (22, 12), (23, 13);
             INSERT INTO image(id, file, copy) VALUES(24, 10, 'Kopie 1');",
        )
        .unwrap();
    Lib { db, dir }
}

fn kw(db: &Db, path: &[&str]) -> i64 {
    let mut parent = None;
    let mut id = 0;
    for s in path {
        id = keywords::child(&db.conn, parent, s).unwrap();
        parent = Some(id);
    }
    id
}

fn set_kw(db: &Db, image: i64, ids: &[i64]) {
    keywords::set_ids(db, image, ids, 1, false).unwrap();
}

fn sorted(mut v: Vec<i64>) -> Vec<i64> {
    v.sort_unstable();
    v
}

fn sc(c: &Choice) -> Scope {
    Scope::of_choice(c)
}

fn choice(parts: &[Part], mode: KeywordMode) -> Choice {
    Choice::of(parts.iter().copied(), mode)
}

/// Everything the paste can touch, per photo (to compare before and after ⌘Z).
fn state(db: &Db, images: &[i64]) -> Vec<String> {
    images
        .iter()
        .map(|&b| {
            let texts: Vec<_> = text_fields::editable_fields().map(|id| text_fields::get(&db.conn, b, id)).collect();
            let row: (i64, i64, Option<i64>, Option<i64>, Option<i64>) = db
                .conn
                .query_row("SELECT stars, label, rating_time, keywords_time, keywords_changed FROM image WHERE id = ?1", [b], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
                .unwrap();
            format!("{b}: {texts:?} {row:?} {:?}", sorted(keywords::ids_of(&db.conn, b).unwrap()))
        })
        .collect()
}

/// The words of [`Clip::summary`] with what happens to the value.
fn words(c: &Clip) -> Vec<String> {
    c.summary().into_iter().map(|(name, e)| e.map_or_else(|| name.to_string(), |e| format!("{name} {e:?}"))).collect()
}

#[test]
fn parts_come_from_the_catalogue() {
    // every editable field belongs to exactly one part; the parts named in the request hold their fields
    for id in text_fields::editable_fields() {
        assert_eq!(Part::ALL.iter().filter(|p| p.fields().contains(&id)).count(), 1, "{id:?}");
    }
    assert_eq!(Part::Texts.fields(), vec![FieldId::Title, FieldId::Headline, FieldId::Description]);
    let rights = Part::Rights.fields();
    for id in [FieldId::Creator, FieldId::CreatorJobTitle, FieldId::Copyright, FieldId::UsageTerms, FieldId::Credit, FieldId::Source, FieldId::DescriptionWriter, FieldId::Instructions, FieldId::JobId] {
        assert!(rights.contains(&id), "{id:?}");
    }
    assert_eq!(Part::Location.fields(), vec![FieldId::Sublocation, FieldId::City, FieldId::State, FieldId::Country, FieldId::CountryCode]);
    assert_eq!(Part::Contact.fields().len(), 8);
    assert!(Part::Keywords.fields().is_empty() && Part::Rating.fields().is_empty());
    // the choice round-trips through the settings value; unknown keys are dropped
    let c = choice(&[Part::Contact, Part::Rating], KeywordMode::Replace);
    assert_eq!(Choice::from_json(&c.to_json()), c);
    assert_eq!(Choice::from_json(&serde_json::json!({"parts": ["texts", "nonsense"]})), choice(&[Part::Texts], KeywordMode::Add));
    assert_eq!(Choice::from_json(&serde_json::Value::Null), Choice::default());
}

/// Each part alone: its fields go over, nothing else does; ⌘Z puts every target back exactly.
#[test]
fn each_part_alone() {
    let l = lib("parts");
    let db = &l.db;
    for id in text_fields::editable_fields() {
        text_fields::set(&db.conn, &[20], id, Some(&format!("Q-{id:?}"))).unwrap();
    }
    let rom = kw(db, &["Orte", "Rom"]);
    set_kw(db, 20, &[rom]);
    db.conn.execute("UPDATE image SET stars = 4, label = 2 WHERE id = 20", []).unwrap();
    for part in Part::ALL {
        let before = state(db, &[21, 22]);
        let clip = capture(db, 20, &sc(&choice(&[part], KeywordMode::Add))).unwrap();
        let out = paste(db, &clip, &[21, 22], false).unwrap();
        assert_eq!(out.changed, vec![21, 22], "{part:?}");
        for b in [21, 22] {
            for id in text_fields::editable_fields() {
                let want = (part_of(id) == Some(part)).then(|| format!("Q-{id:?}"));
                assert_eq!(text_fields::get(&db.conn, b, id), want, "{part:?} {id:?}");
            }
            assert_eq!(keywords::ids_of(&db.conn, b).unwrap(), if part == Part::Keywords { vec![rom] } else { vec![] });
            let r: (i64, i64) = db.conn.query_row("SELECT stars, label FROM image WHERE id = ?1", [b], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            assert_eq!(r, if part == Part::Rating { (4, 2) } else { (0, 0) });
        }
        undo(db, &out.undo, false).unwrap();
        assert_eq!(state(db, &[21, 22]), before, "{part:?}");
    }
}

#[test]
fn keywords_replace_and_add() {
    let l = lib("keywords");
    let db = &l.db;
    let orte = kw(db, &["Orte"]);
    let rom = kw(db, &["Orte", "Rom"]);
    let hund = kw(db, &["Tiere", "Hund"]);
    let katze = kw(db, &["Tiere", "Katze"]);
    set_kw(db, 20, &[rom, hund]);
    set_kw(db, 21, &[orte, hund, katze]);
    set_kw(db, 22, &[katze]);
    let before = state(db, &[21, 22, 23]);
    // add: no duplicates, the parent term stays a keyword of its own, the child comes along
    let clip = capture(db, 20, &sc(&choice(&[Part::Keywords], KeywordMode::Add))).unwrap();
    let out = paste(db, &clip, &[21, 22, 23], false).unwrap();
    assert_eq!(sorted(keywords::ids_of(&db.conn, 21).unwrap()), sorted(vec![orte, rom, hund, katze]));
    assert_eq!(sorted(keywords::ids_of(&db.conn, 22).unwrap()), sorted(vec![rom, hund, katze]));
    assert_eq!(sorted(keywords::ids_of(&db.conn, 23).unwrap()), sorted(vec![rom, hund]));
    undo(db, &out.undo, false).unwrap();
    assert_eq!(state(db, &[21, 22, 23]), before);
    // replace: exactly the source's
    let clip = capture(db, 20, &sc(&choice(&[Part::Keywords], KeywordMode::Replace))).unwrap();
    let out = paste(db, &clip, &[21, 22, 23], false).unwrap();
    for b in [21, 22, 23] {
        assert_eq!(sorted(keywords::ids_of(&db.conn, b).unwrap()), sorted(vec![rom, hund]));
    }
    // the keywords count as changed in graineo
    let own: Option<i64> = db.conn.query_row("SELECT keywords_changed FROM image WHERE id = 21", [], |r| r.get(0)).unwrap();
    assert!(own.is_some());
    undo(db, &out.undo, false).unwrap();
    assert_eq!(state(db, &[21, 22, 23]), before);
    // a target that already has the same set is not touched
    set_kw(db, 23, &[hund, rom]);
    let out = paste(db, &clip, &[23], false).unwrap();
    assert!(out.changed.is_empty() && out.undo.is_empty());
}

/// Empty values of the source are skipped: the target keeps its own (texts, keywords even with "replace", stars and
/// label each on their own).
#[test]
fn empty_values_are_skipped() {
    let l = lib("empty");
    let db = &l.db;
    let hund = kw(db, &["Hund"]);
    text_fields::set(&db.conn, &[20], FieldId::Title, Some("Neu")).unwrap();
    text_fields::set(&db.conn, &[20], FieldId::Description, Some("   ")).unwrap();
    db.conn.execute("UPDATE image SET stars = 3, label = 0 WHERE id = 20", []).unwrap();
    text_fields::set(&db.conn, &[21], FieldId::Description, Some("Bleibt")).unwrap();
    text_fields::set(&db.conn, &[21], FieldId::Headline, Some("Bleibt auch")).unwrap();
    set_kw(db, 21, &[hund]);
    db.conn.execute("UPDATE image SET stars = 1, label = 5 WHERE id = 21", []).unwrap();
    let all = choice(&Part::ALL, KeywordMode::Replace);
    let clip = capture(db, 20, &Scope::of_choice(&all)).unwrap();
    assert_eq!(clip.texts, vec![(FieldId::Title, "Neu".to_string())]);
    assert!(clip.keywords.is_none() && clip.label.is_none());
    paste(db, &clip, &[21], false).unwrap();
    assert_eq!(text_fields::get(&db.conn, 21, FieldId::Title).as_deref(), Some("Neu"));
    assert_eq!(text_fields::get(&db.conn, 21, FieldId::Description).as_deref(), Some("Bleibt"));
    assert_eq!(text_fields::get(&db.conn, 21, FieldId::Headline).as_deref(), Some("Bleibt auch"));
    assert_eq!(keywords::ids_of(&db.conn, 21).unwrap(), vec![hund]);
    let r: (i64, i64) = db.conn.query_row("SELECT stars, label FROM image WHERE id = 21", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(r, (3, 5));
    // a source with nothing chosen gives an empty clip
    assert!(capture(db, 22, &Scope::of_choice(&all)).unwrap().is_empty());
    let draft = Draft::new(capture(db, 20, &Scope::everything()).unwrap(), all);
    assert_eq!(draft.count(Part::Texts), (1, 1));
    assert_eq!(draft.count(Part::Rating), (1, 1));
    assert_eq!(draft.count(Part::Keywords), (0, 0));
    assert_eq!(draft.total(), 2);
}

/// The source's value read from the file (not set in graineo) is copied as shown; ⌘Z takes the target back to its
/// own file value.
#[test]
fn values_read_from_the_file_are_copied() {
    let l = lib("file");
    let db = &l.db;
    db.conn
        .execute_batch("INSERT INTO file_text(file, key, value) VALUES(10, 'city', 'Rom'), (11, 'city', 'Paris'); UPDATE file SET text_read = 1;")
        .unwrap();
    let clip = capture(db, 20, &sc(&choice(&[Part::Location], KeywordMode::Add))).unwrap();
    assert_eq!(clip.texts, vec![(FieldId::City, "Rom".to_string())]);
    let out = paste(db, &clip, &[21], false).unwrap();
    assert_eq!(text_fields::values(&db.conn, 21).get(FieldId::City), Some(("Rom", text_fields::Origin::Library)));
    undo(db, &out.undo, false).unwrap();
    assert_eq!(text_fields::values(&db.conn, 21).get(FieldId::City), Some(("Paris", text_fields::Origin::File)));
}

/// Target = source changes nothing; a virtual copy is a photo of its own (its own texts, keywords, rating).
#[test]
fn source_as_target_and_virtual_copies() {
    let l = lib("copies");
    let db = &l.db;
    let hund = kw(db, &["Hund"]);
    text_fields::set(&db.conn, &[20], FieldId::Creator, Some("Ich")).unwrap();
    set_kw(db, 20, &[hund]);
    db.conn.execute("UPDATE image SET stars = 5 WHERE id = 20", []).unwrap();
    let all = choice(&Part::ALL, KeywordMode::Replace);
    let clip = capture(db, 20, &Scope::of_choice(&all)).unwrap();
    let out = paste(db, &clip, &[20], false).unwrap();
    assert!(out.changed.is_empty() && out.undo.is_empty());
    // onto the virtual copy of the same file, and from it
    let before = state(db, &[20, 24]);
    let out = paste(db, &clip, &[20, 24], false).unwrap();
    assert_eq!(out.changed, vec![24]);
    assert_eq!(text_fields::get(&db.conn, 24, FieldId::Creator).as_deref(), Some("Ich"));
    assert_eq!(keywords::ids_of(&db.conn, 24).unwrap(), vec![hund]);
    undo(db, &out.undo, false).unwrap();
    assert_eq!(state(db, &[20, 24]), before);
    text_fields::set(&db.conn, &[24], FieldId::City, Some("Kopie-Ort")).unwrap();
    let clip = capture(db, 24, &sc(&choice(&[Part::Location], KeywordMode::Add))).unwrap();
    paste(db, &clip, &[21], false).unwrap();
    assert_eq!(text_fields::get(&db.conn, 21, FieldId::City).as_deref(), Some("Kopie-Ort"));
    assert_eq!(text_fields::get(&db.conn, 20, FieldId::City), None);
}

/// Several targets with different states: ⌘Z puts each back exactly (texts, keywords with their times, rating with
/// its time); sidecars are queued only with the option on, for paste and ⌘Z.
#[test]
fn undo_restores_every_target_and_sidecars_follow_the_option() {
    let l = lib("undo");
    let db = &l.db;
    let a = kw(db, &["A"]);
    let b = kw(db, &["B"]);
    for id in text_fields::editable_fields() {
        text_fields::set(&db.conn, &[20], id, Some("Quelle")).unwrap();
    }
    set_kw(db, 20, &[a]);
    db.conn.execute("UPDATE image SET stars = 2, label = 3 WHERE id = 20", []).unwrap();
    text_fields::set(&db.conn, &[21], FieldId::Title, Some("Alt")).unwrap();
    set_kw(db, 22, &[b]);
    db.conn.execute("UPDATE image SET stars = 5, rating_time = 77 WHERE id = 23", []).unwrap();
    db.conn.execute("DELETE FROM pending_sidecar_write", []).unwrap();
    let targets = [21, 22, 23, 24];
    let before = state(db, &targets);
    let clip = capture(db, 20, &sc(&choice(&Part::ALL, KeywordMode::Replace))).unwrap();
    let out = paste(db, &clip, &targets, false).unwrap();
    assert_eq!(out.changed, vec![21, 22, 23, 24]);
    let queued = |db: &Db| -> i64 { db.conn.query_row("SELECT COUNT(*) FROM pending_sidecar_write", [], |r| r.get(0)).unwrap() };
    assert_eq!(queued(db), 0);
    undo(db, &out.undo, false).unwrap();
    assert_eq!(state(db, &targets), before);
    // with sidecars: each changed file once (24 is a virtual copy of file 10)
    let out = paste(db, &clip, &targets, true).unwrap();
    let files: Vec<i64> = db.conn.prepare("SELECT file FROM pending_sidecar_write ORDER BY file").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
    assert_eq!(files, vec![10, 11, 12, 13]);
    db.conn.execute("DELETE FROM pending_sidecar_write", []).unwrap();
    undo(db, &out.undo, true).unwrap();
    assert_eq!(queued(db), 4);
    assert_eq!(state(db, &targets), before);
}

/// The block of the ⋮ menu of STICHWÖRTER: keywords alone; the clip says what it carries.
#[test]
fn section_blocks() {
    let l = lib("blocks");
    let db = &l.db;
    let hund = kw(db, &["Hund"]);
    set_kw(db, 20, &[hund]);
    text_fields::set(&db.conn, &[20], FieldId::Title, Some("T")).unwrap();
    text_fields::set(&db.conn, &[20], FieldId::City, Some("Rom")).unwrap();
    db.conn.execute("UPDATE image SET stars = 4 WHERE id = 20", []).unwrap();
    let clip = capture(db, 20, &Scope::keywords(KeywordMode::Add)).unwrap();
    assert!(clip.texts.is_empty() && clip.stars.is_none());
    assert_eq!(words(&clip), vec!["Stichwörter Add"]);
    paste(db, &clip, &[21], false).unwrap();
    assert_eq!(keywords::ids_of(&db.conn, 21).unwrap(), vec![hund]);
    assert_eq!(text_fields::get(&db.conn, 21, FieldId::Title), None);
    // the parts named whole, single fields by name
    let some = Scope { fields: vec![FieldId::Title, FieldId::City], ..Scope::default() };
    assert_eq!(words(&Clip { scope: some, ..Clip::default() }), vec!["Titel", "Stadt"]);
    let all = Scope::of_choice(&choice(&Part::ALL, KeywordMode::Replace));
    assert_eq!(words(&Clip { scope: all, ..Clip::default() }), vec!["Stichwörter Replace", "Titel und Beschreibung", "Urheber und Rechte", "Kontakt des Urhebers", "Ort", "Bewertung und Etikett"]);
}

/// A part partly chosen: single items, remembered by their catalogue keys; all items are the whole part again, so
/// that a field the catalogue gains later comes along.
#[test]
fn single_items_of_a_part_and_the_settings() {
    let mut c = choice(&[Part::Texts, Part::Keywords], KeywordMode::Replace);
    c.toggle(Item::Text(FieldId::Headline));
    c.toggle(Item::Text(FieldId::City));
    c.toggle(Item::Label);
    assert!(c.has(Item::Text(FieldId::Title)) && !c.has(Item::Text(FieldId::Headline)) && c.has(Item::Label) && !c.has(Item::Stars));
    let v = c.to_json();
    assert_eq!(v, serde_json::json!({"parts": ["keywords"], "fields": ["title", "description", "city", "label"], "keywords": "replace"}));
    assert_eq!(Choice::from_json(&v), c);
    c.toggle(Item::Text(FieldId::Headline));
    assert_eq!(c.pick(Part::Texts), Some(&Pick::Whole));
    c.toggle(Item::Label);
    assert_eq!(c.pick(Part::Rating), None);
    // the settings of 1.12.2 (whole parts only); unknown fields are dropped, a whole part wins over its fields
    let old = serde_json::json!({"parts": ["keywords", "rights"], "keywords": "add"});
    assert_eq!(Choice::from_json(&old), choice(&[Part::Keywords, Part::Rights], KeywordMode::Add));
    let odd = serde_json::json!({"parts": ["texts"], "fields": ["title", "fromTheFuture", "fileName", "stars"]});
    let c = Choice::from_json(&odd);
    assert_eq!((c.pick(Part::Texts), c.pick(Part::Rating)), (Some(&Pick::Whole), Some(&Pick::Items([Item::Stars].into_iter().collect()))));
    assert_eq!(c.pick(Part::Rights), None);
    // every item has a key of its own
    let keys: Vec<&str> = Part::ALL.into_iter().flat_map(Part::items).map(Item::key).collect();
    assert_eq!(keys.iter().collect::<BTreeSet<_>>().len(), keys.len());
}

/// The dialog's draft on a library photo: one field, the label alone and one keyword go over, nothing else; one undo
/// puts everything back. In the class of the app's writer thread for the user's changes.
#[test]
fn a_draft_copies_exactly_what_is_ticked() {
    let _user = crate::conn::as_user();
    let l = lib("draft");
    let db = &l.db;
    let (rom, hund) = (kw(db, &["Orte", "Rom"]), kw(db, &["Hund"]));
    for id in text_fields::editable_fields().filter(|id| *id != FieldId::State) {
        text_fields::set(&db.conn, &[20], id, Some(&format!("Q-{id:?}"))).unwrap();
    }
    set_kw(db, 20, &[rom, hund]);
    db.conn.execute("UPDATE image SET stars = 4, label = 2 WHERE id = 20", []).unwrap();
    db.conn.execute("UPDATE image SET stars = 1 WHERE id = 21", []).unwrap();
    let before = state(db, &[21, 22]);
    let mut d = Draft::new(capture(db, 20, &Scope::everything()).unwrap(), choice(&[Part::Location], KeywordMode::Add));
    assert_eq!((d.tick(Part::Location), d.count(Part::Location)), (Tick::On, (4, 4)));
    assert!(!d.has_value(Item::Text(FieldId::State)));
    d.toggle_part(Part::Location);
    assert_eq!((d.tick(Part::Location), d.total()), (Tick::Off, 0));
    assert!(d.clip().is_empty() && d.clip().scope.is_empty());
    d.toggle(Item::Text(FieldId::City));
    d.toggle(Item::Label);
    d.toggle_keyword("Orte|Rom");
    assert_eq!((d.tick(Part::Location), d.tick(Part::Rating), d.tick(Part::Keywords)), (Tick::Some, Tick::Some, Tick::Some));
    assert_eq!((d.count(Part::Keywords), d.total()), ((1, 2), 3));
    let clip = d.clip();
    assert_eq!(words(&clip), vec!["Stichwörter Add", "Stadt", "Farbetikett"]);
    let out = paste(db, &clip, &[21, 22], false).unwrap();
    for b in [21, 22] {
        for id in text_fields::editable_fields() {
            assert_eq!(text_fields::get(&db.conn, b, id).is_some(), id == FieldId::City, "{id:?}");
        }
        assert_eq!(keywords::ids_of(&db.conn, b).unwrap(), vec![rom]);
    }
    let r: (i64, i64) = db.conn.query_row("SELECT stars, label FROM image WHERE id = 21", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(r, (1, 2));
    undo(db, &out.undo, false).unwrap();
    assert_eq!(state(db, &[21, 22]), before);
    // the last keyword out leaves the part; a partly chosen part becomes whole first
    d.toggle_keyword("Orte|Rom");
    assert_eq!(d.tick(Part::Keywords), Tick::Off);
    d.toggle_part(Part::Location);
    assert_eq!(d.tick(Part::Location), Tick::On);
    // a whole part with an empty field names only what it carries
    assert_eq!(words(&d.clip()), vec!["Ortsteil", "Stadt", "Land", "Ländercode", "Farbetikett"]);
    // "Feld kopieren": the caption row is the description
    let one = capture(db, 20, &Scope::field(FieldId::Caption)).unwrap();
    assert_eq!(one.texts, vec![(FieldId::Description, "Q-Description".to_string())]);
    assert_eq!(words(&one), vec!["Beschreibung"]);
}
