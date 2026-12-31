//! The toolbar below the photo (1.7, Develop and the darkroom): one surface over the full width of the photo area,
//! exactly [`lr::TOOLBAR_H`] high, borderless cells of [`lr::BAR_CELL`]. Left the view (and, room permitting, flag,
//! stars and labels), in the middle the overlays (in the darkroom also its tools, then "MEHR" for what gave way),
//! right the condition mark, the rotation and the zoom: navigator, fit, −, the percentage, +. A click on the percentage
//! switches between fit and 100 % like Z (the small arrow next to it lists the steps). Groups that do not fit move
//! whole into "MEHR" in a fixed rank (toolbar_plan.rs); nothing ever overlaps.

use eframe::egui::{self, Color32};

use crate::toolbar_plan::{self, Group};
use crate::{help, lr, photo_state, App};
use lr::{Cell, CellOn};

/// Gap between the groups inside a zone, and the least gap between the three zones.
const GROUP_GAP: f32 = toolbar_plan::GAP;
const ZONE_GAP: f32 = 12.0;
/// Width of the star and label cells (narrower than a symbol cell).
const SMALL_CELL: f32 = 22.0;
/// Star cells sit closer together so the five stars read as one rating.
const STAR_CELL: f32 = 18.0;
/// The percentage of the zoom group and the arrow that lists the steps.
pub(crate) const PCT_W: f32 = 52.0;
pub(crate) const STEPS_W: f32 = 14.0;
/// Width reserved for the condition mark (always kept, so nothing moves when it appears).
const NOTICE_W: f32 = 20.0;

/// Width of the zoom group: navigator, fit, −, percentage with its arrow, + (only percentage and arrow when `compact`;
/// without the navigator in the comparison, which has none).
pub fn zoom_group_width(compact: bool, navigator: bool) -> f32 {
    let pct = PCT_W + STEPS_W;
    let cells = if navigator { 4.0 } else { 3.0 };
    if compact { pct } else { cells * (lr::BAR_CELL + lr::BAR_CELL_GAP) + pct }
}

/// Left edge of the middle zone: centred in the bar, pushed aside so that it keeps [`ZONE_GAP`] to both sides.
pub fn centre_x(bar: egui::Rect, left_end: f32, right_start: f32, width: f32) -> f32 {
    let want = bar.center().x - width / 2.0;
    let lo = left_end + ZONE_GAP;
    let hi = right_start - ZONE_GAP - width;
    if hi < lo { lo } else { want.clamp(lo, hi) }
}

/// One group of the bar at its computed place (left to right inside it); dimmed and inert unless `enabled`.
/// Each group has a salt of its own, so its widget ids do not depend on how many groups were drawn before it (a group
/// that comes or goes must not give the others new ids: an open menu would close, issue #50).
fn group(app: &mut App, ui: &mut egui::Ui, rect: egui::Rect, enabled: bool, key: &str, f: &mut dyn FnMut(&mut App, &mut egui::Ui)) {
    ui.scope_builder(egui::UiBuilder::new().id_salt(("toolbar-group", key)).max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
        if !enabled {
            ui.disable();
            ui.multiply_opacity(lr::DIM_OPACITY());
        }
        f(app, ui);
    });
}

impl App {
    /// The toolbar below the photo; the comparison has its own tools in the same bar (photo_compare_ui.rs).
    pub(crate) fn toolbar(&mut self, ui: &mut egui::Ui) {
        if self.compare_shown() {
            self.compare_toolbar(ui);
            return;
        }
        let Some(i) = self.loading.or(self.current.as_ref().map(|c| c.index)).or(self.not_developable).filter(|&i| i < self.entries.len()) else { return };
        // view, rotation and zoom need the loaded image: dimmed until it is there (same places)
        let loaded = self.loading.is_none() && self.current.as_ref().is_some_and(|c| c.index == i);
        let darkroom = self.darkroom_active();
        let bar = ui.max_rect();
        let n_view = if darkroom { 4 } else { 5 };
        let darkroom_w = if darkroom {
            let guess = self.darkroom_tools_width(ui);
            self.toolbar_widths.get(Group::Darkroom.key()).copied().unwrap_or(guess)
        } else {
            0.0
        };
        let width_of = |g: Group| match g {
            Group::View => lr::bar_cells_width(n_view, lr::BAR_CELL),
            // pick, reject and the switch "advance after flagging"
            Group::Flag => lr::bar_cells_width(3, lr::BAR_CELL),
            Group::Stars => lr::bar_cells_width(5, STAR_CELL),
            Group::Labels => lr::bar_cells_width(5, SMALL_CELL),
            Group::Rotate => lr::bar_cells_width(2, lr::BAR_CELL),
            Group::Overlays => lr::bar_cells_width(7, lr::BAR_CELL),
            Group::ZoomButtons => zoom_group_width(false, true) - zoom_group_width(true, true),
            Group::Darkroom => darkroom_w,
        };
        let mut groups: Vec<(Group, f32)> = [Group::View, Group::ZoomButtons, Group::Flag, Group::Stars, Group::Labels, Group::Rotate, Group::Overlays].iter().map(|g| (*g, width_of(*g))).collect();
        if darkroom {
            groups.push((Group::Darkroom, darkroom_w));
        }
        // the three zones need two more gaps than the plan counts
        // an edit on an older process version offers the update in "MEHR" (process_ui.rs), so the button stays then
        let outdated = develop::process::outdated_for(&self.entries[i].settings, self.process_camera(i));
        // the way back to the people view (the photo was opened from it) leads the left side; an active colour proof or
        // gamut warning is a short note beside the condition mark (both used to stand in the top bar)
        let people_label = (!self.in_grid() && self.lib.people_pending()).then(|| crate::tr("← Personen").to_string());
        let people_w = people_label.as_ref().map_or(0.0, |t| ui.painter().layout_no_wrap(t.clone(), egui::TextStyle::Button.resolve(ui.style()), lr::TEXT()).size().x + 20.0 + GROUP_GAP);
        let proof_note = crate::proof::note().map(|n| n.to_string());
        let proof_w = proof_note.as_ref().map_or(0.0, |t| ui.painter().layout_no_wrap(t.clone(), egui::TextStyle::Body.resolve(ui.style()), lr::TEXT()).size().x + GROUP_GAP);
        let mut fixed = vec![zoom_group_width(true, true), NOTICE_W];
        if people_w > 0.0 { fixed.push(people_w - GROUP_GAP); }
        if proof_w > 0.0 { fixed.push(proof_w - GROUP_GAP); }
        if outdated {
            fixed.push(toolbar_plan::MORE_W);
        }
        // a group keeps its place near a width boundary (hysteresis) and while the menu "MEHR" is open
        let shown = toolbar_plan::plan_stable(bar.width() - 2.0 * ZONE_GAP, &fixed, &groups, &self.toolbar_shown, lr::more_menu_open(ui.ctx()));
        self.toolbar_shown = shown.clone();
        let hidden: Vec<Group> = groups.iter().map(|g| g.0).filter(|g| !shown.contains(g)).collect();
        let has = |g: Group| shown.contains(&g);
        self.zoom_compact = !has(Group::ZoomButtons);
        self.zoom_narrow = false;
        let place = |x: f32, w: f32| egui::Rect::from_min_max(egui::pos2(x, bar.center().y - lr::BAR_CELL / 2.0), egui::pos2(x + w, bar.center().y + lr::BAR_CELL / 2.0));

        // left: view, flag, stars, labels
        let mut x = bar.left();
        if let Some(label) = &people_label {
            let rect = place(x, people_w - GROUP_GAP);
            let b = ui.put(rect, egui::Button::new(label.as_str()));
            lr::tip_key(ui, &b, "Zurück zu Personen: dieselbe Person, dasselbe Gesicht", "grid_esc");
            if b.clicked() {
                self.to_grid();
            }
            x += people_w;
        }
        for g in [Group::View, Group::Flag, Group::Stars, Group::Labels] {
            if !has(g) {
                continue;
            }
            let w = width_of(g);
            let rect = place(x, w);
            match g {
                Group::View => group(self, ui, rect, loaded, g.key(), &mut |app, ui| app.toolbar_view(ui, loaded)),
                Group::Flag => group(self, ui, rect, true, g.key(), &mut |app, ui| app.toolbar_flags(ui, i)),
                Group::Stars => group(self, ui, rect, true, g.key(), &mut |app, ui| app.toolbar_stars(ui, i)),
                _ => group(self, ui, rect, true, g.key(), &mut |app, ui| app.toolbar_labels(ui, i)),
            }
            x += w + GROUP_GAP;
        }
        let left_end = if x > bar.left() { x - GROUP_GAP } else { bar.left() };

        // right: zoom at the edge, then the rotation and the condition mark
        let zw = zoom_group_width(self.zoom_compact, true);
        let mut right = bar.right() - zw;
        group(self, ui, place(right, zw), loaded, "zoom", &mut |app, ui| app.zoom_menu(ui));
        if has(Group::Rotate) {
            let w = width_of(Group::Rotate);
            right -= GROUP_GAP + w;
            group(self, ui, place(right, w), loaded, Group::Rotate.key(), &mut |app, ui| app.toolbar_rotate(ui));
        }
        right -= GROUP_GAP + NOTICE_W;
        if let Some(note) = &proof_note {
            let w = proof_w - GROUP_GAP;
            right -= GROUP_GAP + w;
            let rect = place(right, w);
            ui.put(rect, egui::Label::new(egui::RichText::new(note.as_str()).color(lr::TEXT())).wrap_mode(egui::TextWrapMode::Extend));
        }
        let notices: Vec<help::NoticeItem> = self.photo_notices(i).into_iter().map(|n| help::NoticeItem { title: n.title, text: n.detail, layers: n.layers }).collect();
        let name = self.entries[i].name.clone();
        group(self, ui, place(right, NOTICE_W), true, "notice", &mut |_, ui| {
            help::notice_mark(ui, "werkzeugleiste", &name, &notices, photo_state::YELLOW);
            help::test_card(ui.ctx());
        });

        // middle: overlays, darkroom tools, "MEHR"
        let mut centre: Vec<(Group, f32)> = Vec::new();
        for g in [Group::Overlays, Group::Darkroom] {
            if has(g) {
                centre.push((g, width_of(g)));
            }
        }
        let more = !hidden.is_empty() || outdated;
        let centre_w = centre.iter().map(|c| c.1).sum::<f32>() + if more { toolbar_plan::MORE_W } else { 0.0 } + GROUP_GAP * (centre.len() + usize::from(more)).saturating_sub(1) as f32;
        let mut widths: Vec<(&'static str, f32)> = Vec::new();
        if centre_w > 0.0 {
            let mut cx = centre_x(bar, left_end, right, centre_w);
            self.toolbar_gap = (cx - left_end).min(right - (cx + centre_w));
            for (g, w) in centre {
                let rect = place(cx, w);
                if g == Group::Overlays {
                    group(self, ui, rect, true, g.key(), &mut |app, ui| app.toolbar_overlays(ui));
                } else {
                    let mut measured = w;
                    group(self, ui, rect.with_max_x(rect.left() + w.max(1.0) + 400.0), true, g.key(), &mut |app, ui| {
                        // scope keeps the group's centred row; ui.horizontal started a new row at the top and set the icons lower
                        let r = ui.scope(|ui| app.darkroom_tools(ui));
                        measured = r.response.rect.width();
                    });
                    widths.push((Group::Darkroom.key(), measured));
                }
                cx += w + GROUP_GAP;
            }
            if more {
                let hidden = hidden.clone();
                group(self, ui, place(cx, toolbar_plan::MORE_W), true, "more", &mut |app, ui| app.toolbar_more(ui, i, &hidden));
            }
        } else {
            self.toolbar_gap = right - left_end;
        }
        for (k, w) in widths {
            self.toolbar_widths.insert(k, w);
        }
        if darkroom {
            self.darkroom.top_gap = self.toolbar_gap;
        }
        ui.allocate_rect(bar, egui::Sense::hover());
    }

    /// The view cells: current, default | current, default, camera JPEG and (not in the darkroom) the photo comparison.
    fn toolbar_view(&mut self, ui: &mut egui::Ui, loaded: bool) {
        let darkroom = self.darkroom_active();
        let darkroom_comparing = darkroom && self.darkroom.compare.mode != crate::darkroom_compare::Mode::Off;
        let comparing_photos = self.compare_in_develop();
        let view = if comparing_photos { 4 } else if darkroom_comparing || self.compare { 1 } else if self.show_before { 2 } else if self.show_camera_jpeg { 3 } else { 0 };
        let left = if loaded { self.before_pane().1.label } else { crate::tr("Standardentwicklung").to_string() };
        let key = |k: &str| crate::shortcuts::display(k);
        // fifth cell: the photo comparison (photo_compare_ui.rs), from 2 photos selected in the filmstrip
        let can_compare = comparing_photos || self.selection().len() >= 2;
        let compare_tip = if comparing_photos { lr::with_shortcut("Vergleich beenden", "compare_open") } else if can_compare { lr::with_shortcut("Mit den gewählten Fotos vergleichen", "compare_open") } else { crate::tr("Im Filmstreifen weitere Fotos mit ⌘-Klick wählen").to_string() };
        let tips = [crate::tr("Aktuell").to_string(), format!("{left} | {} ({})", crate::tr("Aktuell"), key("compare")), format!("{left} ({})", key("before")), lr::with_shortcut("Kamera-JPEG", "camera_jpeg"), compare_tip];
        let icons: &[lr::Icon] = if darkroom { &[lr::Icon::Image, lr::Icon::SplitH, lr::Icon::Before, lr::Icon::Camera] } else { &[lr::Icon::Image, lr::Icon::SplitH, lr::Icon::Before, lr::Icon::Camera, lr::Icon::SquaresFour] };
        let cells: Vec<_> = icons.iter().enumerate().map(|(n, ic)| (Cell::Symbol(*ic, lr::TEXT()), n == view, tips[n].as_str())).collect();
        let enabled: Vec<bool> = (0..icons.len()).map(|n| n != 4 || can_compare).collect();
        let Some(v) = lr::bar_cells(ui, "ansicht", &cells, &enabled, lr::BAR_CELL, CellOn::Fill).0 else { return };
        if v == 4 {
            if comparing_photos {
                self.compare_close_back();
            } else if can_compare {
                self.compare_open_with(Default::default());
            }
            return;
        }
        if comparing_photos {
            self.compare_close();
        }
        if darkroom && (v == 1) != darkroom_comparing {
            self.darkroom_choose_view(1);
        }
        if v != view {
            self.compare = v == 1 && !darkroom;
            self.show_before = v == 2;
            if v == 1 || v == 2 {
                self.end_look_compare();
            }
            if (v == 3) != self.show_camera_jpeg {
                self.toggle_camera_jpeg();
            }
        }
    }

    fn toolbar_flags(&mut self, ui: &mut egui::Ui, i: usize) {
        let flag = self.entries[i].meta.flag;
        let (t_pick, t_rej) = (lr::with_shortcut("Als Auswahl markieren", "pick"), lr::with_shortcut("Als abgelehnt markieren", "reject"));
        let cells = [(Cell::Flag(1), flag == engine::meta::Flag::Pick, t_pick.as_str()), (Cell::Flag(-1), flag == engine::meta::Flag::Reject, t_rej.as_str())];
        ui.spacing_mut().item_spacing.x = lr::BAR_CELL_GAP;
        match lr::bar_cells(ui, "markierung", &cells, &[], lr::BAR_CELL, CellOn::Fill).0 {
            Some(0) => self.toolbar_flag(flag, engine::meta::Flag::Pick),
            Some(_) => self.toolbar_flag(flag, engine::meta::Flag::Reject),
            None => {}
        }
        // a switch, not a choice: marked like the overlays (auto_advance.rs)
        let t_auto = lr::with_shortcut("Nach Markieren weiter · Rechtsklick: je Art", crate::auto_advance::SHORTCUT);
        let auto = [(Cell::Symbol(lr::Icon::CaretRight, lr::TEXT()), crate::auto_advance::enabled(), t_auto.as_str())];
        let (click, rect) = lr::bar_cells(ui, "weiter", &auto, &[], lr::BAR_CELL, CellOn::Mark);
        if click.is_some() {
            crate::auto_advance::toggle();
        }
        // right click: the switch per kind of rating (issue #9)
        // (a hover response: the cell keeps its own left click; `hovered()` stays false under the cell's click sense,
        // so the pointer position decides)
        let hover = ui.interact(rect, ui.scope_id().with("weiter-kinds"), egui::Sense::hover());
        let open = hover.contains_pointer() && ui.input(|i| i.pointer.secondary_clicked());
        egui::Popup::menu(&hover).open_memory(open.then_some(egui::containers::SetOpenCommand::Bool(true))).at_pointer_fixed().show(|ui| {
            for k in crate::auto_advance::Kind::ALL {
                let mut on = crate::auto_advance::enabled_for(k);
                if lr::switch_label(ui, &mut on, crate::tr(k.label())).clicked() {
                    crate::auto_advance::toggle_kind(k);
                }
            }
        });
    }

    fn toolbar_stars(&mut self, ui: &mut egui::Ui, i: usize) {
        let rating = self.entries[i].meta.rating;
        let tips: Vec<String> = (1..=5u8).map(|n| format!("{} ({n})", if n == 1 { crate::tr("1 Stern").to_string() } else { crate::trf!("{n} Sterne", n = n) })).collect();
        let cells: Vec<_> = (1..=5u8)
            .map(|n| {
                let set = n <= rating;
                (Cell::Star(set), false, tips[n as usize - 1].as_str())
            })
            .collect();
        if let Some(k) = lr::bar_cells(ui, "sterne", &cells, &[], STAR_CELL, CellOn::Fill).0 {
            let n = k as u8 + 1;
            self.rate(crate::rating::Change::Stars(if rating == n { 0 } else { n }), false);
        }
    }

    fn toolbar_labels(&mut self, ui: &mut egui::Ui, i: usize) {
        let label = self.entries[i].meta.label;
        let names = crate::label_names_ui::tips(true);
        let cells: Vec<_> = (1..=5u8).map(|e| (Cell::Color(lr::LABEL(e)), label == e, names[e as usize - 1].as_str())).collect();
        if let Some(k) = crate::label_names_ui::cells(ui, "toolbar", |ui| lr::bar_cells(ui, "etiketten", &cells, &[], SMALL_CELL, CellOn::Fill).0) {
            let e = k as u8 + 1;
            self.rate(crate::rating::Change::Label(if label == e { 0 } else { e }), false);
        }
    }

    fn toolbar_rotate(&mut self, ui: &mut egui::Ui) {
        let (t_l, t_r) = (lr::with_shortcut("Nach links drehen", "rotate_left"), lr::with_shortcut("Nach rechts drehen", "rotate_right"));
        let cells = [(Cell::Symbol(lr::Icon::RotCcw, lr::TEXT()), false, t_l.as_str()), (Cell::Symbol(lr::Icon::RotCw, lr::TEXT()), false, t_r.as_str())];
        match lr::bar_cells(ui, "drehen", &cells, &[], lr::BAR_CELL, CellOn::Fill).0 {
            Some(0) => self.rotate_image(false),
            Some(_) => self.rotate_image(true),
            None => {}
        }
    }

    /// The overlays: assessment frame, faces, focus field, clipping, HDR, the info bar (I steps through its rows), and the
    /// full preview (⇧-click: across the whole screen).
    fn toolbar_overlays(&mut self, ui: &mut egui::Ui) {
        let has_hdr = self.toolbar_has_hdr();
        let t_info = lr::with_shortcut("Infoleiste im Foto: 1 Zeile → 2 Zeilen → 4 Zeilen → aus", "info_overlay");
        let t_clip = lr::with_shortcut("Clipping-Warnung", "clipping");
        // HDR display: normal ↔ glowing; without one: the overlay "Leuchtende Bereiche"
        let edr = self.hdr_edr();
        let t_hdr = match (has_hdr, edr) {
            (false, _) => crate::tr("Nur bei Fotos mit HDR").to_string(),
            (true, true) => lr::with_shortcut("HDR-Anzeige", crate::hdr_output_ui::SHORTCUT),
            (true, false) => lr::with_shortcut("Leuchtende Bereiche zeigen", crate::hdr_output_ui::SHORTCUT),
        };
        let hdr_active = has_hdr && if edr { self.display.hdr_on } else { self.hdr_out.show_glow };
        let t_focus = lr::with_shortcut("Fokusfeld der Kamera zeigen", "focus_frame");
        let t_assess = lr::with_shortcut("Beurteilungsrahmen", crate::assessment::SHORTCUT);
        let t_full = format!("{} · ⇧ {} ({})", lr::with_shortcut("Vollbild-Vorschau", "full_preview"), crate::tr("ganzer Bildschirm"), crate::shortcuts::display("full_preview_screen"));
        let cells = [
            (Cell::Symbol(lr::Icon::ImageSquare, lr::TEXT()), crate::assessment::on(), t_assess.as_str()),
            (Cell::Symbol(lr::Icon::Smiley, lr::TEXT()), self.show_faces, crate::tr("Gesichter anzeigen")),
            (Cell::Symbol(lr::Icon::Crosshair, lr::TEXT()), self.show_focus, t_focus.as_str()),
            (Cell::Symbol(lr::Icon::Warning, lr::TEXT()), self.show_clipping, t_clip.as_str()),
            (Cell::Symbol(lr::Icon::Sun, lr::TEXT()), hdr_active, t_hdr.as_str()),
            (Cell::Symbol(lr::Icon::Info, lr::TEXT()), self.info_level > 0, t_info.as_str()),
            (Cell::Symbol(lr::Icon::CornersOut, lr::TEXT()), false, t_full.as_str()),
        ];
        match lr::bar_cells(ui, "anzeigen", &cells, &[true, true, true, true, has_hdr, true, true], lr::BAR_CELL, CellOn::Mark).0 {
            Some(0) => crate::assessment::set_on(!crate::assessment::on()),
            Some(1) => self.show_faces = !self.show_faces,
            Some(2) => self.toggle_focus(),
            Some(3) => self.show_clipping = !self.show_clipping,
            Some(4) => self.toggle_hdr_view(),
            Some(5) => self.info_next(),
            Some(6) => {
                let event = if ui.input(|i| i.modifiers.shift) { crate::full_preview::Event::Screen } else { crate::full_preview::Event::PhotoOnly };
                self.full_preview_event(&ui.ctx().clone(), event, "toolbar");
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn middle_zone_is_centred_and_keeps_its_distance() {
        let bar = egui::Rect::from_min_size(egui::pos2(100.0, 0.0), egui::vec2(800.0, 28.0));
        // room enough: exactly in the middle
        assert_eq!(centre_x(bar, 250.0, 750.0, 100.0), 450.0);
        // a wide left zone pushes it to the right, a wide right zone to the left
        assert_eq!(centre_x(bar, 440.0, 850.0, 100.0), 452.0);
        assert_eq!(centre_x(bar, 150.0, 520.0, 100.0), 408.0);
        // too narrow: it stays right of the left zone (the plan has already moved groups into "MEHR")
        assert_eq!(centre_x(bar, 400.0, 450.0, 100.0), 412.0);
    }

    #[test]
    fn zoom_group_widths() {
        assert_eq!(zoom_group_width(true, true), PCT_W + STEPS_W);
        assert!(zoom_group_width(false, false) > zoom_group_width(true, false) + 3.0 * lr::BAR_CELL);
        assert_eq!(zoom_group_width(false, true) - zoom_group_width(false, false), lr::BAR_CELL + lr::BAR_CELL_GAP);
    }
}
