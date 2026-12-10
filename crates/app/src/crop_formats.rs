//! Own aspect ratios of the crop tool ("Eigenes Format …"): entered as number:number, kept in `settings.json`
//! (`cropCustomRatios`, a list of "w:h" in landscape form), shown after the built-in formats and removable from
//! their context menu. This module owns the list; the crop panel only reads it and asks for changes.

use std::sync::Mutex;

const KEY: &str = "cropCustomRatios";
/// More would push the format grid beyond three rows.
const MAX: usize = 10;

/// The list, read once from the settings (the panel draws every frame).
static LIST: Mutex<Option<Vec<(u32, u32)>>> = Mutex::new(None);

/// Parse "4:5", "65 : 24", "1.85:1" is refused (whole numbers only); the result in landscape form (larger first).
pub fn parse(text: &str) -> Option<(u32, u32)> {
    let (a, b) = text.trim().split_once([':', '/', 'x', '×'])?;
    let (a, b): (u32, u32) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    if a == 0 || b == 0 || a > 1000 || b > 1000 {
        return None;
    }
    Some((a.max(b), a.min(b)))
}

fn load() -> Vec<(u32, u32)> {
    library::settings::value(KEY).as_array().map(|v| v.iter().filter_map(|x| x.as_str().and_then(parse)).collect()).unwrap_or_default()
}

fn save(list: &[(u32, u32)]) {
    library::settings::set(KEY, serde_json::Value::Array(list.iter().map(|(a, b)| serde_json::Value::String(format!("{a}:{b}"))).collect()));
}

/// The own formats in the order they were made.
pub fn list() -> Vec<(u32, u32)> {
    let mut g = LIST.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(load).clone()
}

/// Add a format; `false` when it is there already (also as a built-in ratio) or the list is full.
pub fn add(r: (u32, u32), built_in: &[f32]) -> bool {
    let q = r.0 as f32 / r.1 as f32;
    let mut g = LIST.lock().unwrap_or_else(|e| e.into_inner());
    let list = g.get_or_insert_with(load);
    if list.len() >= MAX || built_in.iter().any(|b| (b - q).abs() < 1e-3) || list.iter().any(|&(a, b)| (a as f32 / b as f32 - q).abs() < 1e-3) {
        return false;
    }
    list.push(r);
    save(list);
    true
}

/// Remove the `i`-th own format.
pub fn remove(i: usize) {
    let mut g = LIST.lock().unwrap_or_else(|e| e.into_inner());
    let list = g.get_or_insert_with(load);
    if i < list.len() {
        list.remove(i);
        save(list);
    }
}

/// Row under the format grid: "Eigenes Format …" opens a field for number:number. Returns the ratio just made (to
/// select it at once).
pub fn editor(ui: &mut egui::Ui, built_in: &[f32]) -> Option<f32> {
    let id = ui.id().with("crop-custom-format");
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let mut text = ui.data(|d| d.get_temp::<String>(id.with("text"))).unwrap_or_default();
    let mut made = None;
    ui.horizontal(|ui| {
        if !open {
            if crate::lr::secondary_button(ui, None, crate::tr("Eigenes Format …")).clicked() {
                open = true;
                text.clear();
            }
            return;
        }
        let parsed = parse(&text);
        let r = crate::lr::text_field(ui, egui::TextEdit::singleline(&mut text).hint_text("4:5").desired_width(64.0));
        r.request_focus();
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let add_clicked = ui.add_enabled_ui(parsed.is_some(), |ui| crate::lr::secondary_button(ui, None, crate::tr("Anlegen"))).inner.clicked();
        if (add_clicked || enter) && parsed.is_some() {
            let p = parsed.unwrap_or((1, 1));
            add(p, built_in);
            made = Some(p.0 as f32 / p.1 as f32);
            open = false;
        }
        if crate::lr::secondary_button(ui, None, crate::tr("Abbrechen")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            open = false;
        }
    });
    ui.data_mut(|d| {
        d.insert_temp(id, open);
        d.insert_temp(id.with("text"), text);
    });
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratios_parse_in_landscape_form() {
        assert_eq!(parse("4:5"), Some((5, 4)));
        assert_eq!(parse(" 65 : 24 "), Some((65, 24)));
        assert_eq!(parse("3x2"), Some((3, 2)));
        assert_eq!(parse("1.85:1"), None);
        assert_eq!(parse("0:3"), None);
        assert_eq!(parse("abc"), None);
    }
}
