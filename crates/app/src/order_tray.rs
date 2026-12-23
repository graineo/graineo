//! The fach ORDNEN (right rail, library only): the controls of the own sequence of a collection – chapters, photos set
//! aside, the story band. The cards and everything they write live in `grid_order_tray.rs` next to the grid code they
//! share; this file is the fach's place in the tool rail.

use eframe::egui;

use crate::workspace::ToolTab;
use crate::App;

impl App {
    /// The fach: its cards in one column.
    pub(crate) fn order_tray(&mut self, ui: &mut egui::Ui, side: crate::panel_zones::Side) {
        let host = crate::sections::host::TrayHost::new(ui).id_salt(("order-tray", side == crate::panel_zones::Side::Left)).no_sticky().home(side, 0.0);
        host.show(ui, |ui| {
            self.lib.order_cards(ui);
            ((), false)
        });
    }

    /// Is the fach offered now: in the library grid, with a collection shown in its own order.
    pub(crate) fn order_offered(&self) -> bool {
        self.in_grid() && !self.in_people() && self.lib.order_available()
    }

    /// Show the fach (the photo menu's "Im Fach ordnen").
    pub(crate) fn open_order_tray(&mut self) {
        if self.order_offered() {
            self.choose_tool(ToolTab::Order);
        }
    }
}
