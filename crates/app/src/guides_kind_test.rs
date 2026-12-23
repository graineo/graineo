//! Crop & Straighten, Lines tool, "Art" Lines / Rectangle (issue #28): the marked kind and the guides that act are one
//! state. Before, the kind lived in its own UI flag next to the photo's guides: after "Linien löschen", Cancel or
//! another photo the row still marked "Viereck" while no quadrilateral existed – nothing was drawn, and a click on
//! "Viereck" did nothing until "Linien" was clicked first.
//!
//! Needs `GRAINEO_DATA_DIR`. Two synthetic photos, real pointer events through `raw_input_hook` and the whole `App`.

use crate::*;
use eframe::App as _;

struct Run {
    a: App,
    ctx: egui::Context,
    time: f64,
    dir: std::path::PathBuf,
    /// Texts drawn in the last frame with their rectangles
    texts: Vec<(String, egui::Rect)>,
}

impl Run {
    fn new() -> Self {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let dir = std::env::temp_dir().join(format!("graineo-guides-kind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (n, b) in [("a.png", 120u8), ("b.png", 40)] {
            image::RgbImage::from_fn(1200, 800, |x, y| image::Rgb([(x / 5) as u8, (y / 4) as u8, b])).save(dir.join(n)).unwrap();
        }
        {
            let db = library::db::Db::open(&library::db_path()).unwrap();
            library::reconcile::add_root(&db, &dir, &|_| {}).unwrap();
        }
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let a = App::new(&cc);
        let mut r = Run { a, ctx, time: 10.0, dir: dir.clone(), texts: Vec::new() };
        r.a.open_folder_inner(dir);
        r.a.tab = Tab::Develop;
        r.wait_loaded();
        r.a.toggle_crop(true);
        r.a.set_geo_tool(align::GeoTool::Guides);
        r.idle(10);
        r
    }

    fn wait_loaded(&mut self) {
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while self.a.current.as_ref().is_none_or(|c| c.texture.is_none()) || self.a.loading.is_some() {
            self.frame(vec![]);
            assert!(sysdirs::clock::Instant::now() < deadline, "photo not loaded");
        }
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 0.05;
        let mut input = egui::RawInput { time: Some(self.time), events, focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1512.0, 900.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        self.a.raw_input_hook(&self.ctx, &mut input);
        let a = &mut self.a;
        let out = crate::ui_test::run(&self.ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        self.a.handle_results(&self.ctx);
        self.texts = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_string(), egui::Rect::from_min_size(t.pos, t.galley.size()).intersect(c.clip_rect))),
                _ => None,
            })
            .collect();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    fn idle(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(vec![]);
        }
    }

    /// A real click (move, press, release) on the drawn text `label`.
    fn click(&mut self, label: &str) {
        let p = self.texts.iter().find(|(t, r)| t == label && r.is_positive()).unwrap_or_else(|| panic!("{label:?} not drawn")).1.center();
        let btn = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.frame(vec![egui::Event::PointerMoved(p)]);
        self.frame(vec![btn(true)]);
        self.frame(vec![btn(false)]);
        self.idle(3);
    }

    fn guides(&self) -> &develop::guides::Guides {
        &self.a.entries[self.a.current.as_ref().unwrap().index].settings.perspective_guides
    }

    /// The kind the panel shows: the list "Linien n/4" belongs to the Lines kind only.
    fn shows_lines(&self) -> bool {
        self.texts.iter().any(|(t, _)| t.to_lowercase().starts_with("linien ") && t.ends_with("/4"))
    }

    /// Shown and acting kind agree; returns whether it is the rectangle.
    fn kind(&self) -> bool {
        let quad = self.guides().quad.is_some();
        assert_eq!(self.shows_lines(), !quad, "the marked kind is the kind that acts (quad {quad})");
        quad
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Lines → Rectangle → Lines → Rectangle, then "Linien löschen", another photo, Cancel and reopening: every click on a
/// kind acts at once, and the marked kind always follows the photo's guides.
#[test]
fn kind_switch_follows_the_photo() {
    let _app_lock = crate::ui_test::app_lock();
    let mut r = Run::new();
    assert!(!r.kind(), "a photo without guides: Lines");
    r.click("Viereck");
    assert!(r.kind(), "first click on Viereck: the rectangle acts");
    r.click("Linien");
    assert!(!r.kind(), "Linien: no rectangle");
    r.click("Viereck");
    assert!(r.kind(), "Viereck again: the rectangle at once");

    // "Linien löschen" removes the rectangle: the row goes back to Lines, one click on Viereck brings it back
    r.click("Linien löschen");
    assert!(!r.kind(), "after Linien löschen: Lines");
    r.click("Viereck");
    assert!(r.kind(), "one click on Viereck after clearing");

    // another photo (no guides): Lines there, a click on Viereck acts there; back on the first photo: Rectangle
    r.a.step(true, false);
    r.wait_loaded();
    r.idle(5);
    assert!(!r.kind(), "second photo without guides: Lines");
    r.click("Viereck");
    assert!(r.kind(), "second photo: one click on Viereck");
    r.click("Linien");
    r.a.step(false, false);
    r.wait_loaded();
    r.idle(5);
    assert!(r.kind(), "first photo keeps its rectangle");

    // Cancel restores the photo without guides; reopened, the tool marks Lines
    r.a.toggle_crop(false);
    r.idle(3);
    r.a.toggle_crop(true);
    r.a.set_geo_tool(align::GeoTool::Guides);
    r.idle(5);
    let quad = r.kind();
    r.click(if quad { "Linien" } else { "Viereck" });
    assert_eq!(r.kind(), !quad, "after Cancel and reopening one click switches the kind");
}

impl Run {
    /// A real drag (press, eight moves, release) between two points of the crop frame (fractions of its screen box).
    fn drag_in_frame(&mut self, from: [f32; 2], to: [f32; 2]) {
        let c = crop_bounds::SCREEN_CORNERS.lock().unwrap().expect("crop frame drawn");
        let at = |u: [f32; 2]| {
            let top = c[0].lerp(c[1], u[0]);
            let bottom = c[3].lerp(c[2], u[0]);
            top.lerp(bottom, u[1])
        };
        let (a, b) = (at(from), at(to));
        let btn = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.frame(vec![egui::Event::PointerMoved(a)]);
        self.frame(vec![btn(a, true)]);
        for i in 1..=8 {
            self.frame(vec![egui::Event::PointerMoved(a + (b - a) * (i as f32 / 8.0))]);
        }
        self.frame(vec![btn(b, false)]);
        self.idle(3);
    }

    fn drawn(&self, text: &str) -> bool {
        self.texts.iter().any(|(t, r)| t == text && r.is_positive())
    }

    /// The role button of the panel row of line `name` (the name in the label column, the role on the same line right
    /// of it).
    fn row(&self, name: &str) -> Option<(String, egui::Rect)> {
        let roles = ["Senkrecht", "Waagerecht"];
        self.texts.iter().filter(|(t, r)| t == name && r.is_positive()).find_map(|(_, n)| {
            self.texts.iter().find(|(t, r)| roles.contains(&t.as_str()) && r.left() > n.right() && (r.center().y - n.center().y).abs() < 6.0).cloned()
        })
    }

    /// The panel shows line `name` with `role`.
    fn shows_row(&self, name: &str, role: &str) -> bool {
        self.row(name).is_some_and(|(t, _)| t == role)
    }

    /// A click on the role button of line `name` (switches its role).
    fn click_row(&mut self, name: &str) {
        let (_, r) = self.row(name).unwrap_or_else(|| panic!("row {name:?} not drawn"));
        let p = r.center();
        let btn = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.frame(vec![egui::Event::PointerMoved(p)]);
        self.frame(vec![btn(true)]);
        self.frame(vec![btn(false)]);
        self.idle(3);
    }

    fn roles(&self) -> (usize, usize) {
        let v = self.guides().lines.iter().filter(|l| l.role == develop::guides::Role::Vertical).count();
        (v, self.guides().lines.len() - v)
    }
}

/// GitHub 30: at most two lines per direction, and every line carries its name (V1, V2, H1, H2) on the photo and in the
/// panel. A third vertical line drawn with the mouse is not created (a hint says why), a horizontal one is; switching
/// a line's direction never makes a third one either.
#[test]
fn two_lines_per_direction_with_names() {
    let _app_lock = crate::ui_test::app_lock();
    let mut r = Run::new();
    r.a.set_guides(guides_ui::from_test_env("v:0.15,0.2,0.15,0.8;v:0.85,0.2,0.85,0.8"));
    r.idle(8);
    assert_eq!(r.roles(), (2, 0));
    assert!(r.drawn("V1") && r.drawn("V2"), "names on the lines");
    assert!(r.shows_row("V1", "Senkrecht") && r.shows_row("V2", "Senkrecht"), "names in the panel");

    // a third vertical line: refused with a hint, the guides stay
    r.drag_in_frame([0.5, 0.25], [0.5, 0.75]);
    assert_eq!(r.roles(), (2, 0), "no third vertical line");
    assert!(r.drawn("Höchstens zwei senkrechte Linien"), "the hint below the list");

    // horizontal lines are still free
    r.drag_in_frame([0.3, 0.5], [0.7, 0.5]);
    assert_eq!(r.roles(), (2, 1), "a horizontal line is added");
    assert!(r.drawn("H1") && r.shows_row("H1", "Waagerecht"));

    // switching H1 to vertical would make a third vertical line: refused
    r.click_row("H1");
    assert_eq!(r.roles(), (2, 1), "the switch is refused");
    // switching V2 to horizontal is fine (two horizontals then); its name follows its direction
    r.click_row("V2");
    assert_eq!(r.roles(), (1, 2));
    assert!(r.shows_row("H2", "Waagerecht") && !r.shows_row("V2", "Senkrecht"), "the switched line is named as a horizontal one");
    // and now a third horizontal line is refused as well
    r.drag_in_frame([0.3, 0.3], [0.7, 0.3]);
    assert_eq!(r.roles(), (1, 2), "no third horizontal line");
    assert!(r.drawn("Höchstens zwei waagerechte Linien"));
}

#[cfg(test)]
mod names {
    use crate::guides_ui::*;
    use develop::guides::{Guides, Line, Role};

    fn line(role: Role) -> Line {
        Line { p0: [0.1, 0.1], p1: [0.2, 0.9], role }
    }

    #[test]
    fn names_count_per_direction() {
        let l = [line(Role::Vertical), line(Role::Horizontal), line(Role::Vertical), line(Role::Horizontal)];
        let names: Vec<String> = (0..4).map(|k| line_name(&l, k)).collect();
        assert_eq!(names, ["V1", "H1", "V2", "H2"]);
    }

    #[test]
    fn at_most_two_per_direction() {
        let g = Guides { lines: vec![line(Role::Vertical), line(Role::Vertical), line(Role::Horizontal)], ..Guides::default() };
        assert!(with_line(&g, line(Role::Vertical)).is_err());
        let g4 = with_line(&g, line(Role::Horizontal)).expect("second horizontal");
        assert_eq!(g4.lines.len(), 4);
        assert!(with_line(&g4, line(Role::Horizontal)).is_err());
        // H → V would be a third vertical; V → H with only one horizontal is fine
        assert!(toggled(&g, 2).is_err());
        assert_eq!(toggled(&g, 0).unwrap().lines[0].role, Role::Horizontal);
        // the test hook keeps the limit too
        assert_eq!(from_test_env("v:0,0,0,1;v:0.5,0,0.5,1;v:1,0,1,1").lines.len(), 2);
    }
}
