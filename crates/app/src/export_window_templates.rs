//! The templates of the export window (design "Import- und Export-Fenster entschlackt"): one large menu over the list
//! with "Eigene Einstellungen" (the last state by hand; what "Mit letzten Einstellungen exportieren" uses) and the saved
//! templates, a gold dot when the settings differ from the chosen template; at the end of the menu "Als Vorlage
//! sichern …", "Vorlage aktualisieren", "Umbenennen …", "Duplizieren" and "In den Papierkorb legen". The name of a new
//! or renamed template is typed in a field under the menu button.
//!
//! A click on a template applies it; whoever changes something afterwards sees the gold dot at the menu and at the rows.

use eframe::egui;

use crate::export_templates::Template;
use crate::export_window::Group;
use crate::lr;
use crate::App;

/// Settings key: the last settings by hand ("Eigene Einstellungen"), kept while a template is chosen.
const OWN_KEY: &str = "exportOwnSettings";
/// A name being typed in the list.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Typing {
    /// renaming this template (otherwise: a new one from the current settings)
    pub from: Option<String>,
    pub text: String,
    /// a template of that name exists
    pub taken: bool,
}

#[derive(Default)]
pub(crate) struct ListState {
    pub typing: Option<Typing>,
    /// test aid: the template menu is open
    menu_open: Option<String>,
}

impl ListState {
    /// Test aid steps (`export_window::test_step`): "new", "rename", "menu".
    pub fn test(&mut self, what: &str, chosen: Option<String>) {
        match what {
            "new" => self.typing = Some(Typing::default()),
            "rename" => self.typing = chosen.clone().map(|c| Typing { from: Some(c.clone()), text: c, taken: false }),
            "menu" => self.menu_open = chosen,
            _ => {}
        }
    }
}

/// Short tag of a template's format for the list ("JPEG", "TIFF", "DNG", "Orig.").
fn tag(t: &Template) -> String {
    use develop::export::Format;
    if t.original {
        return crate::tr("Orig.").to_string();
    }
    match t.file_format {
        Some(Format::Jpeg { .. }) => "JPEG".into(),
        Some(Format::Jxl { .. }) => "JXL".into(),
        Some(Format::Webp { .. }) => "WebP".into(),
        Some(Format::Tiff16 | Format::TiffFloat | Format::RawLayers) => "TIFF".into(),
        Some(Format::Png16) => "PNG".into(),
        Some(Format::Exr { .. }) => "EXR".into(),
        Some(Format::Dng | Format::DngProfiles) => "DNG".into(),
        None => String::new(),
    }
}

impl App {
    /// Apply template `t`; leaving "Eigene Einstellungen", their state is kept for coming back.
    pub(crate) fn export_choose_template(&mut self, t: &Template) {
        if self.export_names_ui.chosen.is_none() {
            if let Ok(v) = serde_json::to_value(self.export_current_template("")) {
                library::settings::set(OWN_KEY, v);
            }
        }
        self.export_apply_template(t);
    }

    /// Back to "Eigene Einstellungen": the state by hand from before a template was chosen.
    pub(crate) fn export_choose_own(&mut self) {
        if self.export_names_ui.chosen.is_none() {
            return;
        }
        if let Ok(own) = serde_json::from_value::<Template>(library::settings::value(OWN_KEY)) {
            self.export_apply_template(&own);
        }
        self.export_names_ui.chosen = None;
    }

    /// ⌥-click on a summary row that differs: this group back to the template `t` (the other groups stay).
    pub(crate) fn export_reset_group(&mut self, t: &Template, g: Group) {
        let mut mixed = self.export_current_template(&t.name);
        match g {
            Group::Format => {
                mixed.original = t.original;
                mixed.file_format = t.file_format.or(mixed.file_format);
                mixed.color_space = t.color_space.or(mixed.color_space);
            }
            Group::Size => {
                mixed.limit_size = t.limit_size.or(mixed.limit_size);
                mixed.size = t.size.clone().or(mixed.size);
                mixed.resize = t.resize.clone().or(mixed.resize);
                mixed.file_size_limit = t.file_size_limit.or(mixed.file_size_limit);
                mixed.sharpen = t.sharpen.or(mixed.sharpen);
            }
            Group::Name => {
                mixed.naming.pattern = t.naming.pattern.clone();
                mixed.naming.start = t.naming.start;
            }
            Group::Target => {
                mixed.dir = t.dir.clone().or(mixed.dir);
                mixed.naming.beside = t.naming.beside;
                mixed.naming.subfolder = t.naming.subfolder;
                mixed.naming.subfolder_text = t.naming.subfolder_text.clone();
            }
            Group::Metadata => {
                mixed.metadata = t.metadata.or(mixed.metadata);
                mixed.gps = t.gps.or(mixed.gps);
            }
            Group::Watermark => mixed.watermark = t.watermark.clone(),
            Group::Foveon => mixed.engine = t.engine.or(mixed.engine),
            Group::After => {
                mixed.after = t.after.or(mixed.after);
                mixed.open_with = t.open_with.clone().or(mixed.open_with);
            }
            Group::Other => mixed.naming.collision = t.naming.collision,
        }
        self.export_apply_template(&mixed);
        self.export_window.editor_reset();
    }

    /// The template menu over the list: a large button with the chosen template (gold dot when the settings differ) and
    /// the menu; below it the name field while a name is typed.
    pub(crate) fn export_template_menu(&mut self, ui: &mut egui::Ui) {
        let list = self.export_template_list();
        let chosen = self.export_names_ui.chosen.clone();
        let differs = chosen.as_ref().and_then(|c| list.iter().find(|(_, t)| &t.name == c)).map(|(_, t)| self.export_differs(t).any()).unwrap_or(false);
        let shown = chosen.clone().unwrap_or_else(|| crate::tr("Eigene Einstellungen").to_string());
        let w = ui.available_width();
        let button = lr::head_menu_button_ex(ui, lr::LineIcon::Tag, &shown, w, "Vorlage: Format, Größe, Dateiname, Ziel, Metadaten, Foveon und Danach", differs);
        if self.export_window.list.menu_open.take().is_some() {
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&button));
        }
        let mut apply = None;
        let mut own = false;
        let mut action: Option<MenuAction> = None;
        egui::Popup::menu(&button).align(egui::RectAlign::BOTTOM_START).width(w).show(|ui| {
            ui.set_min_width(w - 16.0);
            ui.set_max_width(w.max(200.0));
            if ui.selectable_label(chosen.is_none(), crate::tr("Eigene Einstellungen")).clicked() {
                own = true;
            }
            for (_, t) in &list {
                let on = chosen.as_deref() == Some(t.name.as_str());
                let r = ui.horizontal(|ui| {
                    let r = ui.add(egui::Button::selectable(on, &t.name).truncate());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new(tag(t)).size(9.0).color(lr::TEXT_DIM()));
                    });
                    r
                });
                if r.inner.clicked() {
                    apply = Some(t.clone());
                    ui.close();
                }
            }
            ui.separator();
            let own_chosen = chosen.is_some();
            let entries: [(MenuAction, &str, bool); 5] = [
                (MenuAction::SaveNew, crate::tr("Als Vorlage sichern …"), true),
                (MenuAction::Update, crate::tr("Vorlage aktualisieren"), own_chosen && differs),
                (MenuAction::Rename, crate::tr("Umbenennen …"), own_chosen),
                (MenuAction::Duplicate, crate::tr("Duplizieren"), own_chosen),
                (MenuAction::Trash, crate::tr("In den Papierkorb legen"), own_chosen),
            ];
            for (a, label, enabled) in entries {
                if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                    action = Some(a);
                    ui.close();
                }
            }
        });
        if own {
            self.export_choose_own();
            egui::Popup::close_id(ui.ctx(), egui::Popup::default_response_id(&button));
        }
        if let Some(t) = apply {
            self.export_choose_template(&t);
        }
        if let Some(m) = action {
            let current = chosen.as_ref().and_then(|c| list.iter().find(|(_, t)| &t.name == c)).cloned();
            match (m, current) {
                (MenuAction::SaveNew, _) => self.export_window.list.typing = Some(Typing::default()),
                (MenuAction::Update, Some((_, t))) => {
                    self.export_template_save(&t.name, true);
                }
                (MenuAction::Rename, Some((_, t))) => self.export_window.list.typing = Some(Typing { from: Some(t.name.clone()), text: t.name.clone(), taken: false }),
                (MenuAction::Duplicate, Some((_, t))) => {
                    let dir = library::data_dir();
                    let mut n = 2;
                    let name = loop {
                        let name = crate::trf!("{a} Kopie {n}", a = t.name, n = n);
                        if crate::export_templates::existing(&dir, &name).is_none() {
                            break name;
                        }
                        n += 1;
                    };
                    let mut copy = t.clone();
                    copy.name = name;
                    match crate::export_templates::save(&dir, &copy) {
                        Ok(_) => self.export_names_ui.templates = None,
                        Err(e) => self.export_names_ui.message = crate::trf!("Vorlage nicht gesichert: {e}", e = e),
                    }
                }
                (MenuAction::Trash, Some((path, t))) => self.export_template_trash(&path, &t.name),
                _ => {}
            }
        }
        if self.export_window.list.typing.is_some() {
            self.export_name_field(ui);
        }
    }

    /// The name field of a new or renamed template, with "Sichern" and "Abbrechen".
    fn export_name_field(&mut self, ui: &mut egui::Ui) {
        let Some(mut ty) = self.export_window.list.typing.clone() else { return };
        let r = lr::edit_field(ui, egui::TextEdit::singleline(&mut ty.text).hint_text(crate::tr("Name der Vorlage")).desired_width(ui.available_width()));
        if !r.has_focus() && self.export_window.list.typing.as_ref().is_some_and(|t| t.text.is_empty() && !t.taken) && ty.text.is_empty() {
            r.request_focus();
        }
        if r.changed() {
            ty.taken = false;
        }
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ty.taken {
            ui.label(egui::RichText::new(crate::trf!("„{a}“ gibt es schon.", a = ty.text.trim())).small().color(lr::STATE_WARN()));
        }
        let mut save = enter;
        let mut cancel = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = lr::ITEM_GAP;
            save |= ui.add_enabled_ui(!ty.text.trim().is_empty(), |ui| lr::secondary_button(ui, None, "Sichern")).inner.clicked();
            cancel = lr::secondary_button(ui, None, "Abbrechen").clicked();
        });
        if cancel {
            self.export_window.list.typing = None;
            return;
        }
        if save && !ty.text.trim().is_empty() {
            let name = ty.text.trim().to_string();
            let ok = match &ty.from {
                Some(from) => {
                    let list = self.export_template_list();
                    match list.into_iter().find(|(_, t)| &t.name == from) {
                        Some((path, t)) if name != *from => self.export_template_rename(&path, &t, &name),
                        _ => true,
                    }
                }
                None => self.export_template_save(&name, false),
            };
            if ok {
                self.export_window.list.typing = None;
                return;
            }
            ty.taken = true;
        }
        self.export_window.list.typing = Some(ty);
    }
}

impl App {
    /// ⌥⇧⌘E "Mit letzten Einstellungen exportieren": the selection (without one the active photo) with
    /// "Eigene Einstellungen", queued without the window (concept section 12, quick export).
    pub(crate) fn export_with_last(&mut self, ctx: &egui::Context) {
        if self.entries.is_empty() || self.show_export {
            return;
        }
        if self.in_grid() {
            self.sync_source(true);
        }
        self.export_choose_own();
        self.export_after = crate::export_after::AfterExport::load();
        let (items, _) = self.export_scope_items(0);
        self.export_requested(ctx, items);
    }
}

/// What the template menu asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuAction {
    Update,
    SaveNew,
    Rename,
    Duplicate,
    Trash,
}
