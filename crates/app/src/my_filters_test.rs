//! Saved filters: how they are stored, chosen, changed, undone and remembered, and the columns "Titel", "Urheber" and
//! "Credit". Needs `GRAINEO_DATA_DIR`. Synthetic photos.

use super::*;
use library::meta_fields::FieldId;

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// Six photos: three countries, two years, two cameras, two titles.
fn library(tag: &str) -> LibraryView {
    let ctx = egui::Context::default();
    let mut b = LibraryView::new(&ctx);
    let dir = sysdirs::temp_dir().join(format!("graineo-my-filters-{tag}-{}", sysdirs::process::id()));
    let _ = sysdirs::vfs::remove_dir_all(&dir);
    sysdirs::vfs::create_dir_all(&dir).unwrap();
    let db = Db::open(&dir.join("library.sqlite")).unwrap();
    db.conn.execute_batch("INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/x/', 'x', 'own'); INSERT INTO folder(id, root, path) VALUES(1, 1, ''), (2, 1, 'b/');").unwrap();
    let mut rows = Vec::new();
    for k in 1..=6i64 {
        db.conn.execute_batch(&format!("INSERT INTO file(id, folder, name, format) VALUES({k}, {f}, 'p{k}.jpg', 'JPG'); INSERT INTO image(id, file, stars) VALUES({k}, {k}, 0);", f = 1 + k % 2)).unwrap();
        let country = ["Island", "Italien", "Japan"][(k as usize - 1) / 2];
        rows.push(Row {
            image: k,
            file: k,
            folder: 1 + k % 2,
            name: format!("p{k}.jpg"),
            format: "JPG".into(),
            stars: (k - 1) as u8,
            camera: Some(if k <= 3 { "Canon EOS RP" } else { "RICOH GR IV" }.into()),
            iso: Some(100 * k),
            capture: Some(format!("{}-0{k}-01T10:00:00", if k <= 4 { 2023 } else { 2024 })),
            geo: library::geo::Geo::new([country, "", "", ""], "", true).map(Arc::new),
            ..Row::default()
        });
    }
    library::text_fields::set(&db.conn, &[1, 2], FieldId::Title, Some("Reise")).unwrap();
    library::text_fields::set(&db.conn, &[3], FieldId::Title, Some("Hafen")).unwrap();
    library::text_fields::set(&db.conn, &[4], FieldId::Creator, Some("Studio Nord")).unwrap();
    b.db = Some(db);
    b.loader.first_done = true;
    b.source = Source::All;
    b.filter = Default::default();
    b.rows = Arc::new(rows);
    b.index = b.rows.iter().enumerate().map(|(i, z)| (z.image, i)).collect();
    b.facets_now();
    b.my_filters.list = List::default();
    shown(&mut b);
    b
}

/// Filter now; the photos shown.
fn shown(b: &mut LibraryView) -> Vec<i64> {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        b.poll_facets();
        b.poll_facets_texts();
        b.search_job.sync_next = true;
        b.refilter = true;
        b.apply_filter();
        if !b.refilter && b.facets_job.is_none() {
            break;
        }
        assert!(std::time::Instant::now() < end, "the filters never came");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let mut v: Vec<i64> = b.visible.iter().map(|&i| b.rows[i as usize].image).collect();
    v.sort();
    v
}

fn save(b: &mut LibraryView, name: &str, columns: &[&str]) -> String {
    let (f, t) = (b.filter_state(), b.filter.text.trim().to_string());
    b.add_my_filter(name, &ids(columns), &f, &t);
    b.my_filters.chosen.as_ref().unwrap().id.clone()
}

fn own(b: &LibraryView) -> Option<Vec<String>> {
    b.facets.as_ref().unwrap().own_columns()
}

macro_rules! guard {
    () => {
        assert!(crate::test_data_guard::own_data(), "UI tests need their own data folder");
        let _app_lock = crate::ui_test::app_lock();
    };
}

/// Two filters with the same columns in another order are two filters; stored and read they are the same again.
#[test]
fn stored_as_text_and_in_order() {
    let mut f = FilterState { stars_min: 4, ..Default::default() };
    f.columns = (vec![(0, "Canon EOS RP".into()), (14, "IS\u{1}Island".into())], vec![(2, "iso:200".into())]);
    let list = List { filters: vec![SavedFilter::new("a", "Eins", &ids(&["year", "camera"]), &f, "strand"), SavedFilter::new("b", "Zwei", &ids(&["camera", "year"]), &Default::default(), "")], hidden: vec!["place".into()] };
    let text = serde_json::to_string(&list.to_json()).unwrap();
    let back = List::from_json(&serde_json::from_str(&text).unwrap());
    assert_eq!(back, list);
    assert_eq!((back.filters[0].values(), back.filters[0].text(), back.filters[0].columns()), (f, "strand", ids(&["year", "camera"])));
    assert_ne!(back.filters[0].columns(), back.filters[1].columns());
    assert!(back.filters[0].has_values() && !back.filters[1].has_values());
    assert_eq!(back.supplied().iter().map(|f| f.id().to_string()).collect::<Vec<_>>(), ["date", "technique"]);
    // broken parts are left out, the rest is there
    assert_eq!(List::from_json(&json!({ "filters": [3, { "name": "ohne id" }, { "id": "x" }] })).filters.len(), 1);
}

/// Columns, values and keys of a newer version stay through a change of the filter and a new name.
#[test]
fn unknown_parts_survive() {
    let v = json!({ "id": "n", "name": "Neu", "columns": ["year", "altitude", "camera"], "starsMin": 3, "columnValues": [[0, "X"]], "newColumnValues": [[77, "hoch"]], "columnRanges": [[9, "alt:5"]], "colour": "red" });
    let mut f = SavedFilter::from_json(&v).unwrap();
    assert_eq!(f.columns(), ids(&["year", "camera"]));
    assert_eq!(f.values().columns, (vec![(0, "X".to_string())], vec![]));
    f.rename("Anders");
    f.set(&ids(&["camera"]), &FilterState { stars_min: 5, ..Default::default() }, "");
    let j = Value::Object(f.0.clone());
    assert_eq!(j["columns"], json!(["camera", "altitude"]));
    assert_eq!((&j["newColumnValues"], &j["columnRanges"], &j["colour"]), (&json!([[77, "hoch"]]), &json!([[9, "alt:5"]]), &json!("red")));
    assert_eq!((&j["columnValues"], &j["starsMin"], &j["name"]), (&json!([]), &json!(5), &json!("Anders")));
    // columns left alone keep the place of the unknown one
    let mut f = SavedFilter::from_json(&v).unwrap();
    f.set(&ids(&["year", "camera"]), &f.values(), "");
    assert_eq!(Value::Object(f.0)["columns"], v["columns"]);
}

#[test]
fn names_from_values_or_columns() {
    let mut f = FilterState { stars_min: 4, flags: FLAG_PICKED, ..Default::default() };
    f.columns = (vec![(9, "07".into()), (14, "IS\u{1}Island".into())], vec![(2, "iso:200".into())]);
    assert_eq!(suggested(&ids(&["year"]), &f, "strand"), "„strand“, Juli, Island, ISO 200, Markiert, ab 4 Sterne");
    assert_eq!(suggested(&ids(&["year", "month", "country"]), &Default::default(), ""), "Jahr, Monat, Land");
    let mut text = "strand".to_string();
    for p in [Part::Text, Part::Column(9, false), Part::Column(2, true), Part::Flags] {
        leave_out(&mut f, &mut text, p);
    }
    assert_eq!(suggested(&[], &f, &text), "Island, ab 4 Sterne");
}

/// A filter without values only swaps the columns: the photos stay the same, whatever filters now.
#[test]
fn columns_alone_never_change_the_photos() {
    guard!();
    let mut b = library("columns");
    let usual = b.facets.as_ref().unwrap().columns_on_screen();
    for stars in [0, 3] {
        b.filter.stars_min = stars;
        b.facets.as_mut().unwrap().choose_name(0, "RICOH GR IV");
        let before = shown(&mut b);
        for id in ["date", "place", "technique"] {
            b.choose_my_filter(id);
            assert_eq!(shown(&mut b), before, "{id}");
            assert!(!b.my_filter_modified());
        }
        assert_eq!(own(&b), Some(ids(&["camera", "shutter", "aperture", "iso"])));
        b.leave_my_filter();
        assert_eq!((shown(&mut b), own(&b)), (before, None));
    }
    assert_eq!(b.facets.as_ref().unwrap().columns_on_screen(), usual, "the usual columns are untouched");
}

/// Values replace all filters; the filter goes on in a folder, a collection and all photos.
#[test]
fn values_replace_everything_in_every_source() {
    guard!();
    let mut b = library("values");
    b.facets.as_mut().unwrap().choose_name(0, "Canon EOS RP");
    b.filter.stars_min = 1;
    assert_eq!(shown(&mut b), [2, 3]);
    let id = save(&mut b, "Canon ab 1", &["camera", "year"]);
    b.reset_all_filters();
    assert!(b.my_filters.chosen.is_none(), "cleared: no longer chosen");
    assert_eq!(shown(&mut b), [1, 2, 3, 4, 5, 6]);
    b.filter.stars_min = 5;
    b.filter.labels = 2;
    b.choose_my_filter(&id);
    assert_eq!(shown(&mut b), [2, 3]);
    assert_eq!(b.my_filter_in_force().as_deref(), Some("Canon ab 1"));
    // folder "b/" holds the odd photos, the collection 3 and 4
    b.roots = vec![Root { id: 1, path: "/x/".into(), name: "x".into(), origin: "own".into() }];
    b.folder = vec![Folder { id: 1, root: 1, path: String::new() }, Folder { id: 2, root: 1, path: "b/".into() }];
    b.source = Source::Folder(1, "b/".into());
    assert_eq!(shown(&mut b), [3]);
    b.db.as_ref().unwrap().conn.execute_batch("INSERT INTO collection(id, name, kind) VALUES(7, 'S', 0); INSERT INTO collection_image(collection, image, position) VALUES(7, 3, 1), (7, 4, 2);").unwrap();
    b.source = Source::Collection(7);
    b.source_changed();
    assert_eq!(shown(&mut b), [3]);
    assert!(!b.my_filter_modified(), "another source changes nothing");
    b.source = Source::All;
    assert_eq!(shown(&mut b), [2, 3]);
    b.leave_my_filter();
    assert_eq!(shown(&mut b), [1, 2, 3, 4, 5, 6]);
}

/// Changed: the dot; saving the changes or going back; the supplied ones are never written.
#[test]
fn changed_saved_and_undone() {
    guard!();
    let mut b = library("changed");
    b.filter.stars_min = 4;
    let id = save(&mut b, "Vier", &["camera"]);
    assert!(!b.my_filter_modified());
    b.filter.stars_min = 2;
    assert!(b.my_filter_modified());
    b.choose_my_filter(&id);
    assert_eq!(b.filter.stars_min, 4, "back to the saved one");
    b.filter.stars_min = 2;
    b.my_filter_columns_changed(Some(ids(&["year", "camera"])));
    b.save_my_filter_changes();
    assert!(!b.my_filter_modified());
    let f = b.my_filters.list.get(&id).unwrap();
    assert_eq!((f.values().stars_min, f.columns()), (2, ids(&["year", "camera"])));
    // ⌘Z: the saved one again, what shows stays and counts as changed
    assert!(b.manage_undo());
    assert_eq!(b.my_filters.list.get(&id).unwrap().values().stars_min, 4);
    assert!(b.my_filter_modified() && b.filter.stars_min == 2);
    // ⌘Z once more: the filter was never saved
    assert!(b.manage_undo());
    assert!(b.my_filters.list.filters.is_empty() && b.my_filters.chosen.is_none());
    b.choose_my_filter("date");
    b.my_filter_columns_changed(Some(ids(&["day"])));
    b.save_my_filter_changes();
    assert_eq!(b.my_filters.list, List::default());
}

/// Rename, order, hide and delete in the window: ⌘Z there step by step, afterwards all of it.
#[test]
fn managing_is_undoable() {
    guard!();
    let mut b = library("manage");
    let a = save(&mut b, "A", &["camera"]);
    save(&mut b, "B", &["year"]);
    b.choose_my_filter(&a);
    let before = b.my_filters.list.clone();
    let names = |b: &LibraryView| b.my_filters.list.filters.iter().map(|f| f.name().to_string()).collect::<Vec<_>>();
    b.manage_my_filters();
    ui::test_access::manage(&mut b, |l| l.filters.reverse());
    ui::test_access::manage(&mut b, |l| l.hidden.push("place".into()));
    ui::test_access::manage(&mut b, |l| l.filters.retain(|f| f.name() != "A"));
    assert_eq!(names(&b), ["B"]);
    assert!(b.my_filters.chosen.is_none(), "the chosen one is gone");
    assert_eq!(own(&b), None);
    assert!(b.my_filters_step(false));
    assert_eq!(names(&b), ["B", "A"], "the deleted one is back in its place");
    assert!(b.my_filters_step(true));
    assert_eq!(names(&b), ["B"]);
    // Esc closes the window
    let ctx = egui::Context::default();
    crate::lr::apply_theme(&ctx);
    let steps = b.manage.undo.len();
    for k in 0..4 {
        let events = if k == 2 { vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }] } else { vec![] };
        let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0))), events, ..Default::default() }, |ui| b.my_filters_frame(ui.ctx()));
    }
    assert!(b.my_filters.window.is_none() && b.manage.undo.len() == steps + 1);
    assert!(b.manage_undo());
    assert_eq!(b.my_filters.list, before);
}

/// After a restart: the chosen filter with its changed columns, its values and its search text.
#[test]
fn remembered_over_a_restart() {
    guard!();
    let mut b = library("restart");
    b.filter.stars_min = 1;
    b.filter.file_type = FILE_JPEG;
    b.filter.text = "name:p3".into();
    save(&mut b, "Drei", &["year", "title"]);
    b.my_filter_columns_changed(Some(ids(&["title", "year"])));
    let was = shown(&mut b);
    assert_eq!(was, [3]);
    let state = b.view_state();
    let stored: Value = serde_json::from_str(&state.to_json().to_string()).unwrap();
    let list = b.my_filters.list.clone();
    let mut b = library("restart2");
    let s = b.view_state().merged(&stored);
    assert_eq!(s, state);
    b.my_filters.list = list;
    b.set_filter_state(&s.filter, &Default::default());
    b.take_chosen(s.my_filter);
    assert_eq!((shown(&mut b), own(&b)), (was, Some(ids(&["title", "year"]))));
    assert!(b.my_filter_modified(), "the changed order is remembered too");
    // a filter that is gone: the filters stay, nothing is chosen
    b.my_filters.list = List::default();
    b.take_chosen(Some(Chosen { id: "weg".into(), columns: ids(&["year"]), text: true }));
    assert!(b.my_filters.chosen.is_none() && own(&b).is_none());
}

/// A value no photo has shows nothing, not everything – also after the filters are built again.
#[test]
fn a_missing_value_shows_nothing() {
    guard!();
    let mut b = library("missing");
    let cases: Vec<columns::Remembered> = vec![
        (vec![(0, "Leica M11".into())], vec![]),
        (vec![(14, "NO\u{1}Norwegen".into())], vec![]),
        (vec![(13, "norwegen > oslo\u{1}Oslo".into())], vec![]),
        (vec![(3, "Leuchtturm".into())], vec![]),
        (vec![(8, "Niemand".into())], vec![]),
        (vec![(17, "Kein Titel".into())], vec![]),
        (vec![], vec![(2, "iso:51200".into())]),
    ];
    for c in cases {
        let f = SavedFilter::new("f", "Fehlt", &ids(&["camera"]), &FilterState { columns: c.clone(), ..Default::default() }, "");
        b.my_filters.list.filters = vec![f];
        b.choose_my_filter("f");
        assert_eq!(shown(&mut b), Vec::<i64>::new(), "{c:?}");
        assert!(!b.my_filter_modified(), "{c:?} {:?}", b.filter_state());
        // draw it once: a value without photos has its row
        let ctx = egui::Context::default();
        crate::lr::apply_theme(&ctx);
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            b.facets.as_mut().unwrap().ui(ui);
        });
        b.rebuild_facets();
        assert_eq!(shown(&mut b), Vec::<i64>::new(), "built again: {c:?}");
        assert!(!b.my_filter_modified());
    }
}

/// Titles are read when a column asks for them, and follow a change.
#[test]
fn title_and_creator_columns() {
    guard!();
    let mut b = library("texts");
    assert!(b.facets.as_ref().unwrap().texts.is_none(), "not read without need");
    let f = |k: usize, v: &str| FilterState { columns: (vec![(k, v.to_string())], vec![]), ..Default::default() };
    b.my_filters.list.filters = vec![SavedFilter::new("t", "T", &ids(&["title"]), &f(17, "Reise"), ""), SavedFilter::new("c", "C", &ids(&["creator"]), &f(18, "Studio Nord"), ""), SavedFilter::new("n", "N", &ids(&["credit"]), &f(19, "\u{0}ohne"), "")];
    b.choose_my_filter("t");
    assert_eq!(shown(&mut b), [1, 2]);
    assert!(b.facets.as_ref().unwrap().texts.is_some());
    b.choose_my_filter("c");
    assert_eq!(shown(&mut b), [4]);
    b.choose_my_filter("n");
    assert_eq!(shown(&mut b).len(), 6, "no photo has a credit");
    b.choose_my_filter("t");
    library::text_fields::set(&b.db.as_ref().unwrap().conn, &[5], FieldId::Title, Some("Reise")).unwrap();
    b.facets_texts = Default::default();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while shown(&mut b) != [1, 2, 5] {
        assert!(std::time::Instant::now() < end, "the new title never came");
        std::thread::sleep(std::time::Duration::from_millis(20));
        b.facets_texts.again();
    }
}
