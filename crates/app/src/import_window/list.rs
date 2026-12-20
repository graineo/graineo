//! The list at the right of the import window: the mode as three segments, the notices, the target folder and one box
//! per group ([`lr::fold_card`], the same cards as the sections of the side panels, several can be open at once) –
//! titles are plain nouns, no sentences:
//!
//! - **Ordner** is open at the start (not for "Hinzufügen"): the pattern of the subfolders as a menu with the example
//!   path; **Stichwörter, Metadaten, Entwicklung, Bewertung, Sammlung** closed: keywords, creator and copyright, the
//!   develop preset, rating and label, the collection;
//! - **"Mehr …"** in a box: the rare values – own pattern, camera names, "auch für JPEG und HEIC", the set "Importe";
//! - **Zweite Kopie, Neue Fotos später, Mitteilung** at the end, closed.
//!
//! A change dot on a box says the group differs from the template; double click, ⌥-click or the menu ⋮ puts it back.
//! The list scrolls inside and never reaches under the foot.

use super::*;
use crate::token_editor::{pattern, Outcome, TokenEditor};
use template_ui::Group;

/// Inner margin of the column.
const PAD: f32 = 14.0;
/// Labels of the rows inside the groups (one label column for all, measured in the current language).
const LABELS: [&str; 7] = ["Muster", "Urheber", "Copyright", "Vorgabe", "Sterne", "Etikett", crate::meta_source_ui::LABEL];
/// Names of the "Mehr …" toggles inside the boxes.
const MORE_FOLDER: &str = "import-folder-more";
const MORE_DEVELOP: &str = "import-develop-more";
const MORE_COLLECTION: &str = "import-collection-more";
const MORE_METADATA: &str = "import-metadata-more";

/// Width of the label column: the widest label, between 56 and 96 pt.
fn label_width(ui: &egui::Ui) -> f32 {
    let font = egui::FontId::monospace(lr::SMALL_SIZE);
    let w = LABELS.iter().map(|l| ui.painter().layout_no_wrap(crate::tr(l).to_string(), font.clone(), lr::TEXT_DIM()).size().x).fold(0.0, f32::max);
    (w + lr::ITEM_GAP).clamp(56.0, 96.0)
}

/// Open the placeholder editor of the subfolders (also from the pattern menu).
pub(in super::super) fn open_subfolders(imp: &mut Import) {
    let stored = if imp.folder_pattern.trim().is_empty() { library::folder_pattern::DEFAULT.to_string() } else { imp.folder_pattern.clone() };
    imp.subfolder_editor = Some(TokenEditor::new(pattern::Kind::ImportFolder, "import-subfolders", &stored, library::folder_pattern::DEFAULT));
    imp.cameras_sheet = false;
}

/// Test aid `GRAINEO_IMPORT_WINDOW="open=<group>;more=<group>"`: open a box of the list / the "Mehr …" inside a box.
pub(in super::super) fn test_open(ctx: &egui::Context, group: Option<&str>, more: Option<&str>) {
    if let Some(g) = group {
        lr::set_fold_open(&format!("import-{g}"), true);
    }
    match more {
        Some("folder") => lr::set_more(ctx, MORE_FOLDER, true),
        Some("develop") => lr::set_more(ctx, MORE_DEVELOP, true),
        Some("collection") => lr::set_more(ctx, MORE_COLLECTION, true),
        Some("metadata") => lr::set_more(ctx, MORE_METADATA, true),
        _ => {}
    }
}

pub(super) fn show(ui: &mut egui::Ui, imp: &mut Import, f: &Frame, pick: &mut side::Picks) {
    // the window's ground behind the boxes: they are cards lying on it, as the sections of the side panels
    ui.painter().rect_filled(ui.max_rect(), 0.0, lr::IMAGE_BG());
    let mut area = egui::ScrollArea::vertical().id_salt("import-cards").auto_shrink([false, false]);
    // test aid: scroll the column once (`GRAINEO_IMPORT_WINDOW=…;cards=<pt>`)
    let id = egui::Id::unique(CARDS_SCROLL_ID);
    if let Some(y) = ui.ctx().data_mut(|d| d.remove_temp::<f32>(id)) {
        area = area.vertical_scroll_offset(y);
    }
    area.show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin { left: PAD as i8, right: (PAD - 4.0) as i8, top: 14, bottom: 14 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 10.0;
            if imp.subfolder_editor.is_some() || imp.cameras_sheet {
                sheet(ui, imp);
                return;
            }
            mode_segment(ui, imp);
            let notices = hints::collect(imp, f);
            hints::show(ui, imp, &notices, pick);
            if imp.mode != Mode::InPlace {
                target_field(ui, imp, f, pick);
            }
            lr::fold_cards(ui, |ui| groups(ui, imp, f, pick));
        });
    });
}

/// Word for a mode.
pub(super) fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::InPlace => "Hinzufügen",
        Mode::CopyFiles => "Kopieren",
        Mode::MoveFiles => "Verschieben",
    }
}

/// The mode as three segments; a mode the source does not allow is struck through with the reason in its tooltip, the
/// sentence of each mode is its tooltip; the mode never changes silently.
fn mode_segment(ui: &mut egui::Ui, imp: &mut Import) {
    let from_camera = camera::is_camera(imp.source.as_deref());
    let source = imp.source.is_some();
    let modes = [Mode::InPlace, Mode::CopyFiles, Mode::MoveFiles];
    let options: Vec<(Mode, &str)> = modes.iter().map(|m| (*m, mode_name(*m))).collect();
    let locked: Vec<&str> = modes.iter().map(|m| lock_reason(*m, imp.kind, from_camera, source)).collect();
    let tips: Vec<&str> = modes.iter().map(|m| side::mode_sentence(*m, from_camera)).collect();
    if lr::segmented_locked_full_tips(ui, &mut imp.mode, &options, &tips, &locked) {
        imp.mode_automatic = false;
    }
}

/// Why a mode cannot be chosen for this source ("" = it can).
pub(super) fn lock_reason(mode: Mode, kind: SourceKind, from_camera: bool, source: bool) -> &'static str {
    if !source || mode_allowed(mode, kind, from_camera) {
        return "";
    }
    if from_camera {
        "Von der Kamera wird immer kopiert."
    } else {
        "Von einer Karte wird immer kopiert."
    }
}

/// The target folder (not for "Hinzufügen"): the folder field with its button.
fn target_field(ui: &mut egui::Ui, imp: &mut Import, f: &Frame, pick: &mut side::Picks) {
    let unreachable = imp.target.is_none() && imp.target_missing.is_some() || f.target_gone;
    let missing = imp.target.is_none();
    let w = ui.available_width();
    let shown = imp.target.clone().or_else(|| imp.target_missing.clone());
    let button = if imp.target.is_none() { "Wählen …" } else { "Ändern …" };
    if lr::folder_field(ui, shown.as_deref(), "Zielordner wählen …", button, missing || unreachable, w).change {
        pick.target = true;
    }
}

/// The pattern presets of the subfolders: (menu entry, pattern).
const PATTERNS: [(&str, &str); 4] = [("Jahr", "{YYYY}"), ("Jahr / Datum", library::folder_pattern::DEFAULT), ("Jahr / Monat", "{YYYY}/{YYYY}-{MM}"), ("Kamera / Datum", "{Camera}/{YYYY}-{MM}-{DD}")];

/// The menu entry of the current pattern (`None`: an own pattern).
fn pattern_preset(imp: &Import) -> Option<&'static str> {
    let now = library::folder_pattern::effective(&imp.folder_pattern);
    PATTERNS.iter().find(|(_, p)| *p == now).map(|(n, _)| *n)
}

/// The subfolder pattern in words ("Jahr / Datum", "Keine", an own pattern in its marks).
fn pattern_words(imp: &Import) -> String {
    if !imp.by_date {
        return crate::tr("keine").to_string();
    }
    if let Some(name) = pattern_preset(imp) {
        return crate::tr(name).to_string();
    }
    let p = pattern::Pattern::parse(pattern::Kind::ImportFolder, library::folder_pattern::effective(&imp.folder_pattern));
    let mut out = String::new();
    for (i, t) in p.texts.iter().enumerate() {
        out.push_str(t);
        if let Some(code) = p.marks.get(i) {
            out.push_str(crate::tr(pattern::describe(pattern::Kind::ImportFolder, code).0));
        }
    }
    out.replace('/', " / ")
}

/// "Name · ©" of METADATEN.
fn creator_words(imp: &Import) -> String {
    let mut parts = Vec::new();
    if !imp.creator.trim().is_empty() {
        parts.push(imp.creator.trim().to_string());
    }
    if !imp.copyright.trim().is_empty() {
        parts.push("©".to_string());
    }
    parts.extend(crate::meta_source_ui::summary(imp.meta_source));
    parts.join(" · ")
}

/// "★★★ · Grün" of BEWERTUNG.
fn rating_words(imp: &Import) -> String {
    let mut parts = Vec::new();
    if imp.stars > 0 {
        parts.push("★".repeat(imp.stars as usize));
    }
    if (1..=5).contains(&imp.label) {
        parts.push(crate::label_names_ui::list(1 << imp.label));
    }
    parts.join(" · ")
}

fn collection_name(imp: &Import, f: &Frame) -> String {
    match imp.collection {
        Choice::Nothing => String::new(),
        Choice::New => {
            if imp.new_collection.trim().is_empty() {
                crate::tr("Neue Sammlung …").to_string()
            } else {
                imp.new_collection.trim().to_string()
            }
        }
        Choice::Existing(id) => f.collections.iter().find(|s| s.0 == id).map(|s| s.1.clone()).unwrap_or_default(),
    }
}

/// A value, or "keine" where there is none.
fn or_none(v: String) -> String {
    if v.is_empty() { crate::tr("keine").to_string() } else { v }
}

fn on_off(on: bool) -> String {
    if on { crate::tr("an") } else { crate::tr("aus") }.to_string()
}

fn keywords(s: &str) -> Vec<String> {
    s.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
}

/// The boxes ([`lr::fold_card`]): one per group; the usual ones first, the rare ones (second copy, later photos,
/// notification) closed at the end.
fn groups(ui: &mut egui::Ui, imp: &mut Import, f: &Frame, pick: &mut side::Picks) {
    let lw = label_width(ui);
    let copies = imp.mode != Mode::InPlace;
    // the second copy needs copies; "Neue Fotos später" only a folder source in place
    let later = imp.mode == Mode::InPlace && imp.kind == SourceKind::Folder;
    let mut reset: Vec<Group> = Vec::new();
    if copies {
        let changed = template_ui::group_changed(imp, Group::Where);
        if lr::fold_card(ui, "import-folder", "Ordner", true, changed, &pattern_words(imp), |ui| folder_body(ui, imp, lw)) {
            reset.push(Group::Where);
        }
    }
    let changed = template_ui::group_changed(imp, Group::Keywords);
    if lr::fold_card(ui, "import-keywords", "Stichwörter", false, changed, &or_none(keywords(&imp.keywords).join(", ")), |ui| keyword_row(ui, imp)) {
        reset.push(Group::Keywords);
    }
    let changed = template_ui::group_changed(imp, Group::Creator);
    if lr::fold_card(ui, "import-metadata", "Metadaten", false, changed, &or_none(creator_words(imp)), |ui| {
        lr::card_row(ui, "Urheber", lw, |ui| {
            let w = ui.available_width();
            lr::edit_field(ui, egui::TextEdit::singleline(&mut imp.creator).desired_width(w - 8.0));
        });
        lr::card_row(ui, "Copyright", lw, |ui| {
            let w = ui.available_width();
            lr::edit_field(ui, egui::TextEdit::singleline(&mut imp.copyright).desired_width(w - 8.0));
        });
        if lr::more_toggle(ui, MORE_METADATA) {
            lr::card_row(ui, crate::meta_source_ui::LABEL, lw, |ui| {
                crate::meta_source_ui::choice(ui, &mut imp.meta_source);
            });
        }
    }) {
        reset.push(Group::Creator);
    }
    let apply_changed = template_ui::group_changed(imp, Group::Apply);
    if lr::fold_card(ui, "import-develop", "Entwicklung", false, apply_changed, &or_none(if imp.preset.is_empty() { String::new() } else { crate::tr(&imp.preset).to_string() }), |ui| {
        lr::card_row(ui, "Vorgabe", lw, |ui| {
            let w = ui.available_width();
            let r = apply::combo(ui, &mut imp.preset, w - 8.0);
            lr::hover_tip(ui, &r, "Look oder Film-Rezept für die importierten RAWs");
        });
        if lr::more_toggle(ui, MORE_DEVELOP) {
            lr::switch_text(ui, &mut imp.preset_jpeg, "auch für JPEG und HEIC");
        }
    }) {
        reset.push(Group::Apply);
    }
    if lr::fold_card(ui, "import-rating", "Bewertung", false, apply_changed, &or_none(rating_words(imp)), |ui| rating_body(ui, imp, lw)) {
        reset.push(Group::Apply);
    }
    let changed = template_ui::group_changed(imp, Group::Collection);
    if lr::fold_card(ui, "import-collection", "Sammlung", false, changed, &or_none(collection_name(imp, f)), |ui| collection_body(ui, imp, f)) {
        reset.push(Group::Collection);
    }
    // the rare ones, closed
    if copies && lr::fold_card(ui, "import-backup", "Zweite Kopie", false, false, &or_none(imp.backup.as_ref().map(|p| lr::home_tilde(&sysdirs::display_path(p))).unwrap_or_default()), |ui| backup_body(ui, imp, pick)) {
        reset.push(Group::Where);
    }
    if later {
        lr::fold_card(ui, "import-later", "Neue Fotos später", false, false, &on_off(imp.take_new), |ui| {
            let r = lr::switch_text(ui, &mut imp.take_new, "Neue Fotos später hinzufügen");
            lr::hover_tip(ui, &r, "Aus: nur die jetzt gewählten Fotos kommen in die Bibliothek; Dateien, die später in diesen Ordnern landen, nicht. Umschalten im Ordner-Menü der Bibliothek.");
        });
    }
    lr::fold_card(ui, "import-notify", "Mitteilung", false, false, &on_off(imp.notify), |ui| {
        let r = lr::switch_text(ui, &mut imp.notify, "Mitteilung, wenn fertig");
        lr::hover_tip(ui, &r, "Systemmitteilung, wenn der Import fertig ist und graineo nicht vorn ist");
    });
    for g in reset {
        template_ui::group_reset(imp, g);
    }
}

/// ORDNER: the pattern as a menu, the example path, the folders that come up; "Mehr …": own pattern, camera names.
fn folder_body(ui: &mut egui::Ui, imp: &mut Import, lw: f32) {
    lr::card_row(ui, "Muster", lw, |ui| {
        let current = if imp.by_date { pattern_preset(imp).map(|n| crate::tr(n).to_string()).unwrap_or_else(|| crate::tr("Eigenes …").to_string()) } else { crate::tr("Keine").to_string() };
        let w = ui.available_width() - 8.0;
        let mut open_editor = false;
        lr::combo("imp-muster").selected_text(current).width(w).height(f32::INFINITY).show_ui(ui, |ui| {
            if ui.selectable_label(!imp.by_date, crate::tr("Keine")).clicked() {
                imp.by_date = false;
                ui.close();
            }
            for (name, p) in PATTERNS {
                let on = imp.by_date && pattern_preset(imp) == Some(name);
                if ui.selectable_label(on, crate::tr(name)).clicked() {
                    imp.by_date = true;
                    imp.folder_pattern = if p == library::folder_pattern::DEFAULT { String::new() } else { p.to_string() };
                    ui.close();
                }
            }
            if ui.selectable_label(imp.by_date && pattern_preset(imp).is_none(), crate::tr("Eigenes …")).clicked() {
                open_editor = true;
                ui.close();
            }
        });
        if open_editor {
            open_subfolders(imp);
        }
    });
    if imp.by_date {
        example(ui, imp);
    }
    if lr::more_toggle(ui, MORE_FOLDER) {
        if imp.by_date {
            let r = lr::secondary_button(ui, None, "Eigenes Muster …");
            lr::hover_tip(ui, &r, "Unterordner mit Platzhaltern selbst zusammenstellen");
            if r.clicked() {
                open_subfolders(imp);
            }
        }
        let r = lr::link_text(ui, egui::RichText::new(crate::tr("Kameranamen …")).size(lr::SMALL_SIZE), lr::BLUE_TEXT());
        lr::hover_tip(ui, &r, "Ordnernamen je Kamera für die Platzhalter „Kamera“ und „Sensor“");
        if r.clicked() {
            imp.cameras_sheet = true;
        }
    }
}

/// The example path of the first photo and the quiet counts ("3 neue Ordner · 2 ohne Datum").
fn example(ui: &mut egui::Ui, imp: &Import) {
    if let (Some(t), Some(sub)) = (imp.target.as_deref(), sub_folders(imp)) {
        let base = lr::home_tilde(&sysdirs::display_path(t));
        let parts = [lr::PathPart::fixed(format!("{base}{}", std::path::MAIN_SEPARATOR)), lr::PathPart::generated(sub.replace('/', std::path::MAIN_SEPARATOR_STR))];
        lr::path_preview(ui, &parts, f32::INFINITY);
    }
    let Some(o) = targets::current(imp) else { return };
    let photos = |n: usize| dialog::count(n, crate::tr("Foto"), crate::tr("Fotos"));
    let mut quiet: Vec<(String, String)> = vec![(dialog::count(o.new_folders, crate::tr("neuer Ordner"), crate::tr("neue Ordner")), String::new())];
    if o.no_date > 0 {
        quiet.push((crate::trf!("{a} ohne Datum", a = dialog::number(o.no_date)), crate::trf!("{a} ohne Aufnahmedatum: sie werden nach Dateidatum abgelegt.", a = photos(o.no_date))));
    }
    if o.no_model > 0 && library::folder_pattern::uses_camera(&imp.folder_pattern) {
        quiet.push((crate::trf!("{a} ohne Modell", a = dialog::number(o.no_model)), crate::trf!("{a} ohne Kameramodell: sie kommen in den Ordner „Unknown“.", a = photos(o.no_model))));
    }
    let by_camera = library::folder_pattern::uses_camera(&imp.folder_pattern);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (i, (text, tip)) in quiet.iter().enumerate() {
            if i > 0 {
                ui.label(egui::RichText::new("·").size(lr::SMALL_SIZE).color(lr::TEXT_DIM()));
            }
            let r = ui.add(egui::Label::new(egui::RichText::new(text).size(lr::SMALL_SIZE).color(lr::TEXT_DIM())).sense(egui::Sense::hover()));
            if !tip.is_empty() {
                lr::hover_tip(ui, &r, tip);
            }
        }
        if by_camera {
            let r = lr::link_text(ui, egui::RichText::new(crate::tr("Je Kamera …")).size(lr::SMALL_SIZE), lr::BLUE_TEXT());
            lr::hover_tip(ui, &r, "Wohin die Fotos je Kamera kommen");
            egui::Popup::menu(&r).align(egui::RectAlign::BOTTOM_START).open_memory(targets::test_popup("folders")).show(|ui| targets::tree(ui, &o));
        }
    });
}

/// ZWEITE KOPIE: the folder of the second copy.
fn backup_body(ui: &mut egui::Ui, imp: &mut Import, pick: &mut side::Picks) {
    ui.horizontal(|ui| {
        let (t, c) = match &imp.backup {
            Some(p) => (lr::home_tilde(&sysdirs::display_path(p)), lr::TEXT()),
            None => (crate::tr("keine").to_string(), lr::TEXT_DIM()),
        };
        let bw = 80.0;
        let x_w = if imp.backup.is_some() { 26.0 } else { 0.0 };
        ui.allocate_ui_with_layout(egui::vec2((ui.available_width() - bw - x_w - lr::ITEM_GAP).max(20.0), lr::CONTROL_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let r = ui.add(egui::Label::new(egui::RichText::new(&t).color(c)).truncate());
            if let Some(p) = &imp.backup {
                lr::hover_tip(ui, &r, &p.display().to_string());
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if imp.backup.is_some() && lr::icon_button_hint(ui, lr::Icon::X, false, "Keine zweite Kopie") {
                imp.backup = None;
            }
            let r = lr::secondary_button_sized(ui, None, "Wählen …", bw, 22.0);
            lr::hover_tip(ui, &r, "Ordner für die zweite Kopie");
            if r.clicked() {
                pick.backup = true;
            }
        });
    });
}

/// BEWERTUNG: stars and label.
fn rating_body(ui: &mut egui::Ui, imp: &mut Import, lw: f32) {
    lr::card_row(ui, "Sterne", lw, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for s in 1..=5u8 {
            let (rect, r) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
            lr::paint_rating_star(ui.painter(), rect.center(), 15.0, imp.stars >= s, r.hovered());
            lr::hover_tip(ui, &r, &crate::trf!("{n} Sterne", n = s));
            if r.clicked() {
                imp.stars = if imp.stars == s { 0 } else { s };
            }
        }
    });
    lr::card_row(ui, "Etikett", lw, |ui| {
        let names = crate::label_names_ui::tips(false);
        let cells: Vec<_> = (1..=5u8).map(|e| (lr::Cell::Color(lr::LABEL(e)), imp.label == e, names[e as usize - 1].as_str())).collect();
        if let Some(i) = crate::label_names_ui::cells(ui, "import", |ui| lr::cell_group_sized(ui, "imp-etikett", &cells, 26.0, 22.0).0) {
            let e = i as u8 + 1;
            imp.label = if imp.label == e { 0 } else { e };
        }
    });
}

/// STICHWÖRTER: the keywords as marks (a click removes one) and a field "+ hinzufügen" (↩ or comma adds).
fn keyword_row(ui: &mut egui::Ui, imp: &mut Import) {
    let list = keywords(&imp.keywords);
    let id = egui::Id::unique("import-keyword-new");
    let mut new: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let mut remove = None;
    let mut add = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        for (i, k) in list.iter().enumerate() {
            let r = keyword_mark(ui, k);
            lr::hover_tip(ui, &r, &crate::trf!("„{k}“ entfernen (Klick)", k = k));
            if r.clicked() {
                remove = Some(i);
            }
        }
        let w = 110.0_f32.min(ui.available_width().max(60.0));
        let r = lr::edit_field(ui, egui::TextEdit::singleline(&mut new).hint_text(crate::tr("+ hinzufügen")).desired_width(w));
        add = (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) || new.contains(',');
    });
    let mut list = list;
    if let Some(i) = remove {
        list.remove(i);
        imp.keywords = list.join(", ");
    } else if add {
        for k in keywords(&new) {
            if !list.contains(&k) {
                list.push(k);
            }
        }
        imp.keywords = list.join(", ");
        new.clear();
    }
    ui.data_mut(|d| d.insert_temp(id, new));
}

/// A keyword as a round mark (the keyword itself, never translated).
fn keyword_mark(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let (fill, fg) = lr::token_colors(lr::TokenGroup::Name);
    let g = ui.painter().layout_no_wrap(text.to_string(), lr::token_font(), fg);
    let size = egui::vec2(g.size().x + 16.0, 20.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let fill = if resp.hovered() { fill.lerp_to_gamma(fg, 0.12) } else { fill };
    ui.painter().rect_filled(rect, rect.height() / 2.0, fill);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, fg);
    resp
}

/// SAMMLUNG: none, a new one (name; "Mehr …": in the set "Importe") or an existing one.
fn collection_body(ui: &mut egui::Ui, imp: &mut Import, f: &Frame) {
    let name = match imp.collection {
        Choice::Nothing => crate::tr("Keine").to_string(),
        Choice::New => crate::tr("Neue Sammlung …").to_string(),
        Choice::Existing(id) => f.collections.iter().find(|s| s.0 == id).map(|s| s.1.clone()).unwrap_or_default(),
    };
    let w = ui.available_width() - 8.0;
    lr::combo("imp-sammlung").selected_text(name).width(w).height(f32::INFINITY).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
        lr::list_menu(ui, "imp-sammlung", f.collections.len() + 2, |ui, flt| {
            if ui.selectable_value(&mut imp.collection, Choice::Nothing, crate::tr("Keine")).clicked() || ui.selectable_value(&mut imp.collection, Choice::New, crate::tr("Neue Sammlung …")).clicked() {
                ui.close();
            }
            for (id, n) in f.collections.iter().filter(|(_, n)| flt.shows(n)) {
                if ui.selectable_value(&mut imp.collection, Choice::Existing(*id), n).clicked() || flt.take_enter() {
                    imp.collection = Choice::Existing(*id);
                    ui.close();
                }
            }
        });
    });
    if imp.collection == Choice::New {
        if !imp.name_prefilled && imp.new_collection.is_empty() {
            imp.new_collection = crate::trf!("Import {a}", a = ci::today());
            imp.name_prefilled = true;
        }
        let w = ui.available_width();
        lr::edit_field(ui, egui::TextEdit::singleline(&mut imp.new_collection).hint_text(crate::tr("Name der Sammlung")).desired_width(w - 8.0));
        if lr::more_toggle(ui, MORE_COLLECTION) {
            lr::switch_text(ui, &mut imp.under_imports, "im Satz „Importe“");
        }
    }
}

/// The sheet over the column: the placeholder editor of the subfolders, or the camera names.
fn sheet(ui: &mut egui::Ui, imp: &mut Import) {
    if imp.cameras_sheet {
        lr::subheading(ui, "Kameranamen");
        if crate::import_cameras_ui::compact(ui) {
            imp.camera_names = library::camera_names::load();
        }
        ui.add_space(6.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            if lr::secondary_button(ui, None, "Fertig").clicked() {
                imp.cameras_sheet = false;
            }
        });
        return;
    }
    let samples = samples(imp);
    lr::subheading(ui, "Unterordner");
    let Some(ed) = imp.subfolder_editor.as_mut() else { return };
    if let Outcome::Done(s) = ed.show(ui, &samples, None) {
        imp.folder_pattern = if s == library::folder_pattern::DEFAULT { String::new() } else { s };
        imp.by_date = true;
        imp.subfolder_editor = None;
    }
    ui.add_space(4.0);
    let r = lr::link_text(ui, egui::RichText::new(crate::tr("Kameranamen …")), lr::BLUE_TEXT());
    lr::hover_tip(ui, &r, "Ordnernamen je Kamera für die Platzhalter „Kamera“ und „Sensor“");
    if r.clicked() {
        imp.subfolder_editor = None;
        imp.cameras_sheet = true;
    }
}
