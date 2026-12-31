//! What the second window draws and how its view moves (`second_window.rs` owns the window). Runs in the window's own
//! passes, without `App`: it reads the published [`Scene`](crate::second_window::Scene) and keeps the view in
//! [`Shared`]. Only the photo on the quiet ground and, while the pointer moves, a small bar (`second_window_bar.rs`) – every other
//! control is in the main window.
//!
//! The gestures are those of the main window: click = fitted ↔ 100 % at that place, drag, wheel, trackpad and pinch
//! (`zoom::develop_gesture`). No context menu.

use std::sync::{Arc, Mutex};

use eframe::egui;
use egui::{Rect, Vec2};

use crate::native_window::Which;
use crate::photo_display::PhotoTex;
use crate::second_window::{Live, OwnKey, Picture, Shared, Source};
use crate::second_window_grow::{self as grow, Seen};
use crate::second_window_plan::Rested;
use crate::zoom;

/// Zoom steps of ⌘+ / ⌘− (percent), as in the main window.
const STEPS: [f32; 5] = [25.0, 50.0, 100.0, 200.0, 400.0];
/// The picture is short of pixels from this many times its own resolution on (as in the main window).
const FINER: f32 = 1.1;
/// Calm time (s) before a view a hair above fitted goes back to fitted.
const SETTLE: f64 = 0.3;

/// The view: magnification over the fitted photo and the offset of its middle (points). When the photo changes, the
/// next one shows the same part (`zoom::Carried`, as in the main window).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct View {
    pub zoom: f32,
    pub pan: Vec2,
}

impl Default for View {
    fn default() -> Self {
        View { zoom: 1.0, pan: Vec2::ZERO }
    }
}

/// What a running gesture remembers.
#[derive(Default)]
pub(crate) struct Gesture {
    transition: zoom::Transition,
    /// the last scroll came from a trackpad
    trackpad: bool,
    /// time of the last movement
    moved_at: f64,
}

/// The photo in the window: size when fitted (points) and the magnification that shows it pixel by pixel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fit {
    size: Vec2,
    one_to_one: f32,
}

/// `full`: pixels of the photo at 100 %.
pub(crate) fn fit(full: Vec2, area: Vec2, pixels_per_point: f32) -> Fit {
    let scale = (area.x / full.x.max(1.0)).min(area.y / full.y.max(1.0)).max(1e-6);
    Fit { size: full * scale, one_to_one: 1.0 / (scale * pixels_per_point) }
}

impl Fit {
    /// The same photo with this share of its size when fitted (a stand-in, `second_window_grow.rs`).
    fn at(self, share: f32) -> Fit {
        Fit { size: self.size * share, one_to_one: self.one_to_one / share }
    }
}

impl View {
    /// The same size on the screen where fitted means `after` instead of `before` (shares of the window's fit); fitted
    /// stays fitted.
    fn rescaled(self, before: f32, after: f32) -> View {
        let zoom = self.zoom * before / after;
        if self.zoomed() && zoom > zoom::FIT_SNAP { View { zoom, ..self } } else { View::default() }
    }

    /// The part of the photo before (fitted as `before`, a stand-in at `share` of that) in the next one, as in the main
    /// window: in proportion to the photo, and unchanged by photos of another shape in between.
    fn onward(self, carried: &mut Option<zoom::Carried>, (before, share): (Vec2, f32), (now, share_now): (Vec2, f32), area: Vec2) -> View {
        *carried = zoom::Carried::onward(*carried, self.zoom * share, self.pan, before);
        match carried {
            Some(c) => {
                let (zoom, pan) = c.place(now, area);
                View { zoom: zoom / share_now, pan }
            }
            None => self.rescaled(share, share_now),
        }
    }

    /// No empty border beside the photo; an axis that fits is centred.
    fn clamped(self, fit: Fit, area: Vec2) -> View {
        let excess = (fit.size * self.zoom - area) * 0.5;
        let axis = |pan: f32, excess: f32| if excess > 0.5 { pan.clamp(-excess, excess) } else { 0.0 };
        View { zoom: self.zoom, pan: Vec2::new(axis(self.pan.x, excess.x), axis(self.pan.y, excess.y)) }
    }

    fn zoomed(self) -> bool {
        self.zoom > zoom::FIT_SNAP
    }

    /// Fitted ↔ 100 %, with the place `at` (from the middle of the window) staying where it is.
    fn toggled(self, fit: Fit, at: Vec2) -> View {
        // a photo with fewer pixels than the window: there is nothing to see closer
        if self.zoomed() || fit.one_to_one <= zoom::FIT_SNAP { View::default() } else { View { zoom: fit.one_to_one, pan: at - at * fit.one_to_one } }
    }

    fn scaled(self, factor: f32, fit: Fit, at: Vec2) -> View {
        // (below 1: taken over from a photo that was still growing)
        let zoom = (self.zoom * factor).clamp(self.zoom.min(1.0), fit.one_to_one.max(1.0) * zoom::maximum_factor(false, false));
        let rel = at - self.pan;
        View { zoom, pan: self.pan + rel - rel * (zoom / self.zoom) }
    }

    /// One step of ⌘+ / ⌘− (`dir`), 0: fitted.
    fn stepped(self, dir: i32, fit: Fit) -> View {
        let one = fit.one_to_one.max(1e-3);
        let steps: Vec<f32> = STEPS.into_iter().filter(|p| *p > 100.0 / one * 1.02).collect();
        match zoom::next_step(dir, self.zoom / one * 100.0, &steps) {
            None => self,
            Some(None) => View::default(),
            Some(Some(p)) => {
                let zoom = (one * p / 100.0).max(1.0);
                View { zoom, pan: self.pan * (zoom / self.zoom) }
            }
        }
    }
}

/// One pass of the window.
pub(crate) fn show(ui: &mut egui::Ui, shared: &Mutex<Shared>) {
    let before = crate::ui_watchdog::set_place("second window");
    crate::surface_recovery::second_window(true);
    crate::second_window_test::frame();
    crate::display_color::apply(Which::Second);
    let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
    let hdr_screen = crate::display_color::headroom(Which::Second).1 > crate::photo_display::HDR_FROM;
    if s.hdr_screen != hdr_screen {
        // the main window chooses the picture
        s.hdr_screen = hdr_screen;
        ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
    }
    draw(ui, &mut s);
    crate::ui_overlap::step(ui.ctx());
    crate::display_color::set_edr(Which::Second, glows(&s).is_some() && crate::photo_display::float_surface());
    crate::ui_watchdog::set_place(before);
}

/// The HDR version drawn now.
fn glows(s: &Shared) -> Option<Arc<PhotoTex>> {
    match &s.scene.picture.as_ref()?.source {
        Source::Live(l) => l.hdr.clone().filter(|_| s.hdr_screen),
        Source::Stored(..) => None,
    }
}

fn draw(ui: &mut egui::Ui, s: &mut Shared) {
    let ctx = ui.ctx().clone();
    let area = ctx.content_rect();
    let painter = ui.painter_at(area);
    painter.rect_filled(area, 0.0, crate::lr::IMAGE_BG());
    let area_px = (area.size() * ctx.pixels_per_point()).round();
    if s.area_px != area_px {
        // another size: the main window looks for the version that fits it
        s.area_px = area_px;
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    let scene = s.scene.clone();
    let Some(photo) = &scene.picture else {
        s.keys.clear();
        s.grow.clear();
        return;
    };
    let fit = placed(&ctx, s, photo, area);
    let resp = ui.interact(area, ui.scope_id().with("photo"), egui::Sense::click_and_drag());
    gestures(&ctx, &resp, s, photo.image, fit, area);
    let view = s.view;
    let middle = area.center() + view.pan;
    let step = s.grow.step(ctx.input(|i| i.time), fit.size * view.zoom, s.grow.under().is_some() && zoom::reduced_motion(), crate::second_window_test::pace());
    let mut rect = Rect::from_center_size(middle, step.map_or(fit.size * view.zoom, |t| t.size));
    if let (Source::Stored(tex, _), None) = (&photo.source, step) {
        // a stored preview at its own resolution: pixel on pixel
        rect = photo_minify::on_pixels(rect, tex.size_vec2(), ctx.pixels_per_point());
    }
    s.grow.drawn = rect.size();
    crate::second_window_test::grows(step);
    // screen pixels per pixel of the photo, and how many the picture itself has
    let scale = rect.width() * ctx.pixels_per_point() / photo.full.x.max(1.0);
    let has = match &photo.source {
        Source::Stored(tex, _) => tex.size_vec2().x / photo.full.x.max(1.0),
        Source::Live(live) => live.preview_scale,
    };
    // (a small stand-in and a photo still growing ask for nothing)
    let calm = step.is_none() && (view.zoomed() || !s.grow.stands_in());
    rest(&ctx, s, (calm && scale > has * FINER).then(|| rested(photo.image, rect, area, scale, view.zoomed())));
    crate::second_window::set_zoomed(s.view.zoomed());
    let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    if let (Some(t), Some(under)) = (step, s.grow.under()) {
        // opaque below, the new picture over it: nothing gets darker in between
        painter.image(photo_minify::averaged(under.id()), Rect::from_center_size(middle, t.under), uv, egui::Color32::WHITE);
        ctx.request_repaint();
    }
    let tint = step.map_or(egui::Color32::WHITE, |t| egui::Color32::WHITE.gamma_multiply(t.opacity));
    match &photo.source {
        Source::Stored(tex, sharp) => {
            painter.image(photo_minify::averaged(tex.id()), rect, uv, tint);
            if let Some(sharp) = sharp.as_ref().filter(|_| scale > has * FINER) {
                let painter = painter.with_clip_rect(rect.intersect(area));
                for d in &sharp.details {
                    d.paint_as(&painter, &sharp.frame, rect, tint, scale, false);
                }
            }
        }
        Source::Live(live) => paint_live(&painter.with_clip_rect(rect.intersect(area)), live, glows(s), rect, ctx.pixels_per_point(), tint),
    }
    if view.zoomed() && s.missing == Some(photo.image) {
        crate::badge(&painter, rect.intersect(area), crate::view_facts::full_missing(), None);
    }
    crate::quiet_spinner_beside(&mut s.spinner, &ctx, &painter, area, &[], photo.waiting, None, ctx.input(|i| i.time));
    crate::second_window_bar::show(ui, s, view.zoom / fit.one_to_one * 100.0, view.zoomed());
}

/// What fitted means for the picture shown: a stand-in is smaller. The view follows a change of it, and a photo whose
/// stand-in is replaced starts to grow.
fn placed(ctx: &egui::Context, s: &mut Shared, photo: &Picture, area: Rect) -> Fit {
    let whole = fit(photo.full, area.size(), ctx.pixels_per_point());
    let stand_in = match &photo.source {
        Source::Stored(tex, _) if photo.stand_in => Some(tex.clone()),
        _ => None,
    };
    let share = stand_in.as_ref().map_or(1.0, |t| grow::share(t.size_vec2(), whole.size * ctx.pixels_per_point()));
    let before = std::mem::replace(&mut s.grow.share, share);
    let fitted = std::mem::replace(&mut s.fitted, whole.size);
    match s.grow.see(photo.image, stand_in) {
        Seen::Other => {
            // the wait begins anew
            s.spinner.2 = None;
            s.view = s.view.onward(&mut s.carried, (fitted, before), (whole.size, share), area.size());
            let part = s.view.pan / (whole.size * share * s.view.zoom);
            crate::second_window_test::trace(&format!("photo {} zoom {:.2} part {:.3},{:.3}", photo.image, s.view.zoom * share, part.x, part.y));
        }
        Seen::Better => {
            let zoomed = s.view.zoomed();
            s.view = s.view.rescaled(before, share);
            if zoomed && s.view.zoomed() {
                s.grow.only_fade();
            }
        }
        Seen::Same if before != share => s.view = s.view.rescaled(before, share),
        Seen::Same => {}
    }
    whole.at(share)
}

/// The part of the photo (drawn into `rect`) that `area` shows.
fn rested(image: i64, rect: Rect, area: Rect, scale: f32, zoomed: bool) -> Rested {
    let seen = rect.intersect(area);
    let (a, b) = ((seen.min - rect.min) / rect.size(), (seen.max - rect.min) / rect.size());
    Rested { image, part: [a.x, a.y, b.x, b.y], scale, zoomed }
}

/// Hands the view (`None`: the picture has pixels enough) to the main window once it rests; a view that moves wakes
/// nobody.
fn rest(ctx: &egui::Context, s: &mut Shared, view: Option<Rested>) {
    if s.rested == view {
        return;
    }
    s.rested = None;
    if view.is_none() {
        return;
    }
    let left = crate::detail_plan::SETTLED - (ctx.input(|i| i.time) - s.gesture.moved_at);
    if left > 0.0 {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(left + 0.01));
    } else {
        s.rested = view;
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

/// The main window's textures, drawn as there (`App::viewer`).
fn paint_live(painter: &egui::Painter, live: &Live, hdr: Option<Arc<PhotoTex>>, rect: Rect, pixels_per_point: f32, tint: egui::Color32) {
    if !live.frame.inside() {
        painter.rect_filled(rect, 0.0, egui::Color32::from_gray(engine::display_render::OUTSIDE_GRAY).gamma_multiply(tint.a() as f32 / 255.0));
    }
    let id = hdr.as_ref().or(live.wide.as_ref()).map_or(live.preview.id(), |t| t.id());
    crate::paint_src_quad(painter, photo_minify::averaged(id), [0.0, 0.0, live.sensor[0], live.sensor[1]], &live.frame, rect, tint);
    // full resolution where the preview has too few pixels for the screen
    let scale = rect.width() * pixels_per_point / live.frame.w.max(1.0);
    if scale > live.preview_scale * FINER {
        for d in &live.details {
            d.paint_as(painter, &live.frame, rect, tint, scale, hdr.is_some());
        }
    }
}

fn gestures(ctx: &egui::Context, resp: &egui::Response, s: &mut Shared, image: i64, fit: Fit, area: Rect) {
    let now = ctx.input(|i| i.time);
    let start = s.view;
    let frame: zoom::Frame = (image as usize, fit.size, area.size(), false);
    let Shared { view, gesture: g, keys, grow, .. } = s;
    // the user zooms while the photo grows: on from the size drawn
    let mut take_over = |view: &mut View| {
        if let Some(zoom) = grow.take_over(fit.size) {
            *view = View { zoom, pan: Vec2::ZERO };
        }
    };
    if let Some((zoom, pan)) = g.transition.step(now, frame, zoom::direct_gesture(ctx, true) && !resp.clicked()) {
        *view = View { zoom, pan };
        ctx.request_repaint();
    }
    if resp.hovered() {
        let (pinch, swipe, alt) = ctx.input(|i| (i.zoom_delta(), i.smooth_scroll_delta, i.modifiers.alt));
        if let Some(t) = zoom::scroll_source(ctx) {
            g.trackpad = t;
        }
        let (factor, pan) = zoom::develop_gesture(pinch, swipe, g.trackpad, alt, view.zoomed());
        view.pan += pan;
        if factor != 1.0 {
            take_over(view);
            let at = resp.hover_pos().map_or(Vec2::ZERO, |p| p - area.center());
            *view = view.scaled(factor, fit, at);
        }
        if view.zoomed() {
            ctx.set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
        }
    }
    if resp.dragged_by(egui::PointerButton::Primary) {
        view.pan += resp.drag_delta();
    }
    let mut target = None;
    if resp.clicked() || !keys.is_empty() {
        take_over(view);
    }
    if resp.clicked() {
        let at = resp.interact_pointer_pos().map_or(Vec2::ZERO, |p| p - area.center());
        target = Some(view.toggled(fit, at));
    }
    for k in keys.drain(..) {
        let from = target.unwrap_or(*view);
        target = Some(match k {
            OwnKey::ZoomToggle => from.toggled(fit, resp.hover_pos().map_or(Vec2::ZERO, |p| p - area.center())),
            OwnKey::ZoomIn => from.stepped(1, fit),
            OwnKey::ZoomOut => from.stepped(-1, fit),
            OwnKey::ZoomFit => from.stepped(0, fit),
            OwnKey::FullScreen | OwnKey::Escape => from,
        });
    }
    if let Some(t) = target {
        let t = t.clamped(fit, area.size());
        let (zoom, pan) = g.transition.start(now, (view.zoom, view.pan), (t.zoom, t.pan), frame, zoom::reduced_motion());
        *view = View { zoom, pan };
        ctx.request_repaint();
    }
    // fitted stays fitted: a gesture that ended a hair above goes back
    if *view != start || g.transition.active() || ctx.input(|i| i.pointer.any_down()) {
        g.moved_at = now;
    }
    if !view.zoomed() && *view != View::default() {
        if now - g.moved_at >= SETTLE {
            let (zoom, pan) = g.transition.start(now, (view.zoom, view.pan), (1.0, Vec2::ZERO), frame, zoom::reduced_motion() || view.zoom > 0.99);
            *view = View { zoom, pan };
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(SETTLE));
        }
    }
    *view = view.clamped(fit, area.size());
    if *view != start {
        crate::second_window_test::view(view.zoom / fit.one_to_one * 100.0, view.pan, g.transition.active());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Vec2 = Vec2::new(1000.0, 500.0);

    #[test]
    fn a_photo_is_fitted_and_100_percent_shows_its_pixels() {
        let f = fit(Vec2::new(6000.0, 4000.0), AREA, 2.0);
        assert_eq!(f.size, Vec2::new(750.0, 500.0));
        // 4000 pixels on 500 points of two pixels each
        assert!((f.one_to_one - 4.0).abs() < 1e-4);
    }

    #[test]
    fn a_click_zooms_to_its_place_and_back() {
        let f = fit(Vec2::new(6000.0, 4000.0), AREA, 2.0);
        let at = Vec2::new(100.0, -50.0);
        let v = View::default().toggled(f, at).clamped(f, AREA);
        assert_eq!(v.zoom, f.one_to_one);
        // the place clicked stays under the pointer
        assert!((at * v.zoom + v.pan - at).length() < 1e-3);
        assert_eq!(v.toggled(f, at), View::default());
        // fewer pixels than the window: nothing to zoom to
        assert_eq!(View::default().toggled(fit(Vec2::new(300.0, 200.0), AREA, 2.0), at), View::default());
    }

    #[test]
    fn keys_step_through_the_percentages() {
        let f = fit(Vec2::new(6000.0, 4000.0), AREA, 2.0);
        // fitted is 25 %: the first step above it is 50 %
        let v = View::default().stepped(1, f);
        assert!((v.zoom / f.one_to_one - 0.5).abs() < 1e-4);
        assert_eq!(v.stepped(-1, f), View::default());
        let top = (0..9).fold(View::default(), |v, _| v.stepped(1, f));
        assert!((top.zoom / f.one_to_one - 4.0).abs() < 1e-4);
        assert_eq!(top.stepped(0, f), View::default());
    }

    #[test]
    fn the_size_on_the_screen_stays_when_the_picture_changes() {
        let at = |zoom| View { zoom, pan: Vec2::new(3.0, 0.0) };
        for (view, before, after, expected) in [
            // fitted stays fitted, small or large
            (View::default(), 0.5, 1.0, View::default()),
            (View::default(), 1.0, 0.5, View::default()),
            (at(8.0), 0.5, 1.0, at(4.0)),
            (at(4.0), 1.0, 0.5, at(8.0)),
            // a stand-in made a little larger, still smaller than the window: it goes on to fitted
            (at(1.5), 0.5, 1.0, View::default()),
        ] {
            assert_eq!(view.rescaled(before, after), expected, "{view:?} {before} {after}");
        }
        let f = fit(Vec2::new(6000.0, 4000.0), AREA, 2.0);
        assert_eq!(f.at(0.5), Fit { size: f.size * 0.5, one_to_one: f.one_to_one * 2.0 });
        // taken over while it grows: the wheel goes on from there, never first to fitted
        assert!((at(0.6).scaled(1.1, f, Vec2::ZERO).zoom - 0.66).abs() < 1e-4);
    }

    #[test]
    fn the_next_photo_shows_the_same_part_also_after_one_of_another_shape() {
        let size = |full| fit(full, AREA, 2.0).size;
        let (wide, coarse, tall) = (size(Vec2::new(6000.0, 4000.0)), size(Vec2::new(1500.0, 1000.0)), size(Vec2::new(4000.0, 6000.0)));
        let mut carried = None;
        let start = View { zoom: 4.0, pan: Vec2::new(900.0, -200.0) };
        // another resolution: the same part in the same place
        let v = start.onward(&mut carried, (wide, 1.0), (coarse, 1.0), AREA);
        assert!((v.pan - start.pan).length() < 1e-2 && v.zoom == 4.0, "{v:?}");
        // a tall one is pushed by its edges, the wide one after it is where it was
        let t = v.onward(&mut carried, (coarse, 1.0), (tall, 1.0), AREA);
        assert_eq!(t, t.clamped(fit(Vec2::new(4000.0, 6000.0), AREA, 2.0), AREA), "no border");
        assert!((t.pan.x - start.pan.x).abs() > 100.0);
        let back = t.onward(&mut carried, (tall, 1.0), (wide, 1.0), AREA);
        assert!((back.pan - start.pan).length() < 1e-2, "{back:?}");
        // moved by hand: that part counts from now on
        let moved = View { pan: Vec2::new(-300.0, 80.0), ..back };
        let v = moved.onward(&mut carried, (wide, 1.0), (tall, 1.0), AREA).onward(&mut carried, (tall, 1.0), (wide, 1.0), AREA);
        assert!((v.pan - moved.pan).length() < 1e-2, "{v:?}");
        // a stand-in at half size: the same size and place on the screen
        let v = moved.onward(&mut carried, (wide, 1.0), (wide, 0.5), AREA);
        assert!(v.zoom == 8.0 && (v.pan - moved.pan).length() < 1e-2, "{v:?}");
        // fitted stays fitted
        assert_eq!(View::default().onward(&mut carried, (wide, 1.0), (tall, 1.0), AREA), View::default());
        assert_eq!(carried, None);
    }

    #[test]
    fn no_empty_border_beside_the_photo() {
        let f = fit(Vec2::new(6000.0, 4000.0), AREA, 2.0);
        let far = View { zoom: 1.2, pan: Vec2::splat(9000.0) }.clamped(f, AREA);
        // 900 points wide in 1000: centred; 600 high in 500: up to 50
        assert_eq!(far.pan, Vec2::new(0.0, 50.0));
    }
}
