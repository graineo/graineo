//! Crop & Straighten, Lines tool: the crop frame shown with grips works there too, and a crop made "Whole" (margins of
//! the guided perspective included) reaches the same area when the tool is opened again.
//!
//! Before, a press on a grip of the frame in the Lines tool drew a new guide line (the frame never moved, the pointer
//! stayed the crosshair), and after "Fertig" with "Whole" the next crop was held on the photo: the first drag of an
//! edge shrank the frame into the photo.
//!
//! Needs `GRAINEO_DATA_DIR`. A synthetic photo, real pointer events through `raw_input_hook` and the whole `App`.

use crate::*;
use eframe::App as _;

/// The whole app on a synthetic photo, opened in Crop & Straighten, Lines tool, two converging verticals, crop "Whole"
/// (as in the forum report: the frame with the grey margins).
struct Run {
    a: App,
    ctx: egui::Context,
    time: f64,
    index: usize,
    dir: std::path::PathBuf,
}

impl Run {
    fn new(name: &str) -> Self {
        assert!(crate::env::var_os("GRAINEO_DATA_DIR").is_some());
        let dir = std::env::temp_dir().join(format!("graineo-crop-lines-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbImage::from_fn(1200, 800, |x, y| image::Rgb([(x / 5) as u8, (y / 4) as u8, 120])).save(dir.join("p.png")).unwrap();
        {
            let db = library::db::Db::open(&library::db_path()).unwrap();
            library::reconcile::add_root(&db, &dir, &|_| {}).unwrap();
        }
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let a = App::new(&cc);
        let mut r = Run { a, ctx, time: 10.0, index: 0, dir: dir.clone() };
        r.a.open_folder_inner(dir);
        r.a.tab = Tab::Develop;
        let deadline = std::time::Instant::now() + crate::ui_test::WAIT;
        while r.a.current.as_ref().is_none_or(|c| c.texture.is_none()) {
            r.frame(vec![]);
            assert!(std::time::Instant::now() < deadline, "photo not loaded");
        }
        r.index = r.a.current.as_ref().unwrap().index;
        r.a.toggle_crop(true);
        r.a.set_geo_tool(align::GeoTool::Guides);
        r.a.guides_ui.whole = true;
        r.a.set_guides(guides_ui::from_test_env(GUIDES));
        r.idle(10);
        r
    }

    /// One frame with these events; returns the pointer the app asked for.
    fn frame(&mut self, events: Vec<egui::Event>) -> egui::CursorIcon {
        self.time += 0.05;
        let mut input = egui::RawInput { time: Some(self.time), events, focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1512.0, 900.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        self.a.raw_input_hook(&self.ctx, &mut input);
        let a = &mut self.a;
        let out = crate::ui_test::run(&self.ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        self.a.handle_results(&self.ctx);
        std::thread::sleep(std::time::Duration::from_millis(5));
        out.platform_output.cursor_icon
    }

    fn idle(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(vec![]);
        }
    }

    /// The pointer over `p` (two frames: hover settles).
    fn hover(&mut self, p: egui::Pos2) -> egui::CursorIcon {
        self.frame(vec![egui::Event::PointerMoved(p)]);
        self.frame(vec![])
    }

    /// Press at `from`, move to `to` in eight steps, release; returns the pointer while dragging.
    fn drag(&mut self, from: egui::Pos2, to: egui::Pos2) -> egui::CursorIcon {
        let btn = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.frame(vec![egui::Event::PointerMoved(from)]);
        self.frame(vec![btn(from, true)]);
        let mut during = egui::CursorIcon::Default;
        for i in 1..=8 {
            during = self.frame(vec![egui::Event::PointerMoved(from + (to - from) * (i as f32 / 8.0))]);
        }
        self.frame(vec![btn(to, false)]);
        self.idle(3);
        during
    }

    fn crop(&self) -> Frame {
        let c = self.a.current.as_ref().unwrap();
        Frame::from_settings(&self.a.entries[self.index].settings, c.loaded.full_size[0], c.loaded.full_size[1], c.loaded.cal.orientation)
    }

    fn lines(&self) -> usize {
        self.a.entries[self.index].settings.perspective_guides.lines.len()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const GUIDES: &str = "v:0.2,0.9,0.3,0.1;v:0.8,0.9,0.7,0.1";

fn corners() -> [egui::Pos2; 4] {
    crop_bounds::SCREEN_CORNERS.lock().unwrap().expect("crop frame drawn")
}

/// Lines tool: the right edge of the frame is a grip – the pointer says so, a drag resizes the crop and draws no line;
/// inside the frame a drag still draws a guide.
#[test]
fn lines_tool_frame_grip_resizes_the_crop() {
    let _app_lock = crate::ui_test::app_lock();
    let mut r = Run::new("grip");
    let whole = r.crop();
    assert!(crop_bounds::shows_margins(&whole), "the Whole crop shows margins");
    let c = corners();
    let right = c[1].lerp(c[2], 0.5);
    assert_eq!(r.hover(right), egui::CursorIcon::ResizeHorizontal, "Lines tool, over the frame's edge: the resize pointer");
    let inside = c[0].lerp(c[2], 0.5);
    assert_eq!(r.hover(inside), egui::CursorIcon::Crosshair, "Lines tool, inside the frame: drawing a guide");
    let during = r.drag(right, right - egui::vec2(60.0, 0.0));
    assert_eq!(r.lines(), 2, "a drag on the frame's grip draws no guide line");
    assert_eq!(during, egui::CursorIcon::ResizeHorizontal, "while the edge is dragged");
    let resized = r.crop();
    assert!(resized.w < whole.w - 20.0, "the edge moved the crop ({} → {})", whole.w, resized.w);
    assert!((resized.h - whole.h).abs() < 1.0, "only the width changed");
    assert!(crop_bounds::shows_margins(&resized), "still Whole: not pulled into the photo");
    let p = inside + egui::vec2(-40.0, 0.0);
    r.drag(p, p + egui::vec2(0.0, -120.0));
    assert_eq!(r.lines(), 3, "inside the frame a drag draws a guide");
}

/// "Fertig" with a Whole crop, then the tool opened again (as after a fresh start): the frame reaches the same area.
#[test]
fn whole_crop_after_done_reaches_the_same_area() {
    let _app_lock = crate::ui_test::app_lock();
    let mut r = Run::new("again");
    let whole = r.crop();
    r.a.toggle_crop(true);
    r.idle(5);
    r.a.guides_ui.whole = false; // what a fresh start of the app has
    r.a.toggle_crop(true);
    assert_eq!(r.a.geo_tool, align::GeoTool::Crop);
    r.idle(5);
    let c = corners();
    let right = c[1].lerp(c[2], 0.5);
    r.drag(right, right - egui::vec2(10.0, 0.0));
    let f = r.crop();
    assert!(f.w > whole.w * 0.9 && (f.h - whole.h).abs() < 1.0, "a small drag of an edge stays a small change ({} × {} → {} × {})", whole.w, whole.h, f.w, f.h);
    let c = corners();
    let right = c[1].lerp(c[2], 0.5);
    r.drag(right, right + egui::vec2(200.0, 0.0));
    let f = r.crop();
    assert!((f.w - whole.w).abs() < 2.0 && (f.cx - whole.cx).abs() < 2.0 && (f.h - whole.h).abs() < 1.0, "the whole area is reachable again, the height stays ({} × {} vs {} × {})", f.w, f.h, whole.w, whole.h);
    assert!(r.a.guides_ui.whole, "opened again: the crop with margins opens as Whole");
}
