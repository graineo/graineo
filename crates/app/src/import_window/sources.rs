//! The source of the import window as a menu in the head (design "Import- und Export-Fenster entschlackt": no source
//! column): the button shows the source read now ("SIGMA · 38 neu"); the menu lists the cards (with ⏏) and cameras,
//! the recent folders, "Ordner wählen …" and the catalog takeovers (Lightroom, Capture One; each has its own window).
//! A click on a row reads that source; photos and folders may also be dragged onto the window.

use super::*;
use crate::lr::LineIcon;

/// Recent folders shown.
const RECENT: usize = 4;

/// The head button: the source and how many photos are new in it.
pub(super) fn head_button(ui: &mut egui::Ui, imp: &Import, max_w: f32) -> egui::Response {
    let icon = match &imp.source {
        Some(q) if camera::is_camera(Some(q)) => LineIcon::Camera,
        Some(q) if imp.cards.contains(q) => LineIcon::Drive,
        _ => LineIcon::Folder,
    };
    let text = match source_name(imp) {
        None => crate::tr("Keine Quelle").to_string(),
        Some(name) if imp.scanning && imp.cand.is_empty() => name,
        Some(name) => {
            let o = library::import_select::overview(&imp.cand, &imp.cells.iter().map(|c| c.members.clone()).collect::<Vec<_>>());
            if imp.scanning {
                name
            } else {
                format!("{name} · {}", crate::trf!("{a} neu", a = dialog::number(o.new)))
            }
        }
    };
    lr::head_menu_button(ui, icon, &text, max_w, "Quelle wählen: Karte, Kamera, Ordner oder Katalog")
}

/// The menu below the head button.
pub(super) fn menu(ui: &mut egui::Ui, imp: &mut Import, pick: &mut side::Picks) {
    ui.set_min_width(260.0);
    let current = imp.source.clone();
    let mut any = false;
    let mut copied = false;
    for card in imp.cards.clone() {
        any = true;
        let (r, eject) = row(ui, LineIcon::Drive, &folder_name(&card), current.as_ref() == Some(&card), true);
        if eject {
            pick.eject_card = Some(card.clone());
        } else if r.clicked() && current.as_ref() != Some(&card) {
            pick.card = Some(card.clone());
        }
    }
    for name in imp.reading.clone() {
        any = true;
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(11.0));
            ui.add(egui::Label::new(egui::RichText::new(crate::trf!("„{n}“ wird gelesen …", n = name)).small().color(lr::TEXT_DIM())).truncate());
        });
    }
    if !imp.cameras.rows().is_empty() {
        any = true;
        camera::sources(ui, imp, pick, &|ui, name, chosen| row(ui, LineIcon::Camera, name, chosen, false).0);
    }
    if let Some(m) = imp.cameras.missing() {
        any = true;
        copied = camera_install::show(ui, &m);
    }
    if any {
        ui.separator();
    }
    for p in recent_sources().into_iter().filter(|p| Some(p) != current.as_ref()).take(RECENT) {
        let (r, _) = row(ui, LineIcon::Folder, &folder_name(&p), false, false);
        lr::hover_tip(ui, &r, &p.display().to_string());
        if r.clicked() {
            pick.card = Some(p);
        }
    }
    let (r, _) = row(ui, LineIcon::Plus, crate::tr("Ordner wählen …"), false, false);
    lr::hover_tip(ui, &r, "Einen Ordner als Quelle wählen");
    if r.clicked() {
        pick.source = true;
    }
    ui.separator();
    let (r, _) = row(ui, LineIcon::Image, crate::tr("Lightroom …"), false, false);
    lr::hover_tip(ui, &r, "Fotos, Bewertungen und Entwicklungen aus einem Lightroom-Katalog übernehmen (eigenes Fenster)");
    if r.clicked() {
        pick.lightroom = true;
    }
    let (r, _) = row(ui, LineIcon::Image, crate::tr("Capture One …"), false, false);
    lr::hover_tip(ui, &r, "Fotos und Bewertungen aus einem Capture-One-Katalog übernehmen (eigenes Fenster)");
    if r.clicked() {
        pick.capture_one = true;
    }
    // every other click in the menu closes it; after copying the check mark stays to be seen (the click that opened
    // the menu lies outside)
    let area = ui.min_rect();
    if !copied && ui.input(|i| i.pointer.any_click() && i.pointer.interact_pos().is_some_and(|p| area.contains(p))) {
        ui.close();
    }
}

/// One row: line symbol, name (cut with "…"), ⏏ for a card; the source read now is marked. Returns the row and whether
/// ⏏ was clicked.
fn row(ui: &mut egui::Ui, icon: LineIcon, name: &str, current: bool, ejectable: bool) -> (egui::Response, bool) {
    let mut eject = false;
    let r = lr::list_item(ui, "", current);
    let rect = r.rect;
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut right = rect.right() - 4.0;
    if ejectable {
        let e = egui::Rect::from_min_max(egui::pos2(right - 18.0, rect.top()), egui::pos2(right, rect.bottom()));
        let er = ui.interact(e, ui.scope_id().with(("eject", name)), egui::Sense::click());
        let col = if er.hovered() { lr::TEXT_STRONG() } else { lr::TEXT_DIM() };
        ui.painter().text(e.center(), egui::Align2::CENTER_CENTER, "⏏", font.clone(), col);
        lr::hover_tip(ui, &er, "Karte auswerfen");
        if er.clicked() {
            eject = true;
        }
        right -= 22.0;
    }
    let p = ui.painter();
    let color = if r.hovered() || current { lr::TEXT_STRONG() } else { lr::TEXT() };
    lr::line_icon(p, egui::Rect::from_center_size(egui::pos2(rect.left() + 12.0, rect.center().y), egui::vec2(13.0, 13.0)), icon, lr::TEXT_DIM());
    let mut job = egui::text::LayoutJob::simple_singleline(name.to_string(), font, color);
    job.wrap = egui::text::TextWrapping { max_width: (right - rect.left() - 28.0).max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let g = p.layout_job(job);
    p.galley(egui::pos2(rect.left() + 26.0, rect.center().y - g.size().y / 2.0), g, color);
    (r, eject)
}
