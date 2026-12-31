use super::*;
use crate::card_import::Options;
use crate::conn::{run_as, Class};
use crate::db::Db;
use crate::metadata_copy as mc;
use crate::{keywords, viewed_meta, xmp};

struct Lib {
    db: Db,
    dir: PathBuf,
}

impl Drop for Lib {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("graineo-metatemplate-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Photos 20 (a.jpg), 21 (b.jpg) in a real folder.
fn lib(name: &str) -> Lib {
    let dir = dir(name);
    std::fs::write(dir.join("a.jpg"), b"a").unwrap();
    std::fs::write(dir.join("b.jpg"), b"b").unwrap();
    let db = Db::open(&dir.join("library.sqlite")).unwrap();
    let root = format!("{}/", dir.display());
    db.conn.execute("INSERT INTO root_folder(id, path, name, origin) VALUES(1, ?1, 'x', 'own')", [root]).unwrap();
    db.conn
        .execute_batch(
            "INSERT INTO folder(id, root, path) VALUES(1, 1, '');
             INSERT INTO file(id, folder, name, format) VALUES(10, 1, 'a.jpg', 'JPG'), (11, 1, 'b.jpg', 'JPG');
             INSERT INTO image(id, file) VALUES(20, 10), (21, 11);",
        )
        .unwrap();
    Lib { db, dir }
}

fn template(name: &str, folder: &str, values: Values) -> Template {
    Template { id: new_id(name, std::iter::empty()), name: name.into(), folder: folder.into(), values }
}

fn texts(v: &[(FieldId, &str)]) -> BTreeMap<FieldId, String> {
    v.iter().map(|(id, t)| (*id, t.to_string())).collect()
}

fn shown(db: &Db, image: i64) -> Vec<String> {
    let mut v: Vec<String> = keywords::shown_of(&db.conn, image).unwrap().into_iter().map(|k| k.1).collect();
    v.sort();
    v
}

fn rating(db: &Db, image: i64) -> (i64, i64) {
    db.conn.query_row("SELECT stars, label FROM image WHERE id = ?1", [image], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
}

fn full() -> Values {
    Values {
        texts: texts(&[(FieldId::Creator, "C"), (FieldId::Headline, "")]),
        keywords: Some((KeywordMode::Replace, vec!["Orte|Rom".into(), "Hund".into()])),
        stars: Some(3),
        label: Some(0),
    }
}

/// Files round-trip with folder and empty fields; the id stays through renaming and moving; broken files are skipped.
#[test]
fn files_folders_and_ids() {
    let d = dir("files");
    let mut t = template("Agentur: Süd", "Kunden", full());
    assert_eq!(t.id, "agentur-süd");
    save(&d, &t).unwrap();
    save(&d, &template("Zoo", "", Values::default())).unwrap();
    assert_eq!(load_all(&d).iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Zoo", "Agentur: Süd"], "without a folder first");
    assert_eq!(load_all(&d)[1], t);
    (t.name, t.folder) = ("Nord".into(), "Archiv".into());
    save(&d, &t).unwrap();
    assert_eq!(load_all(&d).len(), 2, "the same file");
    assert_eq!(load_all(&d)[1], t);
    std::fs::write(path_of(&d, "broken"), "{ no").unwrap();
    std::fs::write(path_of(&d, "foreign"), r#"{"format":"x","version":1,"name":"x"}"#).unwrap();
    std::fs::write(path_of(&d, "newer"), format!(r#"{{"format":"{FORMAT}","version":9,"name":"x"}}"#)).unwrap();
    // unknown fields and fields that cannot be set are left out
    std::fs::write(path_of(&d, "min"), format!(r#"{{"format":"{FORMAT}","version":1,"name":"Min","fields":{{"nonsense":"a","camera":"b","city":"Rom"}}}}"#)).unwrap();
    let all = load_all(&d);
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].values, Values { texts: texts(&[(FieldId::City, "Rom")]), ..Values::default() });
    assert_eq!(new_id("agentur SÜD", all.iter().map(|t| t.id.as_str())), "agentur-süd-2");
    assert_eq!(new_id("…", std::iter::empty()), "template");
    assert_eq!(new_id("CON", std::iter::empty()), "template-con");
    let _ = std::fs::remove_dir_all(&d);
}

/// Ticked fields are written, a ticked empty one empties the photo's, the others stay; one undo puts all back.
#[test]
fn applies_and_undoes() {
    let l = lib("apply");
    let db = &l.db;
    text_fields::set(&db.conn, &[20], FieldId::Headline, Some("alt")).unwrap();
    text_fields::set(&db.conn, &[20], FieldId::City, Some("Bonn")).unwrap();
    keywords::change_text(db, &[20], &["Katze".into()], &[]).unwrap();
    db.conn.execute("UPDATE image SET stars = 1, label = 4 WHERE id = 20", []).unwrap();
    let get = |id| text_fields::get(&db.conn, 20, id);
    let out = mc::paste(db, &full().clip(), &[20, 21], false).unwrap();
    assert_eq!(out.changed, [20, 21]);
    assert_eq!((get(FieldId::Creator), get(FieldId::Headline), get(FieldId::City)), (Some("C".into()), None, Some("Bonn".into())));
    assert_eq!(shown(db, 20), ["Hund", "Orte › Rom"]);
    assert_eq!(rating(db, 20), (3, 0));
    assert!(mc::paste(db, &full().clip(), &[20, 21], false).unwrap().undo.is_empty(), "nothing more to change");
    mc::undo(db, &out.undo, false).unwrap();
    assert_eq!((get(FieldId::Creator), get(FieldId::Headline)), (None, Some("alt".into())));
    assert_eq!((shown(db, 20), rating(db, 20)), (vec!["Katze".to_string()], (1, 4)));
    assert_eq!((shown(db, 21).len(), rating(db, 21)), (0, (0, 0)));
}

#[test]
fn keywords_add_replace_and_none() {
    let l = lib("keywords");
    let db = &l.db;
    let put = |mode, list: &[&str]| {
        let v = Values { keywords: Some((mode, list.iter().map(|k| k.to_string()).collect())), ..Values::default() };
        (v.is_empty(), mc::paste(db, &v.clip(), &[20], false).unwrap())
    };
    put(KeywordMode::Add, &["A"]);
    put(KeywordMode::Add, &["B|C"]);
    assert_eq!(shown(db, 20), ["A", "B › C"]);
    let (empty, out) = put(KeywordMode::Add, &[]);
    assert!(empty && out.undo.is_empty());
    put(KeywordMode::Replace, &["D"]);
    assert_eq!(shown(db, 20), ["D"]);
    let (empty, _) = put(KeywordMode::Replace, &[]);
    assert!(!empty && shown(db, 20).is_empty(), "replace by none takes all away");
}

/// Photos without a library entry: the same values in their sidecars.
#[test]
fn applies_to_sidecars() {
    let d = dir("viewed");
    let p = d.join("a.xmp");
    viewed_meta::change_keywords(std::slice::from_ref(&p), &["Katze".into()], &[]).unwrap();
    xmp::set_texts(&p, &[(text_fields::xmp_name(FieldId::Headline), Some("alt"))]).unwrap();
    let before = viewed_meta::paste(&full().clip(), std::slice::from_ref(&p)).unwrap();
    let headline = || xmp::stored_text(&xmp::read_limited(&p).unwrap(), text_fields::xmp_name(FieldId::Headline));
    assert_eq!(viewed_meta::keywords(&p), ["Hund", "Orte › Rom"]);
    assert_eq!(headline().as_deref(), Some(""));
    assert!(viewed_meta::paste(&full().clip(), std::slice::from_ref(&p)).unwrap().is_empty());
    let none = Values { keywords: Some((KeywordMode::Replace, Vec::new())), ..Values::default() };
    viewed_meta::paste(&none.clip(), std::slice::from_ref(&p)).unwrap();
    assert!(viewed_meta::keywords(&p).is_empty());
    viewed_meta::restore(&before).unwrap();
    assert_eq!((viewed_meta::keywords(&p), headline()), (vec!["Katze".to_string()], Some("alt".into())));
    let _ = std::fs::remove_dir_all(&d);
}

/// An import: the template, then what the window says; the photos' own metadata is read first, so "replace" acts on
/// it. With the connection class of an import.
#[test]
fn import_applies_the_template() {
    let l = lib("import");
    xmp::write(&l.dir.join("a.xmp"), &xmp::Values { keywords: vec!["Aus der Datei".into()], has_keywords: true, stars: 5, has_rating: true, ..Default::default() }).unwrap();
    let _class = run_as(Class::Job);
    let db = Db::open(&l.db.path).unwrap();
    let opt = Options { metadata: Some(template("T", "", full())), copyright: "© X".into(), keywords: vec!["Reise".into()], ..Default::default() };
    assert_eq!(Options::from_json(&opt.to_json()).metadata, opt.metadata, "the journal keeps it");
    for _ in 0..2 {
        let done = crate::import_steps::apply_details(&db, &opt, None, &[(20, true), (21, false)]);
        assert_eq!(done.notes, Vec::<String>::new());
        assert_eq!(shown(&db, 20), ["Hund", "Orte › Rom", "Reise"]);
        for id in [20, 21] {
            assert_eq!(text_fields::get(&db.conn, id, FieldId::Creator).as_deref(), Some("C"));
            assert_eq!(text_fields::get(&db.conn, id, FieldId::Copyright).as_deref(), Some("© X"));
        }
        assert_eq!((rating(&db, 20).0, rating(&db, 21).0), (5, 3), "a rating a photo in the library has stays");
    }
    // the window's own values go before the template's
    let opt = Options { creator: "Ich".into(), stars: 4, ..opt };
    crate::import_steps::apply_details(&db, &opt, None, &[(21, false)]);
    assert_eq!(text_fields::get(&db.conn, 21, FieldId::Creator).as_deref(), Some("Ich"));
    assert_eq!(rating(&db, 21).0, 4);
}

/// Creator and copyright without a template, as before.
#[test]
fn import_without_a_template() {
    let l = lib("plain");
    let opt = Options { creator: " Ich ".into(), copyright: "© Ich".into(), ..Default::default() };
    assert!(crate::import_steps::apply_details(&l.db, &opt, None, &[(20, false)]).notes.is_empty());
    let get = |id| text_fields::get(&l.db.conn, 20, id);
    assert_eq!((get(FieldId::Creator).as_deref(), get(FieldId::Copyright).as_deref(), get(FieldId::Title)), (Some("Ich"), Some("© Ich"), None));
    assert!(Options::default().metadata_clip().is_empty());
}

/// Metadata into JPEG files on, XMP files off: what is pasted, and what its undo puts back, is queued for the JPEG.
#[test]
fn pasting_reaches_jpeg_files_without_sidecars() {
    let l = lib("embed");
    let queued = || -> Vec<i64> {
        let mut st = l.db.conn.prepare("SELECT file FROM pending_embed_write ORDER BY file").unwrap();
        let v = st.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        l.db.conn.execute("DELETE FROM pending_embed_write", []).unwrap();
        v
    };
    crate::store::EMBED_FORCED.set(true);
    let out = mc::paste(&l.db, &full().clip(), &[20, 21], false).unwrap();
    let pasted = queued();
    mc::undo(&l.db, &out.undo, false).unwrap();
    let undone = queued();
    crate::store::EMBED_FORCED.set(false);
    assert_eq!((pasted, undone), (vec![10, 11], vec![10, 11]));
    mc::paste(&l.db, &full().clip(), &[20], false).unwrap();
    assert_eq!(queued(), Vec::<i64>::new(), "the option is off");
}

#[test]
fn summary_names_what_happens() {
    use mc::Effect::*;
    let v = Values { texts: texts(&[(FieldId::Headline, ""), (FieldId::City, "Rom")]), keywords: Some((KeywordMode::Add, vec!["A".into()])), stars: Some(0), label: None };
    assert_eq!(v.clip().summary(), [("Stichwörter", Some(Add)), ("Überschrift", Some(Clear)), ("Stadt", None), (Item::Stars.label(), Some(Clear))]);
    let of = |m, k: &[&str]| Values { keywords: Some((m, k.iter().map(|k| k.to_string()).collect())), ..Values::default() }.clip().summary();
    assert_eq!(of(KeywordMode::Replace, &["A"]), [("Stichwörter", Some(Replace))]);
    assert_eq!(of(KeywordMode::Replace, &[]), [("Stichwörter", Some(Clear))]);
}
