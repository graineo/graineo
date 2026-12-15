//! Table test of the Edit tray's scroll area while its sections open and close (report on 1.8.0-test.8: in solo mode,
//! a section open and a click on another one, the tray trembled for about half a second – the content jumped up and
//! down, at some heights the scroll bar came and went).
//!
//! The whole `App` with real pointer events (`GRAINEO_DATA_DIR` required). Photos: the Sigma X3F and the Fuji RAF in
//! `GRAINEO_TEST_PANEL_PHOTOS` (only read, copied; photos without people), each in colour and in black & white;
//! without the variable a synthetic photo. For every pair (section A open → click on the header of section B) at
//! fixed window heights and at the heights where the scroll bar just comes or goes (the content with A or with B open
//! one point higher or lower than the room), scrolled to the top and to the bottom, every frame of the change is
//! recorded (scroll offset, content and view height) and checked:
//!
//! - the scroll bar changes at most once (shown → hidden or the other way round, never back and forth),
//! - the scroll offset moves in one direction only (no back and forth),
//! - the header clicked is on screen at the end.
//!
//! Further: single opening and closing without solo mode and ⌘-click (all open, all closed) on every section.
//!
//! The library's left panel (Bibliothek, Nach Datum, Ordner, Sammlungen; synthetic folders and collections so it
//! scrolls) in solo mode the same way, and stricter: the header clicked stands where it was clicked at the end (as far
//! as the panel can scroll back), and it moves in one direction only.

use eframe::egui;
use egui::{Pos2, Rect};

use crate::sections::host::Shown;

/// Frames per second of the recorded changes (the animations are timed by the input's clock).
const FPS: f64 = 60.0;
/// Frames recorded after a click: longer than the animations and the time the clicked header is held (0.6 s).
const AFTER: usize = 50;
const WIDTH: f32 = 1512.0;
const TRAY: &str = "edit";
/// The scroll position key of the library's left panel (`sections::host::shown`).
const LEFT: &str = "library-left";
/// The sections of the library's left panel.
const LEFT_SECTIONS: [&str; 4] = ["Bibliothek", "Nach Datum", "Ordner", "Sammlungen"];

/// The panel a run records.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    /// the Edit tray of Develop
    Edit,
    /// the library's left panel in the grid
    LibraryLeft,
}

/// The model's key of section `title` of the library's left panel (its own cards, `Section::local`).
fn left_key(title: &str) -> String {
    let salt = match title {
        "Bibliothek" => "library-library",
        "Nach Datum" => "library-date",
        "Ordner" => "library-folders",
        _ => "library-collections",
    };
    format!("local/{salt}")
}

struct Run {
    ctx: egui::Context,
    app: crate::App,
    time: f64,
    height: f32,
    panel: Panel,
    dir: std::path::PathBuf,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl Run {
    /// The app with `photo` (a copy of it; a synthetic photo when `None`) open in Develop → Edit.
    fn new(name: &str, photo: Option<&std::path::Path>) -> Self {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let lock = crate::ui_test::app_lock();
        let dir = sysdirs::temp_dir().join(format!("graineo-{name}-{}", sysdirs::process::id()));
        let _ = sysdirs::vfs::remove_dir_all(&dir);
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let file = dir.join(photo.and_then(|p| p.file_name()).unwrap_or("p.png".as_ref()));
        match photo {
            Some(p) => {
                sysdirs::vfs::copy(p, &file).unwrap();
            }
            None => image::RgbImage::from_fn(600, 400, |x, y| image::Rgb([(x / 3) as u8, (y / 2) as u8, 90])).save(&file).unwrap(),
        }
        {
            let db = library::db::Db::open(&library::db_path()).unwrap();
            library::reconcile::add_root(&db, &dir, &|_| {}).unwrap();
        }
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = crate::App::new(&cc);
        app.open_folder_inner(dir.clone());
        let mut r = Run { ctx, app, time: 10.0, height: 900.0, panel: Panel::Edit, dir, _lock: lock };
        // the photo of this run (the library of the test program may still list those of earlier runs)
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        let i = loop {
            r.frame(vec![]);
            if let Some(i) = r.app.entries.iter().position(|e| e.path == file) {
                break i;
            }
            assert!(sysdirs::clock::Instant::now() < deadline, "photo not listed");
        };
        r.app.to_single_image();
        r.app.lib.set_active(r.app.entries[i].image);
        r.app.select(i, false);
        r.app.tab = crate::Tab::Develop;
        r.app.choose_tool(crate::workspace::ToolTab::Edit);
        // a RAW takes long to develop while other programs build (Sigma: the exact base)
        let deadline = sysdirs::clock::Instant::now() + 3 * crate::ui_test::WAIT;
        while r.app.current.as_ref().is_none_or(|c| c.texture.is_none() || r.app.entries[c.index].path != file) || r.app.loading.is_some() {
            r.frame(vec![]);
            sysdirs::thread::sleep(std::time::Duration::from_millis(10));
            assert!(sysdirs::clock::Instant::now() < deadline, "photo not loaded: current {:?}, loading {}", r.app.current.as_ref().map(|c| (c.index, c.texture.is_some())), r.app.loading.is_some());
        }
        crate::panel_zones::reset();
        crate::section_dock::change(TRAY, |l| *l = Default::default());
        r
    }

    /// The app in the library's grid with folders and collections enough that its left panel scrolls: `folders`
    /// synthetic folders added as roots of their own (one row each in "Ordner"), `collections` collections.
    fn library(name: &str, folders: usize, collections: usize) -> Self {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let lock = crate::ui_test::app_lock();
        let dir = sysdirs::temp_dir().join(format!("graineo-{name}-{}", sysdirs::process::id()));
        let _ = sysdirs::vfs::remove_dir_all(&dir);
        {
            let db = library::db::Db::open(&library::db_path()).unwrap();
            for f in 0..folders {
                let sub = dir.join(format!("folder-{f:02}"));
                sysdirs::vfs::create_dir_all(&sub).unwrap();
                image::RgbImage::from_pixel(40, 30, image::Rgb([(f * 9) as u8, 90, 160])).save(sub.join("p.png")).unwrap();
                library::reconcile::add_root(&db, &sub, &|_| {}).unwrap();
            }
            for c in 0..collections {
                db.create_collection(&format!("{name} {c:02}")).unwrap();
            }
        }
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = crate::App::new(&cc);
        app.tab = crate::Tab::Library;
        let mut r = Run { ctx, app, time: 10.0, height: 900.0, panel: Panel::LibraryLeft, dir, _lock: lock };
        crate::panel_zones::reset();
        // loaded: all headers drawn, the lowest at the same place for a while
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        let (mut last, mut calm) = (None, 0);
        while calm < 60 {
            r.frame(vec![]);
            sysdirs::thread::sleep(std::time::Duration::from_millis(5));
            let now = (r.slots().len() == LEFT_SECTIONS.len()).then(|| r.shown().content);
            calm = if now.is_some() && now == last { calm + 1 } else { 0 };
            last = now;
            assert!(sysdirs::clock::Instant::now() < deadline, "library's left panel not loaded: {:?}", r.slots());
        }
        r
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        use eframe::App as _;
        self.time += 1.0 / FPS;
        let mut input = egui::RawInput { time: Some(self.time), predicted_dt: (1.0 / FPS) as f32, events, focused: true, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(WIDTH, self.height))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        let ctx = self.ctx.clone();
        self.app.raw_input_hook(&ctx, &mut input);
        let app = &mut self.app;
        crate::ui_test::run(&ctx, input, |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()));
        self.app.handle_results(&ctx);
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(vec![]);
        }
    }

    fn shown(&self) -> Shown {
        match self.panel {
            Panel::Edit => crate::sections::host::shown(TRAY).expect("the Edit tray is drawn"),
            Panel::LibraryLeft => crate::sections::host::shown(LEFT).expect("the library's left panel is drawn"),
        }
    }

    /// The sections of the panel as drawn in the last frame: key, top, height (Edit: the docked sections; the left
    /// panel: its headers).
    fn slots(&self) -> Vec<(String, f32, f32)> {
        match self.panel {
            Panel::Edit => crate::section_dock::tray_for_test(TRAY).1,
            Panel::LibraryLeft => {
                let frame = self.ctx.cumulative_frame_nr().saturating_sub(1);
                LEFT_SECTIONS.iter().filter_map(|t| crate::section_solo::head_for_test(&left_key(t)).filter(|(_, f)| *f == frame).map(|(r, _)| (t.to_string(), r.top(), r.height()))).collect()
            }
        }
    }

    /// Where a click on the header of `key` goes, and where the wheel scrolls the panel.
    fn x_of(&self, key: Option<&str>) -> f32 {
        match self.panel {
            Panel::Edit => WIDTH - if key.is_some() { 200.0 } else { 100.0 },
            // over the title, left of the "+" of FOLDERS and COLLECTIONS
            Panel::LibraryLeft => crate::section_solo::head_for_test(&left_key(LEFT_SECTIONS[0])).map_or(60.0, |(r, _)| r.left() + 60.0),
        }
    }

    /// Black & white or colour (the photo's "Treatment").
    fn set_mono(&mut self, mono: bool) {
        let i = self.app.current.as_ref().expect("photo open").index;
        self.app.entries[i].settings.monochrome = mono;
        self.frames(20);
    }

    /// Only `open` open (at once, without animation in between), the window `height` high, the tray scrolled to its
    /// top or its bottom.
    fn set_up(&mut self, height: f32, open: &[&str], bottom: bool) {
        self.height = height;
        match self.panel {
            Panel::Edit => {
                crate::section_dock::set_all_for_test(TRAY, false);
                for k in open {
                    crate::sections::runtime::set_open(&crate::panel_zones::item(TRAY, k), true);
                }
            }
            Panel::LibraryLeft => {
                for t in LEFT_SECTIONS {
                    crate::sections::runtime::set_open(&left_key(t), open.contains(&t));
                }
            }
        }
        self.frames(30);
        let s = self.shown();
        let p = egui::pos2(self.x_of(None), s.top + 40.0);
        let wheel = egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, if bottom { -20000.0 } else { 20000.0 }), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: egui::Modifiers::NONE };
        self.frame(vec![egui::Event::PointerMoved(p), wheel]);
        self.frames(20);
        // the pointer away from the tray (no hover over a header while recording)
        self.frame(vec![egui::Event::PointerMoved(egui::pos2(400.0, 300.0))]);
    }

    /// Click on the header of section `key` (with `mods`) and record the frames after it: the tray before the click,
    /// then per frame the tray and the top of that header. `None`: the header is not wholly on screen.
    fn click_and_record(&mut self, key: &str, mods: egui::Modifiers) -> Option<Vec<(Shown, Option<f32>)>> {
        let before = self.shown();
        let (_, top, _) = self.slots().into_iter().find(|s| s.0 == key)?;
        let head_h = crate::sections::card::HEAD_H;
        if top < before.top || top + head_h > before.top + before.view {
            return None;
        }
        let p = egui::pos2(self.x_of(Some(key)), top + head_h / 2.0);
        let mut rec = vec![(before, Some(top))];
        let button = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: mods };
        self.frame(vec![egui::Event::ModifiersChanged(mods), egui::Event::PointerMoved(p)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        self.frame(vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE), egui::Event::PointerMoved(egui::pos2(400.0, 300.0))]);
        for _ in 0..AFTER {
            self.frame(vec![]);
            let top = self.slots().into_iter().find(|s| s.0 == key).map(|s| s.1);
            rec.push((self.shown(), top));
        }
        Some(rec)
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        crate::sections::runtime::set_solo(false);
        for t in LEFT_SECTIONS {
            crate::sections::runtime::set_open(&left_key(t), true);
        }
        crate::panel_zones::reset();
        crate::section_dock::change(TRAY, |l| *l = Default::default());
        let _ = sysdirs::vfs::remove_dir_all(&self.dir);
    }
}

/// What is wrong with the frames of one change: the scroll bar more than once on/off, the offset back and forth, the
/// clicked header off screen at the end.
fn faults(rec: &[(Shown, Option<f32>)], keep_head: bool) -> Vec<String> {
    let mut out = Vec::new();
    let bars: Vec<bool> = rec.iter().map(|r| r.0.bar()).collect();
    let toggles = bars.windows(2).filter(|w| w[0] != w[1]).count();
    if toggles > 1 {
        out.push(format!("scroll bar on/off {toggles}× {:?}", rec.iter().map(|r| (r.0.bar() as u8, r.0.content.round(), r.0.view.round())).collect::<Vec<_>>()));
    }
    let moves: Vec<f32> = rec.windows(2).map(|w| w[1].0.offset - w[0].0.offset).filter(|d| d.abs() > 0.5).collect();
    let reversals = moves.windows(2).filter(|w| w[0] * w[1] < 0.0).count();
    if reversals > 0 {
        out.push(format!("offset back and forth {reversals}× {:?}", rec.iter().map(|r| r.0.offset.round()).collect::<Vec<_>>()));
    }
    if keep_head {
        let (s, top) = rec.last().unwrap();
        let head_h = crate::sections::card::HEAD_H;
        match top {
            Some(t) if *t >= s.top - 0.5 && t + head_h <= s.top + s.view + 0.5 => {}
            _ => out.push(format!("clicked header off screen at the end: {top:?} in {:.0}…{:.0}", s.top, s.top + s.view)),
        }
    }
    out
}

/// The header clicked does not stay where it was clicked: at the end it stands elsewhere although the panel could
/// scroll there (neither at its top nor at its bottom), or it moves back and forth. The panel follows one frame late (its offset is set before
/// the content is laid out): in the first frame the header moves by what the sections above shrank, then back to its
/// place, and away once more where the panel reaches its top – at most two turns; more is trembling.
fn head_moved(rec: &[(Shown, Option<f32>)]) -> Vec<String> {
    let mut out = Vec::new();
    let Some(top0) = rec[0].1 else { return out };
    let tops: Vec<f32> = rec.iter().filter_map(|r| r.1).collect();
    let (s, end) = (&rec.last().unwrap().0, *tops.last().unwrap_or(&top0));
    // the panel at its top or its bottom (the content shorter than before) cannot scroll further: where the header
    // stands then is the content's
    let can_follow = s.offset > 0.5 && s.offset < s.content - s.view - 0.5;
    if (end - top0).abs() > 1.0 && can_follow {
        out.push(format!("clicked header moved from {top0:.0} to {end:.0} (offset {:.0})", s.offset));
    }
    let moves: Vec<f32> = tops.windows(2).map(|w| w[1] - w[0]).filter(|d| d.abs() > 0.5).collect();
    let reversals = moves.windows(2).filter(|w| w[0] * w[1] < 0.0).count();
    if reversals > 2 {
        out.push(format!("clicked header back and forth {reversals}× {:?}", tops.iter().map(|t| t.round()).collect::<Vec<_>>()));
    }
    out
}

/// The photos of the table: Sigma and Fuji from `GRAINEO_TEST_PANEL_PHOTOS`, else one synthetic photo.
fn photos() -> Vec<Option<std::path::PathBuf>> {
    let Some(dir) = engine::env::var_os("GRAINEO_TEST_PANEL_PHOTOS").map(std::path::PathBuf::from) else { return vec![None] };
    let mut found: Vec<std::path::PathBuf> = sysdirs::vfs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("x3f") || e.eq_ignore_ascii_case("raf"))).collect();
    found.sort();
    assert!(!found.is_empty(), "no X3F/RAF in {dir:?}");
    found.into_iter().map(Some).collect()
}

/// The window heights of a pair: fixed ones and those where the content with `a` or with `b` open is one point higher
/// or lower than the room (the scroll bar just comes or goes at the start or the end of the change).
fn heights(chrome: f32, content_a: f32, content_b: Option<f32>) -> Vec<f32> {
    let mut h = vec![1300.0, 900.0, 640.0];
    for c in [Some(content_a), content_b].into_iter().flatten() {
        h.push((c + chrome - 1.0).round());
        h.push((c + chrome + 1.0).round());
    }
    h.retain(|v| *v >= 420.0);
    h.dedup();
    h
}

#[test]
fn solo_switches_never_make_the_edit_tray_tremble() {
    let mut cases = 0;
    let mut bad = Vec::new();
    let quick = engine::env::var_os("GRAINEO_TEST_PANEL_PHOTOS").is_none();
    for photo in photos() {
        let name = photo.as_ref().map_or("synthetic".to_string(), |p| p.file_name().unwrap().to_string_lossy().to_string());
        let mut r = Run::new("solo-scroll", photo.as_deref());
        crate::sections::runtime::set_solo(true);
        for mono in [false, true] {
            r.set_mono(mono);
            // every section alone open: its content height (for the heights at the edge of the scroll bar)
            r.set_up(1300.0, &[], false);
            let keys: Vec<String> = r.slots().into_iter().map(|s| s.0).collect();
            let chrome = r.height - r.shown().view;
            let mut content = std::collections::HashMap::new();
            for k in &keys {
                r.set_up(1300.0, &[k.as_str()], false);
                content.insert(k.clone(), r.shown().content);
            }
            for a in &keys {
                for b in keys.iter().filter(|b| *b != a) {
                    let hs = if quick { vec![(content[a] + chrome + 1.0).round(), 640.0] } else { heights(chrome, content[a], Some(content[b])) };
                    for h in hs {
                        for bottom in [false, true] {
                            r.set_up(h, &[a.as_str()], bottom);
                            let Some(rec) = r.click_and_record(b, egui::Modifiers::NONE) else { continue };
                            cases += 1;
                            let f = faults(&rec, true);
                            if !f.is_empty() {
                                bad.push(format!("{name} {} {a} → {b} h {h} {}: {}", if mono { "b&w" } else { "colour" }, if bottom { "bottom" } else { "top" }, f.join("; ")));
                            }
                        }
                    }
                }
            }
        }
    }
    eprintln!("solo table: {cases} changes, {} faulty", bad.len());
    assert!(bad.is_empty(), "{} of {cases} solo changes tremble:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn single_and_all_clicks_never_make_the_edit_tray_tremble() {
    let mut cases = 0;
    let mut bad = Vec::new();
    for photo in photos() {
        let name = photo.as_ref().map_or("synthetic".to_string(), |p| p.file_name().unwrap().to_string_lossy().to_string());
        let mut r = Run::new("single-scroll", photo.as_deref());
        crate::sections::runtime::set_solo(false);
        for mono in [false, true] {
            r.set_mono(mono);
            r.set_up(1300.0, &[], false);
            let keys: Vec<String> = r.slots().into_iter().map(|s| s.0).collect();
            let chrome = r.height - r.shown().view;
            let closed = r.shown().content;
            let mut content = std::collections::HashMap::new();
            for k in &keys {
                r.set_up(1300.0, &[k.as_str()], false);
                content.insert(k.clone(), r.shown().content);
            }
            for k in &keys {
                for h in heights(chrome, content[k], Some(closed)) {
                    for bottom in [false, true] {
                        // opening it, all others closed
                        r.set_up(h, &[], bottom);
                        if let Some(rec) = r.click_and_record(k, egui::Modifiers::NONE) {
                            cases += 1;
                            let f = faults(&rec, true);
                            if !f.is_empty() {
                                bad.push(format!("{name} {mono} open {k} h {h} bottom {bottom}: {}", f.join("; ")));
                            }
                        }
                        // closing it
                        r.set_up(h, &[k.as_str()], bottom);
                        if let Some(rec) = r.click_and_record(k, egui::Modifiers::NONE) {
                            cases += 1;
                            let f = faults(&rec, false);
                            if !f.is_empty() {
                                bad.push(format!("{name} {mono} close {k} h {h} bottom {bottom}: {}", f.join("; ")));
                            }
                        }
                    }
                }
            }
            // ⌘-click: all open, then all closed
            for h in [1300.0, 900.0, 640.0, (closed + chrome + 1.0).round()] {
                for bottom in [false, true] {
                    r.set_up(h, &[], bottom);
                    let Some(k) = r.slots().first().map(|s| s.0.clone()) else { continue };
                    for step in ["all open", "all closed"] {
                        if let Some(rec) = r.click_and_record(&k, egui::Modifiers::COMMAND) {
                            cases += 1;
                            let f = faults(&rec, false);
                            if !f.is_empty() {
                                bad.push(format!("{name} {mono} ⌘ {step} h {h} bottom {bottom}: {}", f.join("; ")));
                            }
                        }
                    }
                }
            }
        }
    }
    eprintln!("single/all table: {cases} changes, {} faulty", bad.len());
    assert!(bad.is_empty(), "{} of {cases} changes tremble:\n{}", bad.len(), bad.join("\n"));
}

/// The library's left panel in solo mode: every pair (section A open → click on the header of section B) at fixed
/// heights and at the heights where the scroll bar just comes or goes, scrolled to the top and to the bottom.
#[test]
fn solo_switches_hold_the_header_in_the_library_left_panel() {
    let mut cases = 0;
    let mut bad = Vec::new();
    let mut r = Run::library("left-solo", 30, 25);
    crate::sections::runtime::set_solo(true);
    r.set_up(1300.0, &[], false);
    let chrome = r.height - r.shown().view;
    let mut content = std::collections::HashMap::new();
    for k in LEFT_SECTIONS {
        r.set_up(1300.0, &[k], false);
        content.insert(k, r.shown().content);
    }
    eprintln!("left panel: chrome {chrome:.0}, content per open section {content:?}");
    for a in LEFT_SECTIONS {
        for b in LEFT_SECTIONS.iter().filter(|b| **b != a) {
            let mut hs = heights(chrome, content[a], Some(content[b]));
            hs.extend([560.0, 480.0, 420.0]);
            hs.sort_by(|x, y| y.total_cmp(x));
            hs.dedup();
            for h in hs {
                for bottom in [false, true] {
                    r.set_up(h, &[a], bottom);
                    let Some(rec) = r.click_and_record(b, egui::Modifiers::NONE) else { continue };
                    cases += 1;
                    let mut f = faults(&rec, true);
                    f.extend(head_moved(&rec));
                    if !f.is_empty() {
                        bad.push(format!("{a} → {b} h {h} {}: {}", if bottom { "bottom" } else { "top" }, f.join("; ")));
                    }
                }
            }
        }
    }
    eprintln!("left solo table: {cases} changes, {} faulty", bad.len());
    assert!(cases > 0, "no change recorded");
    assert!(bad.is_empty(), "{} of {cases} solo changes of the left panel move or tremble:\n{}", bad.len(), bad.join("\n"));
}
