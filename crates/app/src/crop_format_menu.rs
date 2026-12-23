//! Format row of the Crop tool: "Format  3:2 ▾" with a menu (Original, Free, the built-in ratios, own ratios with a
//! remove button, and two number fields "w : h" the frame follows while typing), next to it landscape/portrait and the
//! lock. One fixed-height row instead of a grid of buttons (issue #23), so nothing below it moves when own formats
//! are added. The own ratios are owned by [`crate::crop_formats`]; this module only draws and reports the choice.

use crate::crop_formats;
use crate::lr;

/// Width of the landscape/portrait toggle (`lr::orientation_toggle`).
const ORIENTATION_W: f32 = 56.0;

/// Built-in ratios in landscape form with their labels.
pub const BUILT_IN: [(f32, &str); 9] =
    [(1.0, "1:1"), (5.0 / 4.0, "5:4"), (4.0 / 3.0, "4:3"), (7.0 / 6.0, "7:6"), (7.0 / 5.0, "7:5"), (3.0 / 2.0, "3:2"), (16.0 / 9.0, "16:9"), (21.0 / 9.0, "21:9"), (65.0 / 24.0, "65:24 (XPan)")];

/// What was chosen in the row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    /// A ratio in landscape form (`None` = free); the caller turns it to the current orientation.
    Preset { ratio: Option<f32>, original: bool },
    /// Typed into the number fields: width / height exactly as entered (not turned).
    Exact(f32),
    /// "As shot": the framing the camera chose (X3F), restored exactly; the caller reads it from the photo.
    AsShot,
}

#[derive(Default)]
pub struct Outcome {
    pub pick: Option<Pick>,
    /// Landscape/portrait toggled
    pub flip: bool,
    /// The segment that is already active was clicked: apply the shown format to the frame
    pub apply: bool,
    /// Lock clicked (hold the current ratio, or release it)
    pub lock: bool,
}

fn norm(r: f32) -> f32 {
    if r >= 1.0 { r } else { 1.0 / r }
}

/// "3:2" → "2:3" in portrait; a name in brackets stays at the end ("65:24 (XPan)" → "24:65 (XPan)").
fn oriented(label: &str, landscape: bool) -> String {
    let (ratio, name) = match label.find(" (") {
        Some(i) => label.split_at(i),
        None => (label, ""),
    };
    match ratio.split_once(':') {
        Some((a, b)) if !landscape && a != b => format!("{b}:{a}{name}"),
        _ => label.to_string(),
    }
}

/// Label of the active ratio for the closed menu.
fn shown_label(current: Option<f32>, original: f32, original_on: bool, own: &[(u32, u32)], landscape: bool) -> String {
    let Some(c) = current else { return crate::tr("Frei").to_string() };
    let n = norm(c);
    if original_on && (n - norm(original)).abs() < 1e-3 {
        return crate::tr("Original").to_string();
    }
    if let Some((_, l)) = BUILT_IN.iter().find(|(r, _)| (r - n).abs() < 1e-3) {
        return oriented(l, landscape);
    }
    if let Some((a, b)) = own.iter().find(|(a, b)| (*a as f32 / *b as f32 - n).abs() < 1e-3) {
        return oriented(&format!("{a}:{b}"), landscape);
    }
    if (n - norm(original)).abs() < 1e-3 {
        return crate::tr("Original").to_string();
    }
    // a ratio from the lock or the number fields: as "1,62:1" in its orientation
    let t = format!("{:.2}", n).replace('.', ",");
    if landscape { format!("{t}:1") } else { format!("1:{t}") }
}

/// A ratio (landscape form, ≥ 1) as a short label: the name of a built-in format ("21:9") or "1,75:1"; turned to
/// portrait when the frame lies upright.
fn ratio_label(r: f32, landscape: bool) -> String {
    if let Some((_, l)) = BUILT_IN.iter().find(|(b, _)| (b - r).abs() < 1e-3) {
        return oriented(l, landscape);
    }
    let t = format!("{:.2}", r).replace('.', ",");
    if landscape { format!("{t}:1") } else { format!("1:{t}") }
}

/// Draws the row. `current` is the active ratio (`None` = free), `original` the ratio of the photo (w/h, oriented),
/// `original_on` whether "Original" was chosen, `as_shot` the ratio (w/h) of the camera's framing when the photo has
/// one that differs from the whole image.
pub fn row(ui: &mut egui::Ui, current: Option<f32>, original: f32, original_on: bool, as_shot: Option<f32>) -> Outcome {
    let mut out = Outcome::default();
    let landscape = current.map_or(original >= 1.0, |a| a >= 1.0);
    // own formats equal to a built-in ratio (hand-edited settings) are not shown twice
    let own: Vec<(usize, (u32, u32))> = crop_formats::list()
        .into_iter()
        .enumerate()
        .filter(|(_, (a, b))| !BUILT_IN.iter().any(|(r, _)| (r - *a as f32 / *b as f32).abs() < 1e-3))
        .collect();
    let own_pairs: Vec<(u32, u32)> = own.iter().map(|(_, p)| *p).collect();
    let is = |r: f32| current.is_some_and(|c| (norm(c) - r).abs() < 1e-3);
    // the item "As shot" carries the check mark when the active frame has the camera's ratio (not also the list entry)
    let as_on = !original_on && as_shot.is_some_and(|r| is(norm(r)));
    let fields_id = ui.scope_id().with("crop-format-fields");
    // a ratio typed into the number fields is named as typed ("11:8"), not as a decimal
    let typed_label = ui.data(|d| d.get_temp::<(String, String)>(fields_id)).and_then(|(w, h)| {
        let (a, b) = (w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?);
        (b > 0.0 && current.is_some_and(|c| (c - a / b).abs() < 1e-3)).then(|| format!("{}:{}", w.trim(), h.trim()))
    });
    let label = match typed_label {
        Some(l) if !original_on => l,
        _ => shown_label(current, original, original_on, &own_pairs, landscape),
    };
    ui.horizontal(|ui| {
        // a narrow tray: the label column gives up some room so menu, orientation and lock fit beside it
        let label_w = if lr::visible_width(ui) < 260.0 { 70.0 } else { 96.0 };
        lr::field_label_sized(ui, crate::tr("Format"), label_w, lr::CONTROL_H);
        // the menu fills the value column up to landscape/portrait and the lock at the right edge; all three as high
        // as a segmented choice
        // tight gaps: in a narrow tray the three parts have to fit beside the label
        ui.spacing_mut().item_spacing.x = 4.0;
        let gap = ui.spacing().item_spacing.x;
        let combo_w = (lr::visible_width(ui) - ORIENTATION_W - lr::CONTROL_H - 2.0 * gap).max(40.0);
        ui.spacing_mut().interact_size.y = lr::CONTROL_H;
        lr::combo("crop-format").selected_text(egui::RichText::new(label).color(lr::TEXT_STRONG())).width(combo_w).height(f32::INFINITY).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
            ui.set_min_width(170.0);
            if lr::menu_item_checked(ui, original_on && current.is_some(), crate::tr("Original"), "", true) {
                out.pick = Some(Pick::Preset { ratio: Some(norm(original)), original: true });
            }
            if let Some(r) = as_shot {
                let label = crate::trf!("Wie Aufnahme ({r})", r = ratio_label(norm(r), landscape));
                if lr::menu_item_checked(ui, as_on, &label, "", true) {
                    out.pick = Some(Pick::AsShot);
                }
            }
            if lr::menu_item_checked(ui, current.is_none(), crate::tr("Frei"), "", true) {
                out.pick = Some(Pick::Preset { ratio: None, original: false });
            }
            ui.separator();
            for (r, l) in BUILT_IN {
                if lr::menu_item_checked(ui, !original_on && !as_on && is(r), &oriented(l, landscape), "", true) {
                    out.pick = Some(Pick::Preset { ratio: Some(r), original: false });
                }
            }
            if !own.is_empty() {
                ui.separator();
            }
            let mut remove = None;
            for (i, (a, b)) in &own {
                let r = *a as f32 / *b as f32;
                ui.horizontal(|ui| {
                    if lr::menu_item_checked(ui, !original_on && !as_on && is(r), &oriented(&format!("{a}:{b}"), landscape), "", true) {
                        out.pick = Some(Pick::Preset { ratio: Some(r), original: false });
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if lr::icon_button_hint(ui, lr::Icon::X, false, crate::tr("Format entfernen")) {
                            remove = Some(*i);
                        }
                    });
                });
            }
            if let Some(i) = remove {
                crop_formats::remove(i);
            }
            ui.separator();
            // number fields: the frame follows each change; "Als Format merken" keeps the ratio in the list
            let (mut w, mut h) = ui.data(|d| d.get_temp::<(String, String)>(fields_id)).unwrap_or_else(|| ("16".into(), "9".into()));
            let mut typed = false;
            ui.horizontal(|ui| {
                lr::field_label(ui, crate::tr("Eigenes Format"));
                typed |= lr::text_field(ui, egui::TextEdit::singleline(&mut w).desired_width(34.0).align(egui::Align2::CENTER_CENTER)).changed();
                ui.label(":");
                typed |= lr::text_field(ui, egui::TextEdit::singleline(&mut h).desired_width(34.0).align(egui::Align2::CENTER_CENTER)).changed();
            });
            let parsed = crop_formats::parse(&format!("{w}:{h}"));
            let exact = parsed.and_then(|_| Some(w.trim().parse::<f32>().ok()? / h.trim().parse::<f32>().ok()?));
            if typed {
                if let Some(r) = exact {
                    out.pick = Some(Pick::Exact(r));
                }
            }
            let known = parsed.is_some_and(|(a, b)| {
                let q = a as f32 / b as f32;
                BUILT_IN.iter().any(|(r, _)| (r - q).abs() < 1e-3) || own_pairs.iter().any(|(x, y)| (*x as f32 / *y as f32 - q).abs() < 1e-3)
            });
            let save = ui.add_enabled_ui(parsed.is_some() && !known, |ui| lr::secondary_button(ui, None, crate::tr("Als Format merken"))).inner.clicked();
            if save {
                if let (Some(p), Some(r)) = (parsed, exact) {
                    crop_formats::add(p, &BUILT_IN.map(|(r, _)| r));
                    out.pick = Some(Pick::Exact(r));
                }
                ui.close();
            }
            ui.data_mut(|d| d.insert_temp(fields_id, (w, h)));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let locked = current.is_some();
            let (icon, tip) = if locked { (lr::Icon::Lock, crate::tr("Format gesperrt – klicken zum Freigeben")) } else { (lr::Icon::LockOpen, crate::tr("Format frei – klicken zum Sperren")) };
            out.lock = lr::icon_button_sized(ui, icon, locked, tip, egui::vec2(lr::CONTROL_H, lr::CONTROL_H), 16.0);
            let mut l = landscape;
            match lr::orientation_toggle(ui, &mut l) {
                lr::OrientationClick::Changed => out.flip = true,
                lr::OrientationClick::Active => out.apply = true,
                lr::OrientationClick::None => {}
            }
        });
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_camera_ratio_is_named_like_a_format() {
        assert_eq!(ratio_label(21.0 / 9.0, true), "21:9");
        assert_eq!(ratio_label(21.0 / 9.0, false), "9:21");
        assert_eq!(ratio_label(1.75, true), "1,75:1");
    }

    #[test]
    fn labels_follow_orientation_and_choice() {
        assert_eq!(shown_label(None, 1.5, false, &[], true), crate::tr("Frei"));
        assert_eq!(shown_label(Some(1.5), 1.5, false, &[], true), "3:2");
        assert_eq!(shown_label(Some(2.0 / 3.0), 1.5, false, &[], false), "2:3");
        assert_eq!(shown_label(Some(1.5), 1.5, true, &[], true), crate::tr("Original"));
        assert_eq!(shown_label(Some(0.8), 1.5, false, &[], false), "4:5");
        assert_eq!(shown_label(Some(11.0 / 8.0), 1.5, false, &[(11, 8)], true), "11:8");
        assert_eq!(shown_label(Some(1.62), 1.5, false, &[], true), "1,62:1");
    }
}
