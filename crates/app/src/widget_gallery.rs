//! Test hook `GRAINEO_WIDGET_GALLERY=1` (only with `GRAINEO_DATA_DIR`): a window with the building blocks of the import
//! and export windows (boxes of the lists, head menu button, notice line, marks, example paths, mode
//! choice with a locked segment, main button) and the
//! placeholder editor for import subfolders and export names, each in columns 200, 260 and 300 pt wide, for screenshots
//! in every theme (`GRAINEO_THEME`) and language. Example photos are made up; nothing is read or written.

use crate::lr;
use crate::token_editor::{pattern, TokenEditor};
use std::sync::Mutex;

/// Is the gallery switched on for this run?
fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var("GRAINEO_WIDGET_GALLERY").is_ok_and(|v| v == "1" || v == "area"))
}

struct State {
    mode: u8,
    /// chosen tab of the sample fach (`area_tray`) in each column
    tab: [usize; 3],
    import: Vec<TokenEditor>,
    export: Vec<TokenEditor>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

const WIDTHS: [f32; 3] = [200.0, 260.0, 300.0];

fn samples() -> Vec<pattern::Sample> {
    let cam = |c: &str| library::folder_pattern::CameraVars { make: "SIGMA".into(), camera: c.into(), sensor: "Foveon".into(), serial: "9431".into() };
    vec![
        pattern::Sample { file: "DP3M0454.X3F".into(), capture: Some("2026-12-12T10:11:12".into()), camera: cam("dp3 Merrill"), title: Some("Libelle".into()), mono: false, chapter: None, creator: None, copyright: None },
        pattern::Sample { file: "IMG_0012.JPG".into(), capture: Some("2026-12-14T09:00:00".into()), camera: library::folder_pattern::CameraVars::unknown(), title: None, mono: false, chapter: None, creator: None, copyright: None },
        pattern::Sample { file: "DP3M0471.X3F".into(), capture: Some("2026-12-14T15:30:00".into()), camera: cam("dp3 Merrill"), title: None, mono: true, chapter: None, creator: None, copyright: None },
    ]
}

/// Draw the gallery (every frame; does nothing unless switched on).
pub fn show(ctx: &egui::Context) {
    if !enabled() {
        return;
    }
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let st = guard.get_or_insert_with(|| State {
        mode: 1,
        tab: [0; 3],
        import: WIDTHS.iter().enumerate().map(|(i, _)| TokenEditor::new(pattern::Kind::ImportFolder, &format!("gallery-import-{i}"), "{YYYY}/{YYYY}-{MM}-{DD}_{Camera}", library::folder_pattern::DEFAULT)).collect(),
        export: WIDTHS.iter().enumerate().map(|(i, _)| TokenEditor::new(pattern::Kind::ExportName, &format!("gallery-export-{i}"), "{name}_{date}_{n:3}", engine::export_names::DEFAULT_PATTERN)).collect(),
    });
    let photos = samples();
    egui::Area::new(egui::Id::unique("widget-gallery")).fixed_pos(egui::pos2(8.0, 44.0)).order(egui::Order::Foreground).show(ctx, |ui| {
        egui::Frame::NONE.fill(lr::PANEL()).inner_margin(10).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 24.0;
                for (col, w) in WIDTHS.iter().enumerate() {
                    ui.allocate_ui_with_layout(egui::vec2(*w, 2000.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.set_width(*w);
                        column(ui, st, col, &photos);
                    });
                }
            });
        });
    });
}

fn column(ui: &mut egui::Ui, st: &mut State, col: usize, photos: &[pattern::Sample]) {
    ui.label(egui::RichText::new(format!("{} pt", ui.available_width() as i32)).small().color(lr::TEXT_DIM()));
    // `GRAINEO_WIDGET_GALLERY=area`: only the fach with tabs (the rest is taller than a window)
    if engine::env::var("GRAINEO_WIDGET_GALLERY").is_ok_and(|v| v == "area") {
        area_sample(ui, st, col);
        return;
    }
    // mode choice: grey, "Hinzufügen" locked for a card
    let modes = [(0u8, "Hinzufügen"), (1, "Kopieren"), (2, "Verschieben")];
    lr::segmented_locked(ui, &mut st.mode, &modes, &["Von einer Karte wird immer kopiert", "", ""]);
    // head menu button and a notice line
    lr::head_menu_button(ui, lr::LineIcon::Drive, crate::tr("SIGMA · 38 neu"), ui.available_width(), "Quelle wählen: Karte, Kamera, Ordner oder Katalog");
    lr::notice_line(ui, lr::NoticeKind::Warn, "Ziel nicht erreichbar", Some("Anderer Ordner …"));
    // boxes: the cards of the lists (as the sections of the side panels), a changed one, a closed one at the end
    ui.spacing_mut().item_spacing.y = 4.0;
    lr::fold_card(ui, &format!("gallery-folder-{col}"), "Ordner", true, false, "Jahr / Datum", |ui| {
        ui.label("…");
    });
    lr::fold_card(ui, &format!("gallery-keywords-{col}"), "Stichwörter", true, true, "", |ui| {
        ui.label("…");
    });
    lr::fold_card(ui, &format!("gallery-more-{col}"), "Mehr", false, false, "", |ui| {
        ui.label("…");
    });
    ui.add_space(4.0);
    // marks of every group
    ui.horizontal_wrapped(|ui| {
        for (label, g) in [("Jahr", lr::TokenGroup::Date), ("Kamera", lr::TokenGroup::Camera), ("Originalname", lr::TokenGroup::Name), ("Nummer", lr::TokenGroup::Number)] {
            lr::token(ui, label, g, false);
        }
    });
    // example path
    lr::path_preview(ui, &[lr::PathPart::fixed("/Volumes/Fotos/Archiv/"), lr::PathPart::generated("2026/2026-12-14_dp3 Merrill"), lr::PathPart::fixed("/DP3M0454.X3F")], f32::INFINITY);
    ui.horizontal(|ui| {
        lr::main_button(ui, "Importieren", true);
        lr::secondary_button(ui, None, "Abbrechen");
    });
    ui.add_space(8.0);
    lr::subheading(ui, "Unterordner");
    let _ = st.import[col].show(ui, photos, None);
    ui.add_space(8.0);
    lr::subheading(ui, "Dateiname");
    let _ = st.export[col].show(ui, photos, Some(".jpg"));
    ui.add_space(8.0);
    lr::subheading(ui, crate::tr("Fach mit Reitern"));
    area_sample(ui, st, col);
}

/// The frame of a fach with tabs (`area_tray`): head with state line and menu, tab row, parts with their value while
/// closed, a fixed foot. Made-up content, 600 pt high.
fn area_sample(ui: &mut egui::Ui, st: &mut State, col: usize) {
    use crate::area_tray::{AreaTray, PartOptions, Tab};
    const TABS: [Tab; 3] = [Tab { name: "Film", icon: lr::Icon::Film }, Tab { name: "Abzug", icon: lr::Icon::Image }, Tab { name: "Abwedeln", icon: lr::Icon::PaintBrush }];
    let tab = &mut st.tab[col];
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 600.0), egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_height(600.0);
        let mut foot = |ui: &mut egui::Ui| {
            ui.add_space(lr::GAP);
            lr::main_button_min(ui, "Speichern", true, ui.available_width());
        };
        AreaTray::new("gallery", "Film", &TABS).state("Delta 100 · neutral", true).menu(&["Speichern"]).show(ui, tab, Some(&mut foot), |ui, tab, parts| {
            if tab != 0 {
                return;
            }
            parts.part(ui, &format!("korn-{col}"), "Korn", PartOptions { modified: true, open_at_start: true, ..Default::default() }, |ui| {
                ui.label("…");
            });
            parts.part(ui, &format!("farbton-{col}"), "Farbton", PartOptions::default(), |ui| {
                ui.label("…");
            });
            parts.part(ui, &format!("filter-{col}"), "Aufnahmefilter", PartOptions::default(), |ui| {
                ui.label("…");
            });
        });
    });
}
