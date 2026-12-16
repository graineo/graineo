//! The side panels of the module Print in the main layout (P5a, `docs/plan-p5a-dunkelkammer-schiene.md`, step S7b):
//! on the left the rail of the area (the home fach DRUCKEN, the library, Look, Import, Export, Activity; `left_host.rs`)
//! and beside it the fach chosen there; in the middle the page preview; on the right only the page overview
//! (`print_pages.rs`), never the Develop tray (the print is made of a finished photo, Develop beside it would be a
//! circle). F7 shows and hides the left fach, F8 the page overview. Esc never leaves Print.

use eframe::egui;
use egui::Rect;
use print::layout::Layout;

use crate::panel_zones::{self as zones, Side};
use crate::tool_placement::View;
use crate::{lr, App};

impl App {
    /// The rail and the left fach of Print, drawn before the middle (the page overview is drawn by the caller).
    /// `pages_w`: the width the page overview takes now (it leaves the photo less room).
    pub(super) fn print_left_panels(&mut self, ui: &mut egui::Ui, l: &Layout, pages_w: f32) {
        let ctx = ui.ctx().clone();
        let bottom_gap = lr::GAP_I;
        // the stored width (and the test hooks' `GRAINEO_LEFT_WIDTH`) of the left fach
        self.fit_panels(&ctx, true, true);
        let open = !self.print_room.left_closed;
        if let Some(r) = self.print_room.left_rect.filter(|_| lr::slide(&ctx, "print-left", open) >= 0.999) {
            let spec = crate::panel_width::Panel::Left.spec();
            let cap = (ctx.content_rect().width() - crate::panel_width::PHOTO_MIN - crate::rail_labels::width() - pages_w - 6.0 * lr::GAP).max(spec.min);
            let y = egui::Rangef::new(r.top(), r.bottom() - bottom_gap as f32);
            self.panel_now.left = crate::panel_width::grip(&ctx, crate::panel_width::Panel::Left, r.left(), 1.0, y, &mut self.panel_widths.left, self.panel_now.left, cap);
        }
        let left_w = self.panel_now.left;
        self.print_room.left_rect = None;
        self.left_rail_panel(ui, bottom_gap as i8);
        // a rail click can change the home fach during this frame
        zones::set_left_home_tray(self.placement.view(View::Print).left_tool().is_some());
        let t = lr::slide(&ctx, "print-left", open);
        if t > 0.001 {
            let outer = egui::Margin { right: lr::GAP_I, bottom: bottom_gap as i8, ..Default::default() };
            let r = egui::Panel::left("print-links").show_separator_line(false).resizable(false).exact_size((left_w + lr::GAP) * t).frame(egui::Frame::new().outer_margin(outer)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                lr::slid(ui, egui::vec2(left_w, 0.0), true, |ui| self.print_left_fach(ui, l));
            }).response.rect;
            crate::layout_probe::note("fach", r);
            self.print_room.left_rect = Some(r);
        }
    }

    /// The fach beside the rail: the home fach DRUCKEN, or the global tray chosen in the rail.
    fn print_left_fach(&mut self, ui: &mut egui::Ui, l: &Layout) {
        let ctx = ui.ctx().clone();
        let full: Rect = ui.available_rect_before_wrap();
        ui.allocate_rect(full, egui::Sense::hover());
        match self.placement.view(View::Print).left_tool() {
            Some(tool) => {
                let parts = zones::layout(&ctx, Side::Left, full);
                for (i, z) in parts.iter().enumerate().skip(1) {
                    zones::zone_surface(ui, Side::Left, i, *z);
                }
                zones::register(Side::Left, 0, parts[0], parts[0], ui.layer_id());
                let mut actions = Vec::new();
                ui.scope_builder(egui::UiBuilder::new().max_rect(parts[0]).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                    actions = lr::bounded(ui, |ui| self.tool_tray(ui, Side::Left, tool));
                });
                self.library_actions(actions);
            }
            None => {
                ui.scope_builder(egui::UiBuilder::new().max_rect(full).layout(egui::Layout::top_down(egui::Align::Min)), |ui| self.print_fach(ui, l));
            }
        }
    }

    /// F7 and F8 in Print: the left fach and the page overview.
    pub(super) fn print_panel_keys(&mut self, ctx: &egui::Context) {
        // Tab (the app's input hook keeps it from egui): both panels away, or back when none is shown – like the
        // side panels of the other areas
        if self.tab_pressed.take().is_some() {
            let any_open = !self.print_room.left_closed || !self.print_pages_hidden();
            if any_open != self.print_room.left_closed {
                self.print_toggle_left();
            }
            if any_open != self.print_pages_hidden() {
                self.print_toggle_pages();
            }
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F7)) {
            self.print_toggle_left();
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F8)) {
            self.print_toggle_pages();
        }
    }

    /// The left fach on/off (F7, the rail's arrow).
    pub(crate) fn print_toggle_left(&mut self) {
        self.print_room.left_closed = !self.print_room.left_closed;
    }
}
