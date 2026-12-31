//! Shared tool buttons and the context-menu move command for both rails.

use eframe::egui;
use crate::{lr, panel_zones::Side, tool_table, workspace::ToolTab, App};

impl App {
    /// Draw task trays (only the Activity is left since 1.9.4), independently of photo availability.
    /// `bottom_up`: the surrounding layout stacks from the bottom (the buttons are then added in reverse order).
    pub(crate) fn task_rail_buttons(&mut self, ui: &mut egui::Ui, side: Side, active: Option<ToolTab>, open: bool, bottom_up: bool) -> Option<ToolTab> {
        let view = self.area_view();
        let mut chosen = None;
        let on_side: Vec<ToolTab> = tool_table::ALL.into_iter().filter(|t| self.placement.view(view).side(*t) == side).collect();
        for tool in task_draw_order(&on_side, bottom_up) {
            let tip = tool_table::tooltip(tool);
            let (clicked, _) = self.rail_tool_button(ui, tool, side, open && active == Some(tool), true, false, &tip);
            if clicked { chosen = Some(tool); }
        }
        chosen
    }

    pub(crate) fn task_rail_rule(ui: &mut egui::Ui) {
        ui.add_space(4.0);
        let (r, _) = ui.allocate_exact_size(egui::vec2(24.0, 1.0), egui::Sense::hover());
        ui.painter().rect_filled(r, 0.0, lr::RULE());
        ui.add_space(4.0);
    }

    /// The button of the second window: bright while it is open.
    pub(crate) fn second_window_button(&mut self, ui: &mut egui::Ui) {
        let label = crate::rail_labels::on().then_some("2. Fenster");
        let resp = lr::rail_switch_button(ui, lr::Icon::CopySimple, label, crate::second_window::is_on());
        lr::tip_key(ui, &resp, "Zweites Fenster", "second_window");
        if resp.clicked() {
            self.toggle_second_window(ui.ctx());
        }
        let mode = self.second_window.mode();
        let mut chosen = None;
        let mut screen = None;
        resp.context_menu(|ui| {
            let screens = crate::external_screen::desktop();
            lr::tool_menu(ui, 400.0, |ui, menu| {
                for (m, name) in crate::second_window_mode::Mode::ALL {
                    let key = if m == crate::second_window_mode::Mode::Hold { crate::shortcuts::display("second_window_hold") } else { String::new() };
                    if menu.row(ui, None, None, &crate::tr(name), &key, mode == Some(m)) {
                        chosen = Some(m);
                        ui.close();
                    }
                }
                if screens.len() > 1 {
                    ui.separator();
                    for s in &screens {
                        if menu.row(ui, None, None, &s.name, "", self.second_window.screen() == Some(s.id)) {
                            screen = Some(s.clone());
                            ui.close();
                        }
                    }
                }
            });
        });
        if let Some(s) = screen {
            self.second_window_go(ui.ctx(), s);
        }
        if chosen.is_some() {
            self.second_window_choose(ui.ctx(), chosen);
        }
    }

    pub(crate) fn rail_tool_button(&mut self, ui: &mut egui::Ui, tool: ToolTab, side: Side, active: bool, enabled: bool, marked: bool, tip: &str) -> (bool, egui::Rect) {
        // a fach of the open photo (the look) stays greyed in the grid, in its place: it would act on the active photo
        // only, which reads like an action on the selection
        // (in Print likewise while no photo is open: the fach would stand empty on "Wird geladen …", the print's
        // selection being photos of the library, not the open one)
        let view = self.area_view();
        // the grid's own trays need no open photo: ORDNEN works on the collection, Info shows the library's active
        // photo (after a start none is an entry yet: Info could not be reached again from ORDNEN)
        let enabled = enabled || tool == ToolTab::Order || (tool == ToolTab::Info && self.in_grid());
        let grid_blocked = tool_table::get(tool).photo_only
            && (view == crate::tool_placement::View::Library || (view == crate::tool_placement::View::Print && self.current.is_none()));
        let blocked_tip = grid_blocked.then(|| lr::with_shortcut(&crate::trf!("{tool}: nur bei geöffnetem Foto", tool = crate::tr(tool_table::get(tool).title)), "single_photo_d"));
        let (enabled, tip) = if grid_blocked { (false, blocked_tip.as_deref().unwrap_or(tip)) } else { (enabled, tip) };
        let movable = tool_table::get(tool).allow_left && !self.area_view().is_area();
        let mut state_tip = None;
        let mut alpha = 1.0;
        let mut dot = None;
        if tool == ToolTab::Activity {
            let tasks = self.activities();
            let signal = crate::activity::rail_signal(&tasks);
            let unseen = self.notes.unseen(self.lib.import_note_id());
            let mut text = tool_table::tooltip(tool);
            if signal == crate::activity::RailSignal::Background {
                let status = if tasks.len() == 1 { crate::tr("1 Hintergrundaufgabe").to_string() } else { crate::trf!("Hintergrund: {n} Aufgaben", n = tasks.len()) };
                text.push_str(&format!("\n{status}"));
            } else if let Some(summary) = crate::activity::summary(&tasks) { text.push_str(&format!("\n{summary}")); }
            if unseen { text.push_str(&format!("\n{}", if self.notes.unseen_fault { crate::tr("Fehler") } else { crate::tr("Erledigt") })); }
            state_tip = Some(text);
            let (pulse, repaint) = crate::activity::rail_pulse(signal, ui.input(|i| i.time));
            alpha = pulse;
            if let Some(delay) = repaint { ui.ctx().request_repaint_after(delay); }
            if unseen { dot = Some(lr::STATE_WARN()); }
            else if signal == crate::activity::RailSignal::Background { dot = Some(lr::TEXT_DIM()); }
        }
        let label = (side == Side::Left && crate::rail_labels::on()).then(|| tool_table::get(tool).title);
        // the left rail reads the one rule (`rail_rules`); the right one has its own state
        let marker = match side {
            Side::Left => crate::rail_rules::rail_state(self.rail_snapshot()).of_tool(tool).map(|m| (side, m == crate::rail_rules::Mark::Block)),
            Side::Right => (self.tool_rail_active() == tool).then_some((side, self.show_right || self.peek[3])),
        };
        if side == Side::Left { if let Some((_, block)) = marker { crate::layout_probe::note_mark(crate::ui_memory::tool_key(tool), if block { "block" } else { "stroke" }); } }
        let response = lr::tool_rail_button_labeled_marker(ui, tool_table::get(tool).icon, label, active, enabled, marked, state_tip.as_deref().unwrap_or(tip), movable, alpha, marker);
        if let Some(color) = dot { ui.painter().circle_filled(response.rect.right_top() + egui::vec2(-7.0, 6.0), 2.5, color); }
        crate::sections::interact::tool_button(ui.ctx(), side, tool, &response);
        let mut move_tool = false;
        if movable {
            response.context_menu(|ui| {
                if lr::menu_item(ui, crate::tr("Auf die andere Seite"), "", true) {
                    move_tool = true;
                    ui.close();
                }
            });
        }
        if move_tool {
            let view = self.placement_view();
            let destination = if side == Side::Left { Side::Right } else { Side::Left };
            let target = if destination == Side::Left { crate::panel_width::Panel::Left } else { crate::panel_width::Panel::Right };
            if !self.request_panel_space(target) { return (false, response.rect); }
            if self.placement.move_to(view, tool, destination) {
                self.placement.view_mut(view).select(tool);
                if destination == Side::Right { self.set_right_open(true); }
            }
        }
        (response.clicked() && enabled, response.rect)
    }
}

/// Task trays among `on_side` in the order they are added to the layout: table order (Import, Export, Activity from
/// the top), reversed for a bottom-up layout so that the screen still reads top to bottom in table order.
pub(crate) fn task_draw_order(on_side: &[ToolTab], bottom_up: bool) -> Vec<ToolTab> {
    let mut tasks: Vec<ToolTab> = tool_table::ALL.into_iter().filter(|t| tool_table::get(*t).group == tool_table::Group::Tasks && on_side.contains(t)).collect();
    if bottom_up { tasks.reverse(); }
    tasks
}

#[cfg(test)]
mod task_order_tests {
    use super::*;

    #[test]
    fn tasks_are_drawn_after_the_trays_and_stack_bottom_up() {
        let all = [ToolTab::FilmLook, ToolTab::Activity];
        assert_eq!(task_draw_order(&all, false), vec![ToolTab::Activity]);
        assert_eq!(task_draw_order(&all, true), vec![ToolTab::Activity]);
        assert_eq!(task_draw_order(&[ToolTab::Activity], true), vec![ToolTab::Activity]);
    }
}
