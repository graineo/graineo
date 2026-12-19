//! The folder tree of an import from a folder (`library::import_tree`): indented rows that open and close, a check per
//! row (a check switches the subfolders with it, a partly checked subtree shows a dash), the number of photos of each
//! folder and below it ("12 · 340 darunter", "wird gezählt …" while it is being read; empty subtrees dimmed) and "schon in der Bibliothek". Above it "Alle", "Keine" and
//! "Mit Unterordnern", and while folders are being read a "Abbrechen" for the reading. Only the rows in view are drawn.

use super::*;
use library::import_tree::Check;

const ROW_H: f32 = 22.0;
const INDENT: f32 = 16.0;

/// The tree in a fixed area of `height` points (buttons line included). Returns the folder clicked (its photos are
/// shown below).
pub(super) fn show(ui: &mut egui::Ui, imp: &mut Import, height: f32) {
    let Some(tree) = imp.tree.as_mut() else { return };
    let width = ui.available_width();
    // the buttons: all, none, with subfolders; reading: how far and a cancel
    // one row across the column, flush with the list below
    let buttons = lr::secondary_button_row(ui, &["Alle", "Keine", "Mit Unterordnern"]);
    if buttons[0].clicked() {
        tree.all(true);
    }
    if buttons[1].clicked() {
        tree.all(false);
    }
    lr::hover_tip(ui, &buttons[2], "Den gewählten Ordner mit allen Unterordnern wählen");
    if buttons[2].clicked() {
        tree.set(0, true);
    }
    let reading = tree.nodes.iter().filter(|n| n.asked && n.children.is_none()).count();
    if reading > 0 || tree.limited {
        ui.allocate_ui_with_layout(egui::vec2(width, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            if reading > 0 {
                ui.add(egui::Spinner::new().size(11.0));
                ui.label(egui::RichText::new(crate::trf!("{a} Ordner werden gezählt …", a = dialog::number(reading))).small().color(lr::TEXT_DIM()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(l) = &imp.lister {
                        if lr::secondary_button(ui, None, "Abbrechen").clicked() {
                            l.stop(tree);
                        }
                    }
                });
            } else {
                ui.label(egui::RichText::new(crate::tr("sehr viele Ordner – nur ein Teil gelesen")).small().color(crate::lr::STATE_WARN()));
            }
        });
    }
    let rows = tree.visible();
    let list_h = (height - 28.0 - if reading > 0 || tree.limited { 20.0 } else { 0.0 }).max(ROW_H * 3.0);
    let mut toggle: Option<usize> = None;
    let mut open: Option<usize> = None;
    let mut focus: Option<PathBuf> = None;
    egui::Frame::new().fill(lr::PANEL_DARK()).inner_margin(egui::Margin::symmetric(4, 4)).show(ui, |ui| {
        ui.set_min_size(egui::vec2(width - 8.0, list_h - 8.0));
        ui.set_max_width(width - 8.0);
        egui::ScrollArea::vertical().id_salt("import-baum").auto_shrink([false, false]).max_height(list_h - 8.0).show_rows(ui, ROW_H, rows.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for &i in &rows[range] {
                let n = &tree.nodes[i];
                let (rect, row) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), egui::Sense::click());
                let x0 = rect.left() + 4.0 + n.depth as f32 * INDENT;
                let arrow = egui::Rect::from_min_size(egui::pos2(x0, rect.center().y - 7.0), egui::vec2(14.0, 14.0));
                let check = egui::Rect::from_min_size(egui::pos2(arrow.right() + 4.0, rect.center().y - 7.5), egui::vec2(15.0, 15.0));
                let has_kids = n.children.as_ref().is_none_or(|c| !c.is_empty());
                let arrow_r = ui.interact(arrow.expand(2.0), ui.scope_id().with(("imp-baum-pfeil", i)), egui::Sense::click());
                let check_r = ui.interact(check.expand(3.0), ui.scope_id().with(("imp-baum-haken", i)), egui::Sense::click());
                let focused = imp.folder_focus.as_deref() == Some(n.path.as_path());
                let p = ui.painter();
                if focused {
                    p.rect_filled(rect, 0.0, crate::lr::gray(0x3a));
                } else if row.hovered() {
                    p.rect_filled(rect, 0.0, crate::lr::gray(0x26));
                }
                if has_kids && n.depth > 0 {
                    let c = arrow.center();
                    let col = if arrow_r.hovered() { lr::TEXT_STRONG() } else { lr::TEXT_DIM() };
                    let pts = if n.open {
                        vec![c + egui::vec2(-4.0, -2.0), c + egui::vec2(4.0, -2.0), c + egui::vec2(0.0, 3.0)]
                    } else {
                        vec![c + egui::vec2(-2.0, -4.0), c + egui::vec2(3.0, 0.0), c + egui::vec2(-2.0, 4.0)]
                    };
                    p.add(egui::Shape::convex_polygon(pts, col, egui::Stroke::NONE));
                }
                // check: filled = on, dash = partly, empty = off (light, never gold)
                p.rect_stroke(check, 0.0, egui::Stroke::new(1.0, crate::lr::gray(if check_r.hovered() { 0xe0 } else { 0xb0 })), egui::StrokeKind::Inside);
                match tree.check(i) {
                    Check::On => {
                        p.rect_filled(check.shrink(3.5), 0.0, crate::lr::gray(0xe8));
                    }
                    Check::Mixed => {
                        p.rect_filled(egui::Rect::from_center_size(check.center(), egui::vec2(8.0, 2.0)), 0.0, crate::lr::gray(0xe8));
                    }
                    Check::Off => {}
                }
                let font = egui::TextStyle::Body.resolve(ui.style());
                // own photos · photos below (counted in the background; never a provisional 0)
                let dim = n.empty_subtree();
                let below = match (n.below, n.below_capped) {
                    _ if n.children.as_ref().is_some_and(|c| c.is_empty()) && n.below.is_some() => String::new(),
                    (None, _) => crate::tr("wird gezählt …").to_string(),
                    (Some(b), false) => crate::trf!("{a} darunter", a = dialog::number(b)),
                    (Some(b), true) => crate::trf!("≥ {a} darunter", a = dialog::number(b)),
                };
                let (count, color) = match n.photo_count() {
                    None if n.asked => (crate::tr("wird gezählt …").to_string(), lr::TEXT_DIM()),
                    None => (String::new(), lr::TEXT_DIM()),
                    Some(_) if n.error => (crate::tr("kein Zugriff").to_string(), crate::lr::STATE_WARN()),
                    Some(c) if below.is_empty() => (dialog::count(c, crate::tr("Foto"), crate::tr("Fotos")), lr::TEXT_DIM()),
                    Some(c) => (format!("{} · {below}", dialog::number(c)), lr::TEXT_DIM()),
                };
                let color = if dim { crate::lr::DIMMED() } else { color };
                let g = p.layout_no_wrap(count, font.clone(), color);
                let mut right = rect.right() - 8.0 - g.size().x;
                p.galley(egui::pos2(right, rect.center().y - g.size().y / 2.0), g, color);
                let there = n.photos_there();
                if there > 0 {
                    let all = n.photo_count() == Some(there);
                    let t = if all { crate::tr("schon in der Bibliothek").to_string() } else { crate::trf!("{a} schon da", a = dialog::number(there)) };
                    let g = p.layout_no_wrap(t, font.clone(), crate::lr::STATE_OK());
                    right -= g.size().x + 10.0;
                    p.galley(egui::pos2(right, rect.center().y - g.size().y / 2.0), g, crate::lr::STATE_OK());
                }
                let color = if focused || row.hovered() {
                    crate::lr::TEXT_STRONG()
                } else if dim {
                    crate::lr::DIMMED()
                } else {
                    lr::TEXT()
                };
                let name = p.layout_no_wrap(n.name.clone(), font, color);
                let clip = egui::Rect::from_min_max(egui::pos2(check.right() + 8.0, rect.top()), egui::pos2(right - 10.0, rect.bottom()));
                p.with_clip_rect(clip).galley(egui::pos2(clip.left(), rect.center().y - name.size().y / 2.0), name, color);
                if check_r.clicked() {
                    toggle = Some(i);
                } else if arrow_r.clicked() && has_kids && n.depth > 0 {
                    open = Some(i);
                } else if row.double_clicked() && has_kids && n.depth > 0 {
                    open = Some(i);
                } else if row.clicked() {
                    focus = Some(n.path.clone());
                }
                lr::hover_tip(ui, &check_r, "Ordner mit Unterordnern wählen oder abwählen");
            }
        });
    });
    if let Some(i) = toggle {
        tree.toggle(i);
    }
    if let Some(i) = open {
        tree.nodes[i].open = !tree.nodes[i].open;
    }
    if let Some(f) = focus {
        imp.folder_focus = Some(f);
    }
}
