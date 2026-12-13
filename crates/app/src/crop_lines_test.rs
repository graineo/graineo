//! Crop & Straighten, Lines tool: the crop frame shown with grips works there too, and a crop made "Whole" (margins of
//! the guided perspective included) reaches the same area when the tool is opened again.
//!
//! Before, a press on a grip of the frame in the Lines tool drew a new guide line (the frame never moved, the pointer
//! stayed the crosshair), and after "Fertig" with "Whole" the next crop was held on the photo: the first drag of an
//! edge shrank the frame into the photo.
//!
//! ⌘ at a grip takes the frame over the edge of the photo (Issue #30 c, `crop_bounds.rs`).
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
    /// keys held during the next frames (⌘ at a grip)
    mods: egui::Modifiers,
}

impl Run {
    fn new(name: &str) -> Self {
        Self::open(name, Some(GUIDES))
    }

    /// The photo in Crop & Straighten; with `guides` in the Lines tool with these lines and crop "Whole", without in
    /// the Crop tool on the whole photo.
    fn open(name: &str, guides: Option<&str>) -> Self {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let dir = sysdirs::temp_dir().join(format!("graineo-crop-lines-{name}-{}", sysdirs::process::id()));
        let _ = sysdirs::vfs::remove_dir_all(&dir);
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        image::RgbImage::from_fn(1200, 800, |x, y| image::Rgb([(x / 5) as u8, (y / 4) as u8, 120])).save(dir.join("p.png")).unwrap();
        {
            let db = library::db::Db::open(&library::db_path()).unwrap();
            library::reconcile::add_root(&db, &dir, &|_| {}).unwrap();
        }
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let a = App::new(&cc);
        let mut r = Run { a, ctx, time: 10.0, index: 0, dir: dir.clone(), mods: egui::Modifiers::NONE };
        r.a.open_folder_inner(dir);
        r.a.tab = Tab::Develop;
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while r.a.current.as_ref().is_none_or(|c| c.texture.is_none()) {
            r.frame(vec![]);
            assert!(sysdirs::clock::Instant::now() < deadline, "photo not loaded");
        }
        r.index = r.a.current.as_ref().unwrap().index;
        r.a.toggle_crop(true);
        if let Some(g) = guides {
            r.a.set_geo_tool(align::GeoTool::Guides);
            r.a.guides_ui.whole = true;
            r.a.set_guides(guides_ui::from_test_env(g));
        }
        r.idle(10);
        r
    }

    /// One frame with these events; returns the pointer the app asked for.
    fn frame(&mut self, events: Vec<egui::Event>) -> egui::CursorIcon {
        self.time += 0.05;
        let mut events = events;
        events.insert(0, egui::Event::ModifiersChanged(self.mods));
        let mut input = egui::RawInput { time: Some(self.time), events, focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(1512.0, 900.0))), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        self.a.raw_input_hook(&self.ctx, &mut input);
        let a = &mut self.a;
        let out = crate::ui_test::run(&self.ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        self.a.handle_results(&self.ctx);
        sysdirs::thread::sleep(std::time::Duration::from_millis(5));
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
        let modifiers = self.mods;
        let btn = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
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
        let _ = sysdirs::vfs::remove_dir_all(&self.dir);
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
    // horizontal: the two verticals are already set, a third one would be refused (GitHub 30)
    r.drag(p, p + egui::vec2(120.0, 0.0));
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

/// Crop tool without corrections: ⌘ at the right edge takes the frame beyond the photo; after the release the view holds
/// the whole frame. Without ⌘ the next drag keeps that area (no jump back) but goes no further out; ⌘⇧ at a corner
/// keeps the aspect ratio beyond the edge.
#[test]
fn command_drag_goes_beyond_the_edge() {
    let _app_lock = crate::ui_test::app_lock();
    let mut r = Run::open("beyond", None);
    let photo = r.crop();
    assert!(photo.inside() && (photo.w - 1200.0).abs() < 1.0);
    // without ⌘ the edge stops at the photo
    let c = corners();
    let right = c[1].lerp(c[2], 0.5);
    r.drag(right, right + egui::vec2(80.0, 0.0));
    assert!((r.crop().w - photo.w).abs() < 1.0 && r.crop().inside(), "without ⌘ the frame stays on the photo: {:?} vs {photo:?}", r.crop());
    // ⌘: beyond the right edge
    r.mods = egui::Modifiers::COMMAND;
    let during = r.drag(right, right + egui::vec2(80.0, 0.0));
    r.mods = egui::Modifiers::NONE;
    assert_eq!(during, egui::CursorIcon::ResizeHorizontal, "⌘ at the grip resizes (no straighten line)");
    let beyond = r.crop();
    assert!(beyond.w > photo.w + 50.0 && (beyond.h - photo.h).abs() < 1.0 && !beyond.inside(), "⌘: beyond the edge ({} × {})", beyond.w, beyond.h);
    assert!((beyond.cx - beyond.w / 2.0).abs() < 1.0, "the left edge stayed");
    // the view grew: the whole frame is on screen, its right edge left of where the pointer let go
    let c = corners();
    let right = c[1].lerp(c[2], 0.5);
    let shown = r.a.image_rect.expect("photo drawn");
    assert!(c.iter().all(|p| shown.expand(1.0).contains(*p)), "the whole frame lies in the view: {c:?} in {shown:?}");
    // without ⌘: a small drag inwards keeps the area outside, outwards it goes no further
    r.drag(right, right - egui::vec2(10.0, 0.0));
    let kept = r.crop();
    assert!(!kept.inside() && kept.w > beyond.w - 40.0 && kept.w < beyond.w, "no jump back onto the photo ({} → {})", beyond.w, kept.w);
    let c = corners();
    let right = c[1].lerp(c[2], 0.5);
    r.drag(right, right + egui::vec2(120.0, 0.0));
    assert!(r.crop().w <= beyond.w + 1.0, "without ⌘ no further out ({} > {})", r.crop().w, beyond.w);
    // ⌘⇧ at the bottom right corner: the aspect ratio stays, the frame goes beyond the bottom too
    let before = r.crop();
    let c = corners();
    r.mods = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    r.drag(c[2], c[2] + egui::vec2(60.0, 60.0));
    r.mods = egui::Modifiers::NONE;
    let f = r.crop();
    assert!((f.w / f.h - before.w / before.h).abs() < 0.01, "⌘⇧ keeps the aspect ratio ({} vs {})", f.w / f.h, before.w / before.h);
    assert!(f.cy + f.h / 2.0 > photo.h + 10.0, "beyond the bottom edge too");
    // the export's pixels outside the photo are the grey fill (develop::geometry)
    let s = &r.a.entries[r.index].settings;
    let img = develop::Rgb16 { width: 1200, height: 800, data: vec![40000; 1200 * 800 * 3] };
    let out = develop::geometry::apply(img, s, 0);
    let last = &out.data[out.data.len() - 3..];
    assert_eq!(last, [0x2020; 3], "bottom right corner outside the photo is grey");
    assert_eq!(&out.data[..3], [40000; 3], "top left on the photo");
}
