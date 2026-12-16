//! Settings → Import: the camera names of the import's folder pattern ([`library::camera_names`]): one row per camera
//! (model as the file names it, folder name for `{Camera}`, group for `{Sensor}`) and the folder names of the groups.
//! Cameras appear by themselves when a source with a new camera is read. The fields keep their text while typed and
//! take it with ↩ (or when they lose the focus); the table only decides where *new* imports go.

use library::camera_names::{self as cn, Sensor, Table};

use crate::lr;

/// The table as last read or saved (the settings file is not read every frame).
static TABLE: std::sync::Mutex<Option<(sysdirs::clock::Instant, Table)>> = std::sync::Mutex::new(None);

fn table() -> Table {
    let mut g = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    match &*g {
        Some((t, table)) if t.elapsed() < std::time::Duration::from_secs(2) => table.clone(),
        _ => {
            let table = cn::load();
            *g = Some((sysdirs::clock::Instant::now(), table.clone()));
            table
        }
    }
}

fn store(t: &Table) {
    cn::save(t);
    *TABLE.lock().unwrap_or_else(|e| e.into_inner()) = Some((sysdirs::clock::Instant::now(), t.clone()));
}

/// Name of a group as shown in the menu (the folder name is the user's).
fn group_label(s: Sensor) -> &'static str {
    match s {
        Sensor::Foveon => "Foveon",
        Sensor::Bayer => "Bayer",
        Sensor::XTrans => "X-Trans",
    }
}

/// A text field that edits `value` only on ↩ or when it loses the focus; `true` when it took a new value.
fn name_field(ui: &mut egui::Ui, id: egui::Id, value: &mut String, hint: &str, width: f32) -> bool {
    let mut text: String = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| value.clone());
    let r = lr::edit_field(ui, egui::TextEdit::singleline(&mut text).id(id).hint_text(crate::tr(hint)).desired_width(width).font(egui::FontId::monospace(11.0)));
    lr::hover_tip(ui, &r, "↩ übernimmt; „/“ legt eine weitere Ebene an");
    if r.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, text));
        return false;
    }
    ui.data_mut(|d| d.remove::<String>(id));
    if r.lost_focus() && text.trim() != value.trim() {
        *value = text.trim().to_string();
        return true;
    }
    false
}

pub fn settings_page(ui: &mut egui::Ui) {
    let mut t = table();
    let mut changed = false;

    crate::prefs::group(ui, &crate::trf!("Kameranamen · {n} Kameras", n = t.cameras.len()), |ui| {
        if t.cameras.is_empty() {
            ui.add_space(4.0);
            ui.add(egui::Label::new(egui::RichText::new(crate::tr("Keine Kameras")).color(lr::TEXT_DIM())).wrap());
            ui.add_space(4.0);
            return;
        }
        let width = ui.available_width() - 12.0;
        let gap = lr::ITEM_GAP;
        let group_w = 110.0;
        let model_w = ((width - group_w - 2.0 * gap) * 0.5).max(120.0);
        let folder_w = (width - model_w - group_w - 2.0 * gap - 8.0).max(100.0);
        // column headings
        ui.horizontal(|ui| {
            for (title, w) in [("Kamera (aus der Datei)", model_w), ("Ordnername {Camera}", folder_w), ("Gruppe {Sensor}", group_w)] {
                ui.allocate_ui_with_layout(egui::vec2(w, 20.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(w);
                    lr::subheading(ui, crate::tr(title));
                });
            }
        });
        for (i, e) in t.cameras.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(egui::vec2(model_w, 26.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_width(model_w);
                    ui.add(egui::Label::new(egui::RichText::new(e.label()).color(lr::TEXT())).truncate());
                });
                let mut folder = e.folder.clone();
                if name_field(ui, egui::Id::new(("import-camera-folder", i)), &mut folder, "Ordnername", folder_w) {
                    e.folder = if folder.is_empty() { cn::default_folder(&e.make, &e.model) } else { folder };
                    changed = true;
                }
                let mut s = e.sensor;
                lr::combo(("import-camera-group", i)).selected_text(crate::tr(group_label(s))).width(group_w).show_ui(ui, |ui| {
                    for g in Sensor::ALL {
                        ui.selectable_value(&mut s, g, crate::tr(group_label(g)));
                    }
                });
                if s != e.sensor {
                    e.sensor = s;
                    changed = true;
                }
            });
        }
    });
    crate::prefs::group(ui, crate::tr("Ordnernamen der Gruppen"), |ui| {
        for s in Sensor::ALL {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(egui::vec2(140.0, 26.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_width(140.0);
                    ui.label(egui::RichText::new(crate::tr(group_label(s))).color(lr::TEXT()));
                });
                let mut name = t.sensor_name(s).to_string();
                if name_field(ui, egui::Id::new(("import-sensor-name", s.key())), &mut name, s.default_name(), 200.0) {
                    t.sensor_names[s as usize] = if name == s.default_name() { String::new() } else { name };
                    changed = true;
                }
            });
        }
    });
    ui.add_space(4.0);
    ui.add(egui::Label::new(egui::RichText::new(crate::tr("Gilt nur für neue Importe. Vorhandene Ordner werden nie umbenannt oder verschoben.")).small().color(lr::TEXT_DIM())).wrap());
    if changed {
        store(&t);
    }
}

/// The same camera-name table in a narrow import tray.
pub fn compact(ui: &mut egui::Ui) -> bool {
    let mut t = table();
    let mut changed = false;
    for (i, entry) in t.cameras.iter_mut().enumerate() {
        ui.add(egui::Label::new(entry.label()).wrap());
        ui.label(crate::tr("Ordnername {Camera}"));
        let mut folder = entry.folder.clone();
        if name_field(ui, egui::Id::new(("import-tray-camera-folder", i)), &mut folder, "Ordnername", ui.available_width()) {
            entry.folder = if folder.is_empty() { cn::default_folder(&entry.make, &entry.model) } else { folder };
            changed = true;
        }
        ui.label(crate::tr("Gruppe {Sensor}"));
        let mut sensor = entry.sensor;
        lr::combo(("import-tray-camera-group", i)).selected_text(crate::tr(group_label(sensor))).width(ui.available_width()).show_ui(ui, |ui| {
            for group in Sensor::ALL { ui.selectable_value(&mut sensor, group, crate::tr(group_label(group))); }
        });
        if sensor != entry.sensor { entry.sensor = sensor; changed = true; }
    }
    ui.label(crate::tr("Ordnernamen der Gruppen"));
    for sensor in Sensor::ALL {
        ui.label(crate::tr(group_label(sensor)));
        let mut name = t.sensor_name(sensor).to_string();
        if name_field(ui, egui::Id::new(("import-tray-sensor-name", sensor.key())), &mut name, sensor.default_name(), ui.available_width()) {
            t.sensor_names[sensor as usize] = if name == sensor.default_name() { String::new() } else { name };
            changed = true;
        }
    }
    if changed { store(&t); }
    changed
}
