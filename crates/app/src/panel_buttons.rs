//! Panel and lights commands, with a corner button to restore the view.
//! The corner button stays above the lights-out shade and is available when every panel is hidden.

use eframe::egui;
use egui::{Color32, Rect, Stroke};

use crate::{lr, App};

/// Which symbol a switch shows.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Symbol {
    /// Frame with a strip on each side: the panels.
    Panels,
    /// Frame with a bright centre: the image stays lit, the surroundings go dark.
    Lights,
}

/// Size of the switches (like the other icon buttons).
const SIZE: egui::Vec2 = egui::vec2(26.0, 24.0);
/// Distance of the way-back button from the window corner: above the bar below the image (zoom buttons), so it covers nothing.
const CORNER_GAP: egui::Vec2 = egui::vec2(14.0, 56.0);
/// Layer order of the way-back button: above everything painted in `Foreground`, including the lights-out shade.
const WAY_BACK_ORDER: egui::Order = egui::Order::Tooltip;
/// Pointer zone around the corner in which the way-back button gets stronger.
const CORNER_ZONE: egui::Vec2 = egui::vec2(120.0, 130.0);

fn paint_symbol(painter: &egui::Painter, rect: Rect, symbol: Symbol, color: Color32) {
    let stroke = Stroke::new(1.2, color);
    let frame = Rect::from_center_size(rect.center(), egui::vec2(15.0, 11.0));
    painter.rect_stroke(frame, 1.5, stroke, egui::StrokeKind::Inside);
    match symbol {
        Symbol::Panels => {
            let (l, r) = (frame.left() + frame.width() * 0.3, frame.right() - frame.width() * 0.3);
            painter.line_segment([egui::pos2(l, frame.top()), egui::pos2(l, frame.bottom())], stroke);
            painter.line_segment([egui::pos2(r, frame.top()), egui::pos2(r, frame.bottom())], stroke);
        }
        Symbol::Lights => {
            painter.rect_filled(Rect::from_center_size(frame.center(), egui::vec2(7.0, 5.0)), 0.5, color);
        }
    }
}

impl App {
    /// Tab (`all` = false) and ⇧Tab (`all` = true). Darkroom: both toggle "image only".
    pub(crate) fn toggle_panels(&mut self, all: bool) {
        if self.darkroom_active() {
            self.darkroom.image_only = !self.darkroom.image_only;
        } else if all {
            let any = self.show_filmstrip || self.left_open() || self.show_right;
            self.show_filmstrip = !any;
            self.set_left_open(!any);
            self.set_right_open(!any);
        } else {
            let any = self.left_open() || self.show_right;
            self.set_left_open(!any);
            self.set_right_open(!any);
        }
    }

    /// L: normal → dimmed → off → normal.
    /// (The state of this frame for code without the app: [`lights`].)
    pub(crate) fn cycle_lights(&mut self) {
        self.lights = (self.lights + 1) % 3;
    }

    /// The side panels are hidden (darkroom: "image only"), the state shown by the panels switch.
    pub(crate) fn panels_hidden(&self) -> bool {
        if self.darkroom_active() {
            self.darkroom.image_only
        } else {
            !(self.left_open() || self.show_right)
        }
    }

    /// Every panel is hidden (⇧Tab, F6 – F8), the full preview is on, or the lights are dimmed: the corner button must
    /// offer the way back.
    pub(crate) fn needs_way_back(&self) -> bool {
        self.full_preview_on() || self.lights > 0 || (!self.darkroom_active() && !self.show_filmstrip && self.panels_hidden())
    }

    /// Everything visible again: leave the fullscreen preview, show all panels, lights on.
    pub(crate) fn show_everything(&mut self, ctx: &egui::Context) {
        self.leave_full_preview(ctx, "way back");
        self.show_filmstrip = true;
        self.set_left_open(true);
        self.set_right_open(true);
        self.darkroom.image_only = false;
        self.lights = 0;
    }

    /// Pale button in the bottom right corner while every panel is hidden or the lights are dimmed; stronger when the
    /// pointer is near the corner. One click shows everything again.
    pub(crate) fn way_back_button(&mut self, ctx: &egui::Context) {
        if !self.needs_way_back() {
            return;
        }
        let screen = ctx.content_rect();
        let pos = screen.right_bottom() - SIZE - CORNER_GAP;
        let zone = Rect::from_min_max(screen.right_bottom() - CORNER_ZONE, screen.right_bottom());
        let near = ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| zone.contains(p));
        let t = ctx.animate_bool_with_time(egui::Id::new("way-back-near"), near, 0.15);
        let strength = 0.4 + 0.6 * t;
        let hidden = self.panels_hidden() || self.full_preview_on();
        let (symbol, tip) = match (hidden, self.lights > 0) {
            (true, true) => (Symbol::Panels, lr::with_shortcut("Alles wieder einblenden", "all_panels")),
            (true, false) => (Symbol::Panels, lr::with_shortcut("Bedienfelder einblenden", "all_panels")),
            _ => (Symbol::Lights, lr::with_shortcut("Licht wieder an", "lights_out")),
        };
        // above the whole Foreground order: the lights-out shade is painted on an unregistered Foreground layer, and
        // egui draws such layers after all registered ones, so in Foreground the shade covered the button (with the
        // lights fully out it was black on black, the way back invisible)
        let area = egui::Area::new(egui::Id::new("way-back"))
            .order(WAY_BACK_ORDER)
            .fixed_pos(pos)
            .constrain(false)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(SIZE, egui::Sense::click());
                let painter = ui.painter();
                let bg = if resp.hovered() { crate::lr::gray(0x38) } else { crate::lr::gray(0x20) };
                painter.rect_filled(rect, 0.0, bg.gamma_multiply(strength));
                paint_symbol(painter, rect, symbol, crate::lr::gray(0xe0).gamma_multiply(strength));
                lr::hover_tip(ui, &resp, &tip);
                resp.clicked()
            });
        ctx.move_to_top(area.response.layer_id);
        if area.inner {
            self.show_everything(ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::App as _;

    fn app() -> (egui::Context, App, std::sync::MutexGuard<'static, ()>) {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let lock = crate::ui_test::app_lock();
        let a = App::new(&cc);
        (ctx, a, lock)
    }

    const SCREEN: egui::Vec2 = egui::vec2(1400.0, 900.0);

    fn frame(ctx: &egui::Context, a: &mut App) -> egui::FullOutput {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, SCREEN)), ..Default::default() };
        crate::ui_test::run(ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()))
    }

    /// Position in the paint order (later = on top) of the way-back button's fill and of the last opaque shade
    /// over its place.
    fn way_back_and_shade(out: &egui::FullOutput, button: Rect) -> (Option<usize>, Option<usize>) {
        let (mut b, mut shade) = (None, None);
        for (i, c) in out.shapes.iter().enumerate() {
            if let egui::Shape::Rect(r) = &c.shape {
                if button.contains_rect(r.rect) && r.rect.area() > 0.0 {
                    // the switch itself or its hover cell
                    b = Some(i);
                } else if r.fill.a() == 255 && r.rect.contains_rect(button) && r.rect.area() > button.area() * 4.0 {
                    // the lights-out shade: opaque black (1.7, `--lights-off`)
                    shade = Some(i);
                }
            }
        }
        (b, shade)
    }

    #[test]
    fn modes_toggle_and_always_have_a_way_back() {
        let (ctx, mut a, _lock) = app();
        let folder = sysdirs::temp_dir().join(format!("graineo-panelknoepfe-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&folder).unwrap();
        image::RgbImage::from_pixel(900, 600, image::Rgb([110, 80, 60])).save(folder.join("sample.png")).unwrap();
        a.open_folder_inner(folder.clone());
        a.to_single_image();
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while a.current.is_none() || a.loading.is_some() {
            a.handle_results(&ctx);
            a.schedule(0.0);
            assert!(sysdirs::clock::Instant::now() < deadline);
            sysdirs::thread::sleep(std::time::Duration::from_millis(10));
        }
        frame(&ctx, &mut a);
        assert!(a.tab == crate::Tab::Develop);
        assert!(!a.panels_hidden() && !a.needs_way_back());

        // Tab: side panels away, the filmstrip stays, so no extra button
        a.toggle_panels(false);
        assert!(a.panels_hidden() && !a.needs_way_back());
        a.toggle_panels(false);
        assert!(!a.panels_hidden());

        // ⇧Tab: everything away, the corner button takes over; it restores everything at once
        a.toggle_panels(true);
        assert!(!a.show_filmstrip && a.panels_hidden() && a.needs_way_back());
        frame(&ctx, &mut a);
        a.show_everything(&ctx);
        assert!(a.show_filmstrip && a.left_open() && a.show_right && !a.needs_way_back());

        // lights: normal → dimmed → off → normal; while dimmed the corner button is there
        a.cycle_lights();
        assert_eq!(a.lights, 1);
        assert!(a.needs_way_back());
        a.cycle_lights();
        assert_eq!(a.lights, 2);
        frame(&ctx, &mut a);
        // The fixed corner button stays above the shade when the lights are out.
        let corner = Rect::from_min_size((SCREEN - SIZE - CORNER_GAP).to_pos2(), SIZE);
        let (button, shade) = way_back_and_shade(&frame(&ctx, &mut a), corner);
        assert!(button.expect("corner button drawn") > shade.expect("shade drawn"));
        a.cycle_lights();
        assert_eq!(a.lights, 0);
        assert!(!a.needs_way_back());

        // both at once: one click brings both back
        a.toggle_panels(true);
        a.cycle_lights();
        assert!(a.needs_way_back());
        a.show_everything(&ctx);
        assert!(!a.needs_way_back() && !a.panels_hidden() && a.lights == 0);

        // darkroom: Tab = image only (same switch), way back by the rail, restore clears it as well
        a.darkroom.active = true;
        a.toggle_panels(false);
        assert!(a.darkroom.image_only && a.panels_hidden() && !a.needs_way_back());
        a.toggle_panels(true);
        assert!(!a.darkroom.image_only);
        a.toggle_panels(false);
        a.show_everything(&ctx);
        assert!(!a.darkroom.image_only);
        a.darkroom.active = false;
        let _ = sysdirs::vfs::remove_dir_all(&folder);

        // library (1.7): the lights work there too, the grid stays lit
        a.tab = crate::Tab::Library;
        a.lights = 1;
        frame(&ctx, &mut a);
    }

    /// Fix 1.12.0-test.3: in the full preview the panel keys (Tab, ⇧Tab, F6 – F8, ⇧T) ended nowhere: they set the flags
    /// of the left panel and the filmstrip, which are drawn in the preview, while the right panel and the toolbar
    /// (always hidden in the preview) stayed away although the state said "visible". Now every such key ends the
    /// preview and brings its panels back, all of them; nothing is half visible.
    #[test]
    fn panel_keys_in_the_full_preview_bring_everything_back() {
        use crate::full_preview::Reveal;
        let (ctx, mut a, _lock) = app();
        let folder = sysdirs::temp_dir().join(format!("graineo-preview-keys-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&folder).unwrap();
        image::RgbImage::from_pixel(900, 600, image::Rgb([110, 80, 60])).save(folder.join("sample.png")).unwrap();
        a.open_folder_inner(folder.clone());
        a.to_single_image();
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while a.current.is_none() || a.loading.is_some() {
            a.handle_results(&ctx);
            a.schedule(0.0);
            assert!(sysdirs::clock::Instant::now() < deadline);
            sysdirs::thread::sleep(std::time::Duration::from_millis(10));
        }
        frame(&ctx, &mut a);
        a.set_left_open(true);
        a.set_right_open(true);
        a.show_filmstrip = true;
        a.show_toolbar = true;
        let all = |a: &App| a.show_filmstrip && a.left_open() && a.show_right && a.show_toolbar;
        for (what, hidden_before) in [(Reveal::All, true), (Reveal::Side, true), (Reveal::Strip, false), (Reveal::Left, false), (Reveal::Right, false), (Reveal::Toolbar, false)] {
            // F: the preview in the window hides everything
            a.full_preview_event(&ctx, crate::full_preview::Event::PhotoOnly, "test");
            assert!(a.full_preview_on() && !a.show_right && !a.show_filmstrip && !a.left_open());
            assert!(a.needs_way_back());
            // the key: the preview ends and the panels are back as before
            assert!(a.reveal_from_preview(&ctx, what));
            assert!(!a.full_preview_on(), "{what:?}");
            assert!(all(&a), "{what:?}: a panel is missing after the key");
            let _ = hidden_before;
            frame(&ctx, &mut a);
            // without a preview the key is none of the preview's business
            assert!(!a.reveal_from_preview(&ctx, what));
        }
        // panels hidden by the user before the preview: the key shows its own, the rest stays as it was
        a.show_filmstrip = false;
        a.set_left_open(false);
        a.full_preview_event(&ctx, crate::full_preview::Event::PhotoOnly, "test");
        assert!(a.reveal_from_preview(&ctx, Reveal::Right));
        assert!(a.show_right && !a.show_filmstrip && !a.left_open() && !a.full_preview_on());
        // Esc / the way back: unchanged, exactly what was there
        a.full_preview_event(&ctx, crate::full_preview::Event::PhotoOnly, "test");
        a.leave_full_preview(&ctx, "Esc");
        assert!(a.show_right && !a.show_filmstrip && !a.left_open());
        let _ = sysdirs::vfs::remove_dir_all(&folder);
    }

    /// The left panel keeps its state per view (user 11.12.2026): closed on a photo, the grid keeps it open and the
    /// next photo opens with it closed; the panel shown follows the view in the same frame, without sliding.
    #[test]
    fn left_panel_remembers_grid_and_photo_apart() {
        let (ctx, mut a, _lock) = app();
        let folder = sysdirs::temp_dir().join(format!("graineo-left-per-view-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&folder).unwrap();
        for n in ["a.png", "b.png"] {
            image::RgbImage::from_pixel(600, 400, image::Rgb([110, 80, 60])).save(folder.join(n)).unwrap();
        }
        a.open_folder_inner(folder.clone());
        a.to_grid();
        frame(&ctx, &mut a);
        assert!(a.in_grid() && a.left_open());
        let open_w = a.panel_rects[2].expect("left panel drawn").width();

        // into a photo: open as in the grid; F7 there closes it for photos only
        a.to_single_image();
        frame(&ctx, &mut a);
        assert!(a.left_open());
        a.set_left_open(false);
        frame(&ctx, &mut a);
        assert!(!a.left_open());

        // back to the grid: open as it was there, at full width in the first frame (no slide)
        a.to_grid();
        assert!(a.left_open());
        frame(&ctx, &mut a);
        assert_eq!(a.panel_rects[2].map(|r| r.width()), Some(open_w));

        // the next photo: closed again
        a.to_single_image();
        assert!(!a.left_open());

        // closing it in the grid leaves the photo view's state alone
        a.to_grid();
        a.set_left_open(false);
        a.to_single_image();
        a.set_left_open(true);
        a.to_grid();
        assert!(!a.left_open());
        a.to_single_image();
        assert!(a.left_open());
        assert_eq!(a.panel_snapshot(), crate::panel_memory::LeftPanel { grid: false, photo: true, darkroom: true });
        let _ = sysdirs::vfs::remove_dir_all(&folder);
    }
}

thread_local! {
    /// The lights of the current frame (0 on, 1 dimmed, 2 off), for overlays drawn without the app (floating fields,
    /// mini equalizer): set by the app each frame before the panels are drawn ([`set_lights`]). Per UI thread: an app
    /// test with the lights dimmed must not fade the fields of another test running beside it (a floating field took
    /// no clicks in the full test run).
    static LIGHTS: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

pub(crate) fn set_lights(l: u8) {
    LIGHTS.with(|c| c.set(l));
}

pub(crate) fn lights() -> u8 {
    LIGHTS.with(|c| c.get())
}

/// How far an overlay on the photo is faded out by the lights dimmed or off (0 shown … 1 gone), soft over 150 ms.
pub(crate) fn lights_off_fade(ctx: &egui::Context, id: egui::Id) -> f32 {
    ctx.animate_bool_with_time(id.with("lights-off"), lights() > 0, 0.15)
}
