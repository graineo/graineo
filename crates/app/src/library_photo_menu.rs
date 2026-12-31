//! The context menu of a photo, one for the grid, the filmstrip and the single image: above how many photos it acts on
//! and the row to rate them, then what is needed often, the rest by subject in submenus, removing last. The menu "Foto"
//! of the menu bar lists everything flat. How a row looks: `photo_menu_rows.rs`. Submodule of `library_ui` (accesses its
//! fields).

use super::library_pair_view::PairCmd;
use super::library_series::StackCmd;
use super::*;
use crate::photo_menu_rows::{self as rows, Marks, Row, Sign};
use crate::photo_treat::Treat;
use crate::recent_picks;
use crate::shortcuts::display;
use lr::Icon;

/// The command chosen in the menu.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Picked {
    Photo(Menu),
    Stack(StackCmd),
    Pair(PairCmd),
}

/// The submenus with fixed entries (the own sequence brings its own, `grid_reorder::order_submenu`).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Sub {
    Merge,
    Compare,
    /// into a collection
    Collect,
    Develop,
    /// submenus of "Entwicklung"
    Auto,
    Looks,
    Denoise,
    Lens,
    Metadata,
    /// the stack the photo is in, or bundling the selection
    Stack,
    Output,
    File,
}

/// What the menu of one photo depends on.
pub(super) struct PhotoMenu<'a> {
    lib: &'a LibraryView,
    image: i64,
    /// the photos it acts on (the selection, or only this one)
    images: Vec<i64>,
    /// how many photos that are for the user (a RAW+JPEG pair is one)
    count: usize,
    /// why the commands on the file cannot act (missing, not reachable, a merged photo); `None`: the file is there
    no_file: Option<String>,
    /// entry of a photo of a viewed folder (add it to the library, or show it there)
    browse: Option<view_folder_library::BrowseMenu>,
    /// a photo of the library (`false`: of a viewed folder, what needs the library is greyed with the reason)
    library: bool,
    merged: Option<Kind>,
    /// what this photo is merged to (image, kind, name)
    pub(super) part_of: Vec<(i64, Kind, String)>,
    /// name of the collection shown, if photos can be taken out of it (then ⌫ does that, ⌘⌫ the trash)
    collection: Option<String>,
}

/// Left out in the browser (browser.rs).
fn shown(m: Menu) -> bool {
    !crate::browser::hidden_entry(m)
}

impl LibraryView {
    /// The menu of `image` in the grid.
    pub(super) fn grid_photo_menu(&self, ui: &mut egui::Ui, image: i64) -> Option<Picked> {
        let images = if self.selection.len() > 1 && self.selection.contains(&image) { self.selection() } else { vec![image] };
        self.photo_menu_of(image, images).show(ui, true)
    }

    /// The same outside the grid (filmstrip, single image) for `images`, without what folds and splits tiles of the grid.
    pub fn photo_menu_for(&self, ui: &mut egui::Ui, image: i64, images: Vec<i64>) -> Option<Menu> {
        match self.photo_menu_of(image, images).show(ui, false) {
            Some(Picked::Photo(m)) => Some(m),
            _ => None,
        }
    }

    pub(super) fn photo_menu_of(&self, image: i64, images: Vec<i64>) -> PhotoMenu<'_> {
        let merged = self.merged_image_kind(image);
        let status = self.row_of_image(image).map_or(1, |r| r.status);
        PhotoMenu {
            lib: self,
            image,
            count: self.photos_among(images.iter().copied()),
            images,
            no_file: if merged.is_some() { Some(crate::tr(NOT_A_FILE).to_string()) } else { (status != 0).then(|| crate::state_message(status)) },
            browse: self.browse_menu(image),
            library: self.quick_possible(image),
            merged,
            part_of: self.merges_of(image).iter().map(|m| (m.image, m.kind, m.name.clone())).collect(),
            collection: self.removable_collection(),
        }
    }

    /// Stars, flag or label from the row at the top of the menu, the way the info bar sets them; a flag all of them have
    /// already is taken off.
    pub(super) fn rate_change(&mut self, c: crate::rating::Change, actions: &mut Vec<Action>) {
        use crate::rating::Change;
        let target = self.target();
        match crate::rating::toggled(c, |n| self.all_flagged(&target, n)) {
            Change::Stars(n) => self.rate(Some(n), None, None, actions),
            Change::Flag(n) => self.rate(None, Some(n), None, actions),
            Change::Label(n) => self.rate(None, None, Some(n), actions),
        }
    }

    /// The looks used last that suit one of these photos.
    pub(crate) fn recent_looks_of(&self, images: &[i64]) -> Vec<recent_picks::RecentLook> {
        let mut kinds: Vec<_> = images.iter().filter_map(|b| self.row_of_image(*b)).map(|r| (recent_picks::kind_by_name(Path::new(&r.name)), r.camera.as_deref())).collect();
        kinds.sort_by_key(|k| (k.0 as u8, k.1));
        kinds.dedup();
        recent_picks::looks_for(&kinds)
    }

    /// One virtual copy of each photo in one job of the background; then the list is read again and
    /// `Action::CopiesCreated` reports them. `false`: no library.
    pub(crate) fn create_copies_for(&mut self, images: Vec<i64>) -> bool {
        let ticket = self.load_ticket();
        self.in_background(
            move |db| {
                let (mut made, mut error) = (Vec::new(), None);
                for image in images {
                    match library::sync::create_copy(db, image, None) {
                        Ok(copy) => made.push((image, copy)),
                        // what is made stays, and is told
                        Err(e) => {
                            error = Some(e);
                            break;
                        }
                    }
                }
                Ok((made, error, ticket.load(db).ok()))
            },
            |b, actions, r| match r {
                Ok((made, error, loaded)) => {
                    b.adopt_or_reload(loaded);
                    actions.push(Action::CopiesCreated(made, error));
                }
                Err(e) => actions.push(Action::CopiesCreated(Vec::new(), Some(e))),
            },
        )
    }

    /// Test aid `GRAINEO_LIBRARY_TEST="menu=1"`: the menu of the active photo (or the selection) drawn open over the
    /// grid, its submenus beside it.
    pub(super) fn test_photo_menu(&self, ui: &mut egui::Ui) {
        let Some(a) = self.active else { return };
        let menu = self.photo_menu_of(a, self.target());
        let origin = ui.max_rect().left_top() + egui::vec2(10.0, 10.0);
        // columns filled from the top, each menu below the one before (its height as drawn in the last frame)
        let bottom = ui.max_rect().bottom();
        let mut at = origin;
        let mut open = |id: &str, width: f32, alone: bool, body: &dyn Fn(&mut egui::Ui)| {
            let id = egui::Id::unique(("test-photo-menu", id));
            let height = ui.ctx().memory(|m| m.area_rect(id)).map_or(120.0, |r| r.height());
            if at.y > origin.y && at.y + height > bottom {
                at = egui::pos2(at.x + 330.0, origin.y);
            }
            egui::Area::new(id).order(egui::Order::Foreground).fixed_pos(at).constrain(false).show(ui.ctx(), |ui| {
                egui::Frame::menu(ui.style()).show(ui, |ui| {
                    ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                        ui.spacing_mut().button_padding = egui::vec2(6.0, 3.0);
                        ui.set_width(width);
                        body(ui);
                    });
                });
            });
            at = if alone { egui::pos2(at.x + 350.0, origin.y) } else { egui::pos2(at.x, at.y + height + 8.0) };
        };
        open("main", 320.0, true, &|ui| {
            menu.show(ui, true);
        });
        let subs = [Sub::Develop, Sub::Auto, Sub::Looks, Sub::Denoise, Sub::Lens, Sub::Collect, Sub::Compare, Sub::Merge, Sub::Stack, Sub::Metadata, Sub::Output, Sub::File];
        for sub in subs.into_iter().filter(|s| menu.offered(*s, true)) {
            open(&format!("{sub:?}"), 300.0, false, &|ui| {
                menu.entries(ui, sub);
            });
        }
    }
}

impl PhotoMenu<'_> {
    fn show(&self, ui: &mut egui::Ui, grid: bool) -> Option<Picked> {
        let mut chosen = None;
        let c = &mut chosen;
        let several = self.count > 1;
        let n = thousands(self.count);
        if several {
            rows::count(ui, self.count);
        }
        let marks = Marks::common(self.images.iter().filter_map(|b| self.lib.row_of_image(*b)).map(|r| (r.stars, r.flag, r.label)));
        if let Some(change) = rows::rating(ui, marks) {
            *c = Some(Picked::Photo(Menu::Rate(change)));
        }
        ui.separator();
        match &self.browse {
            Some(view_folder_library::BrowseMenu::Add(text)) => {
                self.item(ui, Menu::AddToLibrary, Row::new(Icon::TrayArrowDown, text), c);
                ui.separator();
            }
            Some(view_folder_library::BrowseMenu::Show) => {
                self.item(ui, Menu::ShowInLibrary, Row::new(Icon::FolderOpen, crate::tr("In der Bibliothek zeigen")), c);
                ui.separator();
            }
            None => {}
        }
        self.merged_entries(ui, c);
        self.sub(ui, Sub::Compare, grid, c);
        self.sub(ui, Sub::Merge, grid, c);
        self.sub(ui, Sub::Stack, grid, c);
        if let Some(m) = self.lib.reorder_menu(self.image).and_then(|o| grid_reorder::order_submenu(ui, o)) {
            *c = Some(Picked::Photo(m));
        }
        if grid {
            if let Some(p) = self.lib.pair_menu(ui, self.image) {
                *c = Some(Picked::Pair(p));
            }
        }
        ui.separator();
        self.item(ui, Menu::CopySettings, Row::new(Icon::Copy, crate::tr("Einstellungen kopieren …")).key("copy_settings"), c);
        self.item(ui, Menu::PasteSettings, Row::new(Icon::Clipboard, crate::tr("Einstellungen einfügen")).key("paste_settings").unless(self.lib.can_paste, crate::tr("Noch keine Einstellungen kopiert")), c);
        self.sub(ui, Sub::Develop, grid, c);
        self.sub(ui, Sub::Metadata, grid, c);
        if shown(Menu::Quick) || shown(Menu::VirtualCopy) {
            ui.separator();
        }
        let (quick, sign) = if self.library && self.lib.quick.contains(&self.image) { (crate::tr("Aus der Schnellsammlung entfernen"), Icon::Minus) } else { (crate::tr("Zur Schnellsammlung hinzufügen"), Icon::PlusCircle) };
        self.item(ui, Menu::Quick, Row::new(sign, quick).key("quick"), c);
        self.sub(ui, Sub::Collect, grid, c);
        let copy = if several { crate::tr("Virtuelle Kopien anlegen") } else { crate::tr("Virtuelle Kopie anlegen") };
        self.item(ui, Menu::VirtualCopy, Row::new(Icon::CopySimple, copy).key("virtual_copy"), c);
        ui.separator();
        let export = if several { crate::trf!("{n} Fotos exportieren …", n = n) } else { crate::tr("Exportieren …").to_string() };
        self.item(ui, Menu::Export, Row::new(Icon::Export, &export).key("export"), c);
        self.sub(ui, Sub::Output, grid, c);
        self.sub(ui, Sub::File, grid, c);
        if self.merged.is_some() || self.collection.is_some() || shown(Menu::Delete) {
            ui.separator();
        }
        if let Some(kind) = self.merged {
            self.item(ui, Menu::HdrRemove, Row::new(Icon::X, kind.remove_only()), c);
        }
        if let Some(name) = &self.collection {
            let text = crate::trf!("Aus „{a}“ entfernen", a = rows::cut(ui, name));
            self.item(ui, Menu::RemoveFromCollection, Row::new(Icon::Minus, &text).key_text("⌫".into()), c);
        }
        // in a collection ⌫ only takes the photo out of it; ⌘⌫ moves it to the trash everywhere
        let trash_key = if self.collection.is_some() { display("trash_selected") } else { "⌫".into() };
        let trash = if several { crate::trf!("{n} Fotos in den Papierkorb …", n = n) } else { crate::tr("In den Papierkorb …").to_string() };
        self.item(ui, Menu::Delete, Row::new(Icon::Trash, &trash).key_text(trash_key).why(self.no_file.clone()).danger(), c);
        chosen
    }

    /// A merged photo and its frames: into it, first of all.
    fn merged_entries(&self, ui: &mut egui::Ui, chosen: &mut Option<Picked>) {
        if let Some(kind) = self.merged {
            self.item(ui, Menu::OpenMerged(self.image), Row::new(Icon::Stack, kind.open()), chosen);
            self.item(ui, Menu::HdrSources, Row::new(Icon::Images, crate::tr("Aufnahmen zeigen")), chosen);
            self.item(ui, Menu::PickFor, Row::new(Icon::Plus, crate::tr("Fotos hinzufügen …")), chosen);
            ui.separator();
        }
        match &self.part_of[..] {
            [] => return,
            [(image, _, name)] => self.item(ui, Menu::OpenMerged(*image), Row::new(Icon::Stack, &crate::trf!("„{a}“ öffnen", a = rows::cut(ui, name))), chosen),
            [(_, kind, _), ..] => {
                let title = if self.part_of.iter().all(|m| m.1 == *kind) { kind.open() } else { crate::tr("Zusammengefügtes öffnen") };
                let picked = Row::new(Icon::Stack, title).sub(ui, |ui| {
                    let mut chosen = None;
                    for (image, _, name) in &self.part_of {
                        self.item(ui, Menu::OpenMerged(*image), Row::new(Icon::Stack, &rows::cut(ui, name)), &mut chosen);
                    }
                    chosen
                });
                if let Some(c) = picked.flatten() {
                    *chosen = Some(c);
                }
            }
        }
        ui.separator();
    }

    /// Why the menu's photo cannot take this command, whatever else holds for it.
    fn refused(&self, m: Menu) -> Option<String> {
        if crate::browser::desktop_only_entry(m) {
            return Some(crate::tr(crate::browser::UNAVAILABLE).to_string());
        }
        if !self.library && m.needs_library() {
            return Some(crate::tr(view_folder_guard::NEEDS_LIBRARY).to_string());
        }
        None
    }

    /// One entry: left out or greyed with the reason where it cannot act.
    fn item(&self, ui: &mut egui::Ui, m: Menu, row: Row, chosen: &mut Option<Picked>) {
        if !shown(m) {
            return;
        }
        let why = self.refused(m).or(row.why.clone());
        if (Row { why, ..row }).show(ui) {
            *chosen = Some(Picked::Photo(m));
        }
    }

    /// A submenu that would be empty is left out.
    fn offered(&self, sub: Sub, grid: bool) -> bool {
        match sub {
            Sub::Metadata => [Menu::CopyMetadata, Menu::PasteMetadata, Menu::MetadataTemplates, Menu::Time, Menu::Reread].into_iter().any(shown),
            Sub::File => [Menu::Rename, Menu::Move, Menu::CopyTo, Menu::Finder, Menu::ShowFolder, Menu::RemoveFromLibrary].into_iter().any(shown),
            Sub::Merge => self.merged.is_none(),
            Sub::Stack => grid && self.lib.has_series_menu(self.image),
            Sub::Collect => shown(Menu::NewCollection),
            Sub::Denoise => crate::ai_denoise_ui::offered() && !crate::browser::ACTIVE,
            _ => true,
        }
    }

    fn sign(sub: Sub) -> Sign {
        match sub {
            Sub::Compare => lr::DrawnIcon::TwoFields.into(),
            Sub::Merge | Sub::Stack => Icon::Stack.into(),
            Sub::Collect => Icon::FolderPlus.into(),
            Sub::Develop => Icon::Sliders.into(),
            Sub::Auto => Icon::Auto.into(),
            Sub::Looks => Icon::Film.into(),
            Sub::Denoise => Icon::DotsNine.into(),
            Sub::Lens => Icon::Target.into(),
            Sub::Metadata => Icon::Tag.into(),
            Sub::Output => Icon::Printer.into(),
            Sub::File => Icon::File.into(),
        }
    }

    /// Why a submenu as a whole cannot act on these photos.
    fn sub_refused(&self, sub: Sub) -> Option<String> {
        match sub {
            Sub::Collect => self.refused(Menu::NewCollection),
            Sub::Denoise => {
                let any = self.images.iter().filter_map(|b| self.lib.row_of_image(*b)).any(|r| crate::photo_treat::denoises(recent_picks::kind_by_name(Path::new(&r.name)), r.status));
                (!any).then(|| crate::tr("Nur für RAW-Fotos").to_string())
            }
            _ => None,
        }
    }

    fn title(&self, sub: Sub) -> &'static str {
        match sub {
            Sub::Merge => crate::tr("Zusammenfügen"),
            Sub::Compare => crate::tr("Vergleichen"),
            Sub::Collect => crate::tr("Zu Sammlung hinzufügen"),
            Sub::Develop => crate::tr("Entwicklung"),
            Sub::Auto => crate::tr("Automatisch"),
            Sub::Looks => crate::tr("Look anwenden"),
            Sub::Denoise => crate::tr("KI-Entrauschen"),
            Sub::Lens => crate::tr("Objektivkorrektur"),
            Sub::Metadata => crate::tr("Metadaten"),
            Sub::Stack => self.lib.series_menu_title(self.image),
            Sub::Output => crate::tr("Drucken und zeigen"),
            Sub::File => crate::tr("Datei"),
        }
    }

    fn sub(&self, ui: &mut egui::Ui, sub: Sub, grid: bool, chosen: &mut Option<Picked>) {
        if !self.offered(sub, grid) {
            return;
        }
        let title = capital(self.title(sub));
        if let Some(c) = Row::new(Self::sign(sub), &title).why(self.sub_refused(sub)).sub(ui, |ui| self.entries(ui, sub)).flatten() {
            *chosen = Some(c);
        }
    }

    fn entries(&self, ui: &mut egui::Ui, sub: Sub) -> Option<Picked> {
        let mut chosen = None;
        let c = &mut chosen;
        let treat = |t: Treat| Some(Picked::Photo(Menu::Treat(t)));
        match sub {
            Sub::Merge => {
                self.item(ui, Menu::MergeHdr, Row::new(Icon::Stack, crate::tr("HDR zusammenfügen …")).key("merge_hdr"), c);
                self.item(ui, Menu::MergeFocus, Row::new(Icon::Stack, crate::tr("Fokus-Stapel zusammenfügen …")), c);
                self.item(ui, Menu::MergeHdrAll, Row::new(Icon::SquaresFour, crate::tr("Alle Reihen zusammenfügen …")), c);
            }
            Sub::Compare => {
                // photo_compare_ui.rs: the selection, or this photo held as the reference
                let several = self.images.len() >= 2 || self.lib.compare_count(self.image) >= 2;
                self.item(ui, Menu::Compare, Row::new(lr::DrawnIcon::TwoFields, crate::tr("Auswahl vergleichen")).key("stack_review").unless(several, crate::tr("Mindestens 2 Fotos auswählen (⌘-Klick)")), c);
                self.item(ui, Menu::CompareWith, Row::new(Icon::ImageSquare, crate::tr("Mit diesem Foto vergleichen")), c);
                if shown(Menu::Similar) {
                    ui.separator();
                }
                self.item(ui, Menu::Similar, Row::new(Icon::Images, crate::tr("Ähnliche Fotos")), c);
                if several {
                    self.item(ui, Menu::Best, Row::new(Icon::Star, crate::tr("Beste Fotos der Auswahl …")), c);
                }
            }
            Sub::Collect => self.collections(ui, c),
            Sub::Develop => {
                self.sub(ui, Sub::Auto, true, c);
                self.sub(ui, Sub::Looks, true, c);
                if Row::new(Icon::CircleHalf, crate::tr("Schwarzweiß")).show(ui) {
                    *c = treat(Treat::Mono);
                }
                ui.separator();
                self.sub(ui, Sub::Denoise, true, c);
                self.sub(ui, Sub::Lens, true, c);
                ui.separator();
                if Row::new(Icon::RotCcw, crate::tr("Einstellungen zurücksetzen")).show(ui) {
                    *c = treat(Treat::Reset);
                }
                use crate::process_ui::Offer;
                let why = match self.lib.process_update_offer(self.image) {
                    Offer::Hidden => return chosen,
                    Offer::Update => None,
                    Offer::Current(why) => Some(why),
                };
                self.item(ui, Menu::UpdateProcess, Row::new(Icon::ArrowCircleUp, &crate::process_ui::update_label()).why(why), c);
            }
            Sub::Auto => {
                // the buttons of the auto row under the histogram, each photo measured on itself; "Alle vier" runs
                // them in the order of the row
                use engine::auto::Auto;
                for (i, a) in Auto::ALL.into_iter().enumerate() {
                    let sign = match a {
                        Auto::WhiteBalance => Icon::Picker,
                        Auto::Tone => Icon::Sun,
                        Auto::Curve => Icon::ChartLine,
                        Auto::Perspective => Icon::Perspective,
                    };
                    self.item(ui, Menu::Auto(1 << i), Row::new(sign, &capital(crate::tr(a.area()))), c);
                }
                ui.separator();
                self.item(ui, Menu::Auto(0b1111), Row::new(Icon::Auto, crate::tr("Alle vier")), c);
            }
            Sub::Looks => {
                let looks = self.lib.recent_looks_of(&self.images);
                if !looks.is_empty() {
                    rows::heading(ui, crate::tr("Zuletzt benutzt"));
                    for (k, look) in looks.iter().enumerate() {
                        if rows::named(ui, Icon::Film, look.label(), "") {
                            *c = treat(Treat::Look(k as u8));
                        }
                    }
                    ui.separator();
                }
                self.item(ui, Menu::AllLooks, Row::new(Icon::SquaresFour, crate::tr("Alle Looks …")), c);
            }
            Sub::Denoise => {
                let missing = (!rawdev::ai_denoise::module_ready()).then(|| crate::tr("Modul fehlt").to_string());
                if Row::new(Icon::Check, crate::tr("An")).why(missing).show(ui) {
                    *c = treat(Treat::Denoise(true));
                }
                if Row::new(Icon::X, crate::tr("Aus")).show(ui) {
                    *c = treat(Treat::Denoise(false));
                }
            }
            Sub::Lens => {
                for (on, sign, text) in [(true, Icon::Check, crate::tr("An")), (false, Icon::X, crate::tr("Aus"))] {
                    if Row::new(sign, text).show(ui) {
                        *c = treat(Treat::Lens(on));
                    }
                }
            }
            Sub::Metadata => {
                self.item(ui, Menu::CopyMetadata, Row::new(Icon::Copy, crate::tr("Metadaten kopieren …")).key("copy_metadata"), c);
                self.item(ui, Menu::PasteMetadata, Row::new(Icon::Clipboard, crate::tr("Metadaten einfügen")).key("paste_metadata").unless(self.lib.meta_copy.has_clip(), crate::tr("Noch keine Metadaten kopiert")), c);
                self.item(ui, Menu::MetadataTemplates, Row::new(Icon::Tag, crate::tr("Metadaten-Vorlagen …")), c);
                ui.separator();
                self.item(ui, Menu::Time, Row::new(Icon::ClockCounterClockwise, crate::tr("Aufnahmezeit bearbeiten …")), c);
                self.item(ui, Menu::Reread, Row::new(Icon::RotCw, crate::tr("Metadaten neu einlesen …")), c);
                if library::store::write_embedded() {
                    self.item(ui, Menu::WriteEmbedded, Row::new(Icon::Pencil, crate::tr("Metadaten in Dateien schreiben")), c);
                }
            }
            Sub::Stack => *c = self.lib.series_menu(ui, self.image).map(Picked::Stack),
            Sub::Output => {
                self.item(ui, Menu::Print, Row::new(Icon::Printer, crate::tr("Drucken …")).key("print"), c);
                self.item(ui, Menu::Slideshow, Row::new(Icon::Play, crate::tr("Diashow")).key("slideshow"), c);
                for screen in crate::external_screen::others(ui.ctx()) {
                    self.item(ui, Menu::SlideshowOn(screen.id), Row::new(Icon::Play, &crate::slideshow_external::menu_title(&screen.name)), c);
                }
            }
            Sub::File => {
                let gone = || self.no_file.clone();
                let copying = self.lib.photo_copy.busy().then(|| crate::tr("Es wird noch kopiert").to_string());
                self.item(ui, Menu::Rename, Row::new(Icon::Pencil, crate::tr("Umbenennen …")).key("rename").why(gone()), c);
                self.item(ui, Menu::Move, Row::new(Icon::Folder, crate::tr("Verschieben nach …")).why(gone()), c);
                self.item(ui, Menu::CopyTo, Row::new(Icon::Copy, crate::tr("Kopieren nach …")).why(gone()).why(copying), c);
                ui.separator();
                // in a viewed folder "In der Bibliothek zeigen" at the top does the same (not offered twice)
                if self.browse != Some(view_folder_library::BrowseMenu::Show) {
                    self.item(ui, Menu::ShowFolder, Row::new(Icon::FolderOpen, crate::tr("Im Bibliotheksordner zeigen")).key("show_in_library_folder"), c);
                }
                self.item(ui, Menu::Finder, Row::new(Icon::ArrowSquareOut, crate::system::show_label()).key("show_in_finder").why(gone()), c);
                if shown(Menu::RemoveFromLibrary) {
                    ui.separator();
                }
                self.item(ui, Menu::RemoveFromLibrary, Row::new(Icon::Minus, crate::tr("Aus der Bibliothek entfernen …")), c);
            }
        }
        chosen
    }

    /// "Zu Sammlung hinzufügen ▸": those used last, then the others as the panel lists them, and a new one.
    fn collections(&self, ui: &mut egui::Ui, chosen: &mut Option<Picked>) {
        let all = self.lib.collections_to_fill();
        let twice = |name: &str| all.iter().filter(|c| c.1 == name).count() > 1;
        let (recent, others) = recent_picks::collections(all.clone());
        if !all.is_empty() {
            lr::list_menu(ui, "photo-menu-collections", all.len(), |ui, filter| {
                let mut group = |ui: &mut egui::Ui, list: &[(i64, String)]| {
                    for (id, name) in list.iter().filter(|(_, name)| filter.shows(name)) {
                        // the same name in two sets: with the way to it
                        let path = self.lib.collection_path(*id);
                        let text = if twice(name) { &path } else { name };
                        let tip = if path == *name { "" } else { path.as_str() };
                        if rows::named(ui, Icon::Folder, text, tip) || filter.take_enter() {
                            *chosen = Some(Picked::Photo(Menu::ToCollection(*id)));
                            ui.close();
                        }
                    }
                };
                group(ui, &recent);
                if recent.iter().any(|c| filter.shows(&c.1)) && others.iter().any(|c| filter.shows(&c.1)) {
                    ui.separator();
                }
                group(ui, &others);
            });
            ui.separator();
        }
        self.item(ui, Menu::NewCollection, Row::new(Icon::FolderPlus, crate::tr("Neue Sammlung …")), chosen);
    }
}

/// With a capital first letter (some of the names stand in the middle of a sentence elsewhere, in English in small ones).
fn capital(name: &str) -> String {
    let mut letters = name.chars();
    letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect()
}
