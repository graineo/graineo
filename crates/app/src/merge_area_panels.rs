//! The panels of the merge area (`merge_area.rs`), laid out like the darkroom's: on the left the rail and beside it the
//! frames (or a global fach chosen in the rail), on the right one fach with what the merge is made of. Both widths are
//! those of the other areas.

use eframe::egui;
use egui::{Color32, Rect};

use crate::area_tray::{AreaTray, PartOptions, Parts};
use crate::focus_panel;
use crate::menu::i18n::DeComma as _;
use crate::merge_area::{Look, Order, Stack};
use crate::merge_sections::{self, Head, Item, Tiles};
use crate::merge_foot::{Clicked, Foot};
use crate::merge_kind::Kind;
use crate::merge_space::Space;
use crate::merge_within::Found;
use crate::panel_width::{self, Panel};
use crate::panel_zones::{self as zones, Side};
use crate::{lr, App};

const COLUMNS: usize = 3;
const TILE_GAP: f32 = 5.0;
const BAR_H: f32 = 4.0;

/// The frames in the order of the list.
fn listed(s: &Stack, order: Order) -> Vec<usize> {
    let mut v: Vec<usize> = (0..s.n()).collect();
    match order {
        Order::Sequence => {}
        Order::Share => v.sort_by(|a, b| s.share(*b).unwrap_or(0.0).total_cmp(&s.share(*a).unwrap_or(0.0))),
        Order::Notable => v.retain(|i| s.notable(*i) || s.empty(*i)),
    }
    v
}

impl App {
    /// The strips at the window's edges: a click closes and opens a side.
    pub(crate) fn merge_area_edges(&mut self, ui: &mut egui::Ui, full: bool) {
        if !self.merge_area_active() || full || self.merge_area.image_only {
            return;
        }
        if crate::edge_strip(ui, "ma-edge-left", crate::Edge::Left, !self.merge_area.left_closed) {
            self.merge_area_toggle(Side::Left);
        }
        if crate::edge_strip(ui, "ma-edge-right", crate::Edge::Right, !self.merge_area.right_closed) {
            self.merge_area_toggle(Side::Right);
        }
    }

    pub(crate) fn merge_area_panels(&mut self, ui: &mut egui::Ui, bottom_gap: i8) {
        if !self.merge_area_active() {
            self.merge_area.column_rects = [None, None];
            return;
        }
        let ctx = ui.ctx().clone();
        let prev = std::mem::take(&mut self.merge_area.column_rects);
        let shown = !self.merge_area.image_only;
        let y = |r: Rect| egui::Rangef::new(r.top(), r.bottom() - bottom_gap as f32);
        if let Some(r) = prev[0].filter(|_| lr::slide(&ctx, "ma-left", shown && !self.merge_area.left_closed) >= 0.999) {
            let cap = self.panel_cap(&ctx, Panel::Left);
            self.panel_now.left = panel_width::grip(&ctx, Panel::Left, r.left(), 1.0, y(r), &mut self.panel_widths.left, self.panel_now.left, cap);
        }
        if let Some(r) = prev[1].filter(|_| lr::slide(&ctx, "ma-right", shown && !self.merge_area.right_closed) >= 0.999) {
            let cap = self.panel_cap(&ctx, Panel::Right);
            self.panel_now.right = panel_width::grip(&ctx, Panel::Right, r.right(), -1.0, y(r), &mut self.panel_widths.right, self.panel_now.right, cap);
        }
        if !shown {
            return;
        }
        let (left_w, right_w) = (self.panel_now.left, self.panel_now.right);
        let t = lr::slide(&ctx, "ma-right", !self.merge_area.right_closed);
        if t > 0.001 {
            let outer = egui::Margin { left: lr::GAP_I, bottom: bottom_gap, ..Default::default() };
            let r = egui::Panel::right("ma-right-panel").show_separator_line(false).resizable(false).exact_size(right_w * t + lr::GAP).frame(egui::Frame::new().outer_margin(outer)).show(ui, |ui| {
                let full = ui.available_rect_before_wrap();
                ui.allocate_rect(full, egui::Sense::hover());
                if t >= 0.999 {
                    let inner = Rect::from_min_max(egui::pos2(full.left() + lr::GAP, full.top()), full.max);
                    ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)), |ui| self.merge_area_right(ui));
                }
            }).response.rect;
            crate::layout_probe::note("right", r);
            self.merge_area.column_rects[1] = Some(r);
        }
        self.left_rail_panel(ui, bottom_gap);
        // (a rail click may have left the area in this frame)
        zones::set_left_home_tray(self.placement.view(self.area_view()).left_tool().is_some());
        let t = lr::slide(&ctx, "ma-left", !self.merge_area.left_closed);
        if t > 0.001 {
            let outer = egui::Margin { right: lr::GAP_I, bottom: bottom_gap, ..Default::default() };
            let r = egui::Panel::left("ma-left-panel").show_separator_line(false).resizable(false).exact_size((left_w + lr::GAP) * t).frame(egui::Frame::new().outer_margin(outer)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                lr::slid(ui, egui::vec2(left_w, 0.0), true, |ui| match self.placement.view(self.area_view()).left_tool() {
                    Some(tool) => self.area_global_fach(ui, tool),
                    None => self.merge_area_frames_fach(ui),
                });
            }).response.rect;
            crate::layout_probe::note("fach", r);
            self.merge_area.column_rects[0] = Some(r);
        }
    }

    /// The home fach: the frames.
    fn merge_area_frames_fach(&mut self, ui: &mut egui::Ui) {
        if self.merge_area.overview.open {
            return self.merge_overview_left(ui);
        }
        if let Some(b) = self.bracket() {
            return self.bracket_left(ui, &b);
        }
        let Some(s) = self.merge_stack() else {
            // (it loads: the list stays where it is)
            let tray = self.merge_back_button(AreaTray::new("merge", "Zusammenfügen", &[]));
            let out = tray.top_block().side(Side::Left).show_with(
                ui,
                &mut 0,
                self,
                |ui, app| app.merge_series_card(ui),
                None,
                |_, _, _, _| {},
            );
            if out.back {
                self.merge_back_clicked();
            }
            return;
        };
        let count = crate::dialog::count(s.n(), crate::tr("Aufnahme"), crate::tr("Aufnahmen"));
        let mut gaps = None;
        let mut quality = |ui: &mut egui::Ui| gaps = crate::merge_quality::card(ui, &s);
        let tray = self.merge_back_button(AreaTray::new("merge", "Zusammenfügen", &[]));
        let out = tray.state_counted(&s.info.name, &count).top_block().side(Side::Left).show_with(
            ui,
            &mut 0,
            self,
            |ui, app| {
                app.merge_series_card(ui);
                let count = if s.left_out().is_empty() { s.n().to_string() } else { crate::trf!("{a} von {b}", a = s.used(), b = s.n()) };
                let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
                let title = Rect::from_min_max(line.min + egui::vec2(0.0, 3.0), line.max - egui::vec2(30.0, 3.0));
                let settings = ui.scope_builder(egui::UiBuilder::new().max_rect(title), |ui| crate::merge_unfit::heading(ui, "Aufnahmen", &count, &s)).inner;
                if let Some(settings) = settings {
                    app.merge_area_change(settings);
                }
                let at = Rect::from_min_size(egui::pos2(line.right() - 24.0, line.top()), egui::vec2(24.0, 24.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(at), |ui| app.merge_add_button(ui));
                ui.add_space(6.0);
                // (an unmerged series has nothing to sort by)
                if s.open {
                    app.merge_area.order = Order::Sequence;
                } else if lr::segmented_full(ui, &mut app.merge_area.order, &[(Order::Sequence, "Folge"), (Order::Share, "Anteil"), (Order::Notable, "Auffällig")]) {
                    app.merge_area.follow = true;
                }
            },
            // (what is not merged yet has no values)
            (!s.open).then_some(&mut quality as &mut dyn FnMut(&mut egui::Ui)),
            |ui, _, _, app| app.merge_area_tiles(ui, &s),
        );
        if out.back {
            self.merge_back_clicked();
            return;
        }
        if let Some(on) = gaps {
            focus_panel::show_gaps(on);
            if on && self.merge_area.look == Look::Frame {
                self.merge_area.look = Look::Result;
            }
        }
    }

    fn merge_area_tiles(&mut self, ui: &mut egui::Ui, s: &Stack) {
        let list = listed(s, self.merge_area.order);
        if list.is_empty() {
            ui.label(egui::RichText::new(crate::tr("Keine")).color(lr::TEXT_DIM()));
            return;
        }
        let width = lr::visible_width(ui);
        let w = ((width - TILE_GAP * (COLUMNS - 1) as f32) / COLUMNS as f32).floor();
        let h = (w / 1.5).round() + BAR_H;
        let tiles = Tiles { columns: COLUMNS, row: h + TILE_GAP };
        let follow = self.merge_area.follow;
        // (sorted by something else than depth there is nothing to divide)
        let sections = if self.merge_area.order == Order::Sequence { focus::sections::of(s.n()) } else { Vec::new() };
        let layout = if sections.len() > 1 { self.merge_area.sections.layout(&sections, self.merge_area.at, follow, tiles) } else { merge_sections::plain(&list, tiles) };
        ui.add_space(2.0);
        let (area, _) = ui.allocate_exact_size(egui::vec2(width, layout.height - TILE_GAP), egui::Sense::hover());
        ui.add_space(4.0);
        let shares: Vec<f32> = sections.iter().map(|r| r.clone().filter_map(|i| s.share(i)).sum()).collect();
        let most = shares.iter().copied().fold(1e-6, f32::max);
        let mut missing = Vec::new();
        for item in &layout.items {
            let (i, column, top) = match *item {
                Item::Frame { frame, column, top } => (frame, column, top),
                Item::Head { section, top } => {
                    let frames = sections[section].clone();
                    let head = Head { section, share: shares[section] / most, notable: frames.clone().any(|i| s.notable(i)), current: frames.contains(&self.merge_area.at), frames };
                    merge_sections::head(ui, area, top, &mut self.merge_area.sections, &head);
                    continue;
                }
            };
            let rect = Rect::from_min_size(area.min + egui::vec2(column as f32 * (w + TILE_GAP), top), egui::vec2(w, h));
            let current = i == self.merge_area.at;
            if current && std::mem::take(&mut self.merge_area.follow) && !ui.clip_rect().contains_rect(rect) {
                ui.scroll_to_rect(rect.expand2(egui::vec2(0.0, h)), None);
            }
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let resp = ui.interact(rect, ui.scope_id().with(("merge-frame", i)), egui::Sense::click());
            let file = s.info.list_files.get(i).copied();
            let tex = file.and_then(|f| self.lib.thumbnail_or_note(f, &mut missing));
            tile(ui.painter(), rect, i, tex.as_ref(), &Tile { current, hovered: resp.hovered(), left_out: s.left_out().contains(&i), notable: s.notable(i), share: s.length(i) });
            if resp.hovered() {
                let name = s.info.sources[i].file_name().unwrap_or_default().to_string_lossy().to_string();
                let mut tip = match s.share(i) {
                    Some(x) => crate::trf!("{name} · {p} % des Bildes", name = name, p = format!("{:.1}", x * 100.0).de_comma()),
                    None => name,
                };
                let unfit = s.unfit(i);
                if let Some(u) = unfit {
                    tip = format!("{tip}\n{}", crate::merge_unfit::text(&u.why));
                }
                // (a wrong exposure is said once)
                let said = |w: &&focus::Warning| matches!(w, focus::Warning::Brightness { .. }) && matches!(unfit, Some(focus::Unfit { why: focus::Reason::Exposure { .. }, .. }));
                for w in s.report.warnings.iter().filter(|w| crate::merge_area::names(w, i) && !said(w)) {
                    tip = format!("{tip}\n{}", focus_panel::warning_text(w));
                }
                lr::hover_tip(ui, &resp, &tip);
            }
            if resp.double_clicked() {
                let i = self.merge_area.pressed.unwrap_or(i);
                self.merge_area_toggle_frame(i);
            } else if resp.clicked() {
                self.merge_area.pressed = Some(i);
                self.merge_area_go(i);
                // it is in view already
                self.merge_area.follow = false;
            }
        }
        self.merge_area.follow = false;
        self.lib.request_thumbnails(&missing);
    }

    /// The right fach: border, what was found out, the state of the merge.
    fn merge_area_right(&mut self, ui: &mut egui::Ui) {
        if self.merge_area.overview.open {
            return self.merge_overview_right(ui);
        }
        if let Some(b) = self.bracket() {
            return self.bracket_right(ui, &b);
        }
        let Some(s) = self.merge_stack() else {
            let title = if self.merge_area_kind() == Some(Kind::Hdr) { "HDR" } else { "Fokus-Stapel" };
            AreaTray::new("merge-right", title, &[]).side(Side::Right).show(ui, &mut 0, None, |_, _, _| {});
            return;
        };
        let refused = s.open.then(|| self.merge_area.series.current().and_then(|c| c.refusal())).flatten();
        let foot = Foot::of(&s.info, s.open, refused, true, self.merge_series_discardable());
        let mut did = Clicked::default();
        let known = !s.open && s.report.share.len() == s.n();
        let mut facts = if known { crate::trf!("Atmen {p} %", p = format!("{:.1}", s.report.breathing.abs() * 100.0).de_comma()) } else { String::new() };
        // (until there is a result the reference stands in for it: its size says nothing)
        if let Some(c) = self.current.as_ref().filter(|_| known && !s.info.pending) {
            facts = format!("{} × {} · {facts}", c.loaded.full_size[0], c.loaded.full_size[1]);
        }
        let menu = ["Zurücksetzen", "Fokus-Stapel entfernen (Quellen bleiben)"];
        let menu = &menu[..if s.open { 1 } else { 2 }];
        let out = AreaTray::new("merge-right", "Fokus-Stapel", &[]).state(facts, false).menu(menu).side(Side::Right).show_with(ui, &mut 0, self, |_, _| {}, Some(&mut |ui: &mut egui::Ui| foot.show(ui, &mut did)), |ui, _, parts, app| {
            if s.open {
                app.merge_kind_part(ui, parts, Kind::Focus);
            }
            app.merge_area_right_body(ui, parts, &s);
        });
        if self.merge_foot_clicked(did, |app| app.merge_area_again()) {
            return;
        }
        match out.menu {
            // the automatic choice of frames, cropped
            Some(0) => self.merge_area_change(focus::Settings::default()),
            Some(1) => {
                let mut actions = Vec::new();
                self.lib.remove_merge(s.info.file, &mut actions);
                self.library_actions(actions);
            }
            _ => {}
        }
    }

    /// Returns whether the series at hand is gone.
    pub(crate) fn merge_foot_clicked(&mut self, did: Clicked, again: impl FnOnce(&mut App)) -> bool {
        if let Some(f) = did.cancel {
            crate::hdr_ui::cancel(f);
        }
        if did.again {
            again(self);
        }
        if did.discard {
            self.merge_series_discard();
            return true;
        }
        if did.start {
            self.merge_series_start(false);
        }
        if did.edit {
            self.show_photos(true);
            self.tool_open = Some(crate::workspace::ToolTab::Edit);
        }
        false
    }

    fn merge_area_right_body(&mut self, ui: &mut egui::Ui, parts: &Parts, s: &Stack) {
        let border = s.settings.border;
        let reset = parts.part(ui, "border", "Rand", PartOptions { modified: border != focus::Border::default(), open_at_start: true }, |ui| {
            let mut b = border;
            let tips = ["Nur der Bereich, den alle Aufnahmen zeigen", "Das ganze Bild; der Rand kommt aus den Aufnahmen, die ihn zeigen"];
            ui.add_enabled_ui(!s.locked(), |ui| lr::segmented_full_with_tips(ui, &mut b, &[(focus::Border::Crop, "Beschneiden"), (focus::Border::Fill, "Auffüllen")], &tips));
            if b != border {
                self.merge_area_change(focus::Settings { border: b, ..s.settings.clone() });
            }
        });
        if reset {
            self.merge_area_change(focus::Settings { border: Default::default(), ..s.settings.clone() });
        }
        if !s.open {
            let reset = parts.part(ui, "check", "Prüfen", PartOptions { modified: !s.settings.checked.is_empty(), open_at_start: true }, |ui| self.merge_check_part(ui, s));
            if reset {
                self.merge_area_change(focus::Settings { checked: Vec::new(), ..s.settings.clone() });
            }
            let reset = parts.part(ui, "corrections", "Korrekturen", PartOptions { modified: !s.settings.corrections.is_empty(), open_at_start: true }, |ui| self.merge_corrections_part(ui, s));
            if reset {
                self.merge_area_change(s.settings.base());
            }
        }
        if self.merge_area.look == Look::Space {
            let found = self.merge_subject(ui.ctx(), s, false);
            let space = &mut self.merge_area.space;
            let modified = *space.spacing() != Space::APART || !space.only_subject;
            let reset = parts.part(ui, "space", "Raum", PartOptions { modified, open_at_start: true }, |ui| {
                lr::slider_plain_f32(ui, "Abstand", space.spacing(), 0.0..=Space::APART, Space::APART, 1.0);
                let reason = match &found {
                    Found::Here(_) => None,
                    // (switched off nobody looks; switched on again the search begins)
                    Found::Looking if !space.only_subject => None,
                    Found::Looking => Some(crate::analysis_progress::SUBJECT),
                    Found::None(why) => Some(*why),
                };
                let mut on = space.only_subject && matches!(found, Found::Here(_));
                lr::locked(ui, reason.map(crate::tr), |ui| lr::switch_label(ui, &mut on, "Nur Motiv"));
                if reason.is_none() {
                    space.only_subject = on;
                }
            });
            if reset {
                *space.spacing() = Space::APART;
                space.only_subject = true;
            }
        }
        // (gaps, movement and brightness are values of the series: `merge_quality.rs`)
        use focus::Warning::{Alignment, Direction, Gap};
        let rest: Vec<focus::Warning> = s.report.warnings.iter().filter(|w| matches!(w, Direction { .. } | Alignment { .. })).cloned().collect();
        let mut lines = focus_panel::warning_lines(&rest);
        if s.locked() {
            lines.insert(0, crate::hdr_paint::locked_text(&s.info));
        }
        let gaps = s.report.warnings.iter().any(|w| matches!(w, Gap { .. }));
        if !gaps {
            focus_panel::show_gaps(false);
        }
        if !lines.is_empty() {
            parts.part(ui, "notes", "Hinweise", PartOptions { modified: false, open_at_start: true }, |ui| {
                for l in lines {
                    focus_panel::small(ui, l);
                }
            });
        }
    }
}

/// The middle of a picture, filling `place`.
pub(crate) fn filling(tex: &egui::TextureHandle, place: Rect) -> Rect {
    let (tw, th) = (tex.size_vec2().x.max(1.0), tex.size_vec2().y.max(1.0));
    let (sw, sh) = (place.width() / tw, place.height() / th);
    let m = sw.max(sh);
    Rect::from_center_size(egui::pos2(0.5, 0.5), egui::vec2(sw / m, sh / m))
}

/// Heading of a list, with its number on the right.
pub(crate) fn heading(ui: &mut egui::Ui, title: &str, count: &str) {
    let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 18.0), egui::Sense::hover());
    let title = lr::caps(ui.painter(), crate::tr(title), lr::semibold(lr::UI_SIZE), lr::TEXT_STRONG());
    ui.painter().galley(egui::pos2(row.left(), row.center().y - title.size().y / 2.0), title, lr::TEXT_STRONG());
    ui.painter().text(row.right_center(), egui::Align2::RIGHT_CENTER, count, egui::FontId::proportional(lr::UI_SIZE), lr::TEXT_DIM());
}

/// [`heading`] with a button (symbol, tooltip) in place of the number; returns whether it was clicked.
pub(crate) fn heading_button(ui: &mut egui::Ui, title: &str, icon: lr::Icon, tip: &str) -> bool {
    heading(ui, title, "");
    let row = ui.min_rect();
    let at = Rect::from_min_size(egui::pos2(ui.max_rect().right() - 24.0, row.bottom() - 21.0), egui::vec2(24.0, 24.0));
    let r = lr::ghost_icon_button(&mut ui.new_child(egui::UiBuilder::new().max_rect(at)), icon, 24.0, 14.0, false, true);
    lr::hover_tip(ui, &r, crate::tr(tip));
    r.clicked()
}

struct Tile {
    current: bool,
    hovered: bool,
    left_out: bool,
    notable: bool,
    share: f32,
}

fn tile(p: &egui::Painter, rect: Rect, i: usize, tex: Option<&egui::TextureHandle>, t: &Tile) {
    let photo = Rect::from_min_max(rect.min, egui::pos2(rect.right(), rect.bottom() - BAR_H));
    p.rect_filled(photo, 0.0, lr::gray(0x0c));
    if let Some(tex) = tex {
        p.image(tex.id(), photo, filling(tex, photo), Color32::WHITE.gamma_multiply(if t.left_out { 0.22 } else { 1.0 }));
    }
    let bar = Rect::from_min_max(egui::pos2(rect.left(), photo.bottom()), rect.max);
    p.rect_filled(bar, 0.0, lr::gray(0x2c));
    if t.share > 0.0 {
        let w = (bar.width() * t.share.clamp(0.0, 1.0)).max(1.0);
        p.rect_filled(Rect::from_min_size(bar.min, egui::vec2(w, BAR_H)), 0.0, if t.notable { lr::STATE_WARN() } else { lr::gray(0xc8) });
    }
    // the number on a chip of its own: readable on every photo
    let g = p.layout_no_wrap((i + 1).to_string(), egui::FontId::proportional(10.5), lr::photo_chip_text());
    let chip = Rect::from_min_size(photo.min + egui::vec2(2.0, 2.0), g.size() + egui::vec2(6.0, 1.0));
    p.rect_filled(chip, 2.0, lr::photo_chip_fill(false));
    p.galley(chip.min + egui::vec2(3.0, 0.5), g, lr::photo_chip_text());
    if t.notable {
        p.circle(photo.right_top() + egui::vec2(-7.0, 7.0), 3.5, lr::STATE_WARN(), egui::Stroke::new(1.0, Color32::BLACK));
    }
    if t.current {
        p.rect_stroke(rect, 0.0, egui::Stroke::new(2.0, lr::TEXT_STRONG()), egui::StrokeKind::Outside);
    } else if t.hovered {
        p.rect_stroke(rect, 0.0, egui::Stroke::new(1.0, lr::TEXT_DIM()), egui::StrokeKind::Outside);
    }
}
