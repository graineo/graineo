//! The small bar of the second window: which photo it shows, zoom, full screen. It lies over the photo, appears when the
//! pointer moves there and goes after a moment; a held photo keeps a small pin in its corner instead. What is pressed is
//! left in [`Shared`](crate::second_window::Shared) for the main window ([`Press`]).

use eframe::egui;
use egui::{Rect, Vec2};

use crate::lr;
use crate::second_window::{OwnKey, Shared};
use crate::second_window_mode::Mode;

/// How long (s) the bar stays after the last movement of the pointer.
const STAYS: f64 = 2.0;

/// Pressed in the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Press {
    Mode(Mode),
    FullScreen,
}

/// When the bar goes again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Bar {
    until: f64,
    /// the pointer is on it: it stays
    over: bool,
}

impl Bar {
    /// One pass. Whether the bar is there, and after how long (s) to look again.
    fn pass(&mut self, moved: bool, now: f64) -> (bool, Option<f64>) {
        if moved {
            self.until = now + STAYS;
        }
        let left = self.until - now;
        (self.over || left > 0.0, (left > 0.0 && !self.over).then_some(left + 0.01))
    }
}

/// `percent`: the magnification shown; `zoomed`: more than the whole photo.
pub(crate) fn show(ui: &egui::Ui, s: &mut Shared, percent: f32, zoomed: bool) {
    let ctx = ui.ctx().clone();
    let (moved, there, now) = ctx.input(|i| (i.events.iter().any(|e| matches!(e, egui::Event::PointerMoved(_))), i.pointer.has_pointer(), i.time));
    if !there {
        s.bar.over = false;
    }
    let (visible, again) = s.bar.pass(moved, now);
    if let Some(t) = again {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(t));
    }
    if s.mode == Mode::Hold {
        pin(ui);
    }
    if !visible {
        return;
    }
    let area = egui::Area::new(egui::Id::unique("second-window-bar")).anchor(egui::Align2::CENTER_BOTTOM, [0.0, -16.0]).order(egui::Order::Foreground).fade_in(false).show(&ctx, |ui| {
        egui::Frame::new().fill(lr::PANEL()).stroke(egui::Stroke::new(1.0, lr::RULE())).corner_radius(lr::RADIUS_INNER).inner_margin(6.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = lr::ITEM_GAP;
                let mut mode = s.mode;
                if lr::segmented(ui, &mut mode, &Mode::ALL) {
                    s.pressed.push(Press::Mode(mode));
                }
                let font = egui::TextStyle::Button.resolve(ui.style());
                let width = ui.painter().layout_no_wrap("400 %".into(), font.clone(), lr::TEXT()).size().x + 16.0;
                let (r, resp) = ui.allocate_exact_size(Vec2::new(width, lr::CONTROL_H), egui::Sense::click());
                let on = resp.hovered() || zoomed;
                ui.painter().rect_filled(r, lr::RADIUS_INNER, if resp.hovered() { lr::HOVER_FILL() } else { egui::Color32::TRANSPARENT });
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, format!("{percent:.0} %"), font, if on { lr::TEXT_STRONG() } else { lr::TEXT() });
                lr::tip_key(ui, &resp, "Zoom", "zoom");
                if resp.clicked() {
                    s.keys.push(OwnKey::ZoomToggle);
                    ctx.request_repaint();
                }
                if lr::icon_button_hint(ui, lr::Icon::CornersOut, s.full_screen, &lr::with_shortcut(&crate::tr("Vollbild"), "full_preview")) {
                    s.pressed.push(Press::FullScreen);
                }
            });
        });
    });
    s.bar.over = there && area.response.contains_pointer();
    if !s.pressed.is_empty() {
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

/// The mark of a held photo.
fn pin(ui: &egui::Ui) {
    let area = ui.ctx().content_rect();
    let r = Rect::from_center_size(area.right_top() + Vec2::new(-24.0, 24.0), Vec2::splat(24.0));
    ui.painter().rect_filled(r, lr::RADIUS_INNER, lr::info_box_fill());
    lr::paint_icon(ui.painter(), Rect::from_center_size(r.center(), Vec2::splat(15.0)), lr::Icon::PushPin, lr::info_box_text().0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_goes_after_a_moment_and_then_asks_for_nothing() {
        let mut b = Bar::default();
        assert_eq!(b.pass(false, 5.0), (false, None));
        assert!(b.pass(true, 5.0).0);
        assert!(b.pass(false, 6.9).0);
        assert_eq!(b.pass(false, 7.0), (false, None));
        // it stays under the pointer without asking for frames
        b.pass(true, 8.0);
        b.over = true;
        assert_eq!(b.pass(false, 8.5), (true, None));
        assert_eq!(b.pass(false, 60.0), (true, None));
    }
}
