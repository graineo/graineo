//! Title band of the left panel (1.9): a row on the window's ground at the top of the left column, with the same font,
//! height and baseline as the title of the right tray (`tool_rail::tool_header`, `darkroom_tray`), so both sides start
//! their cards on one line: "QUELLE" in the library and Develop, "FILM" in the darkroom. The darkroom retains its
//! collapse chevron; the library and Develop use the left rail's button.

use eframe::egui;

use crate::{lr, App};

/// Height of the band: the same as the right tray's header ([`crate::tool_rail::HEAD_SKIP`]: air, row 28, air).
pub const HEIGHT: f32 = crate::tool_rail::HEAD_SKIP;
/// Height of the band's row (the right tray's header row).
const ROW_H: f32 = 28.0;
/// Air above the row in the darkroom (its tray's header: `darkroom_tray`).
pub const TOP: f32 = 6.0;
/// Air above the row in the library and Develop (the right panel's header: `right_panel`).
pub const TOP_DEVELOP: f32 = 4.0;

impl App {
    /// The band at the top of `ui`'s rect: title and, when enabled, the collapse chevron. `top` is the air above the row and `skip` the
    /// band's height, both those of the right tray beside it. Returns whether the chevron was clicked and the rect below
    /// the band (where the first card starts).
    pub(crate) fn left_band(&mut self, ui: &mut egui::Ui, title: &str, collapse_enabled: bool, window_symbols: bool, top: f32, skip: f32) -> (bool, egui::Rect) {
        let full = ui.max_rect();
        let row = egui::Rect::from_min_size(egui::pos2(full.left(), full.top() + top), egui::vec2(full.width(), ROW_H));
        let left = row.left() + crate::sections::card::PAD;
        let buttons = egui::Rect::from_min_max(egui::pos2(left, row.top()), egui::pos2(row.right() - 4.0, row.bottom()));
        let mut collapse = false;
        let r = ui.scope_builder(egui::UiBuilder::new().max_rect(buttons).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
            if window_symbols {
                self.source_head_symbols(ui);
            }
            if collapse_enabled {
                let r = lr::ghost_icon_button(ui, lr::Icon::CaretLeft, lr::ICON_BUTTON, lr::CHEVRON_GLYPH, false, true);
                lr::tip_key(ui, &r, "Leiste einklappen", "f7");
                collapse = r.clicked();
            }
            ui.min_rect()
        });
        // The title gets the room left of the controls, cut with "…"
        let room = (r.inner.left() - 6.0 - left).max(0.0);
        let mut job = egui::text::LayoutJob::default();
        job.append(&crate::tr(title).to_uppercase(), 0.0, egui::TextFormat { font_id: lr::semibold(11.5), color: lr::TEXT_STRONG(), extra_letter_spacing: 1.1, ..Default::default() });
        job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let g = ui.painter().layout_job(job);
        ui.painter().galley(egui::pos2(left, row.center().y - g.size().y / 2.0), g, lr::TEXT_STRONG());
        (collapse, egui::Rect::from_min_max(egui::pos2(full.left(), full.top() + skip), full.max))
    }

    /// The symbols at the right end of the head QUELLE: View folder (⌘O), Import (⇧⌘I) and Export (⇧⌘E). They only open
    /// the dialog or the windows (the same commands as the menu); they are drawn right to left, so Export is placed first. A dot on the
    /// import symbol says an inserted card holds new photos (`import_watch.rs`); a click then opens the window with
    /// that card. The locks are those of the menu entries, with their reasons as tooltips.
    fn source_head_symbols(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.x = 2.0;
        // nothing to export in an empty library: disabled, with the reason
        let can_export = self.lib.has_rows() || !self.entries.is_empty();
        let r = lr::ghost_icon_button(ui, lr::Icon::Export, lr::ICON_BUTTON, 16.0, false, can_export);
        if can_export {
            lr::tip_key(ui, &r, "Exportieren …", "export");
        } else {
            lr::hover_tip(ui, &r, crate::tr("Noch keine Fotos zum Exportieren"));
        }
        if can_export && r.clicked() {
            self.open_export();
        }
        let ctx = ui.ctx().clone();
        if library::db::CATALOG {
            let news = self.lib.import_head_news(&ctx);
            let ring = self.lib.import_progress_ring();
            let can_import = library::backup_view::active().is_none();
            let r = lr::ghost_icon_button(ui, lr::Icon::TrayArrowDown, lr::ICON_BUTTON, 16.0, false, can_import);
            if !can_import {
                lr::hover_tip(ui, &r, crate::tr("Gesperrt, solange du eine Sicherung ansiehst – erst zurück zur Bibliothek"));
            } else if let Some((copied, photos, share)) = ring {
                // an import goes on without its window: a ring around the symbol, a click brings the progress view back
                paint_ring(ui, r.rect.center(), share);
                lr::hover_tip(ui, &r, &crate::trf!("Import · {a} von {b}", a = crate::dialog::number(copied), b = crate::dialog::number(photos)));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(400));
                if r.clicked() {
                    self.lib.import_show_progress(&ctx);
                }
            } else {
                let tip = lr::with_shortcut("Importieren …", "import");
                match &news {
                    Some((_, name, n)) => {
                        let line = format!("{name} · {}", crate::trf!("{n} neu", n = crate::dialog::number(*n)));
                        lr::hover_tip(ui, &r, &format!("{tip}\n{line}"));
                        ui.painter().circle_filled(r.rect.right_top() + egui::vec2(-6.0, 6.0), 2.5, lr::TEXT_DIM());
                    }
                    None => lr::hover_tip(ui, &r, &tip),
                }
                if r.clicked() {
                    match news {
                        Some((path, _, _)) => self.lib.import_open_source(&ctx, path),
                        None => self.lib.open_import(&ctx),
                    }
                }
            }
        }
        let cmd = crate::menu::Cmd::OpenFolder;
        let refusal = crate::browser::refusal(cmd);
        let allowed = refusal.is_none() && crate::command_area::policy(self.current_area(), cmd) != crate::command_area::Policy::Blocked;
        let r = lr::ghost_icon_button(ui, lr::Icon::Folder, lr::ICON_BUTTON, 16.0, false, allowed);
        if let Some(reason) = refusal { lr::hover_tip(ui, &r, &reason); }
        else { lr::tip_key(ui, &r, "Ordner ansehen, ohne zu importieren", "open_folder"); }
        if allowed && r.clicked() { self.run_cmd(cmd, &ctx); }
    }
}

/// The ring around the import symbol while an import runs: a calm track and an arc from the top, as long as the share
/// done (no count yet: a short arc that turns).
fn paint_ring(ui: &egui::Ui, center: egui::Pos2, share: Option<f32>) {
    let radius = 11.0;
    let p = ui.painter();
    p.circle_stroke(center, radius, egui::Stroke::new(1.5, lr::gray(0x44)));
    let (from, sweep) = match share {
        Some(s) => (-std::f32::consts::FRAC_PI_2, s.clamp(0.02, 1.0) * std::f32::consts::TAU),
        None => (ui.input(|i| i.time) as f32 * 2.0, std::f32::consts::FRAC_PI_2),
    };
    let steps = ((sweep / std::f32::consts::TAU) * 48.0).ceil().max(2.0) as usize;
    let points: Vec<egui::Pos2> = (0..=steps).map(|k| {
        let a = from + sweep * k as f32 / steps as f32;
        center + egui::vec2(a.cos(), a.sin()) * radius
    }).collect();
    p.add(egui::Shape::line(points, egui::Stroke::new(1.8, lr::TEXT_STRONG())));
    if share.is_none() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
    }
}

#[cfg(test)]
mod tests {
    /// The band is exactly as high as the right tray's header, so both columns start their cards on one line.
    #[test]
    fn band_as_high_as_the_tray_header() {
        assert_eq!(super::HEIGHT, crate::tool_rail::HEAD_SKIP);
        assert_eq!(super::TOP + super::ROW_H + 8.0, super::HEIGHT);
    }
}
