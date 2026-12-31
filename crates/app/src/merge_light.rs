//! "Mit Licht zeigen": the switch of the HDR display over the photo of a merged bracket, the same one as the sun of the
//! photo toolbar and its shortcut. With an HDR display normal ↔ glowing, without one the areas that would glow.

use eframe::egui;
use egui::Rect;

use crate::merge_area::Look;
use crate::{lr, App};

/// A photo area narrower than this shows only the symbol.
const NARROW: f32 = 620.0;
const NAME: &str = "Mit Licht zeigen";

/// The part of the photo area `avail` that the choice of the view is centred in: a narrow one keeps clear of the switch,
/// which is only its symbol there.
pub(crate) fn beside(avail: Rect) -> Rect {
    const SWITCH: f32 = 12.0 + 36.0 + 4.0;
    if avail.width() < NARROW { avail.with_max_x(avail.right() - SWITCH) } else { avail }
}

impl App {
    /// Does the photo on screen show its light now?
    fn light_shown(&self) -> bool {
        if self.hdr_edr() { self.display.hdr_on } else { self.hdr_out.show_glow }
    }

    /// In the merge area only the result of a bracket glows: a single frame has no light of its own, and over the colours
    /// of "Herkunft" the glowing areas would look like one more frame.
    pub(crate) fn merge_shows_light(&self) -> bool {
        self.merge_area.look == Look::Result || self.bracket().is_none()
    }

    /// Why the result has no light to show.
    fn light_locked(&self) -> Option<String> {
        (!self.toolbar_has_hdr()).then(|| crate::lock_reason::off("HDR-Leuchtkraft"))
    }

    /// The switch, floating at the top right of the photo area.
    pub(crate) fn merge_light_switch(&mut self, ctx: &egui::Context, avail: Rect) {
        let locked = self.light_locked();
        let on = locked.is_none() && self.light_shown() && self.merge_shows_light();
        let name = if avail.width() < NARROW { "" } else { crate::tr(NAME) };
        let mut clicked = false;
        egui::Area::new(egui::Id::unique("merge-light")).order(egui::Order::Foreground).pivot(egui::Align2::RIGHT_TOP).fixed_pos(avail.right_top() + egui::vec2(-12.0, 10.0)).constrain(false).show(ctx, |ui| {
            let slot = crate::float_backdrop::reserve(ui.painter());
            let r = egui::Frame::new().inner_margin(5.0).show(ui, |ui| {
                let font = egui::FontId::proportional(lr::UI_SIZE);
                let color = match (&locked, on) {
                    (Some(_), _) => lr::DIMMED(),
                    (None, true) => lr::TEXT_STRONG(),
                    (None, false) => lr::TEXT_DIM(),
                };
                let text = ui.painter().layout_no_wrap(name.to_string(), font, color);
                let width = if name.is_empty() { 26.0 } else { text.size().x + 38.0 };
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 24.0), if locked.is_none() { egui::Sense::click() } else { egui::Sense::hover() });
                if locked.is_none() && resp.hovered() {
                    ui.painter().rect_filled(rect, lr::RADIUS_INNER, lr::gray(0x2a));
                }
                // (as the overlays of the photo toolbar show that they are on)
                if on {
                    ui.painter().rect_filled(Rect::from_min_size(egui::pos2(rect.left() + 6.0, rect.bottom() - 2.0), egui::vec2(14.0, 2.0)), 0.0, lr::TEXT_STRONG());
                }
                lr::paint_icon(ui.painter(), Rect::from_center_size(egui::pos2(rect.left() + 13.0, rect.center().y), egui::vec2(15.0, 15.0)), lr::Icon::Sun, color);
                ui.painter().galley(egui::pos2(rect.left() + 28.0, rect.center().y - text.size().y / 2.0), text, color);
                let what = if self.hdr_edr() { NAME } else { "Leuchtende Bereiche zeigen" };
                lr::hover_tip(ui, &resp, &locked.clone().unwrap_or_else(|| lr::with_shortcut(what, crate::hdr_output_ui::SHORTCUT)));
                clicked = resp.clicked();
            });
            crate::float_backdrop::place_faded(slot, r.response.rect, lr::RADIUS_SURFACE, 1.0);
        });
        if clicked {
            if on || !self.light_shown() {
                self.toggle_hdr_view();
            }
            if !on {
                self.merge_area.look = Look::Result;
            }
        }
    }
}
