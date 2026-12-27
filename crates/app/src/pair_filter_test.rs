//! RAW+JPEG pairs under the filters of the grid (Forum report, December 2026): with "RAW+JPEG zusammen" a pair is one
//! tile, but a JPEG without a partner never disappears, and the file type filter (RAW · JPEG · Andere · Alle) still
//! reaches the RAWs only / the JPEGs only. The whole filter loop of [`LibraryView`] over an invented library, every
//! file type × both positions of the switch (the table is printed with `--nocapture`).
//!
//! Needs `GRAINEO_DATA_DIR`. Empty files stand in for the photos.

use super::*;
use eframe::App as _;

/// The names shown by the grid under the current filter state, sorted.
fn shown(a: &crate::App) -> Vec<String> {
    let mut v: Vec<String> = a.lib.visible.iter().map(|&i| a.lib.rows[i].name.clone()).collect();
    v.sort();
    v
}

fn set(a: &mut crate::App, stack: bool, file_type: u8) -> Vec<String> {
    a.lib.stack = stack;
    a.lib.filter.file_type = file_type;
    a.lib.refilter = true;
    a.lib.apply_filter();
    shown(a)
}

fn names(v: &[&str]) -> Vec<String> {
    let mut w: Vec<String> = v.iter().map(|s| s.to_string()).collect();
    w.sort();
    w
}

#[test]
fn filter_states_over_pairs_and_single_files() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let base = sysdirs::temp_dir().join(format!("graineo-pair-filter-{}", sysdirs::process::id()));
    let _ = sysdirs::vfs::remove_dir_all(&base);
    let dir = base.join("fotos");
    sysdirs::vfs::create_dir_all(&dir).unwrap();
    {
        let db = Db::standard().unwrap();
        // the library of the test process is shared: start from an empty one, whatever other tests left behind
        for t in ["image", "file", "folder", "root_folder"] {
            db.conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        let root = db.create_root(&format!("{}/", library::nfc(&base.to_string_lossy())), "pairs", "own", None).unwrap();
        let folder = db.create_folder(root, "fotos/", None).unwrap();
        let other = db.create_folder(root, "fotos/zwei/", None).unwrap();
        let mut second = 0;
        let mut add = |folder: i64, name: &str, format: &str| {
            second += 1;
            let capture = format!("2026-12-05T10:{:02}:00", second);
            db.conn
                .execute(
                    &format!(
                        "INSERT INTO file(folder, name, format, capture_time, width, height, size, mtime, exif, text_read, xmp_read)
                         VALUES({folder}, '{name}', '{format}', '{capture}', 3000, 2000, 1, 1, 1, 1, 1)"
                    ),
                    [],
                )
                .unwrap();
            let file = db.conn.last_insert_rowid();
            db.conn.execute("INSERT INTO image(file) VALUES(?1)", [file]).unwrap();
        };
        // a pair, a RAW alone, a JPEG alone (and one with the name of the pair in another folder), a stitched JPEG
        // beside its DNG, a RAW with two camera JPEGs of the same name, other formats
        for (n, f) in [("P1.ARW", "ARW"), ("P1.JPG", "JPG"), ("R1.ARW", "ARW"), ("J1.JPG", "JPG"), ("X-Pano.DNG", "DNG"), ("X-Pano.JPG", "JPG"), ("IMG_1234-Pano.JPG", "JPG")] {
            add(folder, n, f);
        }
        for (n, f) in [("Q1.CR3", "CR3"), ("Q1.JPG", "JPG"), ("Q1.JPEG", "JPG"), ("T1.HEIC", "HEIC"), ("T2.TIF", "TIF")] {
            add(folder, n, f);
        }
        add(other, "P1.JPG", "JPG");
    }
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut a = crate::App::new(&cc);
    let mut time = 10.0;
    let mut frame = |a: &mut crate::App| {
        time += 0.05;
        let mut input = egui::RawInput { time: Some(time), focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1400.0, 900.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        a.raw_input_hook(&ctx, &mut input);
        let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        a.handle_results(&ctx);
        sysdirs::thread::sleep(std::time::Duration::from_millis(10));
    };
    a.tab = crate::Tab::Library;
    a.lib.set_source(Source::All);
    a.lib.reload();
    let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
    while a.lib.rows.len() < 13 {
        frame(&mut a);
        assert!(sysdirs::clock::Instant::now() < deadline, "library did not load");
    }
    for _ in 0..3 {
        frame(&mut a);
    }
    for t in 0..=7u8 {
        for stack in [true, false] {
            let label = if t == FILE_ALL { "Alle".to_string() } else { format!("{}{}{}", if t & FILE_RAW != 0 { "R" } else { "-" }, if t & FILE_JPEG != 0 { "J" } else { "-" }, if t & FILE_OTHER != 0 { "A" } else { "-" }) };
            eprintln!("TABLE {label:6} {} -> {}", if stack { "zusammen" } else { "einzeln " }, set(&mut a, stack, t).join(" "));
        }
    }
    // together, all types: pairs are one tile (the RAW's name; also the DNG with the JPEG of its name); every JPEG
    // without a partner stays, of two camera JPEGs of one name only the partner is hidden
    let all = set(&mut a, true, FILE_ALL);
    for must in ["J1.JPG", "IMG_1234-Pano.JPG", "R1.ARW", "T1.HEIC", "T2.TIF", "P1.ARW", "X-Pano.DNG", "Q1.CR3"] {
        assert!(all.iter().any(|n| n == must), "{must} in {all:?}");
    }
    assert_eq!(all.iter().filter(|n| n.starts_with("Q1.")).count(), 2, "Q1: the RAW and the JPEG that is not its partner, {all:?}");
    assert_eq!(all.iter().filter(|n| *n == "P1.JPG").count(), 1, "the P1.JPG of the other folder is no half, {all:?}");
    assert_eq!(all.len(), 10, "{all:?}");
    assert_eq!(set(&mut a, false, FILE_ALL).len(), 13, "apart: every file");
    // every combination of RAW, JPEG and other, together and apart. RAWs stand for their pairs (the camera JPEG is
    // no tile of its own as long as RAWs are asked for); JPEGs of their own and other formats come as they are.
    let raws = ["P1.ARW", "R1.ARW", "X-Pano.DNG", "Q1.CR3"];
    let jpegs = ["J1.JPG", "IMG_1234-Pano.JPG", "Q1.JPG", "P1.JPG"];
    let halves = ["P1.JPG", "X-Pano.JPG", "Q1.JPEG"];
    let others = ["T1.HEIC", "T2.TIF"];
    for mask in 1..=7u8 {
        for stack in [true, false] {
            let mut want: Vec<&str> = Vec::new();
            if mask & FILE_RAW != 0 {
                want.extend(raws);
            }
            if mask & FILE_JPEG != 0 {
                want.extend(jpegs);
                if !stack || mask & FILE_RAW == 0 {
                    want.extend(halves);
                }
            }
            if mask & FILE_OTHER != 0 {
                want.extend(others);
            }
            assert_eq!(set(&mut a, stack, mask), names(&want), "types {mask:03b}, together {stack}");
        }
    }
    // all three types asked for is the same as no restriction
    let three = set(&mut a, true, FILE_RAW | FILE_JPEG | FILE_OTHER);
    assert_eq!(three, set(&mut a, true, FILE_ALL), "all three types = no restriction");
    // the counts of the group: all (pairs as one), RAW, JPEG (the camera JPEGs of the pairs too), other
    set(&mut a, true, FILE_ALL);
    assert_eq!(a.lib.file_type_counts, [10, 4, 7, 2]);
    keyword_of_the_raw_finds_both_halves(&mut a);
    active_photo_stays_in_view_when_filters_change(&mut a, &mut frame);
}

/// A keyword is kept with the RAW of a pair (with "RAW+JPEG einzeln" the keyword filter
/// showed the RAW alone).
fn keyword_of_the_raw_finds_both_halves(a: &mut crate::App) {
    let image = |a: &crate::App, name: &str| a.lib.rows.iter().find(|z| z.name == name).unwrap().image;
    let raw = image(a, "P1.ARW");
    let db = Db::standard().unwrap();
    db.conn.execute("INSERT INTO keyword(id, name, parent, person) VALUES(901, 'Zebra', NULL, 0), (902, 'Ameise', NULL, 0)", []).unwrap();
    db.conn.execute("INSERT INTO image_keyword(image, keyword) VALUES(?1, 901), (?2, 902), (?1, 902)", [raw, image(a, "R1.ARW")]).unwrap();
    let keywords = db.keywords().unwrap();
    let assignments = library_facets_job::read_assignments(&db);
    let mut f = Facets::build(&a.lib.rows, &keywords, &assignments);
    f.choose_name(crate::library_filter::KEYWORD_COL, "Zebra");
    a.lib.facets = Some(f);
    assert_eq!(set(a, false, FILE_ALL), ["P1.ARW", "P1.JPG"], "apart: both files");
    assert_eq!(set(a, true, FILE_ALL), ["P1.ARW"], "together: one tile");
    // counted once per tile; by name (without a selection the columns count only while they are shown)
    let columns_open = std::mem::replace(&mut a.lib.columns_open, true);
    a.lib.facets.as_mut().unwrap().reset();
    set(a, true, FILE_ALL);
    let shown = |a: &crate::App| a.lib.facets.as_ref().unwrap().keyword_counts();
    assert_eq!(shown(a), [("Ameise".to_string(), 2), ("Zebra".to_string(), 1)]);
    set(a, false, FILE_ALL);
    assert_eq!(shown(a), [("Ameise".to_string(), 3), ("Zebra".to_string(), 2)]);
    a.lib.columns_open = columns_open;
    // the search and the keyword as the source
    for (query, want) in [("keyword:zebra", vec!["P1.ARW", "P1.JPG"]), ("has:keyword", vec!["P1.ARW", "P1.JPG", "R1.ARW"])] {
        let hits = a.lib.evaluate_query(&search::parse(query)).unwrap();
        let mut v: Vec<&str> = hits.iter().zip(a.lib.rows.iter()).filter(|(h, _)| **h).map(|(_, z)| z.name.as_str()).collect();
        v.sort();
        assert_eq!(v, want, "{query}");
    }
    a.lib.set_source(Source::Keyword(901));
    assert_eq!(set(a, false, FILE_ALL), ["P1.ARW", "P1.JPG"]);
    a.lib.set_source(Source::All);
    set(a, false, FILE_ALL);
}

/// Setting and clearing a filter keeps the active photo in view, at its height where possible; another source starts at
/// the top.
fn active_photo_stays_in_view_when_filters_change(a: &mut crate::App, frame: &mut dyn FnMut(&mut crate::App)) {
    let y_of = |a: &crate::App| {
        let l = &a.lib;
        let pos = l.visible.iter().position(|&i| Some(l.rows[i].image) == l.active).expect("active photo in the list");
        l.grid_rows_now().top_of_pos(pos).unwrap() - l.grid_y
    };
    // tiles so large that the thirteen photos need several screens
    a.lib.cell_size = CELL_MAX;
    for _ in 0..4 {
        frame(a);
    }
    let last = *a.lib.visible.iter().rev().find(|&&i| a.lib.rows[i].format == "JPG").unwrap();
    a.lib.set_active(a.lib.rows[last].image);
    a.lib.to_active = true;
    for _ in 0..14 {
        frame(a);
    }
    assert!(a.lib.grid_y > 100.0, "scrolled: {}", a.lib.grid_y);
    for file_type in [FILE_JPEG, FILE_ALL] {
        let before = y_of(a);
        a.lib.filter.file_type = file_type;
        a.lib.refilter = true;
        for _ in 0..14 {
            frame(a);
        }
        let y = y_of(a);
        // (the pitch of the rows counts the space below the tile, the end of the list does not)
        let gap = 5.0;
        assert!(y >= -2.0 && y + a.lib.grid_cell - gap <= a.lib.grid_view_h + 2.0, "type {file_type}: photo at {y}, tile {}, view {}, scrolled {}, before {before}", a.lib.grid_cell, a.lib.grid_view_h, a.lib.grid_y);
        assert_eq!(a.lib.active, Some(a.lib.rows[last].image));
    }
}
