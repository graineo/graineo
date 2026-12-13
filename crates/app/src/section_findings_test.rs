//! Open findings of the monkey test of the sections (`section_fuzz.rs`, 1.8.0 rebuild of the section system), each
//! pinned down as a test that reproduces it (one not reproduced so far is a
//! guard only, see there).
//!
//! The tests are marked `#[should_panic(expected = "OPEN FINDING")]`: they pass while the finding is still there and
//! fail as soon as the behaviour is right – then the mark is removed and the test guards the fix. Only the assertion
//! that describes the finding carries the words "OPEN FINDING"; a broken set-up panics with another message and fails
//! the test.
//!
//! The unit tests draw a tray the way the app does (scroll area, sticky headers, a column of cards, `section_dock`);
//! the app tests build the whole `App` with real pointer events (`GRAINEO_DATA_DIR` required, a synthetic photo).

use crate::sections::Section;
use eframe::egui;
use egui::{Pos2, Rect};

use crate::lr;

const TITLES: [&str; 5] = ["Erster", "Zweiter", "Dritter", "Vierter", "Fünfter"];
const VIEW_H: f32 = 400.0;

/// One frame of a tray of five open sections with bodies `bodies` high, in a scroll area `VIEW_H` high (scrolled to
/// `scroll` when given) with sticky headers and cards, like the trays of the app.
fn tray_frame(ctx: &egui::Context, tray: &str, bodies: [f32; 5], t: f64, scroll: Option<f32>, events: Vec<egui::Event>) -> egui::FullOutput {
    let input = egui::RawInput { time: Some(t), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(320.0, VIEW_H))), events, ..Default::default() };
    crate::ui_test::run(ctx, input, |ui| {
        let w = ui.available_width();
        let mut area = egui::ScrollArea::vertical().id_salt(("findings", tray)).auto_shrink([false; 2]).max_width(w);
        if let Some(off) = scroll {
            area = area.vertical_scroll_offset(off);
        }
        area.show(ui, |ui| {
            crate::sticky::scope(ui, |ui| {
                crate::sections::card::column_filled(ui, |ui| {
                    crate::section_dock::scope(ui, tray, |ui| {
                        let mut sections = crate::sections::dispatch::Tray::<()>::new();
                        for (&t, h) in TITLES.iter().zip(bodies) {
                            sections.add(t, move |ui, _| {
                                Section::new(t).default_open(true).show(ui, |ui| {
                                    ui.allocate_space(egui::vec2(100.0, h));
                                });
                            });
                        }
                        sections.run(ui, &mut ());
                    })
                })
            })
        });
    })
}

/// Top of the first section of `tray` unscrolled (a few frames to settle).
fn first_top(ctx: &egui::Context, tray: &str, bodies: [f32; 5], t: &mut f64) -> f32 {
    for _ in 0..4 {
        tray_frame(ctx, tray, bodies, *t, Some(0.0), vec![]);
        *t += 0.05;
    }
    let first = crate::sections::geometry::shown_order(tray)[0].clone();
    crate::sections::geometry::slot_top(tray, &first).expect("first slot")
}

fn click(p: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }
}

/// Open state of section `title` of `tray` as stored (`sectionOpen`).
fn stored_open(tray: &str, title: &str) -> Option<bool> {
    crate::sections::runtime::is_open(&format!("{tray}/{}", crate::section_dock::key_of(title)))
}

/// Finding (monkey test): with the tray scrolled a little, so that the topmost header is cut at the top and its sticky
/// copy lies over it, a click on it did nothing. The sticky copy takes the click (and hands it to the real header the
/// next frame) and the real header, still under the pointer, took the same press as a click of its own: the section
/// was toggled twice. Fixed in step S4 (a header leaves a click under a sticky copy to the copy, `sticky::covers`).
#[test]
fn a_click_on_the_topmost_header_of_a_slightly_scrolled_tray_toggles_it() {
    const TRAY: &str = "findings-scrolled-click";
    let ctx = egui::Context::default();
    let bodies = [300.0; 5];
    let mut t = 0.0;
    let top0 = first_top(&ctx, TRAY, bodies, &mut t);
    for _ in 0..4 {
        tray_frame(&ctx, TRAY, bodies, t, Some(top0 + 12.0), vec![]);
        t += 0.05;
    }
    let first = crate::sections::geometry::shown_order(TRAY)[0].clone();
    let top = crate::sections::geometry::slot_top(TRAY, &first).expect("first slot");
    assert!(top < -5.0 && top > -crate::sections::card::HEAD_H, "the first header is cut at the top: {top}");
    assert_eq!(stored_open(TRAY, TITLES[0]), None, "untouched");
    let p = egui::pos2(120.0, 10.0);
    tray_frame(&ctx, TRAY, bodies, t, None, vec![egui::Event::PointerMoved(p), click(p, true)]);
    t += 0.05;
    tray_frame(&ctx, TRAY, bodies, t, None, vec![click(p, false)]);
    for _ in 0..4 {
        t += 0.05;
        tray_frame(&ctx, TRAY, bodies, t, None, vec![]);
    }
    assert_eq!(stored_open(TRAY, TITLES[0]), Some(false), "a click on the cut topmost header (sticky copy over it) closes it");
}

/// Finding (monkey test): a section scrolled into (its header sticks at the top) and closed with a click on the sticky
/// header vanishes from view: the content below it moves up, the scroll offset stays, and its header now lies far
/// above the view. Closed this way, the header should stay in view (at the top). Fixed in step S4 (the tray scrolls
/// to the header closed at its sticky copy).
#[test]
fn closing_a_section_by_its_sticky_header_keeps_its_header_in_view() {
    const TRAY: &str = "findings-sticky-close";
    let ctx = egui::Context::default();
    let bodies = [600.0, 300.0, 300.0, 300.0, 300.0];
    let mut t = 0.0;
    let top0 = first_top(&ctx, TRAY, bodies, &mut t);
    for _ in 0..4 {
        tray_frame(&ctx, TRAY, bodies, t, Some(top0 + 300.0), vec![]);
        t += 0.05;
    }
    let first = crate::sections::geometry::shown_order(TRAY)[0].clone();
    let top = crate::sections::geometry::slot_top(TRAY, &first).expect("first slot");
    assert!(top < -200.0, "scrolled into the first section's body: header at {top}");
    let p = egui::pos2(120.0, 12.0);
    tray_frame(&ctx, TRAY, bodies, t, None, vec![egui::Event::PointerMoved(p), click(p, true)]);
    t += 0.05;
    tray_frame(&ctx, TRAY, bodies, t, None, vec![click(p, false)]);
    for _ in 0..30 {
        t += 0.05;
        tray_frame(&ctx, TRAY, bodies, t, None, vec![]);
    }
    assert_eq!(stored_open(TRAY, TITLES[0]), Some(false), "the click on the sticky header closed it");
    let top = crate::sections::geometry::slot_top(TRAY, &first).expect("first slot");
    assert!((-0.5..VIEW_H - 20.0).contains(&top), "the closed section's header stays in view, it lies at {top}");
}

/// Finding (monkey test): the header of a floating field opened/closed it only through its arrow button; a click on
/// the header itself (title) did nothing, unlike the sections in the panel. Fixed in step S4 (a click on the header
/// toggles the section's one open state).
#[test]
fn a_click_on_the_header_of_a_floating_field_toggles_it() {
    const TRAY: &str = "findings-field-click";
    crate::section_dock::change(TRAY, |l| l.detach(&crate::section_dock::key_of(TITLES[1])));
    let key = crate::section_dock::key_of(TITLES[1]);
    let ctx = egui::Context::default();
    let frame = |t: f64, events: Vec<egui::Event>| {
        let input = egui::RawInput { time: Some(t), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, 800.0))), events, ..Default::default() };
        crate::ui_test::run(&ctx, input, |ui| {
            crate::section_dock::begin_frame(ui.ctx());
            let a = crate::section_dock::Anchors { stack_x: 500.0, top: 20.0, photo_left: 0.0, w: 300.0 };
            crate::section_dock::set_geometry(crate::section_dock::Geometry { anchors: a, bounds: Rect::from_min_max(egui::pos2(8.0, 8.0), egui::pos2(1192.0, 792.0)) });
            let panel = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(egui::pos2(880.0, 0.0), egui::vec2(320.0, 800.0))));
            let mut panel = panel;
            crate::section_dock::scope(&mut panel, TRAY, |ui| {
                let mut sections = crate::sections::dispatch::Tray::<()>::new();
                for t in TITLES {
                    sections.add(t, move |ui, _| {
                        Section::new(t).default_open(true).show(ui, |ui| {
                            ui.allocate_space(egui::vec2(100.0, 80.0));
                        });
                    });
                }
                sections.run(ui, &mut ());
            });
        })
    };
    let mut t = 0.0;
    for _ in 0..4 {
        frame(t, vec![]);
        t += 0.05;
    }
    let field = crate::section_dock::field_place(TRAY, &key).expect("the field is drawn");
    let memory = format!("{TRAY}/{key}");
    assert_eq!(crate::sections::runtime::is_open(&memory), None, "untouched: open by default");
    assert!(crate::section_dock::field_rects().iter().any(|r| r.height() > crate::section_dock::FLOAT_HEAD_H + 1.0), "drawn open");
    // on the title, far from the buttons on the right
    let p = field + egui::vec2(40.0, crate::section_dock::FLOAT_HEAD_H / 2.0);
    frame(t, vec![egui::Event::PointerMoved(p), click(p, true)]);
    t += 0.05;
    frame(t, vec![click(p, false)]);
    for _ in 0..3 {
        t += 0.05;
        frame(t, vec![]);
    }
    assert!(crate::section_dock::layout(TRAY).floating(&key).is_some(), "still floating");
    assert_eq!(crate::sections::runtime::is_open(&memory), Some(false), "a click on the field's header closes it");
}

// ---------------------------------------------------------------------------------------------------------------
// with the whole app

struct AppRun {
    ctx: egui::Context,
    app: crate::App,
    time: f64,
    dir: std::path::PathBuf,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl AppRun {
    fn new(name: &str) -> Self {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let lock = crate::ui_test::app_lock();
        let dir = sysdirs::temp_dir().join(format!("graineo-{name}-{}", sysdirs::process::id()));
        let _ = sysdirs::vfs::remove_dir_all(&dir);
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        image::RgbImage::from_pixel(600, 400, image::Rgb([140, 100, 70])).save(dir.join("p.png")).unwrap();
        {
            let db = library::db::Db::open(&library::db_path()).unwrap();
            library::reconcile::add_root(&db, &dir, &|_| {}).unwrap();
        }
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = crate::App::new(&cc);
        app.open_folder_inner(dir.clone());
        app.tab = crate::Tab::Develop;
        app.choose_tool(crate::workspace::ToolTab::Edit);
        let mut r = AppRun { ctx, app, time: 10.0, dir, _lock: lock };
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while r.app.current.as_ref().is_none_or(|c| c.texture.is_none()) {
            r.frame(vec![]);
            assert!(sysdirs::clock::Instant::now() < deadline, "photo not loaded");
        }
        crate::panel_zones::reset();
        crate::section_dock::change("edit", |l| *l = Default::default());
        r
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        use eframe::App as _;
        self.time += 0.05;
        let mut input = egui::RawInput { time: Some(self.time), events, focused: true, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1512.0, 1300.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        let ctx = self.ctx.clone();
        self.app.raw_input_hook(&ctx, &mut input);
        let app = &mut self.app;
        let out = crate::ui_test::run(&ctx, input, |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()));
        self.app.handle_results(&ctx);
        sysdirs::thread::sleep(std::time::Duration::from_millis(5));
        out
    }

    fn frames(&mut self, n: usize) -> egui::FullOutput {
        let mut out = self.frame(vec![]);
        for _ in 1..n {
            out = self.frame(vec![]);
        }
        out
    }

    fn click(&mut self, p: Pos2) {
        self.frame(vec![egui::Event::PointerMoved(p)]);
        self.frame(vec![click(p, true)]);
        self.frame(vec![click(p, false)]);
    }
}

impl Drop for AppRun {
    fn drop(&mut self) {
        crate::panel_zones::reset();
        crate::section_dock::change("edit", |l| *l = Default::default());
        let _ = sysdirs::vfs::remove_dir_all(&self.dir);
    }
}

/// Open state of the section headers titled `label` in the accessibility tree of `out` (each header reports itself as
/// a disclosure triangle with its state).
fn shown_open(out: &egui::FullOutput, label: &str) -> Vec<bool> {
    use egui::accesskit::{Role, Toggled};
    let Some(u) = out.platform_output.accesskit_update.as_ref() else { return Vec::new() };
    u.nodes.iter().filter(|(_, n)| n.role() == Role::DisclosureTriangle && n.label().as_deref() == Some(label)).map(|(_, n)| n.toggled() == Some(Toggled::True)).collect()
}

/// Finding (monkey test, seed 2 step 235 colour grading; seed 18/106 solo; seed 8/90 "Abzug"): after a restart a
/// section is open where it was closed before (or the other way round) – what the panel showed was not what was
/// stored. One way there: a section closed in a zone of a side panel and moved back into its tray showed the open
/// state it had in the tray before (the open state was kept per Ui, the zone is another Ui) while `sectionOpen` said
/// closed; the next start showed it closed. Fixed in step S4 (one open state in the model, egui only animates it).
#[test]
fn a_section_back_from_a_zone_shows_the_open_state_that_is_stored() {
    use crate::panel_zones::{Side, Target};
    let mut r = AppRun::new("findings-open-restart");
    let title = "Farbtonung";
    let key = format!("edit/{}", crate::section_dock::key_of(title));
    let label = crate::tr(lr::section_title(title)).to_string();
    // opened in the tray with a click on its header (all others closed: it is on screen)
    crate::section_dock::set_all_for_test("edit", false);
    let out = r.frames(30);
    assert_eq!(shown_open(&out, &label), vec![false], "closed in the tray");
    let (tray, slots, _) = crate::section_dock::tray_for_test("edit");
    let top = slots.iter().find(|s| s.0 == "color_grading").expect("colour grading in the tray").1;
    r.click(egui::pos2(tray.expect("Edit tray drawn").center().x, top + 12.0));
    let out = r.frames(20);
    assert_eq!(shown_open(&out, &label), vec![true], "open in the tray");
    // into a zone on the left, closed there with a click on its header
    assert!(crate::panel_zones::change(|z| z.move_to(&key, Target::NewZone(Side::Left))));
    let out = r.frames(30);
    assert_eq!(shown_open(&out, &label), vec![true], "open in the zone");
    let head = crate::panel_zones::slot_rect_for_test(&key).expect("drawn in its zone");
    r.click(egui::pos2(head.left() + 40.0, head.top() + 12.0));
    let out = r.frames(20);
    assert_eq!(crate::sections::runtime::is_open(&key), Some(false), "closed in the zone");
    assert_eq!(shown_open(&out, &label), vec![false], "shown closed in the zone");
    // back into the tray
    assert!(crate::panel_zones::change(|z| z.move_to(&key, Target::Home)));
    let out = r.frames(30);
    assert_eq!(shown_open(&out, &label), vec![false], "back in the tray the section shows what is stored (closed)");
}

/// Finding (`GRAINEO_UI_OVERLAP=tight` during the monkey test, 1.8.0-test.7): in a zone of the left panel two click
/// areas overlap partly – `Background [[130.2 y] - [164.4 y+12.5]] x [[157.4 y] - [203.0 y+12.5]]`, row after row
/// (`graineo-testdata/qa-fuzz/full`, seed 8 from step 157: lens, tone, noise, tone equalizer and Details in a zone on
/// the left, the left panel narrowed, a Fuji RAW in black & white). Set up as close as the tests can (a synthetic
/// photo): those sections open in a zone on the left, the left panel at its narrowest, checked with the widget rule of
/// the hook ([`crate::ui_overlap::hit_pairs`]). Not reproduced this way (S0/S2, 03.12.2026): a guard, not a
/// reproduction; the finding stays open for the step that rebuilds the zones' hosts (S8).
#[test]
fn the_sections_in_a_narrow_left_zone_have_no_overlapping_click_areas() {
    use crate::panel_zones::{Side, Target};
    let mut r = AppRun::new("findings-left-overlap");
    r.app.panel_widths.left = crate::panel_width::LEFT.min;
    for k in ["edit/lens", "edit/tone", "edit/noise", "edit/tone_equalizer", "edit/sharpening", "edit/white_balance"] {
        assert!(crate::panel_zones::change(|z| if z.zone_of(k).is_some() { false } else { z.move_to(k, if z.left.zones.is_empty() { Target::NewZone(Side::Left) } else { Target::Zone { side: Side::Left, zone: 1, index: 9 } }) }));
        crate::sections::runtime::set_open(k, true);
    }
    r.frames(60);
    let zone = crate::panel_zones::frame(Side::Left, 1).expect("the zone on the left is drawn").surface;
    let pairs = crate::ui_overlap::hit_pairs(&r.ctx, zone);
    assert!(pairs.is_empty(), "click areas overlap in the left zone ({zone:?}): {pairs:?}");
}
