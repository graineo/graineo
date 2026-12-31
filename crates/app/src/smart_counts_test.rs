//! The numbers beside the smart collections follow every change of the library, through the whole app: ratings and ⌘Z
//! as the keys do them, everything else as other connections write it. Needs `GRAINEO_DATA_DIR`; invented photos.

use super::super::*;
use eframe::App as _;
use std::time::Duration;
use sysdirs::clock::Instant;

struct Run {
    ctx: egui::Context,
    app: crate::App,
    time: f64,
    wrong: Vec<String>,
}

impl Run {
    fn frame(&mut self) {
        self.time += 0.05;
        let mut input = egui::RawInput { time: Some(self.time), focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1400.0, 1400.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        self.app.raw_input_hook(&self.ctx, &mut input);
        let _ = crate::ui_test::run(&self.ctx, input, |ui| self.app.ui(ui, &mut eframe::Frame::_new_kittest()));
        self.app.handle_results(&self.ctx);
        sysdirs::thread::sleep(Duration::from_millis(10));
    }

    /// Frames until the numbers are `want`; a number once shown never disappears on the way.
    fn expect(&mut self, step: &str, want: &[(i64, usize)]) {
        let start = Instant::now();
        let before: Vec<bool> = want.iter().map(|(id, _)| self.app.lib.smart_count(*id).is_some()).collect();
        loop {
            self.frame();
            let now: Vec<Option<usize>> = want.iter().map(|(id, _)| self.app.lib.smart_count(*id)).collect();
            assert!(now.iter().zip(&before).all(|(n, had)| n.is_some() || !had), "{step}: a number disappeared");
            if now.iter().zip(want).all(|(n, (_, w))| *n == Some(*w)) {
                eprintln!("smart-counts: {step}: right after {} ms", start.elapsed().as_millis());
                return;
            }
            if start.elapsed() > Duration::from_secs(8) {
                self.wrong.push(format!("{step}: {now:?}, expected {want:?}"));
                return;
            }
        }
    }
}

#[test]
fn numbers_follow_every_change() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let base = sysdirs::temp_dir().join(format!("graineo-smart-counts-{}", sysdirs::process::id()));
    let db = Db::standard().unwrap();
    for t in ["collection", "image", "file", "folder", "root_folder"] {
        db.conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
    }
    let root = db.create_root(&format!("{}/", library::nfc(&base.to_string_lossy())), "smart", "own", None).unwrap();
    let folder = db.create_folder(root, "fotos/", None).unwrap();
    let add = |n: usize| -> i64 {
        db.conn
            .execute(
                "INSERT INTO file(folder, name, format, capture_time, camera, size, mtime, exif, text_read, xmp_read) VALUES(?1, ?2, 'JPG', '2026-12-05T10:00:00', 'Alpha', 1, 1, 1, 1, 1)",
                (folder, format!("S{n}.JPG")),
            )
            .unwrap();
        db.conn.execute("INSERT INTO image(file) VALUES(?1)", [db.conn.last_insert_rowid()]).unwrap();
        db.conn.last_insert_rowid()
    };
    let images: Vec<i64> = (0..6).map(add).collect();
    let smart = |name: &str, rule: &str| db.save_smart_new(name, rule).unwrap().0;
    let stars = smart("Stars", "rating:>=3");
    let red = smart("Red", "label:red");
    let picked = smart("Picked", "flag:picked");
    let zebra = smart("Zebra", "keyword:zebra");
    let camera = smart("Camera", "camera:beta");
    let edited = smart("Edited", "edited:<1d");
    let all = smart("All", "format:jpg");

    let ctx = egui::Context::default();
    let app = crate::App::new(&eframe::CreationContext::_new_kittest(ctx.clone()));
    let mut r = Run { ctx, app, time: 10.0, wrong: Vec::new() };
    r.app.tab = crate::Tab::Library;
    r.app.lib.set_source(Source::All);
    r.app.lib.reload();
    let deadline = Instant::now() + crate::ui_test::WAIT;
    while r.app.lib.rows.len() < 6 {
        r.frame();
        assert!(Instant::now() < deadline, "library did not load");
    }
    r.expect("start", &[(stars, 0), (red, 0), (picked, 0), (zebra, 0), (camera, 0), (edited, 0), (all, 6)]);

    r.app.lib.rate_images(&images[..2], Some(4), None, None);
    r.expect("stars", &[(stars, 2), (edited, 2)]);
    r.app.lib.undo_rating_change().unwrap();
    r.expect("stars, undone", &[(stars, 0)]);
    r.app.lib.rate_images(&images[..3], None, None, Some(1));
    r.expect("label", &[(red, 3)]);
    r.app.lib.rate_images(&images[..1], None, Some(1), None);
    r.expect("flag", &[(picked, 1)]);

    // other connections: keywords, metadata, a photo added and removed
    db.conn.execute("INSERT INTO keyword(id, name, person) VALUES(951, 'Zebra', 0)", []).unwrap();
    db.conn.execute("INSERT INTO image_keyword(image, keyword) VALUES(?1, 951)", [images[4]]).unwrap();
    r.expect("keyword", &[(zebra, 1)]);
    db.conn.execute("UPDATE file SET camera = 'Beta' WHERE name IN ('S1.JPG', 'S2.JPG')", []).unwrap();
    r.expect("metadata", &[(camera, 2)]);
    let new = add(6);
    r.expect("photo added", &[(all, 7)]);
    db.conn.execute("DELETE FROM image WHERE id = ?1", [new]).unwrap();
    r.expect("photo removed", &[(all, 6)]);
    // rules
    db.conn.execute("UPDATE collection SET search = 'label:red camera:beta' WHERE id = ?1", [red]).unwrap();
    r.expect("rule changed", &[(red, 2)]);
    let late = smart("Late", "camera:alpha");
    r.expect("collection added", &[(late, 4)]);
    db.conn.execute("DELETE FROM collection WHERE id = ?1", [late]).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while r.app.lib.smart_count(late).is_some() && Instant::now() < deadline {
        r.frame();
    }
    if r.app.lib.smart_count(late).is_some() {
        r.wrong.push("collection deleted: number still there".into());
    }
    assert!(r.wrong.is_empty(), "{} steps wrong:\n{}", r.wrong.len(), r.wrong.join("\n"));
}

/// A long series of commits is counted a few times, not once per commit; without a change nothing is counted.
#[test]
fn a_series_of_changes_is_counted_together() {
    let _app_lock = crate::ui_test::app_lock();
    let db = Db::standard().unwrap();
    let wish = super::Wish { path: db.path.clone(), shown: library::db::Shown::All, aesthetic: None, together: true };
    let mut w = super::Watcher::default();
    assert!(w.look(&wish).unwrap().is_some(), "first count");
    assert!(w.look(&wish).unwrap().is_none(), "nothing changed");
    let mut counted = 0;
    for i in 0..100 {
        db.set_info("smart_counts_test", &i.to_string()).unwrap();
        counted += w.look(&wish).unwrap().is_some() as usize;
    }
    assert!(counted <= 1, "{counted} counts during 100 commits");
    let after: Vec<bool> = (0..3).map(|_| w.look(&wish).unwrap().is_some()).collect();
    assert_eq!(after, [true, false, false], "once at the end");
}

/// Measurement (`--ignored --nocapture`): 30 000 photos, 20 smart collections. Time from a rating to the new numbers,
/// frame times of the whole app meanwhile and during a steady stream of commits.
#[test]
#[ignore]
fn large_library() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let db = Db::standard().unwrap();
    for t in ["collection", "image", "file", "folder", "root_folder"] {
        db.conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
    }
    let root = db.create_root("/nowhere/smart-large/", "large", "own", None).unwrap();
    let folder = db.create_folder(root, "fotos/", None).unwrap();
    let n = 30_000;
    db.conn
        .execute_batch("WITH RECURSIVE s(value) AS (SELECT 0 UNION ALL SELECT value + 1 FROM s WHERE value < 199) INSERT OR IGNORE INTO keyword(id, name, person) SELECT 1000 + value, 'Wort ' || value, 0 FROM s;")
        .unwrap();
    let series = format!("(WITH RECURSIVE s(value) AS (SELECT 1 UNION ALL SELECT value + 1 FROM s WHERE value < {n}) SELECT value FROM s)");
    db.conn
        .execute_batch(&format!(
            "BEGIN;
             INSERT INTO file(id, folder, name, format, capture_time, camera, lens, iso, aperture, size, mtime, exif, text_read, xmp_read)
               SELECT value, {folder}, 'L' || value || '.JPG', 'JPG', printf('20%02d-%02d-%02dT10:00:%02d', value % 25, 1 + value % 12, 1 + value % 28, value % 60),
                      'Camera ' || (value % 9), 'Lens ' || (value % 30), 100 << (value % 6), 2.8, 1, 1, 1, 1, 1 FROM {series};
             INSERT INTO image(id, file, stars, label, flag) SELECT value, value, value % 6, value % 5, value % 7 = 0 FROM {series};
             INSERT INTO image_keyword(image, keyword) SELECT value, 1000 + value % 200 FROM {series};
             INSERT INTO image_keyword(image, keyword) SELECT value, 1000 + (value + 77) % 200 FROM {series};
             COMMIT;"
        ))
        .unwrap();
    library::search::build_index(&db).unwrap();
    let mut first = 0;
    for i in 0..20 {
        let rule = match i % 7 {
            0 => format!("rating:>={}", 5 - i / 7),
            1 => format!("keyword:\"wort {i}\""),
            2 => format!("camera:\"camera {}\" rating:>=3", i % 9),
            3 => "label:red flag:picked".to_string(),
            4 => format!("wort iso:>={}", 100 << (i % 6)),
            5 => format!("year:20{:02}", i),
            _ => "edited:<7d".to_string(),
        };
        let id = db.save_smart_new(&format!("Smart {i:02}"), &rule).unwrap().0;
        first = if i == 0 { id } else { first };
    }
    for _ in 0..3 {
        let t = Instant::now();
        library::smart_counts::count(&Db::read_only(&db.path).unwrap(), library::db::Shown::All, None, true).unwrap();
        eprintln!("smart-large: one count of 20 rules over {n} photos: {} ms", t.elapsed().as_millis());
    }
    let ctx = egui::Context::default();
    let app = crate::App::new(&eframe::CreationContext::_new_kittest(ctx.clone()));
    let mut r = Run { ctx, app, time: 10.0, wrong: Vec::new() };
    r.app.tab = crate::Tab::Library;
    r.app.lib.set_source(Source::All);
    r.app.lib.reload();
    while r.app.lib.rows.len() < n || r.app.lib.smart_count(first).is_none() {
        r.frame();
    }
    for _ in 0..100 {
        r.frame();
    }
    let frames = |r: &mut Run, name: &str, until: &mut dyn FnMut(&mut Run, usize) -> bool| {
        let mut ms = Vec::new();
        let start = Instant::now();
        while !until(r, ms.len()) {
            let t = Instant::now();
            r.frame();
            ms.push(t.elapsed().as_secs_f64() * 1000.0 - 10.0);
        }
        let total = start.elapsed().as_millis();
        ms.sort_by(f64::total_cmp);
        eprintln!("smart-large: {name}: {total} ms, {} frames, median {:.1}, p95 {:.1}, max {:.1} ms", ms.len(), ms[ms.len() / 2], ms[ms.len() * 95 / 100], ms[ms.len() - 1]);
    };
    frames(&mut r, "idle", &mut |_, i| i >= 200);
    let was = r.app.lib.smart_count(first).unwrap();
    for (round, id) in [6i64, 12, 18, 24, 30].into_iter().enumerate() {
        r.app.lib.rate_images(&[id], Some(5), None, None);
        frames(&mut r, "one photo rated until the new number", &mut |r, _| r.app.lib.smart_count(first) == Some(was + round + 1));
        for _ in 0..150 {
            r.frame();
        }
    }
    frames(&mut r, "a commit every frame", &mut |_, i| {
        db.set_info("smart_counts_test", &i.to_string()).unwrap();
        i >= 600
    });
}
