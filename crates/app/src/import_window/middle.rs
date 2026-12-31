//! The middle of the import window: the bar ("Neue · Alle", file types, thumbnail size, "Alle · Keine"), the photos by day ("DO 04.10.2012 · 12 Fotos · 560 MB"; for "Hinzufügen" the
//! folders of the source; a folder source shows its tree above the grid) and the status line (dates and what is there
//! already at the left, the choice at the right). While an order of this window runs or after it, its progress or
//! result.

use super::*;
use library::import_select as sel;

/// Height of the bar above the grid.
const BAR_H: f32 = 28.0;
/// Height of the status line below the grid.
const STATUS_H: f32 = 24.0;
/// Room of the thumbnail size control (`side::size_control`) with its symbol.
const SIZE_W: f32 = 140.0;

pub(super) fn show(ui: &mut egui::Ui, imp: &mut Import, f: &Frame, out: &mut Out) {
    if let Some(fin) = &imp.finished {
        (out.eject, out.show_twins) = result_view(ui, fin);
        return;
    }
    if imp.order.is_some() {
        match f.order_view {
            Some(o) => status::order_progress(ui, o),
            None => dialog::progress(ui, None, crate::tr("Wird abgeschlossen …")),
        }
        return;
    }
    if imp.source.is_none() && imp.cand.is_empty() {
        let h = ui.available_height();
        empty(ui, imp, &mut out.pick, h);
        return;
    }
    // "Hinzufügen" has no bar: its folders carry the size control (`side::folders`)
    if imp.mode != Mode::InPlace {
        bar(ui, imp);
        rule(ui);
    }
    let gap = ui.spacing().item_spacing.y;
    let body_h = (ui.available_height() - STATUS_H - 1.0 - 2.0 * gap).max(80.0);
    let in_place = imp.mode == Mode::InPlace;
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), body_h), egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_height(body_h);
        if in_place {
            side::folders(ui, imp);
        } else if imp.big.is_some() {
            grid::big_view(ui, imp);
        } else if imp.tree.is_some() {
            let tree_h = (body_h * 0.34).clamp(5.0 * 22.0 + 40.0, 10.0 * 22.0 + 40.0);
            tree_ui::show(ui, imp, tree_h);
            ui.add_space(6.0);
            grid::show(ui, imp, body_h - tree_h - 6.0);
        } else {
            grid::show(ui, imp, body_h);
        }
    });
    rule(ui);
    status_line(ui, imp);
}

fn rule(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, egui::Stroke::new(1.0, lr::RULE()));
}

/// No source yet: "Keine Quelle" and "Ordner wählen …" (photos and folders may be dragged onto the window as well).
fn empty(ui: &mut egui::Ui, imp: &Import, pick: &mut side::Picks, h: f32) {
    let w = ui.available_width();
    ui.allocate_ui_with_layout(egui::vec2(w, h), egui::Layout::top_down(egui::Align::Center), |ui| {
        ui.set_min_size(egui::vec2(w, h));
        ui.add_space(h * 0.38);
        let t = match &imp.source_error {
            Some(e) => crate::menu::i18n::tr_msg(e).into_owned(),
            None => crate::tr("Keine Quelle").to_string(),
        };
        ui.add(egui::Label::new(egui::RichText::new(t).color(lr::TEXT_DIM())).wrap());
        ui.add_space(8.0);
        if lr::secondary_button(ui, None, "Ordner wählen …").clicked() {
            pick.source = true;
        }
        if let Some(m) = imp.cameras.missing() {
            ui.add_space(24.0);
            camera_install::show(ui, &m);
        }
    });
}

/// "Neue · Alle", the file type menu, the thumbnail size and "Alle · Keine".
fn bar(ui: &mut egui::Ui, imp: &mut Import) {
    let o = sel::overview(&imp.cand, &imp.cells.iter().map(|c| c.members.clone()).collect::<Vec<_>>());
    let checking = imp.scanning && !imp.cand.is_empty();
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), BAR_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        // "Neue": only what is not in the library yet; "Alle": also what is there already and identical copies
        let n = |v: usize| if checking { "…".to_string() } else { dialog::number(v) };
        let new_label = format!("{} · {}", crate::tr("Neue"), n(o.new + o.probable));
        let all_label = format!("{} · {}", crate::tr("Alle"), dialog::number(o.photos));
        let mut all = imp.show_existing || imp.show_identical;
        let opts = [(false, new_label.as_str()), (true, all_label.as_str())];
        let tips = ["Nur Fotos, die noch nicht in der Bibliothek sind", "Auch Fotos, die schon in der Bibliothek sind, und bytegleiche Kopien"];
        if lr::segmented_tips(ui, &mut all, &opts, &tips, 8.0) {
            imp.show_existing = all;
            imp.show_identical = all;
        }
        ui.add_space(lr::ITEM_GAP);
        // the switch for the import checks keeps its room at the right, the size control left of it, the type menu takes
        // what is left
        let links_w = grid::all_toggle_width(ui, imp);
        // a narrow middle: the size control gives way (the menu keeps at least 110 pt)
        let with_size = ui.available_width() >= 150.0 + SIZE_W + links_w + 3.0 * lr::ITEM_GAP;
        let size_w = if with_size { SIZE_W } else { 0.0 };
        let menu_w = (ui.available_width() - size_w - links_w - 3.0 * lr::ITEM_GAP).clamp(70.0, 150.0);
        let with_links = ui.available_width() >= 150.0 + links_w + 2.0 * lr::ITEM_GAP;
        let menu_w = if with_links { menu_w } else { ui.available_width().min(150.0) };
        types_menu(ui, imp, &o, menu_w);
        // too narrow for the switch as well: the day heads and the folder list remain
        if !with_links {
            return;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            grid::all_toggle(ui, imp);
            if with_size {
                ui.add_space(lr::ITEM_GAP);
                side::size_control(ui, imp);
            }
        });
    });
}

/// The file types of the source (switched off types are neither shown nor imported) and "RAW+JPG: nur RAW".
fn types_menu(ui: &mut egui::Ui, imp: &mut Import, o: &sel::Overview, width: f32) {
    let off = o.files.iter().filter(|(f, _)| imp.filter.types_off.contains(f)).count();
    let text = if off == 0 { crate::tr("Alle Typen").to_string() } else { crate::trf!("{a} von {b} Typen", a = o.files.len() - off, b = o.files.len()) };
    let r = lr::combo("imp-typen").selected_text(text).width(width).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
        ui.set_min_width(200.0);
        for (f, n) in &o.files {
            let mut on = !imp.filter.types_off.contains(f);
            if lr::switch_text(ui, &mut on, &format!("{f} · {}", dialog::number(*n))).changed() {
                if on {
                    imp.filter.types_off.remove(f);
                } else {
                    imp.filter.types_off.insert(f.clone());
                }
            }
        }
        ui.separator();
        let mut raw_only = imp.filter.raw_only;
        let r = ui.add_enabled_ui(o.pairs > 0 || raw_only, |ui| lr::switch_text(ui, &mut raw_only, "RAW+JPG: nur RAW")).inner;
        lr::hover_tip(ui, &r, "Bei RAW und JPG derselben Aufnahme nur das RAW importieren; JPGs ohne RAW bleiben dabei");
        if raw_only != imp.filter.raw_only {
            imp.filter.raw_only = raw_only;
            library::settings::set("importRawOnly", serde_json::json!(raw_only));
        }
    });
    lr::hover_tip(ui, &r.response, "Dateitypen der Quelle: abgewählte Dateien werden weder gezeigt noch importiert");
}

/// "04.10.2012 – 28.05.2017 · 2 schon da · 1 identisch" at the left, "37 von 38 gewählt · 1,9 GB" at the right, or the
/// progress of reading.
fn status_line(ui: &mut egui::Ui, imp: &Import) {
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), STATUS_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        // a camera that is not listing (pulled, locked, asleep …) says so: never "liest die Fotos" for nothing
        if imp.scanning {
            if let Some(st) = camera::chosen_state(imp).filter(|s| !matches!(s, library::import_source::CamState::Opening | library::import_source::CamState::Catalog(_) | library::import_source::CamState::Ready(_))) {
                let (t, c) = camera::state_text(&st);
                ui.add(egui::Label::new(egui::RichText::new(t).size(lr::SMALL_SIZE).color(c)).truncate());
                return;
            }
        }
        if imp.scanning {
            let (g, n) = imp.scan.lock().unwrap().state_key;
            let n = n.max(imp.cand.len());
            let cam = camera::chosen_state(imp);
            let listing = matches!(cam, Some(library::import_source::CamState::Opening | library::import_source::CamState::Catalog(_)));
            // a camera listing its files: a bar with how far it is (the camera reports percent; the total follows from it)
            if let (true, false, Some(library::import_source::CamState::Catalog(pct))) = (listing, imp.cand.is_empty(), &cam) {
                let read = imp.cand.len();
                let total = if *pct >= 2 { (read * 100 / *pct as usize).max(read) } else { 0 };
                let (bar, _) = ui.allocate_exact_size(egui::vec2(110.0, 4.0), egui::Sense::hover());
                ui.painter().rect_filled(bar, 0.0, lr::gray(0x2a));
                let done = if total > 0 { (*pct as f32 / 100.0).clamp(0.0, 1.0) } else { 0.0 };
                ui.painter().rect_filled(egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * done, 4.0)), 0.0, lr::gray(0x8a));
                ui.add_space(lr::ITEM_GAP);
                let t = if total > 0 { crate::trf!("{a} von {b} gelesen", a = dialog::number(read), b = dialog::number(total)) } else { crate::trf!("{n} Dateien gelesen", n = dialog::number(read)) };
                ui.add(egui::Label::new(egui::RichText::new(t).size(lr::SMALL_SIZE).color(lr::TEXT_DIM())).truncate());
                return;
            }
            ui.add(egui::Spinner::new().size(11.0));
            let t = if imp.cand.is_empty() {
                crate::tr("liest die Fotos …").to_string()
            } else if listing {
                crate::trf!("{n} Dateien gelesen", n = dialog::number(imp.cand.len()))
            } else if g >= n && n > 0 {
                crate::tr("vergleicht mit der Bibliothek …").to_string()
            } else {
                crate::trf!("prüft, was schon da ist … {g} von {n}", g = dialog::number(g), n = dialog::number(n))
            };
            ui.add(egui::Label::new(egui::RichText::new(t).size(lr::SMALL_SIZE).color(lr::TEXT_DIM())).truncate());
            return;
        }
        let o = sel::overview(&imp.cand, &imp.cells.iter().map(|c| c.members.clone()).collect::<Vec<_>>());
        let mut parts = Vec::new();
        let range = grid::date_range(imp);
        if !range.is_empty() {
            parts.push(range);
        }
        if o.there > 0 {
            parts.push(crate::trf!("{a} schon da", a = dialog::number(o.there)));
        }
        if o.probable > 0 {
            parts.push(crate::trf!("{a} vermutlich da", a = dialog::number(o.probable)));
        }
        if o.identical > 0 {
            parts.push(crate::trf!("{a} identisch", a = dialog::number(o.identical)));
        }
        // the choice keeps its room at the right ("37 von 38 gewählt · 1,9 GB"); the rest is cut before it
        let chosen = (imp.mode != Mode::InPlace).then(|| {
            let t = imp.chosen_tally();
            let total = (0..imp.cells.len()).filter(|&ci| imp.selectable(ci) && imp.cell_visible(ci)).count();
            let mut job = egui::text::LayoutJob::default();
            let strong = egui::TextFormat { font_id: lr::semibold(lr::SMALL_SIZE), color: lr::TEXT_STRONG(), ..Default::default() };
            let quiet = egui::TextFormat { font_id: egui::FontId::monospace(lr::SMALL_SIZE), color: lr::TEXT_DIM(), ..Default::default() };
            job.append(&dialog::number(imp.chosen().count()), 0.0, strong.clone());
            job.append(&format!(" {}", crate::trf!("von {b} gewählt", b = dialog::number(total))), 0.0, quiet.clone());
            if t.bytes > 0 {
                job.append(" · ", 0.0, quiet);
                job.append(&dialog::size(t.bytes), 0.0, strong);
            }
            job
        });
        let right_w = chosen.as_ref().map(|j| ui.painter().layout_job(j.clone()).size().x + 2.0 * lr::ITEM_GAP).unwrap_or(0.0);
        let left_w = (ui.available_width() - right_w).max(40.0);
        ui.allocate_ui_with_layout(egui::vec2(left_w, STATUS_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let r = ui.add(egui::Label::new(egui::RichText::new(parts.join(" · ")).size(lr::SMALL_SIZE).color(lr::TEXT_DIM())).truncate());
            lr::hover_tip(ui, &r, "Schon da: gleicher Inhalt in der Bibliothek, egal unter welchem Namen; vermutlich da: gleiche Größe und Name oder Aufnahmezeit wie ein Foto auf einem nicht verbundenen Laufwerk; identisch: bytegleiche Kopien in dieser Quelle");
        });
        if let Some(job) = chosen {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(job).truncate());
            });
        }
    });
}
