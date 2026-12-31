//! The one section API (1.8.0 rebuild):
//!
//! ```ignore
//! let r = Section::new("Weißabgleich")          // title → start state from the register
//!     .changed(wb_changed)                       // change dot, reset, switch shown
//!     .switch(&mut off)                          // on/off switch in the header (optional)
//!     .auto(Auto::WhiteBalance, tip)             // compact automatic button (optional)
//!     .menu_entries(&["Drucker …"])              // own entries of the menu ⋯ (optional)
//!     .menu_block(size_menu)                     // own block at the top of the menu ⋯ (optional)
//!     .show(ui, |ui| { … });
//! if r.reset { … }  if r.action { … }  if r.menu_entry == Some(0) { … }
//! ```
//!
//! [`Section::local`] is a tool's own group (the corrections of a mask): its open state under its salt, its solo group
//! by a fixed name. [`Section::default_open`] overrides the register's start state (test hooks, a start state kept
//! elsewhere). Everything a section needs travels with it: no state is handed over to "the next section with this
//! title" any more.
//!
//! Where a section is drawn (`section_dock::place`): in its tray's slot (a card), in a zone of a side panel, as a
//! floating field, or plainly (outside the trays, inside another section's body). Its one open state lives in the model
//! (`sections::runtime`); egui's collapsing state only animates it. Its header is `sections::head`; clicks, menu
//! commands and gestures come back from there and are turned into model commands here.

use crate::hist_block::AutoUi as _;
use eframe::egui;

use super::head::{self, FieldSpec, Head, HeadCmd, HeadSpec, MenuExtra};
use super::host;
use super::model::{Command, Group};
use engine::auto::Auto;
use crate::lr;

/// A section about to be drawn (builder; [`Section::show`] draws it).
pub struct Section<'a> {
    title: &'a str,
    /// a tool's own group: its group name and salt
    local: Option<(&'static str, &'a str)>,
    changed: bool,
    off: Option<&'a mut bool>,
    auto: Option<(Auto, String, super::head::AutoChip)>,
    link: Option<(String, String)>,
    value: Option<String>,
    plus: Option<(lr::Icon, String)>,
    menu_entries: &'a [&'static str],
    menu_block: Option<fn(&mut egui::Ui)>,
    menu_stays: bool,
    default_open: Option<bool>,
    /// a tool's own section as a card of the column it is drawn in (the parts of the area fächer), not flush in a card
    card: bool,
    /// the body at the full width of the card, not indented under the title (a list that is built like the one of the card above)
    flush_body: bool,
}

/// What happened in a section's header this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SectionResponse {
    /// reset (double click, ⌥-click, menu ⋯ "Zurücksetzen"); a switch was put back on already
    pub reset: bool,
    /// the automatic button was clicked ([`Section::auto`])
    pub action: bool,
    /// the link of the header was clicked ([`Section::link`])
    pub link: bool,
    /// the "+" of the header ([`Section::plus`])
    pub plus: Option<super::head::PlusButton>,
    /// the own menu entry chosen ([`Section::menu_entries`], its index)
    pub menu_entry: Option<usize>,
}

thread_local! {
    /// Title of the fach (tool tray) being drawn, as shown in its head ([`FachTitle`]).
    static FACH_TITLE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Names the fach drawn while it lives: a card of the fach that carries the fach's own title ("LOOK" in the fach
/// "Look") drops its head, so the word is not said twice. The card stays open; the fach head
/// holds the actions.
pub struct FachTitle;

impl FachTitle {
    pub fn set(translated_title: &str) -> FachTitle {
        FACH_TITLE.with(|t| *t.borrow_mut() = Some(translated_title.to_lowercase()));
        FachTitle
    }
}

impl Drop for FachTitle {
    fn drop(&mut self) {
        FACH_TITLE.with(|t| *t.borrow_mut() = None);
    }
}

/// The card `title` repeats the title of the fach it stands in.
fn repeats_fach_title(title: &str) -> bool {
    FACH_TITLE.with(|t| t.borrow().as_deref().is_some_and(|f| f == crate::tr(lr::section_title(title)).to_lowercase()))
}

impl<'a> Section<'a> {
    /// A section titled `title` (German translation key): of the tray drawn now (re-sorted, moved, detached like every
    /// section there), or outside the trays (only open/closed).
    pub fn new(title: &'a str) -> Self {
        Section { title, local: None, changed: false, off: None, auto: None, link: None, value: None, plus: None, menu_entries: &[], menu_block: None, menu_stays: false, default_open: None, card: false, flush_body: false }
    }

    /// A tool's own group (the corrections of a mask, titles that also occur in Edit): its open state under `salt`, its
    /// start state and solo group (`group`) from the register (`registry::LOCAL`); no copy/paste menu and no help card
    /// of the Edit section of the same title.
    pub fn local(salt: &'a str, title: &'a str) -> Self {
        let group = super::registry::local(salt).map_or("local", |(g, _)| g);
        Section { local: Some((group, salt)), ..Section::new(title) }
    }

    /// Something in the section differs from its default: the change dot, the reset, the switch shown.
    pub fn changed(mut self, changed: bool) -> Self {
        self.changed = changed;
        self
    }

    /// An on/off switch in the header: the section temporarily off (`*off`) without losing its values.
    pub fn switch(mut self, off: &'a mut bool) -> Self {
        self.off = Some(off);
        self
    }

    /// The compact automatic button in the header: the symbol of `auto` and "Auto" (only the
    /// symbol when the header is narrow); `tip` its finished tooltip (with the shortcut, [`auto_tip`]). Clicked:
    /// [`SectionResponse::action`]. Not in a floating field (no room).
    pub fn auto(mut self, auto: Auto, tip: impl Into<String>) -> Self {
        self.auto = Some((auto, tip.into(), super::head::AutoChip::Off));
        self
    }

    /// State of the automatic button of [`Section::auto`] ([`App::auto_chip`](crate::App::auto_chip)): on = the
    /// automatic values are in place (issue #42, `auto_state.rs`), a click restores the values from before; busy = an
    /// automatic setting of the photo is being computed, a click is ignored and the button says so.
    pub fn auto_state(mut self, state: super::head::AutoChip) -> Self {
        if let Some(a) = self.auto.as_mut() {
            a.2 = state;
        }
        self
    }

    /// A quiet link in the header, left of the menu ⋯ ("Alle ›"); `text` and `tip` are translated. Clicked:
    /// [`SectionResponse::link`]. Left out where the header is too narrow.
    pub fn link(mut self, text: impl Into<String>, tip: impl Into<String>) -> Self {
        self.link = Some((text.into(), tip.into()));
        self
    }

    /// The current value (translated text), shown dimmed at the right of the header while the section is closed;
    /// cut with an ellipsis where the title needs the room, the tooltip has the whole text.
    pub fn value(mut self, text: impl Into<String>) -> Self {
        self.value = Some(text.into());
        self
    }

    /// Own entries (translation keys) at the top of the menu ⋯; chosen: [`SectionResponse::menu_entry`].
    pub fn menu_entries(mut self, labels: &'a [&'static str]) -> Self {
        self.menu_entries = labels;
        self
    }

    /// A "+" button in the header before the menu ⋮ (add a folder, create a collection); `tip` is translated. Its state:
    /// [`SectionResponse::plus`]. Left out where the header is too narrow.
    pub fn plus(self, tip: impl Into<String>) -> Self {
        self.action_icon(lr::Icon::Plus, tip)
    }

    /// A symbol button in the header before the menu ⋮ (the "+" of the lists, "import" and "export" of the history); `tip`
    /// is translated. Its state: [`SectionResponse::plus`] (the one button of a header). Left out where the header is
    /// too narrow.
    pub fn action_icon(mut self, icon: lr::Icon, tip: impl Into<String>) -> Self {
        self.plus = Some((icon, tip.into()));
        self
    }

    /// An own block (e.g. a size choice) at the top of the menu ⋯.
    pub fn menu_block(mut self, draw: fn(&mut egui::Ui)) -> Self {
        self.menu_block = Some(draw);
        self
    }

    /// [`Section::menu_block`] of ticks ([`lr::menu_tick`]): the menu stays open while they are clicked; a click outside
    /// or on one of its commands closes it.
    pub fn menu_ticks(mut self, draw: fn(&mut egui::Ui)) -> Self {
        self.menu_stays = true;
        self.menu_block(draw)
    }

    /// A tool's own section ([`Section::local`]) is a card of the column of cards it is drawn in (`sections::card`), like
    /// the sections of a tray, without being placed by a tray.
    pub fn card(mut self) -> Self {
        self.card = true;
        self
    }

    /// The body at the full width of the card instead of under the title.
    pub fn flush_body(mut self) -> Self {
        self.flush_body = true;
        self
    }

    /// Open at the start (never opened or closed) instead of the register's start state: test hooks, a start state kept
    /// elsewhere.
    pub fn default_open(mut self, open: bool) -> Self {
        self.default_open = Some(open);
        self
    }

    /// Draw the section: header, and the body `add` while open.
    pub fn show<R>(mut self, ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> SectionResponse {
        lr::remember_section(self.title);
        // a section of a tray drawn into a column of cards (`sections::card`): what stands above it that is no section
        // gets its card first; while it is drawn, sections inside its body are part of its card
        let column = (self.local.is_none() && crate::section_dock::in_scope() || self.local.is_some() && self.card) && crate::sections::card::active();
        if column {
            crate::sections::card::close_loose(ui);
        }
        // its level of the context stack (`sections::context`): sections inside it are part of its card, not placed by
        // its tray, their headers do not stick
        let r = super::context::within_section(|| self.placed(ui, column, add));
        if column {
            crate::sections::card::open_loose(ui);
        }
        if r.reset {
            // resetting a section also switches it back on
            if let Some(o) = self.off.as_deref_mut() {
                *o = false;
            }
        }
        r
    }

    /// Where the section lies (`section_dock::place`, the model's place of it) and the host that sets it there
    /// (`sections::host`): its tray's slot, a zone of a side panel, a floating field, or plainly.
    fn placed<R>(&mut self, ui: &mut egui::Ui, column: bool, add: impl FnOnce(&mut egui::Ui) -> R) -> SectionResponse {
        use crate::section_dock::Placement;
        match crate::section_dock::place(ui, self.title, self.local.is_some()) {
            Placement::Plain => self.in_panel(ui, None, column, add),
            Placement::Docked { key } => host::in_tray(ui, &key.clone(), |ui| self.in_panel(ui, Some(key), column, add)),
            Placement::Zone { key, side, zone } => self.in_zone(ui, &key, side, zone, add),
            Placement::Floating { key } => self.floating(ui, &key, add),
        }
    }

    /// The start state: the call's own, else the register's (a tray's section by its tray, others by title or salt);
    /// the test hook `GRAINEO_OPEN_SECTIONS="Aufnahmedetails,…"` (own data folder) opens these at first sight.
    fn start_open(&self, panel: &str) -> bool {
        use super::registry;
        let open = self.default_open.unwrap_or_else(|| match self.local {
            Some((_, salt)) => registry::local(salt).is_none_or(|(_, o)| o),
            None => {
                let tray = (!panel.is_empty()).then_some(panel);
                let known = tray.and_then(|t| registry::default_open(Some(t), self.title)).or_else(|| registry::default_open(None, self.title)).or_else(|| registry::SECTIONS.iter().find(|d| d.title == self.title).map(|d| d.default_open));
                if known.is_none() && cfg!(debug_assertions) && !cfg!(test) {
                    engine::log(&format!("section \"{}\" has no start state in the register (open)", self.title));
                }
                known.unwrap_or(true)
            }
        });
        let salt = self.local.map(|(_, s)| s);
        open || super::test_hooks::listed("GRAINEO_OPEN_SECTIONS", &[self.title, salt.unwrap_or(self.title)])
    }

    /// A section in its panel. `dock`: its key inside a tray (`section_dock`): the whole header is dragged to re-sort
    /// it, move it into a zone or detach it; a click opens/closes it, ⌘-click (Ctrl elsewhere) all sections of its
    /// group. `card`: drawn as a card (`sections::card`). In a zone of a side panel (`panel_zones`) when its tray placed
    /// it there (`sections::context`).
    fn in_panel<R>(&mut self, ui: &mut egui::Ui, dock: Option<String>, card: bool, add: impl FnOnce(&mut egui::Ui) -> R) -> SectionResponse {
        let title = self.title;
        let zone = super::context::current().is_some_and(|c| c.surface == super::context::Surface::Zone);
        let local = self.local;
        let panel = crate::section_dock::panel().unwrap_or_default();
        // open or closed: the model (`sections::runtime`, kept across sessions), else the start state; one state per
        // section wherever it lies (tray, zone, field)
        let memory_key = memory_key(&panel, title, local.map(|(_, s)| s));
        // a section of a tray is keyed by its tray and key, not by the Ui it is drawn into: in a zone it is another
        // Ui, and its animation (and the press of a drag) must go on where it went
        let id = match (local, &dock) {
            (Some((_, salt)), _) => egui::Id::unique(("lr-section-local", salt)),
            (None, Some(_)) => egui::Id::unique(("lr-section", memory_key.as_str())),
            (None, None) => ui.make_persistent_id(("lr-section", title)),
        };
        let mut is_open = crate::sections::runtime::is_open(&memory_key).unwrap_or_else(|| self.start_open(&panel));
        // test hook: every section opened once, one after the other (`section_cycle`; shown only, not stored)
        let cycle = match (&dock, local) {
            (Some(k), _) => crate::section_cycle::wants(ui.ctx(), &panel, k),
            (None, Some((_, salt))) => crate::section_cycle::wants(ui.ctx(), "local", salt),
            _ => None,
        };
        if let Some(o) = cycle {
            is_open = o;
        }
        // egui's collapsing state only animates what the model says; a section not drawn last frame (another tool,
        // another photo) shows the model's state at once instead of animating a change made meanwhile (solo, all
        // closed)
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, is_open);
        state.set_open(is_open);
        let frame_nr = ui.ctx().cumulative_frame_nr();
        let seen_id = id.with("drawn-in-frame");
        let last_seen: Option<u64> = ui.ctx().data(|d| d.get_temp(seen_id));
        if last_seen.is_none_or(|n| n + 1 < frame_nr) {
            ui.ctx().animate_bool_with_time(id, is_open, 0.0);
        }
        ui.ctx().data_mut(|d| d.insert_temp(seen_id, frame_nr));
        // a tool's own groups and panels without tray: the sections drawn into the same group form it
        let group_name = local.map_or_else(|| format!("{:?}", ui.scope_id()), |(g, _)| format!("local:{g}"));
        if dock.is_none() {
            crate::sections::geometry::group_drawn(&group_name, &memory_key);
        }
        // 1.8: a card of its own (`sections::card`) in a column of cards or a zone; elsewhere the fine rule above it
        let card_ground = card.then(|| crate::sections::card::begin(ui, !zone));
        if card && local.is_some() && !zone && self.off.is_none() && repeats_fach_title(title) {
            // headless: the card repeats the title of its fach, so it has no head and is always open
            ui.add_space(crate::sections::card::PAD);
            super::context::body(|| lr::bounded(ui, |ui| add(ui)));
            ui.add_space(crate::sections::card::BOTTOM);
            if let Some(g) = card_ground {
                crate::sections::card::end(ui, g, 1.0);
            }
            return SectionResponse::default();
        }
        if !card && local.is_none() && dock.is_some() {
            rule_above(ui);
        }
        // the caret of the arrow variant: title and body one column further in
        let arrow = card && crate::sections::card::arrows();
        // a part of a full-height card (Activity, Import, Export): flush like the library's sections
        let flat = local.is_some() && crate::sections::card::local_flat();
        let flush = self.flush_body;
        // Test hook (own data folder only): `GRAINEO_SECTIONS_OFF="Effekte,…"` keeps these sections switched off
        if let Some(o) = self.off.as_deref_mut() {
            if super::test_hooks::listed("GRAINEO_SECTIONS_OFF", &[title]) {
                *o = true;
            }
        }
        let auto = self.auto.as_ref().map(|(a, tip, on)| (*a, tip.as_str(), *on));
        let link = self.link.as_ref().map(|(t, tip)| (t.as_str(), tip.as_str()));
        let plus = self.plus.as_ref().map(|(i, t)| (*i, t.as_str()));
        let spec = HeadSpec { title, id, panel: &panel, dock: dock.as_deref(), zone, local: local.is_some(), card, arrow, changed: self.changed, auto, link, value: self.value.as_deref(), plus, extra: MenuExtra { entries: self.menu_entries, block: self.menu_block, stays: self.menu_stays } };
        let mut head = Head::layout(ui, &spec, self.off.as_deref().copied());
        if !zone {
            // opened in solo mode: the header stays where it was clicked while the sections above it close
            crate::section_solo::keep_in_place(ui, id, head.rect.top());
            #[cfg(test)]
            crate::section_solo::note_head_for_test(&memory_key, head.rect, frame_nr);
        }
        let out = head.interact(ui, &spec, self.off.as_deref_mut(), state.is_open());
        let mut reset = out.gesture.reset;
        match (out.cmd, &dock) {
            (Some(HeadCmd::Reset), _) => reset = true,
            (Some(HeadCmd::Help), _) => crate::help::open_card(ui.ctx(), id.with("hilfe")),
            (Some(HeadCmd::Layout), _) => crate::panel_zones::reset(),
            (Some(HeadCmd::ToTop), Some(key)) => {
                let present = crate::sections::geometry::code_order(&panel);
                crate::sections::runtime::apply(Command::ToTop { view: view(), tray: panel.clone(), key: key.clone(), present });
            }
            (Some(HeadCmd::DefaultPlace), Some(key)) => {
                crate::sections::runtime::apply(Command::ToDefaultPlace { tray: panel.clone(), key: key.clone() });
            }
            (Some(c @ (HeadCmd::CloseAll | HeadCmd::OpenAll)), Some(key)) => {
                let (group, present) = group_of(&panel, Some(key), &group_name);
                crate::sections::runtime::set_all(group, c == HeadCmd::OpenAll, present);
            }
            (Some(HeadCmd::Detach), Some(key)) => {
                crate::sections::runtime::apply(Command::Float { view: view(), tray: panel.clone(), key: key.clone(), offset: None });
            }
            _ => {}
        }
        if let Some(opening) = out.gesture.open {
            let g = out.gesture;
            if g.all || g.solo {
                let (group, present) = group_of(&panel, dock.as_deref(), &group_name);
                if g.all {
                    // ⌘-click (Ctrl on Windows/Linux): all sections of the group follow this one (also in solo mode:
                    // an explicit command for the whole group, `section_solo`)
                    crate::sections::runtime::set_all(group, opening, present);
                } else {
                    // solo mode: the others of the group close (in the model, drawn or not)
                    crate::sections::runtime::open_solo(group, &memory_key, present);
                    crate::section_solo::opened(ui.ctx(), id, head.rect.top());
                }
            }
            crate::sections::runtime::set_open(&memory_key, opening);
            state.set_open(opening);
            if out.sticky_click && !opening {
                // closed at its sticky copy (scrolled into its body): its header comes into view at the top instead of
                // staying far above it while the content below moves up
                ui.scroll_to_rect(head.rect, Some(egui::Align::TOP));
            }
            ui.ctx().request_repaint();
        }
        let openness = state.openness(ui.ctx());
        if openness > 0.0 && openness < 1.0 {
            // its height animates: the scroll bar of its tray waits for the end (`sections::host`)
            crate::sections::host::note_resizing();
        }
        // accessibility: the header is reported like egui's collapsing header (disclosure triangle) with its state
        // (open/closed) and its translated title
        let (a11y_open, a11y_title, a11y_on) = (state.is_open(), crate::tr(lr::section_title(title)).to_string(), ui.is_enabled());
        head.resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::DisclosureTriangle, a11y_on, a11y_open, &a11y_title));
        let is_off = self.off.as_deref().copied().unwrap_or(false);
        let ping_id = id.with("off-ping");
        let ping = head::off_ping(ui, ping_id, is_off);
        // the section being dragged leaves a calm gap in its place (its lifted copy follows the pointer); the same
        // while the copy let go glides into its place
        let dragged = dock.as_ref().is_some_and(|k| crate::sections::interact::is_dragging(&panel, k));
        let settling = dock.as_ref().is_some_and(|k| crate::section_dock::settle_paint(ui.ctx(), &panel, k, head.rect));
        head.paint(ui, &spec, openness > 0.5, is_off, ping, dragged, settling);
        // the change dot under the pointer: the names of the changed sliders are collected while the body is drawn
        let dot_hot = head.collect_changed(ui);
        let mut add = Some(add);
        let body = state.show_body_unindented(ui, |ui| {
            let Some(add) = add.take() else { return };
            ui.add_space(lr::SECTION_BODY_TOP);
            super::context::body(|| {
                if is_off || dragged {
                    // disabled: sliders stay usable but look visibly dimmed
                    ui.multiply_opacity(if dragged { 0.4 } else { lr::DIM_OPACITY() });
                }
                // the Edit sections (design): controls at the caret's edge; a tool's own groups (masks): under their title
                if !flush && ((local.is_some() && !flat) || arrow) {
                    ui.spacing_mut().indent = if arrow { crate::sections::card::ARROW_COL } else { head::HEAD_LEAD - lr::TEXT_INSET };
                    if arrow {
                        // only the indent: no guide line down the body
                        ui.visuals_mut().indent_has_left_vline = false;
                    }
                    ui.indent(id.with("body"), |ui| {
                        lr::bounded(ui, |ui| {
                            add(ui);
                        });
                    });
                } else {
                    lr::bounded(ui, |ui| {
                        add(ui);
                    });
                }
            });
            ui.add_space(if card { crate::sections::card::BOTTOM } else { lr::SECTION_BODY_BOTTOM });
        });
        if is_off {
            if let Some(b) = body {
                head::off_ping_note(ui, ping_id, b.response.rect);
            }
        }
        if dot_hot {
            // a closed section: its body is laid out once, invisibly, only to collect the names
            if let Some(add) = add.take() {
                let mut hidden = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()).invisible().id_salt(id.with("changed-names")));
                // drawn as the section's body: sections inside it are not placed, their headers do not stick
                super::context::body(|| {
                    add(&mut hidden);
                });
            }
            head.changed_tip(ui, id);
        }
        state.store(ui.ctx());
        if let Some(g) = card_ground {
            // a dragged section's card fades with it (`placed`)
            let fade = dock.as_deref().map_or(0.0, crate::section_dock::fade_of);
            crate::sections::card::end(ui, g, 1.0 - fade);
        }
        SectionResponse { reset, action: out.action, link: out.link, plus: out.plus, menu_entry: out.menu_entry }
    }

    /// A section moved into a zone of a side panel (`panel_zones`): drawn by its tray's code as always, but into its
    /// slot of the zone ([`host::ZoneHost`]) on the layer of the panels. Header and body are the same as in the tray
    /// (no detach entry there: the header moves it on).
    fn in_zone<R>(&mut self, ui: &mut egui::Ui, key: &str, side: crate::panel_zones::Side, zone: usize, add: impl FnOnce(&mut egui::Ui) -> R) -> SectionResponse {
        let Some((zone_host, zui)) = host::ZoneHost::open(ui, key, side, zone) else {
            return SectionResponse::default();
        };
        // test hook: start collapsed (when never opened or closed)
        if crate::panel_zones::test_closed(zone_host.item()) {
            self.default_open = Some(false);
        }
        let title = self.title;
        zone_host.show(zui, title, |zui| self.in_panel(zui, Some(key.to_string()), true, add))
    }

    /// A detached section as a floating field ([`host::FieldHost`]): header with title, change dot, switch, menu and
    /// collapse (`head::field_row`); moved by its header (`sections::interact`). The section's controls are the same
    /// code as in the panel.
    fn floating<R>(&mut self, ui: &mut egui::Ui, key: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> SectionResponse {
        let title = self.title;
        let panel = crate::section_dock::panel().unwrap_or_default();
        // the section's one open state (`sections::runtime`), the same as in its tray or a zone
        let memory_key = memory_key(&panel, title, None);
        let collapsed = !crate::sections::runtime::is_open(&memory_key).unwrap_or_else(|| self.start_open(&panel));
        let extra = MenuExtra { entries: self.menu_entries, block: self.menu_block, stays: self.menu_stays };
        let changed = self.changed;
        let mut off = self.off.as_deref_mut();
        let field = host::FieldHost { panel: &panel, key, collapsed };
        let head = |ui: &mut egui::Ui, f: host::FieldFrame| {
            let spec = FieldSpec { title, id: f.id, panel: &panel, key, changed, collapsed, pos: f.pos, width: f.width, extra };
            head::field_row(ui, &spec, off.as_deref_mut())
        };
        let Some(out) = field.show(ui, head, |ui| {
            add(ui);
        }) else {
            return SectionResponse::default();
        };
        let id = egui::Id::new(("float-field", panel.as_str(), key));
        if let Some(open) = out.gesture.open {
            crate::sections::runtime::set_open(&memory_key, open);
        }
        match out.cmd {
            Some(HeadCmd::Redock) => {
                crate::sections::runtime::apply(Command::Dock { tray: panel.clone(), key: key.to_string() });
            }
            Some(HeadCmd::Help) => crate::help::open_card(ui.ctx(), id.with("hilfe")),
            Some(HeadCmd::Layout) => crate::panel_zones::reset(),
            _ => {}
        }
        SectionResponse { reset: out.gesture.reset, action: false, link: false, plus: None, menu_entry: out.menu_entry }
    }
}

/// The finished tooltip of a header's automatic button: `tip` (translation key) with the shortcut of `auto`.
pub fn auto_tip(auto: Auto, tip: &str) -> String {
    lr::with_shortcut(&crate::tr(tip), auto.shortcut())
}

/// Air above the rule over a section header (sections of a tray drawn outside a column of cards).
const SECTION_RULE_AIR: f32 = 10.0;

/// Before the header of a docked section that is not drawn as a card (no column of cards around its tray): a fine rule
/// over every header but the first. In the trays the sections are cards (`sections::card`).
fn rule_above(ui: &mut egui::Ui) {
    // the first of its column (no rule above it): in a tray its slot is the tray's top; elsewhere no section was drawn
    // in this `ui` yet this frame
    let first = crate::section_dock::at_tray_top(ui.cursor().top()).unwrap_or_else(|| {
        let key = ui.id().with("lr-prev-section");
        let frame = ui.ctx().cumulative_frame_nr();
        let before = ui.ctx().data(|d| d.get_temp::<u64>(key)) == Some(frame);
        ui.ctx().data_mut(|d| d.insert_temp(key, frame));
        !before
    });
    if !first {
        let at = ui.cursor().left_top();
        let y = at.y + SECTION_RULE_AIR;
        ui.painter().hline(at.x..=at.x + ui.available_width(), y.round() + 0.5, egui::Stroke::new(1.0, lr::RULE()));
        ui.add_space(SECTION_RULE_AIR + 1.0);
    }
}

/// The memory key of a section's open state (`sections::runtime`): `<tray>/<key>` in a tray (also in a zone or a
/// field), `local/<salt>` for a tool's own groups, `panel/<key>` elsewhere.
fn memory_key(panel: &str, title: &str, salt: Option<&str>) -> String {
    match salt {
        Some(salt) => format!("local/{salt}"),
        None => format!("{}/{}", if panel.is_empty() { "panel" } else { panel }, crate::section_dock::key_of(title)),
    }
}

/// The view whose zones the sections of the trays lie in now.
fn view() -> crate::panel_zones::View {
    crate::panel_zones::view().unwrap_or(crate::panel_zones::View::Develop)
}

/// Is section `title` of the tray drawn now open (`None`: never opened or closed, its start state applies)?
pub fn open_now(title: &str) -> Option<bool> {
    let panel = crate::section_dock::panel().unwrap_or_default();
    crate::sections::runtime::is_open(&memory_key(&panel, title, None))
}

/// Open section `title` of the tray drawn now (asked for from elsewhere, e.g. the soft proof switch of Print).
pub fn reveal(title: &str) {
    let panel = crate::section_dock::panel().unwrap_or_default();
    crate::sections::runtime::set_open(&memory_key(&panel, title, None), true);
}

/// The group of a section for solo mode and "all open/closed" and what is drawn of it: a section of a tray lies in
/// its tray in this view, a zone or a field (`sections::model::Group`; present: the tray's sections drawn last pass);
/// any other one belongs to its group `name` ([`Group::Local`]; present: its members drawn in the last pass and this
/// one, `sections::geometry::group_members`).
fn group_of(panel: &str, dock: Option<&str>, name: &str) -> (Group, Vec<String>) {
    match dock {
        Some(key) => (crate::sections::runtime::group_of(view(), panel, key), crate::sections::geometry::code_order(panel)),
        None => {
            (Group::Local(name.to_string()), crate::sections::geometry::group_members(name))
        }
    }
}
