//! Import templates ([`library::import_template`]): the menu "Vorlage" in the footer of the import window and in the
//! import tray ("Reise (geändert)" when a field differs), ⋯ beside it in the window (save as new, update, rename,
//! delete), the comparison per group of the window's right column (gold dot, ⌥-click resets), and the
//! template last used per source, chosen again when that source is read (it only fills the fields: nothing is
//! imported without a click). "Standard" is the window as it opens without a template (remembered target and
//! pattern, the mode by the kind of source); it cannot be changed or deleted.

use super::*;
use crate::name_pattern_ui::Names;
use library::import_template::{self as it, NameError, Templates, Values, STANDARD};

/// Naming in the menu: a new template or the chosen one renamed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Naming {
    New,
    Rename,
}

pub(super) struct State {
    all: Templates,
    /// the chosen template ([`STANDARD`] or a saved one)
    chosen: String,
    /// what the chosen template set (to see changes since)
    base: Values,
    /// the window's own start values (template "Standard")
    standard: Values,
    naming: Option<Naming>,
    name: String,
    error: Option<NameError>,
}

impl State {
    pub(super) fn new(standard: Values) -> State {
        State { all: it::load(), chosen: STANDARD.into(), base: standard.clone(), standard, naming: None, name: String::new(), error: None }
    }
}

/// The values of the window's fields as a template.
pub(super) fn values_of(imp: &Import) -> Values {
    let today = crate::trf!("Import {a}", a = ci::today());
    Values {
        mode: Some(imp.mode),
        target: imp.target.clone(),
        by_date: imp.by_date,
        pattern: imp.folder_pattern.trim().to_string(),
        name_pattern: imp.names.stored(),
        name_start: imp.names.start,
        backup: imp.backup.clone(),
        collection: match imp.collection {
            Choice::Nothing => CollectionTarget::Nothing,
            Choice::Existing(id) => CollectionTarget::Existing(id),
            // the name of the day stays "name of the day" (another day, another name)
            Choice::New => CollectionTarget::New(if imp.new_collection.trim() == today { String::new() } else { imp.new_collection.trim().to_string() }),
        },
        under_imports: imp.under_imports,
        keywords: imp.keywords.trim().to_string(),
        preset: imp.preset.clone(),
        preset_jpeg: imp.preset_jpeg,
        stars: imp.stars,
        label: imp.label,
        creator: imp.creator.trim().to_string(),
        copyright: imp.copyright.trim().to_string(),
        metadata: imp.metadata.clone(),
        notify: Some(imp.notify),
        meta_source: imp.meta_source,
    }
}

/// Fill the window's fields from a template.
fn apply(imp: &mut Import, v: &Values) {
    match v.mode {
        Some(m) => {
            imp.mode = m;
            imp.mode_automatic = false;
        }
        None => {
            imp.mode_automatic = true;
            if let Some(q) = imp.source.clone() {
                imp.mode = default_mode(source_kind(&q), read_mode());
            }
        }
    }
    if v.target.is_some() {
        imp.target = v.target.clone();
        imp.target_missing = None;
    }
    imp.by_date = v.by_date;
    imp.folder_pattern = v.pattern.clone();
    imp.names = Names::new(&v.name_pattern, v.name_start);
    imp.backup = v.backup.clone();
    match &v.collection {
        CollectionTarget::Nothing => imp.collection = Choice::Nothing,
        CollectionTarget::Existing(id) => imp.collection = Choice::Existing(*id),
        CollectionTarget::New(n) => {
            imp.collection = Choice::New;
            imp.new_collection = n.clone();
            // empty: the name of the day is filled in again
            imp.name_prefilled = !n.is_empty();
        }
    }
    imp.under_imports = v.under_imports;
    imp.keywords = v.keywords.clone();
    imp.preset = v.preset.clone();
    imp.preset_jpeg = v.preset_jpeg;
    imp.stars = v.stars;
    imp.label = v.label;
    imp.creator = v.creator.clone();
    imp.copyright = v.copyright.clone();
    imp.metadata = v.metadata.clone();
    imp.meta_source = v.meta_source;
    if let Some(notify) = v.notify { imp.notify = notify; }
}

/// Does a field differ from the chosen template? The mode does not count where the template leaves it to the source
/// ("Standard") or where the source decides it (a camera: only copying).
pub(super) fn changed(imp: &Import) -> bool {
    let mut cur = values_of(imp);
    if imp.templates.base.mode.is_none() || camera::is_camera(imp.source.as_deref()) {
        cur.mode = imp.templates.base.mode;
    }
    let mut base = imp.templates.base.clone();
    if base.notify.is_none() { base.notify = cur.notify; }
    // a template without a target keeps the window's (the remembered main folder)
    if base.target.is_none() {
        base.target = cur.target.clone();
    }
    cur != base
}

fn choose(imp: &mut Import, name: &str) {
    let v = if name == STANDARD { Some(imp.templates.standard.clone()) } else { imp.templates.all.get(name).cloned() };
    let Some(v) = v else { return };
    apply(imp, &v);
    imp.templates.chosen = if name == STANDARD { STANDARD.into() } else { imp.templates.all.list.iter().find(|t| t.name.eq_ignore_ascii_case(name)).map(|t| t.name.clone()).unwrap_or_default() };
    imp.templates.base = v;
}

/// Choose a template by name (test hook of the import tray); an unknown name changes nothing.
pub(super) fn choose_named(imp: &mut Import, name: &str) {
    choose(imp, name);
}

/// A source was chosen: its template of last time fills the fields (only while nothing was changed by hand).
pub(super) fn on_source(imp: &mut Import, q: &Path) {
    let key = it::source_key(q);
    let Some(name) = imp.templates.all.for_source(&key).map(str::to_string) else { return };
    if name != imp.templates.chosen && !changed(imp) {
        choose(imp, &name);
    }
}

/// The import starts: remember the template for its source.
pub(super) fn remember(imp: &mut Import) {
    let Some(q) = imp.source.as_deref() else { return };
    let key = it::source_key(q);
    let chosen = imp.templates.chosen.clone();
    if imp.templates.all.by_source.get(&key) != Some(&chosen) {
        imp.templates.all.remember(&key, &chosen);
        it::save(&imp.templates.all);
    }
}

fn shown(name: &str) -> String {
    if name == STANDARD {
        crate::tr("Standard").to_string()
    } else {
        name.to_string()
    }
}

fn error_text(e: NameError) -> &'static str {
    match e {
        NameError::Empty => "Name fehlt",
        NameError::Reserved => "„Standard“ ist schon vergeben",
        NameError::Taken => "Diesen Namen gibt es schon",
    }
}

/// The groups of the import window's right column, each compared with the template on its own (gold dot, ⌥-click
/// puts it back).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Group {
    /// target, subfolders, second copy
    Where,
    /// file names
    Names,
    /// develop preset, rating, label
    Apply,
    /// metadata template, creator, copyright
    Creator,
    Keywords,
    /// collection and the set "Importe"
    Collection,
}

/// The template's values as the window compares them (a template without a target keeps the window's).
fn base_for_compare(imp: &Import) -> Values {
    let mut base = imp.templates.base.clone();
    if base.target.is_none() {
        base.target = imp.target.clone();
    }
    base
}

/// Does the group differ from the chosen template?
pub(super) fn group_changed(imp: &Import, g: Group) -> bool {
    let (cur, base) = (values_of(imp), base_for_compare(imp));
    match g {
        Group::Where => (&cur.target, cur.by_date, &cur.pattern, &cur.backup) != (&base.target, base.by_date, &base.pattern, &base.backup),
        Group::Names => (&cur.name_pattern, cur.name_start) != (&base.name_pattern, base.name_start),
        Group::Apply => (&cur.preset, cur.preset_jpeg, cur.stars, cur.label) != (&base.preset, base.preset_jpeg, base.stars, base.label),
        Group::Creator => (&cur.metadata, &cur.creator, &cur.copyright, cur.meta_source) != (&base.metadata, &base.creator, &base.copyright, base.meta_source),
        Group::Keywords => cur.keywords != base.keywords,
        Group::Collection => (&cur.collection, cur.under_imports) != (&base.collection, base.under_imports),
    }
}

/// Put the group back to the chosen template.
pub(super) fn group_reset(imp: &mut Import, g: Group) {
    let base = base_for_compare(imp);
    match g {
        Group::Where => {
            if base.target.is_some() {
                imp.target = base.target.clone();
                imp.target_missing = None;
            }
            imp.by_date = base.by_date;
            imp.folder_pattern = base.pattern.clone();
            imp.backup = base.backup.clone();
        }
        Group::Names => imp.names = Names::new(&base.name_pattern, base.name_start),
        Group::Apply => {
            imp.preset = base.preset.clone();
            imp.preset_jpeg = base.preset_jpeg;
            imp.stars = base.stars;
            imp.label = base.label;
        }
        Group::Creator => {
            imp.creator = base.creator.clone();
            imp.copyright = base.copyright.clone();
            imp.metadata = base.metadata.clone();
            imp.meta_source = base.meta_source;
        }
        Group::Keywords => imp.keywords = base.keywords.clone(),
        Group::Collection => {
            match &base.collection {
                CollectionTarget::Nothing => imp.collection = Choice::Nothing,
                CollectionTarget::Existing(id) => imp.collection = Choice::Existing(*id),
                CollectionTarget::New(n) => {
                    imp.collection = Choice::New;
                    imp.new_collection = n.clone();
                    imp.name_prefilled = !n.is_empty();
                }
            }
            imp.under_imports = base.under_imports;
        }
    }
}

/// The name shown for the chosen template: "Reise (geändert)" when a field differs from it.
pub(super) fn chosen_label(imp: &Import) -> String {
    let name = shown(&imp.templates.chosen);
    if changed(imp) && imp.templates.chosen != STANDARD {
        crate::trf!("{a} (geändert)", a = name)
    } else {
        name
    }
}

/// The menu choosing the template (`width` wide; the name is cut with "…").
pub(super) fn choose_menu(ui: &mut egui::Ui, imp: &mut Import, width: f32) {
    let mut pick: Option<String> = None;
    let test_open = super::targets::test_popup("template").is_some();
    let r = lr::combo("imp-vorlage").selected_text(chosen_label(imp)).width(width).height(f32::INFINITY).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
        ui.set_min_width(width);
        // a long name is cut off (full name in the tooltip) instead of widening the menu past the window
        ui.set_max_width(2.0 * width.max(160.0));
        for name in imp.templates.all.names() {
            let r = ui.add(egui::Button::selectable(name == imp.templates.chosen, shown(&name)).truncate());
            if r.intrinsic_size_or_nan.x > r.rect.width() + 0.5 {
                lr::hover_tip(ui, &r, &shown(&name));
            }
            if r.clicked() {
                pick = Some(name);
                ui.close();
            }
        }
    });
    lr::hover_tip(ui, &r.response, "Import-Vorlage: Modus, Ziel, Unterordner, zweite Kopie und was beim Import angewandt wird");
    if test_open && r.inner.is_none() {
        egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&r.response));
    }
    if let Some(name) = pick {
        imp.templates.naming = None;
        choose(imp, &name);
    }
}

/// ⋯ beside the template menu: save as a new template, update, rename, delete ("Standard" can only be saved as new).
pub(super) fn manage_menu(ui: &mut egui::Ui, imp: &mut Import) {
    let is_changed = changed(imp);
    let is_standard = imp.templates.chosen == STANDARD;
    let mut action: Option<&'static str> = None;
    // test aid: the menu open with the name field of a new template, see `targets::test_popup`
    let test_save = super::targets::test_popup("template-save").is_some();
    if test_save && imp.templates.naming.is_none() && !ui.ctx().data(|d| d.get_temp::<bool>(egui::Id::new("imp-vorlage-test")).is_some()) {
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("imp-vorlage-test"), true));
        imp.templates.naming = Some(Naming::New);
    }
    let (rect, b) = ui.allocate_exact_size(egui::vec2(lr::CONTROL_H, lr::CONTROL_H), egui::Sense::click());
    let col = if b.hovered() { lr::TEXT_STRONG() } else { lr::TEXT_DIM() };
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "⋯", egui::TextStyle::Body.resolve(ui.style()), col);
    lr::hover_tip(ui, &b, "Vorlagen verwalten");
    let popup = egui::Popup::menu(&b).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let popup = if test_save { popup.open_memory(Some(egui::SetOpenCommand::Bool(true))) } else { popup };
    let shown_popup = popup.show(|ui| {
        ui.set_min_width(220.0);
        if let Some(n) = imp.templates.naming {
            let id = egui::Id::new("imp-vorlage-name");
            let hint = if n == Naming::New { crate::tr("Name der neuen Vorlage") } else { crate::tr("Neuer Name") };
            let r = lr::edit_field(ui, egui::TextEdit::singleline(&mut imp.templates.name).id(id).hint_text(hint).desired_width(208.0));
            if !r.has_focus() && !r.lost_focus() {
                r.request_focus();
            }
            if r.changed() {
                imp.templates.error = None;
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                action = Some("commit");
            }
            // Esc ends naming, not the window
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                action = Some("cancel");
            }
            match imp.templates.error {
                Some(e) => ui.label(egui::RichText::new(crate::tr(error_text(e))).small().color(lr::STATE_WARN())),
                None => ui.label(egui::RichText::new(crate::tr("↩ speichert, Esc bricht ab")).small().color(lr::TEXT_DIM())),
            };
            return;
        }
        if ui.button(crate::tr("Als neue Vorlage sichern …")).clicked() {
            action = Some("new");
        }
        let update = crate::trf!("Vorlage „{a}“ aktualisieren", a = shown(&imp.templates.chosen));
        if ui.add_enabled(!is_standard && is_changed, egui::Button::new(update)).clicked() {
            action = Some("update");
            ui.close();
        }
        if ui.add_enabled(!is_standard, egui::Button::new(crate::tr("Umbenennen …"))).clicked() {
            action = Some("rename");
        }
        if ui.add_enabled(!is_standard, egui::Button::new(crate::tr("Löschen …"))).clicked() {
            action = Some("delete");
            ui.close();
        }
    });
    // the menu closed (click beside it): naming ends
    if shown_popup.is_none() && imp.templates.naming.is_some() && !test_save {
        imp.templates.naming = None;
        imp.templates.error = None;
    }
    run(imp, action);
}

/// Do what was chosen in ⋯.
fn run(imp: &mut Import, action: Option<&'static str>) {
    match action {
        Some("new") => {
            imp.templates.naming = Some(Naming::New);
            imp.templates.name.clear();
            imp.templates.error = None;
        }
        Some("rename") => {
            imp.templates.naming = Some(Naming::Rename);
            imp.templates.name = imp.templates.chosen.clone();
            imp.templates.error = None;
        }
        Some("cancel") => {
            imp.templates.naming = None;
            imp.templates.error = None;
        }
        Some("commit") => {
            let name = imp.templates.name.clone();
            let done = match imp.templates.naming {
                Some(Naming::New) => {
                    let v = values_of(imp);
                    imp.templates.all.add(&name, v.clone()).map(|n| (n, Some(v)))
                }
                Some(Naming::Rename) => {
                    let old = imp.templates.chosen.clone();
                    imp.templates.all.rename(&old, &name).map(|n| (n, None))
                }
                None => return,
            };
            match done {
                Ok((n, v)) => {
                    it::save(&imp.templates.all);
                    imp.templates.chosen = n;
                    if let Some(v) = v {
                        imp.templates.base = v;
                    }
                    imp.templates.naming = None;
                    imp.templates.error = None;
                }
                Err(e) => imp.templates.error = Some(e),
            }
        }
        Some("update") => {
            let v = values_of(imp);
            let name = imp.templates.chosen.clone();
            if imp.templates.all.update(&name, v.clone()) {
                it::save(&imp.templates.all);
                imp.templates.base = v;
            }
        }
        Some("delete") => {
            let name = imp.templates.chosen.clone();
            if imp.templates.all.remove(&name) {
                it::save(&imp.templates.all);
                imp.templates.chosen = STANDARD.into();
                imp.templates.base = imp.templates.standard.clone();
            }
        }
        _ => {}
    }
}
