//! Print size in the section Bild of the module Print (forum feedback 1.9.4: "a photo for 18 × 24 cm"): the photo in a
//! fixed size on paper, whatever the sheet. A choice "Format" with "Zelle" (the cells follow paper and grid, as before),
//! the usual photo sizes, the sizes saved by the user and "Eigenes Format …"; with a size: width × height in the unit
//! chosen (cm, mm, inch), upright or across, and saving it under its name. The photo fills that size; dragging in the
//! preview moves the visible part as with "Ausfüllen". Nothing of the photo file changes.
//!
//! Choosing a size (standard, saved or "Eigenes Format …") sets Hoch/Quer to suit the main photo (portrait photo →
//! upright size, landscape → across). The user may switch it afterwards; that stays until the
//! next choice (changing the photo does not overwrite it).
//!
//! Remembered in `settings.json`: the unit (`printUnit`) and the saved sizes (`printSizes`, list of
//! `{name, widthMm, heightMm}`). The logic is in `print::print_size`.

use eframe::egui;
use print::print_size::{self as ps, NamedSize, PrintSize, Unit};
use print::template::{Orientation, Template};

use super::row;
use crate::lr;

/// Settings keys.
const UNIT_KEY: &str = "printUnit";
const SIZES_KEY: &str = "printSizes";

/// The unit chosen (default cm).
pub(super) fn unit() -> Unit {
    library::settings::value(UNIT_KEY).as_str().and_then(Unit::from_id).unwrap_or_default()
}

fn set_unit(u: Unit) {
    library::settings::set(UNIT_KEY, serde_json::json!(u.id()));
}

/// The sizes the user saved.
pub(super) fn saved() -> Vec<NamedSize> {
    serde_json::from_value(library::settings::value(SIZES_KEY)).unwrap_or_default()
}

fn set_saved(list: &[NamedSize]) {
    library::settings::set(SIZES_KEY, serde_json::to_value(list).unwrap_or_default());
}

/// What the choice "Format" offers, in its order.
#[derive(Clone, Debug, PartialEq)]
enum Pick {
    /// no size: the cells follow paper, margins and grid
    Cell,
    /// a size (short, long side in mm)
    Size(f64, f64),
    /// a free size typed in
    Own,
}

/// Text of the current choice.
fn shown(size: Option<PrintSize>, saved: &[NamedSize], u: Unit) -> String {
    let Some(s) = size else { return crate::tr("Zelle").to_string() };
    if let Some(n) = saved.iter().find(|n| s.same_size(n.width_mm, n.height_mm)) {
        return n.name.clone();
    }
    localize(&ps::label(s.width_mm, s.height_mm, u))
}

/// Decimal comma where the language uses it.
fn localize(text: &str) -> String {
    use crate::menu::i18n::DeComma;
    text.to_string().de_comma()
}

/// The size after a choice in "Format": `current` = size in use, `sheet` = orientation of the sheet, `photo_aspect` =
/// width / height of the main photo (if known). A size suits the photo's orientation; for a square or unknown photo
/// it keeps the orientation in use (of the size before, else of the sheet).
fn picked(pick: &Pick, current: Option<PrintSize>, sheet: Orientation, photo_aspect: Option<f64>) -> Option<PrintSize> {
    let kept = current.map_or(sheet, |s| s.orientation);
    let orientation = photo_aspect.and_then(ps::orientation_for_photo).unwrap_or(kept);
    match *pick {
        Pick::Cell => None,
        Pick::Size(a, b) => Some(PrintSize::new(a, b, orientation)),
        // a free size starts from the one in use, else from 18 × 24 cm
        Pick::Own => {
            let s = current.unwrap_or(PrintSize::new(180.0, 240.0, orientation));
            Some(PrintSize::new(s.width_mm, s.height_mm, orientation))
        }
    }
}

/// The rows of the print size in the section Bild. `t.image.size` is changed in place; `photo_aspect` = width /
/// height of the main photo (sets the orientation of a size chosen).
pub(super) fn rows(ui: &mut egui::Ui, t: &mut Template, photo_aspect: Option<f64>) {
    let u = unit();
    let list = saved();
    let mut pick = test_pick();
    row(ui, crate::tr("Format"), |ui| {
        let c = lr::combo("print-size").selected_text(shown(t.image.size, &list, u)).width(130.0).show_ui(ui, |ui| {
            if ui.selectable_label(t.image.size.is_none(), crate::tr("Zelle")).clicked() {
                pick = Some(Pick::Cell);
            }
            ui.separator();
            for (s, l) in ps::STANDARD {
                let on = t.image.size.is_some_and(|x| x.same_size(*s, *l));
                if ui.selectable_label(on, localize(&ps::label(*s, *l, u))).clicked() {
                    pick = Some(Pick::Size(*s, *l));
                }
            }
            if !list.is_empty() {
                ui.separator();
                for n in &list {
                    let on = t.image.size.is_some_and(|x| x.same_size(n.width_mm, n.height_mm));
                    if ui.selectable_label(on, &n.name).clicked() {
                        pick = Some(Pick::Size(n.width_mm, n.height_mm));
                    }
                }
            }
            ui.separator();
            if ui.selectable_label(false, crate::tr("Eigenes Format …")).clicked() {
                pick = Some(Pick::Own);
            }
        });
        lr::hover_tip(ui, &c.response, "Größe des Fotos auf dem Papier; das Foto füllt sie, der Überstand wird abgeschnitten (im Bild ziehen verschiebt den Ausschnitt)");
    });
    if let Some(p) = pick {
        t.image.size = picked(&p, t.image.size, t.paper.orientation, photo_aspect);
    }
    let Some(mut size) = t.image.size else { return };
    // width × height on the sheet, in the unit chosen
    let (mut w, mut h) = size.size_mm();
    let changed = row(ui, crate::tr("Breite × Höhe"), |ui| {
        let field = |ui: &mut egui::Ui, mm: &mut f64| {
            let mut v = u.from_mm(*mm);
            let lo = u.from_mm(ps::MIN_MM);
            let hi = u.from_mm(ps::MAX_MM);
            let dv = egui::DragValue::new(&mut v).range(lo..=hi).clamp_existing_to_range(false).speed(0.5 / u.mm()).min_decimals(0).max_decimals(u.decimals().max(1)).suffix(format!(" {}", u.symbol()));
            let r = lr::text_field_sized(ui, [70.0, lr::CONTROL_H], lr::localized(dv));
            if r.changed() {
                *mm = u.to_mm(v);
            }
            r.changed()
        };
        // right to left: height first
        let b = field(ui, &mut h);
        ui.label("×");
        let a = field(ui, &mut w);
        a | b
    });
    if changed {
        // typed as width × height on the sheet: the orientation follows the longer side
        let o = if w > h + 1e-9 { Orientation::Landscape } else if h > w + 1e-9 { Orientation::Portrait } else { size.orientation };
        size = PrintSize::new(w, h, o);
    }
    row(ui, crate::tr("Ausrichtung"), |ui| {
        lr::segmented_tips(ui, &mut size.orientation, &[(Orientation::Portrait, "Hoch"), (Orientation::Landscape, "Quer")], &["Format hochkant", "Format quer"], 8.0);
    });
    row(ui, crate::tr("Einheit"), |ui| {
        let mut unit = u;
        let options: Vec<(Unit, &str)> = Unit::ALL.into_iter().map(|u| (u, u.symbol())).collect();
        if lr::segmented_tips(ui, &mut unit, &options, &["Zentimeter", "Millimeter", "Zoll"], 6.0) {
            set_unit(unit);
        }
    });
    // save the size under its name, or forget a saved one (standard sizes are always offered)
    let known = list.iter().any(|n| size.same_size(n.width_mm, n.height_mm));
    if !ps::is_standard(size.width_mm, size.height_mm) {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if known {
                    let r = lr::secondary_button(ui, None, "Format entfernen");
                    lr::hover_tip(ui, &r, "Dieses Format aus der Liste nehmen");
                    if r.clicked() {
                        set_saved(&ps::remove_named(&list, size.width_mm, size.height_mm));
                    }
                } else {
                    let r = lr::secondary_button(ui, None, "Format sichern");
                    lr::hover_tip(ui, &r, "Format in die Liste aufnehmen, für alle Vorlagen");
                    if r.clicked() {
                        let name = localize(&ps::label(size.width_mm, size.height_mm, u));
                        set_saved(&ps::add_named(&list, &name, size.width_mm, size.height_mm));
                    }
                }
            });
        });
    }
    t.image.size = Some(size);
}

/// Test hook (own data folder only): `GRAINEO_PRINT_SIZE="<short>x<long>[@landscape]"` in mm, e.g. `180x240`, sets
/// the print size once when the module opens (screenshots and PDF evidence without mouse control); `cell` clears it.
pub(super) fn test_size() -> Option<Option<PrintSize>> {
    let v = engine::env::var_os("GRAINEO_DATA_DIR").and(engine::env::var("GRAINEO_PRINT_SIZE").ok())?;
    parse_test(&v)
}

/// Test hook: `GRAINEO_PRINT_SIZE="pick:<short>x<long>"` (or `pick:own`) chooses that size in "Format" once, as a
/// click does (the orientation follows the main photo).
fn test_pick() -> Option<Pick> {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let v = engine::env::var_os("GRAINEO_DATA_DIR").and(engine::env::var("GRAINEO_PRINT_SIZE").ok())?;
    let p = parse_pick(&v)?;
    (!DONE.swap(true, std::sync::atomic::Ordering::Relaxed)).then_some(p)
}

fn parse_pick(v: &str) -> Option<Pick> {
    let v = v.trim().strip_prefix("pick:")?;
    if v == "own" {
        return Some(Pick::Own);
    }
    let (a, b) = v.split_once('x')?;
    Some(Pick::Size(a.trim().parse().ok()?, b.trim().parse().ok()?))
}

fn parse_test(v: &str) -> Option<Option<PrintSize>> {
    if v.trim().starts_with("pick:") {
        return None;
    }
    if v.trim() == "cell" {
        return Some(None);
    }
    let (dims, o) = v.split_once('@').map_or((v, ""), |(a, b)| (a, b));
    let (a, b) = dims.split_once('x')?;
    let o = if o.trim() == "landscape" { Orientation::Landscape } else { Orientation::Portrait };
    Some(Some(PrintSize::new(a.trim().parse().ok()?, b.trim().parse().ok()?, o)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hook_values() {
        assert_eq!(parse_test("cell"), Some(None));
        assert_eq!(parse_test("180x240"), Some(Some(PrintSize::new(180.0, 240.0, Orientation::Portrait))));
        assert_eq!(parse_test("180x240@landscape").flatten().map(|s| s.size_mm()), Some((240.0, 180.0)));
        assert_eq!(parse_test("18cm"), None);
    }

    /// The orientation of a chosen size follows the photo; square/unknown photos keep the one in use.
    #[test]
    fn a_chosen_size_suits_the_photo() {
        let o = |p: Option<PrintSize>| p.map(|s| s.orientation);
        let size = Pick::Size(180.0, 240.0);
        assert_eq!(o(picked(&size, None, Orientation::Portrait, Some(1.5))), Some(Orientation::Landscape));
        assert_eq!(o(picked(&size, None, Orientation::Landscape, Some(0.67))), Some(Orientation::Portrait));
        // switched by hand to across, then another size for a portrait photo: upright again
        let manual = Some(PrintSize::new(180.0, 240.0, Orientation::Landscape));
        assert_eq!(o(picked(&Pick::Size(130.0, 180.0), manual, Orientation::Portrait, Some(0.67))), Some(Orientation::Portrait));
        // square or unknown photo: the orientation in use (size before, else sheet)
        assert_eq!(o(picked(&size, manual, Orientation::Portrait, Some(1.0))), Some(Orientation::Landscape));
        assert_eq!(o(picked(&size, None, Orientation::Landscape, None)), Some(Orientation::Landscape));
        // own size: keeps its sides, turned to the photo
        let own = picked(&Pick::Own, Some(PrintSize::new(200.0, 300.0, Orientation::Portrait)), Orientation::Portrait, Some(1.5)).unwrap();
        assert_eq!(own.size_mm(), (300.0, 200.0));
        assert_eq!(picked(&Pick::Own, None, Orientation::Portrait, Some(0.7)).unwrap().size_mm(), (180.0, 240.0));
        assert_eq!(picked(&Pick::Cell, manual, Orientation::Portrait, Some(1.5)), None);
        assert_eq!(parse_pick("pick:180x240"), Some(Pick::Size(180.0, 240.0)));
        assert_eq!(parse_pick("pick:own"), Some(Pick::Own));
        assert_eq!(parse_test("pick:180x240"), None);
    }

    #[test]
    fn the_choice_names_saved_sizes_and_the_cell() {
        let list = ps::add_named(&[], "Galerie", 180.0, 240.0);
        assert_eq!(shown(Some(PrintSize::new(240.0, 180.0, Orientation::Landscape)), &list, Unit::Cm), "Galerie");
        assert!(shown(Some(PrintSize::new(300.0, 400.0, Orientation::Portrait)), &list, Unit::Cm).starts_with("30 × 40"));
    }
}
