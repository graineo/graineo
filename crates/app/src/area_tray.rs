//! The frame of a fach with tabs: the one shape the darkroom's
//! and Print's own trays share, built from the blocks of the import and export trays.
//!
//! ```text
//!  FILMLABOR                ⋮     head on the window's ground: title, state line (gold dot when changed), menu
//!  Delta 100 · geändert •
//! ┌──────────────────────────────┐
//! │ top block (optional, fixed)  │   e.g. the darkroom's histogram: a card of its own
//! ├──────────────────────────────┤
//! │ [ Film | Abzug | Abwedeln ]  │   tab row (`lr::tab_row`, symbols when the names do not fit): a card, fixed
//! ├──────────────────────────────┤
//! │ ▾ KORN                     ⋯ │   parts: sections as cards of the column, as in the Edit panel (`Parts::part`):
//! ├──────────────────────────────┤   header with arrow, title in capitals and menu, one gap between the cards; the
//! │ ▸ FARBTON                  ⋯ │   open state is remembered like a section's (scrolls, its bar at the rail's side)
//! ├──────────────────────────────┤
//! │ foot (optional, fixed)       │   e.g. "Drucken …" of Print, under the scroll area on every tab
//! └──────────────────────────────┘
//! ```
//!
//! The frame owns no state of the area: the chosen tab is the caller's (`selected`), what the parts show is drawn by
//! the caller's closures. The same frame serves a left and a right fach (`AreaTray::side`).

use eframe::egui;

use crate::{lr, panel_zones::Side};

/// One tab: its German name (translation key) and the symbol shown when the names do not fit.
#[derive(Clone, Copy)]
pub(crate) struct Tab {
    pub name: &'static str,
    pub icon: lr::Icon,
}

/// Width of the button that leads out: the same for every target.
const BACK_W: f32 = 98.0;
/// Between the state line and a fixed card below it.
const STATE_GAP: f32 = 10.0;

/// What the head's menu or state line asked for this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Out {
    /// the index of the menu entry chosen ([`AreaTray::menu`])
    pub menu: Option<usize>,
    /// the action symbol next to the menu ([`AreaTray::head_button`]) was clicked
    pub action: bool,
    /// the button that leads out ([`AreaTray::back`]) was clicked
    pub back: bool,
    /// the state line was clicked (it opens the tab it speaks of)
    pub state_clicked: bool,
    /// the tab chosen this frame
    pub tab: Option<usize>,
}

/// A fach with a head and tabs, built up with the methods and drawn with [`AreaTray::show`].
pub(crate) struct AreaTray<'a> {
    /// names the area in the open-state keys and ids ("darkroom", "print")
    id: &'static str,
    title: &'a str,
    tabs: &'a [Tab],
    state: Option<(String, bool)>,
    /// end of the state line that is never cut
    state_end: String,
    menu: &'a [&'static str],
    /// symbol button left of the menu: (icon, tip as German key, enabled)
    action: Option<(lr::Icon, &'static str, bool)>,
    /// framed button at the right end of the head that leaves the area: (text, tip)
    back: Option<(&'static str, String)>,
    side: Option<Side>,
    scroll_to: Option<f32>,
    /// a fixed block (the darkroom's histogram) stands above the tab row
    has_top: bool,
    /// the fixed block is a plain row on the window's ground (no card around it)
    top_row: bool,
}

impl<'a> AreaTray<'a> {
    /// A fach of the area `id`, titled `title` (German key, shown in capitals), with `tabs`.
    pub fn new(id: &'static str, title: &'a str, tabs: &'a [Tab]) -> Self {
        AreaTray { id, title, tabs, state: None, state_end: String::new(), menu: &[], action: None, back: None, side: None, scroll_to: None, has_top: false, top_row: false }
    }

    /// The state line under the title (`text` translated); `modified` puts the gold dot behind it.
    pub fn state(mut self, text: impl Into<String>, modified: bool) -> Self {
        self.state = Some((text.into(), modified));
        self
    }

    /// The state line of a name and a number: only the name is shortened, in its middle.
    pub fn state_counted(mut self, name: &str, count: &str) -> Self {
        self.state_end = format!(" · {count}");
        self.state(name, false)
    }

    /// An always visible symbol button in the head, left of the menu ⋮; chosen: [`Out::action`]. Greyed out when `enabled` is false.
    pub fn head_button(mut self, icon: lr::Icon, tip: &'static str, enabled: bool) -> Self {
        self.action = Some((icon, tip, enabled));
        self
    }

    /// A framed button at the right end of the head that leads out of the area; pressed: [`Out::back`]. (A fach with
    /// one has neither symbol nor menu there.)
    pub fn back(mut self, text: &'static str, tip: String) -> Self {
        self.back = Some((text, tip));
        self
    }

    /// Entries (German keys) of the menu ⋮ in the head; chosen: [`Out::menu`]. No entries, no ⋮.
    pub fn menu(mut self, entries: &'a [&'static str]) -> Self {
        self.menu = entries;
        self
    }

    /// A fixed block stands above the tab row (`show_with`'s `top`), a card of its own.
    pub fn top_block(mut self) -> Self {
        self.has_top = true;
        self
    }

    /// Like [`AreaTray::top_block`], but the block is a plain row on the window's ground, as wide as the cards
    /// (e.g. a template menu with its buttons): no card of its own, one gap below it.
    pub fn top_row(mut self) -> Self {
        self.has_top = true;
        self.top_row = true;
        self
    }

    /// Scroll the tab's list to `px` this frame (test hooks).
    pub fn scroll_to(mut self, px: Option<f32>) -> Self {
        self.scroll_to = px;
        self
    }

    /// The fach stands on `side` of a panel of the main window: its scroll bar stands at the photo's side
    /// (`TrayHost::home`) and the panel's height need is noted. Without: a free-standing fach (the widget gallery).
    pub fn side(mut self, side: Side) -> Self {
        self.side = Some(side);
        self
    }

    /// Draw the fach: the head, then one card over the rest of the height with the tab row, the scrolling `body` of
    /// the chosen tab (its index and the [`Parts`] to draw parts with) and, fixed below it, `foot`.
    pub fn show(self, ui: &mut egui::Ui, selected: &mut usize, foot: Option<&mut dyn FnMut(&mut egui::Ui)>, body: impl FnOnce(&mut egui::Ui, usize, &Parts)) -> Out {
        self.show_with(ui, selected, &mut (), |_, _| {}, foot, |ui, tab, parts, _| body(ui, tab, parts))
    }

    /// [`AreaTray::show`] with a context `cx` handed to both `top` (a fixed block over the tab row: it does not scroll and
    /// stays on every tab, e.g. the darkroom's histogram) and `body`, so both may use the same owner of the state.
    pub fn show_with<C>(self, ui: &mut egui::Ui, selected: &mut usize, cx: &mut C, top: impl FnOnce(&mut egui::Ui, &mut C), foot: Option<&mut dyn FnMut(&mut egui::Ui)>, body: impl FnOnce(&mut egui::Ui, usize, &Parts, &mut C)) -> Out {
        let mut out = Out::default();
        *selected = (*selected).min(self.tabs.len().saturating_sub(1));
        self.head(ui, &mut out);
        let parts = Parts { area: self.id };
        // every element of the fach has the edges of the cards in the scroll area: the bar's band (left of the stack in a
        // fach, right of it in a left one) stays empty above and below it as well
        let (band_l, band_r) = match self.side {
            Some(Side::Right) => (lr::SCROLL_BAND, 0.0),
            Some(Side::Left) => (0.0, lr::SCROLL_BAND),
            None => (0.0, 0.0),
        };
        let full = ui.available_rect_before_wrap();
        let fixed_rect = egui::Rect::from_min_max(egui::pos2((full.left() + band_l).min(full.right()), full.top()), egui::pos2((full.right() - band_r).max(full.left()), full.bottom()));
        let mut fixed = ui.new_child(egui::UiBuilder::new().max_rect(fixed_rect).layout(egui::Layout::top_down(egui::Align::Min)));
        // fixed blocks above the scrolling parts, each a card of its own like the pinned histogram of Develop
        if self.has_top && self.top_row {
            top(&mut fixed, cx);
            fixed.add_space(crate::sections::card::gap());
        } else if self.has_top {
            crate::sections::card::card(&mut fixed, |ui| top(ui, cx));
        }
        if !self.tabs.is_empty() {
            crate::sections::card::card(&mut fixed, |ui| {
                let icons: Vec<(&str, lr::Icon)> = self.tabs.iter().map(|t| (t.name, t.icon)).collect();
                if let Some(i) = lr::tab_row(ui, *selected, &icons) {
                    *selected = i;
                    out.tab = Some(i);
                }
            });
        }
        // the cursor of the fach goes down to where the fixed blocks end
        let used = (fixed.cursor().top() - full.top()).max(0.0);
        ui.allocate_exact_size(egui::vec2(full.width(), used), egui::Sense::hover());
        // the foot is a fixed card below the scroll area: its height is the one measured in the last frame
        let foot_id = ui.scope_id().with(("area-foot-h", self.id));
        let foot_h: f32 = if foot.is_some() { ui.ctx().data(|d| d.get_temp(foot_id)).unwrap_or(40.0) } else { 0.0 };
        let avail = ui.available_rect_before_wrap();
        let gap = if foot.is_some() { crate::sections::card::gap() } else { 0.0 };
        let scroll_rect = egui::Rect::from_min_max(avail.min, egui::pos2(avail.right(), (avail.bottom() - foot_h - gap).max(avail.top())));
        let tab = *selected;
        let mut scroll_ui = ui.new_child(egui::UiBuilder::new().max_rect(scroll_rect).layout(egui::Layout::top_down(egui::Align::Min)));
        scroll_ui.set_clip_rect(ui.clip_rect().intersect(scroll_rect));
        // the parts are the cards of a column as in the Edit panel: the quiet fill below the last one reaches down to the
        // foot on both sides (a sidebar always reaches the bottom, shorter content leaves the fill, longer scrolls)
        let mut host = crate::sections::host::TrayHost::new(&scroll_ui).id_salt(("area-tray", self.id, tab)).no_sticky();
        if let Some(side) = self.side {
            host = host.home(side, foot_h + gap);
        }
        host = host.offset(self.scroll_to);
        host.show(&mut scroll_ui, |ui| {
            // nothing may widen the fach past its width: the content ends at the visible edge
            let visible = ui.clip_rect().right() - ui.max_rect().left();
            ui.set_max_width(ui.available_width().min(visible));
            (body(ui, tab, &parts, cx), false)
        });
        if let Some(foot) = foot {
            let foot_rect = egui::Rect::from_min_max(egui::pos2((avail.left() + band_l).min(avail.right()), (scroll_rect.bottom() + gap).min(avail.bottom())), egui::pos2((avail.right() - band_r).max(avail.left()), avail.bottom()));
            let mut f = ui.new_child(egui::UiBuilder::new().max_rect(foot_rect).layout(egui::Layout::top_down(egui::Align::Min)));
            let top = f.cursor().top();
            crate::sections::card::card(&mut f, |ui| foot(ui));
            let measured = f.min_rect().bottom() - top;
            if (measured - foot_h).abs() > 0.5 {
                ui.ctx().data_mut(|d| d.insert_temp(foot_id, measured));
                // laid out again before the frame is shown: a foot that grew (a message line) never sticks out of the window
                ui.ctx().request_discard("area foot height changed");
                ui.ctx().request_repaint();
            }
        }
        ui.allocate_rect(avail, egui::Sense::hover());
        out
    }

    /// The head on the window's ground, flush with the titles of the card below: title, ⋮, state line.
    fn head(&self, ui: &mut egui::Ui, out: &mut Out) {
        ui.add_space(6.0);
        let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::hover());
        let left = row.left() + crate::sections::card::PAD;
        let g = lr::caps(ui.painter(), crate::tr(self.title), lr::semibold(lr::UI_SIZE), lr::TEXT_STRONG());
        ui.painter().galley(egui::pos2(left, row.center().y - g.size().y / 2.0), g, lr::TEXT_STRONG());
        if let Some((text, tip)) = &self.back {
            let size = egui::vec2(BACK_W, lr::DRAWN_ICON_BUTTON.y);
            let button = egui::Rect::from_min_size(egui::pos2(row.right() - size.x - lr::SCROLL_BAND, row.center().y - size.y / 2.0), size);
            let mut place = ui.new_child(egui::UiBuilder::new().id_salt(("area-back", self.id)).max_rect(button));
            let r = lr::secondary_button_sized(&mut place, None, crate::tr(text), size.x, size.y);
            lr::hover_tip(ui, &r, tip);
            out.back = r.clicked();
        }
        if let Some((icon, tip, enabled)) = self.action {
            let right = if self.menu.is_empty() { row.right() - 4.0 } else { row.right() - lr::DRAWN_ICON_BUTTON.x - 4.0 };
            let button = egui::Rect::from_center_size(egui::pos2(right - lr::DRAWN_ICON_BUTTON.x / 2.0, row.center().y), lr::DRAWN_ICON_BUTTON);
            let r = ui.interact(button, ui.scope_id().with(("area-action", self.id)), egui::Sense::click());
            if enabled {
                lr::head_button_paint(ui.painter(), button, icon, r.hovered());
                lr::hover_tip(ui, &r, crate::tr(tip));
                out.action = r.clicked();
            } else {
                lr::paint_icon(ui.painter(), egui::Rect::from_center_size(button.center(), egui::vec2(14.0, 14.0)), icon, lr::TEXT_DIM().gamma_multiply(0.4));
            }
        }
        if !self.menu.is_empty() {
            let button = egui::Rect::from_center_size(egui::pos2(row.right() - lr::DRAWN_ICON_BUTTON.x / 2.0 - 4.0, row.center().y), lr::DRAWN_ICON_BUTTON);
            let r = ui.interact(button, ui.scope_id().with(("area-menu", self.id)), egui::Sense::click());
            lr::head_button_paint(ui.painter(), button, lr::Icon::DotsThreeVertical, r.hovered());
            lr::hover_tip(ui, &r, crate::tr("Weitere Aktionen"));
            egui::Popup::menu(&r).align(egui::RectAlign::BOTTOM_END).show(|ui| {
                for (i, entry) in self.menu.iter().enumerate() {
                    if lr::menu_item(ui, crate::tr(entry), "", true) {
                        out.menu = Some(i);
                    }
                }
            });
        }
        let mut used = 6.0 + 28.0;
        if let Some((text, modified)) = &self.state {
            let (line, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 16.0), egui::Sense::click());
            let color = if resp.hovered() { lr::TEXT() } else { lr::TEXT_DIM() };
            let font = egui::FontId::monospace(lr::SMALL_SIZE);
            let width = (line.right() - left - if *modified { 14.0 } else { 4.0 }).max(20.0);
            let full = format!("{text}{}", self.state_end);
            let shown = if self.state_end.is_empty() {
                full.clone()
            } else {
                let end = ui.painter().layout_no_wrap(self.state_end.clone(), font.clone(), color).size().x;
                format!("{}{}", lr::middle_ellipsis_font(ui.painter(), text, &font, width - end), self.state_end)
            };
            if shown != full {
                lr::hover_tip(ui, &resp, &full);
            }
            // a long state is cut with "…" (the dot stays visible)
            let mut job = egui::text::LayoutJob::simple_singleline(shown, font, color);
            job.wrap = egui::text::TextWrapping { max_width: width, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
            let g = ui.painter().layout_job(job);
            let text_w = g.size().x;
            ui.painter().galley(egui::pos2(left, line.center().y - g.size().y / 2.0), g, color);
            if *modified {
                ui.painter().circle_filled(egui::pos2(left + text_w + 8.0, line.center().y), 2.5, lr::GOLD());
            }
            out.state_clicked = resp.clicked();
            used += 16.0;
        }
        // as high as the rails' own tray headers, so both sides start their cards on one line
        ui.add_space((crate::tool_rail::HEAD_SKIP - used).max(0.0));
        // a state line has the same air to a fixed card below it on both sides (their columns space their rows differently)
        if self.state.is_some() && self.has_top {
            ui.add_space((STATE_GAP - 2.0 * ui.spacing().item_spacing.y).max(0.0));
        }
    }
}

/// The parts of a tab: each is a standard section of the sidebars (`sections::card::local_section_card`: a card of the column, as in the Edit panel): header with
/// arrow, title in capitals and the menu ⋯, the rows in the card below; open or closed is remembered like a section's.
pub(crate) struct Parts {
    area: &'static str,
}

/// What a part looks like.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PartOptions {
    /// differs from its start (change dot behind the title, the reset of the section's menu)
    pub modified: bool,
    /// open until the user closed it
    pub open_at_start: bool,
}

impl Parts {
    fn salt(&self, key: &str) -> String {
        format!("{}-{}", self.area, key)
    }

    /// The key a part's open state is remembered under (`sections::runtime`, kept across sessions).
    pub(crate) fn memory_key(&self, key: &str) -> String {
        format!("local/{}", self.salt(key))
    }

    /// One part: a section titled `title` (German key) with `body` in its card while it is open. Returns whether the
    /// section was reset (double click, ⌥-click, menu ⋯).
    pub fn part(&self, ui: &mut egui::Ui, key: &str, title: &str, options: PartOptions, body: impl FnOnce(&mut egui::Ui)) -> bool {
        crate::sections::card::local_section_card(ui, &self.salt(key), title, options.open_at_start, options.modified, body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_remember_their_open_state_under_the_area() {
        let parts = Parts { area: "darkroom" };
        assert_eq!(parts.memory_key("grain"), "local/darkroom-grain");
    }
}
