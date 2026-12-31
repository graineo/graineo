//! The naming part of the export window: file name (placeholder editor), number, subfolders, existing files, live
//! preview and export templates. The names themselves come from `export_names`.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use engine::export_names::{self as names, Collision, Info, JobNames, Naming, Plan, Subfolder};
use crate::export_stamps::{Again, Photo};
use crate::export_templates::{self as templates, Template};
use crate::lr;


#[derive(Default)]
pub struct State {
    /// key of the cached plan (photos, rules, format)
    key: u64,
    plan: Plan,
    endings: Vec<String>,
    titles: HashMap<i64, Option<String>>,
    /// capture time and camera read from the file header for photos the library has no row or date for
    headers: HashMap<PathBuf, (Option<String>, Option<String>)>,
    /// files of the plan that exist already (counted in the background: a network drive must not freeze the window)
    existing: Arc<Mutex<Option<(u64, usize)>>>,
    existing_key: u64,
    pub(crate) templates: Option<Vec<(PathBuf, Template)>>,
    pub(crate) chosen: Option<String>,
    pub(crate) message: String,
    /// export waiting for the folder choice ("choose folder and export")
    pub pick: Option<Vec<usize>>,
    /// export waiting for "overwrite?"
    pub confirm: Option<Vec<usize>>,
    /// the export asked for repeats an earlier one ("Nur Geänderte", "Erneut exportieren", retry after a failure):
    /// every photo keeps its number and replaces only its own file
    pub again: bool,
}

/// Groups of the export window that differ from the chosen template.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Differs {
    pub format: bool,
    pub size: bool,
    pub name: bool,
    pub target: bool,
    pub metadata: bool,
    pub watermark: bool,
    pub foveon: bool,
    pub after: bool,
    pub collision: bool,
}

impl Differs {
    pub fn any(&self) -> bool {
        self.format || self.size || self.name || self.target || self.metadata || self.watermark || self.foveon || self.after || self.collision
    }
}

/// File name of photo `k` as the job writes it ("add a number": the job numbers duplicates on its own, the preview
/// shows the name the photo asks for).
fn shown_name(plan: &Plan, endings: &[String], collision: Collision, k: usize) -> Option<String> {
    let p = plan.items.get(k)?;
    let rel = if collision == Collision::Number { &p.base } else { &p.unique };
    Some(format!("{}{}", rel.to_string_lossy(), endings.get(k).map(String::as_str).unwrap_or_default()))
}

/// A row of the export dialog ([`crate::export_ui::row`]).
fn row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    crate::export_ui::row(ui, label, add);
}

impl crate::App {
    /// The photos of `items` the export writes (the same choice as `export_after_probe`).
    pub(crate) fn export_written(&self, items: &[usize]) -> Vec<usize> {
        items.iter().copied().filter(|&i| (self.entries[i].state == 0 || (!self.export_original && crate::developable_state(self.entries[i].state))) && (self.export_original || engine::image_kind::of(&self.entries[i].path).editable())).collect()
    }

    /// The rules as they apply: originals are never overwritten (verified copies), "overwrite" adds a number there.
    pub(crate) fn export_naming_effective(&self) -> Naming {
        let mut n = self.export_naming.clone();
        if self.export_original && n.collision == Collision::Overwrite {
            n.collision = Collision::Number;
        }
        n
    }

    /// Is the file header of `path` (capture time, camera) read already?
    pub(crate) fn export_header_cached(&self, path: &std::path::Path) -> bool {
        self.export_names_ui.headers.contains_key(path)
    }

    /// Take over a file header read on a helper thread.
    pub(crate) fn export_header_put(&mut self, path: PathBuf, header: (Option<String>, Option<String>)) {
        self.export_names_ui.headers.insert(path, header);
    }

    pub(crate) fn export_info(&mut self, i: usize, want_title: bool, want_header: bool) -> Info {
        let e = &self.entries[i];
        let apple = library::apple_photos::in_photos_library(&e.path);
        let stem = apple
            .then(|| crate::apple_photos_ui::original_name(e.file))
            .flatten()
            .map(|n| std::path::Path::new(&n).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(n))
            .unwrap_or_else(|| e.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
        let folder = (!apple).then(|| e.path.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned())).flatten();
        let (image, mono) = (e.image, e.settings.monochrome && !self.export_original);
        let (mut capture, mut camera) = self.lib.row_of_image(image).map(|r| (r.capture.clone(), r.camera.clone())).unwrap_or_default();
        // a folder only viewed (not in the library): the file header, read once per photo
        if want_header && capture.is_none() && !apple && e.state == 0 {
            let (path, format) = (e.path.clone(), e.format.clone());
            let (c, k) = self.export_names_ui.headers.entry(path.clone()).or_insert_with(|| {
                let format = if format.is_empty() { path.extension().map(|x| x.to_string_lossy().to_uppercase()).unwrap_or_default() } else { format };
                library::exif::read(&path, &format).map(|x| (x.capture, x.camera)).unwrap_or_default()
            });
            capture = c.clone();
            camera = camera.or_else(|| k.clone());
        }
        let title = if want_title && image > 0 {
            if !self.export_names_ui.titles.contains_key(&image) {
                let t = self.lib.title_of(image);
                self.export_names_ui.titles.insert(image, t);
            }
            self.export_names_ui.titles.get(&image).cloned().flatten()
        } else {
            None
        };
        let source_dir = e.path.parent().map(|p| p.to_path_buf());
        let chapter = self.lib.chapter_of(image);
        Info { stem, mono, capture, camera, title, chapter: chapter.as_ref().map(|c| c.1.clone()), chapter_no: chapter.as_ref().map(|c| c.0), folder, source_dir }
    }

    /// What follows the stem of photo `i` (".jpg", "_linear.tif", the original's extension).
    fn export_ending(&self, i: usize) -> String {
        if self.export_original {
            self.entries[i].path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default()
        } else {
            format!("{}.{}", self.export_format.name_suffix(), self.export_format.extension())
        }
    }

    /// Names of the photos `items` (already filtered with [`Self::export_written`]) and their endings. `again`: what an
    /// earlier export into the same target gave them stays.
    fn export_plan(&mut self, items: &[usize], again: Option<&Again>) -> (Plan, Vec<String>) {
        let naming = self.export_naming_effective();
        let want_title = naming.uses("title");
        let want_header = naming.uses("date") || naming.uses("camera") || naming.subfolder == Subfolder::Date;
        let infos: Vec<Info> = items.iter().map(|&i| self.export_info(i, want_title, want_header)).collect();
        let endings: Vec<String> = items.iter().map(|&i| self.export_ending(i)).collect();
        let plan = match (again, self.export_target_dir()) {
            (Some(a), Some(dir)) => names::plan_again(&naming, &infos, |k| endings[k].clone(), &dir, &a.past, &a.used),
            _ => names::plan(&naming, &infos, |k| endings[k].clone()),
        };
        (plan, endings)
    }

    /// What the export of `items` has to keep from earlier ones: with "Ersetzen, wenn geändert" and for a repeated
    /// export; `None` otherwise (the names count from the start value).
    fn export_again_of(&mut self, items: &[usize], repeated: bool) -> Option<Again> {
        if !repeated && self.export_naming_effective().collision != Collision::OverwriteIfChanged {
            return None;
        }
        let beside = self.export_naming.beside;
        let dir = if beside { PathBuf::new() } else { self.export_dir.clone()? };
        let target = crate::export_stamps::target(self.export_names_ui.chosen.as_deref(), &dir);
        let photos: Vec<Photo> = items.iter().map(|&i| self.export_photo(i)).collect();
        Some(self.export_history.index.again(&target, beside, &photos))
    }

    /// Original and virtual copy of photo `i`, as the export index names it.
    pub(crate) fn export_photo(&self, i: usize) -> Photo {
        (self.entries[i].path.clone(), self.entries[i].copy.clone().unwrap_or_default())
    }

    /// The names a job gets for `items` (filtered with [`Self::export_written`]), and per photo the number (when the
    /// rules have one) and the planned file name for the export index.
    pub(crate) fn export_job_names(&mut self, items: &[usize]) -> (JobNames, Vec<(Option<u32>, String)>) {
        let repeated = std::mem::take(&mut self.export_names_ui.again);
        let again = self.export_again_of(items, repeated);
        let (plan, endings) = self.export_plan(items, again.as_ref());
        let naming = self.export_naming_effective();
        let mut job = JobNames::from_plan(&plan, naming.collision);
        let numbered = naming.numbered();
        let named: Vec<(Option<u32>, String)> = plan
            .items
            .iter()
            .zip(&endings)
            .map(|(p, end)| (numbered.then_some(p.number), format!("{}{end}", p.base.file_name().unwrap_or_default().to_string_lossy())))
            .collect();
        if let (Some(again), Some(dir), true) = (again, self.export_target_dir(), naming.collision.replaces()) {
            let by_name = naming.pattern.contains("{name}");
            job.foreign = items.iter().zip(&job.names).zip(&endings).map(|((&i, name), end)| !again.may_replace(&self.export_photo(i), &dir.join(format!("{}{end}", name.to_string_lossy())), by_name)).collect();
        }
        (job, named)
    }

    /// Export `items` again: as [`Self::export_requested`], every photo keeps its number and replaces only its own file.
    pub(crate) fn export_requested_again(&mut self, ctx: &egui::Context, items: Vec<usize>) -> bool {
        self.export_names_ui.again = true;
        self.export_ask(ctx, items)
    }

    /// The export button was pressed: without a folder the folder choice comes first, "overwrite" asks first.
    pub(crate) fn export_requested(&mut self, ctx: &egui::Context, items: Vec<usize>) -> bool {
        self.export_names_ui.again = false;
        self.export_ask(ctx, items)
    }

    /// The questions before an export: the folder, "overwrite?".
    fn export_ask(&mut self, ctx: &egui::Context, items: Vec<usize>) -> bool {
        if items.is_empty() || self.export_refuse_misfit(&items) {
            return false;
        }
        if self.export_target_dir().is_none() {
            crate::file_dialog::target_folder(ctx, "export-ordner-start", |d| d);
            self.export_names_ui.pick = Some(items);
            return false;
        }
        if self.export_naming_effective().collision == Collision::Overwrite {
            self.export_names_ui.confirm = Some(items);
            return false;
        }
        self.export(items);
        true
    }

    /// Once per frame: folder chosen for a waiting export, the "overwrite?" question.
    pub(crate) fn export_naming_step(&mut self, ctx: &egui::Context) {
        if let Some(d) = crate::file_dialog::fetch_one("export-ordner-start") {
            self.set_export_dir(d);
            if let Some(items) = self.export_names_ui.pick.take() {
                if self.export_ask(ctx, items) {
                    self.close_export_window();
                }
            }
        }
        let Some(items) = self.export_names_ui.confirm.clone() else { return };
        let n = items.len();
        let a = crate::dialog::show(
            ctx,
            "export-overwrite",
            crate::tr("Vorhandene Dateien überschreiben?"),
            crate::dialog::WIDTH,
            |ui| {
                crate::dialog::text(ui, &crate::trf!("Dateien gleichen Namens im Zielordner werden durch den Export ersetzt ({n} Fotos). Die alten kommen in den Papierkorb.", n = n));
            },
            crate::dialog::Buttons::destructive(crate::tr("Überschreiben"), true),
        );
        match a {
            crate::dialog::Answer::Primary => {
                self.export_names_ui.confirm = None;
                self.export(items);
                self.close_export_window();
            }
            crate::dialog::Answer::Cancel => self.export_names_ui.confirm = None,
            crate::dialog::Answer::Open => {}
        }
    }

    pub(crate) fn set_export_dir(&mut self, d: PathBuf) {
        library::settings::set("exportDir", serde_json::Value::String(d.to_string_lossy().into_owned()));
        self.export_dir = Some(d);
    }

    /// The folder an export goes to: the chosen one, or – "next to the original" – a marker folder ("/") that the
    /// absolute planned names replace (`Path::join` with an absolute path). `None`: a folder must be chosen first.
    pub(crate) fn export_target_dir(&self) -> Option<PathBuf> {
        if self.export_naming.beside {
            Some(PathBuf::from(std::path::MAIN_SEPARATOR_STR))
        } else {
            self.export_dir.clone()
        }
    }

    /// Main button label: without a folder it says that the folder choice comes first.
    pub(crate) fn export_button_label(&self, n: usize) -> String {
        if self.export_target_dir().is_none() {
            crate::tr("Ordner wählen und exportieren …").to_string()
        } else if !self.export_queue.is_idle() {
            // something runs or waits (also a paused queue): this one joins the queue
            crate::tr("In die Warteschlange").to_string()
        } else if n == 1 {
            crate::tr("Exportieren").to_string()
        } else {
            crate::trf!("{a} Fotos exportieren", a = n)
        }
    }

    /// Saves changed naming rules (a chosen template stays chosen; the window marks what differs from it).
    pub(crate) fn export_naming_commit(&mut self, before: &Naming) {
        if self.export_naming != *before {
            if let Ok(v) = serde_json::to_value(&self.export_naming) {
                library::settings::set("exportNaming", v);
            }
        }
    }

    /// File name (relative to the target, or absolute "next to the original") of the k-th written photo of the last
    /// [`Self::export_preview`].
    pub(crate) fn export_name_at(&self, k: usize) -> Option<String> {
        let collision = self.export_naming_effective().collision;
        shown_name(&self.export_names_ui.plan, &self.export_names_ui.endings, collision, k)
    }

    /// [`Self::export_name_at`] of the first photo.
    pub(crate) fn export_first_name(&self) -> Option<String> {
        self.export_name_at(0)
    }

    /// Example photos for the placeholder editor: the first ones of `items` (what the placeholders read from them).
    pub(crate) fn export_name_samples(&mut self, items: &[usize]) -> Vec<crate::token_editor::pattern::Sample> {
        let naming = self.export_naming_effective();
        let want_title = naming.uses("title");
        items
            .iter()
            .take(12)
            .map(|&i| {
                let info = self.export_info(i, want_title, true);
                let file = self.entries[i].path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let mut camera = library::folder_pattern::CameraVars::unknown();
                if let Some(c) = info.camera {
                    camera.camera = c;
                }
                crate::token_editor::pattern::Sample { file, capture: info.capture, camera, title: info.title, mono: info.mono, chapter: info.chapter_no.zip(info.chapter), creator: None, copyright: None }
            })
            .collect()
    }

    /// The file name with the placeholder editor (`token_editor`): edits go to the rules at once (the footer path
    /// follows), "Fertig" returns true (the window closes the group).
    pub(crate) fn export_name_editor(&mut self, ui: &mut egui::Ui, items: &[usize], editor: &mut crate::token_editor::TokenEditor) -> bool {
        let samples = self.export_name_samples(items);
        let ext = if self.export_original { None } else { Some(format!("{}.{}", self.export_format.name_suffix(), self.export_format.extension())) };
        let before = self.export_naming.clone();
        let outcome = editor.show(ui, &samples, ext.as_deref());
        let stored = match &outcome {
            crate::token_editor::Outcome::Done(p) => p.clone(),
            crate::token_editor::Outcome::Open => editor.stored(),
        };
        if stored != self.export_naming.pattern {
            self.export_naming.pattern = stored;
        }
        self.export_naming_commit(&before);
        matches!(outcome, crate::token_editor::Outcome::Done(_))
    }

    /// Row "Wenn vorhanden": what happens with a name that is taken in the target folder.
    pub(crate) fn export_collision_row(&mut self, ui: &mut egui::Ui) {
        let before = self.export_naming.clone();
        row(ui, crate::tr("Wenn vorhanden"), |ui| {
            let mut options = vec![(Collision::Number, crate::tr("Nummer anhängen"))];
            let mut tips = vec![crate::tr("Name-2.jpg; nichts wird überschrieben")];
            if !self.export_original {
                options.push((Collision::Overwrite, crate::tr("Ersetzen")));
                tips.push(crate::tr("Ersetzt Dateien gleichen Namens (alte in den Papierkorb); wird vorher gefragt"));
                options.push((Collision::OverwriteIfChanged, crate::tr("Ersetzen, wenn geändert")));
                tips.push(crate::tr("Für wiederholte Exporte in denselben Ordner: nur Fotos, deren Entwicklung sich seit dem letzten Export geändert hat, werden neu geschrieben (alte in den Papierkorb)"));
            }
            options.push((Collision::Skip, crate::tr("Überspringen")));
            tips.push(crate::tr("Fotos, deren Datei es schon gibt, nicht exportieren"));
            let mut c = self.export_naming_effective().collision;
            if crate::export_ui::choice(ui, "export-collision", &mut c, &options, &tips) {
                self.export_naming.collision = c;
            }
        });
        self.export_naming_commit(&before);
    }

    /// Rows "Unterordner" and "Nummer" (start and digits; greyed out without a number in the pattern).
    pub(crate) fn export_numbering_rows(&mut self, ui: &mut egui::Ui) {
        self.export_subfolder_rows(ui);
        self.export_number_row(ui);
    }

    /// Rows "Unterordner" (none, by date, by folder, own) and the typed subfolder.
    pub(crate) fn export_subfolder_rows(&mut self, ui: &mut egui::Ui) {
        let before = self.export_naming.clone();
        row(ui, crate::tr("Unterordner"), |ui| {
            crate::export_ui::choice(
                ui,
                "export-subfolder",
                &mut self.export_naming.subfolder,
                &[(Subfolder::None, crate::tr("Keine")), (Subfolder::Date, crate::tr("Nach Datum")), (Subfolder::Folder, crate::tr("Nach Ordner")), (Subfolder::Custom, crate::tr("Eigener"))],
                &["", crate::tr("Jahr/Tag der Aufnahme"), crate::tr("Name des Ordners, in dem das Original liegt"), crate::tr("Eigener Name mit Platzhaltern")],
            );
        });
        // the typed subfolder: same placeholders as the name, "/" for nested folders (greyed out unless "Eigener")
        let custom = self.export_naming.subfolder == Subfolder::Custom;
        crate::export_ui::row_if(ui, "", custom, |ui| {
            let r = lr::edit_field(ui, egui::TextEdit::singleline(&mut self.export_naming.subfolder_text).hint_text("Export/{date:YYYY}").desired_width(ui.available_width()));
            lr::hover_tip(ui, &r, crate::tr("Platzhalter wie im Dateinamen: {date}, {date:YYYY}, {camera}, {title}, {n}; / trennt Ordner"));
        });
        self.export_naming_commit(&before);
    }

    /// Row "Nummer": start and digits (greyed out, in the window left out, without a number in the pattern).
    pub(crate) fn export_number_row(&mut self, ui: &mut egui::Ui) {
        let before = self.export_naming.clone();
        let digits = names::number_digits(&self.export_naming.pattern);
        crate::export_ui::row_if(ui, crate::tr("Nummer"), digits.is_some(), |ui| {
            ui.label(egui::RichText::new(crate::tr("Start")).color(lr::TEXT_DIM()));
            lr::text_field(ui, egui::DragValue::new(&mut self.export_naming.start).range(0..=999_999).speed(1.0));
            ui.add_space(8.0);
            ui.label(egui::RichText::new(crate::tr("Stellen")).color(lr::TEXT_DIM()));
            let mut d = digits.unwrap_or(3);
            if lr::text_field(ui, egui::DragValue::new(&mut d).range(1..=9).speed(0.1)).changed() {
                self.export_naming.pattern = names::with_number_digits(&self.export_naming.pattern, d);
            }
        });
        self.export_naming_commit(&before);
    }

    /// Live preview: "→ name of the first photo · n files" and the conflicts (same names, existing files, counted on a
    /// helper thread: a network drive must not freeze the window).
    /// The third value: a note says that files are replaced (shown as a warning).
    pub(crate) fn export_preview(&mut self, ctx: &egui::Context, items: &[usize]) -> (String, Vec<String>, bool) {
        let items = self.export_written(items);
        let key = {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            items.hash(&mut h);
            for &i in &items {
                self.entries[i].path.hash(&mut h);
                self.entries[i].settings.monochrome.hash(&mut h);
            }
            serde_json::to_string(&self.export_naming).unwrap_or_default().hash(&mut h);
            format!("{:?}{}", self.export_format, self.export_original).hash(&mut h);
            if self.export_naming_effective().collision == Collision::OverwriteIfChanged {
                (self.export_history.index.version, &self.export_dir, &self.export_names_ui.chosen).hash(&mut h);
            }
            h.finish()
        };
        if key != self.export_names_ui.key {
            let again = self.export_again_of(&items, false);
            let (plan, endings) = self.export_plan(&items, again.as_ref());
            self.export_names_ui.plan = plan;
            self.export_names_ui.endings = endings;
            self.export_names_ui.key = key;
        }
        let collision = self.export_naming_effective().collision;
        let dir = self.export_target_dir();
        let state = &mut self.export_names_ui;
        let first = shown_name(&state.plan, &state.endings, collision, 0);
        let existing_key = {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            key.hash(&mut h);
            dir.hash(&mut h);
            h.finish()
        };
        if existing_key != state.existing_key {
            state.existing_key = existing_key;
            *state.existing.lock().unwrap_or_else(|e| e.into_inner()) = None;
            if let Some(dir) = dir {
                let paths: Vec<PathBuf> = (0..state.plan.items.len().min(5000)).filter_map(|k| shown_name(&state.plan, &state.endings, collision, k)).map(|n| dir.join(n)).collect();
                let (out, ctx) = (state.existing.clone(), ctx.clone());
                sysdirs::thread::background("export-names-existing", move || {
                    let n = paths.iter().filter(|p| sysdirs::vfs::symlink_metadata(p).is_ok()).count();
                    *out.lock().unwrap_or_else(|e| e.into_inner()) = Some((existing_key, n));
                    ctx.request_repaint();
                });
            }
        }
        let existing = state.existing.lock().unwrap_or_else(|e| e.into_inner()).filter(|(k, _)| *k == existing_key).map(|(_, n)| n).unwrap_or(0);
        let count = state.plan.items.len();
        let preview = match first {
            Some(f) => crate::trf!("→ {f} · {n}", f = f, n = crate::dialog::count(count, "Datei", "Dateien")),
            None => crate::tr("→ keine Datei").to_string(),
        };
        let mut notes = Vec::new();
        if state.plan.duplicates > 0 {
            notes.push(crate::trf!("{n} gleiche Namen → bekommen eine Nummer", n = state.plan.duplicates));
        }
        if existing > 0 {
            notes.push(match collision {
                Collision::Number => crate::trf!("{n} gibt es schon → bekommen eine Nummer", n = existing),
                Collision::Overwrite => crate::trf!("{n} gibt es schon → werden ersetzt", n = existing),
                Collision::Skip => crate::trf!("{n} gibt es schon → werden übersprungen", n = existing),
                Collision::OverwriteIfChanged => crate::trf!("{n} gibt es schon → ersetzt, wenn geändert", n = existing),
            });
        }
        (preview, notes, existing > 0 && collision == Collision::Overwrite)
    }

    /// The saved templates (loaded once, again after a change).
    pub(crate) fn export_template_list(&mut self) -> Vec<(PathBuf, Template)> {
        self.export_names_ui.templates.get_or_insert_with(|| templates::load_all(&library::data_dir())).clone()
    }

    /// The current settings as a template named `name` (format, size, name, target, metadata, Foveon, afterwards; not
    /// the scope – that belongs to the moment).
    pub(crate) fn export_current_template(&self, name: &str) -> Template {
        let mut t = Template::new(name, self.export_naming.clone());
        t.original = self.export_original;
        t.file_format = Some(self.export_format);
        t.color_space = Some(self.export_color_space);
        t.limit_size = Some(self.export_limit_size);
        t.size = serde_json::to_value(self.export_size).ok();
        t.resize = Some(self.export_resize.key().to_string());
        t.file_size_limit = Some(self.export_options.file_size_limit);
        t.dir = self.export_dir.as_ref().map(|d| d.to_string_lossy().into_owned());
        t.after = Some(self.export_after.after);
        t.open_with = self.export_after.program.as_ref().map(|p| p.to_string_lossy().into_owned());
        t.metadata = Some(self.export_options.metadata);
        t.gps = Some(self.export_options.gps);
        t.engine = Some(self.export_engine);
        t.sharpen = Some(self.export_sharpen);
        t.watermark = Some(self.export_watermark.spec.clone());
        t
    }

    /// Save the current settings as template `name` (`replace`: an existing one of that name is overwritten); it
    /// becomes the chosen one. Returns false when a template of that name exists and `replace` is off.
    pub(crate) fn export_template_save(&mut self, name: &str, replace: bool) -> bool {
        let dir = library::data_dir();
        if !replace && templates::existing(&dir, name).is_some() {
            return false;
        }
        let t = self.export_current_template(name);
        match templates::save(&dir, &t) {
            Ok(_) => {
                self.export_names_ui.templates = None;
                self.export_names_ui.chosen = Some(t.name.clone());
                self.export_names_ui.message.clear();
            }
            Err(e) => self.export_names_ui.message = crate::trf!("Vorlage nicht gesichert: {e}", e = e),
        }
        true
    }

    /// Put the template file `path` into the trash (never deleted).
    pub(crate) fn export_template_trash(&mut self, path: &std::path::Path, name: &str) {
        match crate::system::trash::delete(path) {
            Ok(()) => {
                self.export_names_ui.templates = None;
                if self.export_names_ui.chosen.as_deref() == Some(name) {
                    self.export_names_ui.chosen = None;
                }
                self.export_names_ui.message.clear();
            }
            Err(e) => self.export_names_ui.message = crate::trf!("Vorlage nicht entfernt: {e}", e = e),
        }
    }

    /// Rename a template: saved under the new name, the old file into the trash.
    pub(crate) fn export_template_rename(&mut self, path: &std::path::Path, t: &Template, name: &str) -> bool {
        let dir = library::data_dir();
        let name = name.trim();
        if name.is_empty() || templates::existing(&dir, name).is_some() {
            return false;
        }
        let mut renamed = t.clone();
        renamed.name = name.to_string();
        match templates::save(&dir, &renamed) {
            Ok(_) => {
                let chosen = self.export_names_ui.chosen.as_deref() == Some(t.name.as_str());
                self.export_template_trash(path, &t.name);
                if chosen {
                    self.export_names_ui.chosen = Some(renamed.name);
                }
                true
            }
            Err(e) => {
                self.export_names_ui.message = crate::trf!("Vorlage nicht gesichert: {e}", e = e);
                true
            }
        }
    }

    /// Which groups of the window differ from template `t` (the gold dot of the summary rows and the list).
    pub(crate) fn export_differs(&self, t: &Template) -> Differs {
        let now = self.export_current_template(&t.name);
        let size_of = |x: &Template| x.output_size();
        Differs {
            format: now.original != t.original || (!t.original && (t.file_format.is_some_and(|f| Some(f) != now.file_format) || t.color_space.is_some_and(|c| Some(c) != now.color_space))),
            size: t.limit_size.is_some_and(|l| Some(l) != now.limit_size)
                || (now.limit_size == Some(true) && size_of(t).is_some_and(|s| Some(s) != size_of(&now)))
                || t.resize.as_ref().is_some_and(|r| Some(r) != now.resize.as_ref())
                || t.sharpen.is_some_and(|x| Some(x) != now.sharpen),
            name: now.naming.pattern != t.naming.pattern || now.naming.start != t.naming.start,
            target: t.dir.as_ref().is_some_and(|d| Some(d) != now.dir.as_ref()) || now.naming.beside != t.naming.beside || now.naming.subfolder != t.naming.subfolder || now.naming.subfolder_text != t.naming.subfolder_text,
            metadata: t.metadata.is_some_and(|m| Some(m) != now.metadata) || t.gps.is_some_and(|g| Some(g) != now.gps),
            watermark: match &t.watermark {
                Some(w) => Some(w) != now.watermark.as_ref(),
                None => now.watermark.as_ref().is_some_and(|w| w.on),
            },
            foveon: t.engine.is_some_and(|e| Some(e) != now.engine),
            after: t.after.is_some_and(|a| Some(a) != now.after),
            collision: now.naming.collision != t.naming.collision,
        }
    }

    pub(crate) fn export_apply_template(&mut self, t: &Template) {
        // the template's folder: taken when reachable, otherwise the current target stays and the message says so
        // (a template without a folder keeps the current one)
        let mut folder_note = None;
        if let Some(d) = t.dir.as_deref().filter(|d| !d.is_empty()).map(PathBuf::from) {
            match templates::folder_reachable(&d) {
                Ok(()) => self.set_export_dir(d),
                Err(why) => {
                    let current = self.export_dir.as_ref().map(|c| sysdirs::display_path(c)).unwrap_or_else(|| crate::tr("– noch kein Ordner –").into());
                    folder_note = Some(crate::trf!("Ordner der Vorlage {why}: {a} – Ziel bleibt {b}", why = crate::tr(why), a = sysdirs::display_path(&d), b = current));
                }
            }
        }
        self.export_naming = t.naming.clone();
        if let Ok(v) = serde_json::to_value(&self.export_naming) {
            library::settings::set("exportNaming", v);
        }
        // what happens afterwards (templates before 1.9.3 have none: the current choice stays)
        if t.after.is_some() || t.open_with.is_some() {
            if let Some(after) = t.after {
                self.export_after.after = after;
            }
            if let Some(p) = t.open_with.as_deref().filter(|p| !p.is_empty()) {
                self.export_after.program = Some(PathBuf::from(p));
            }
            self.export_after.store();
        }
        self.export_original = t.original;
        if let Some(f) = t.file_format {
            self.export_format = f;
        }
        if let Some(c) = t.color_space {
            self.export_color_space = c;
            if let Ok(v) = serde_json::to_value(c) {
                library::settings::set("exportColorSpace", v);
            }
        }
        if let Some(l) = t.limit_size {
            self.export_limit_size = l;
            library::settings::set("exportLimitSize", serde_json::Value::Bool(l));
            // a template names its size: the doubling (not part of templates) gives way
            if self.export_upscale {
                self.export_upscale = false;
                library::settings::set("exportUpscale", serde_json::Value::Bool(false));
            }
        }
        if let Some(s) = t.output_size() {
            self.export_size = s;
            if let Ok(v) = serde_json::to_value(s) {
                library::settings::set("exportSize", v);
            }
        }
        if let Some(f) = t.resize_filter() {
            self.export_resize = f;
            library::settings::set("exportResize", serde_json::Value::String(f.key().into()));
        }
        // "Limit file size": a template of 1.8 (without the field) switches it off, the amount stays
        let limit = t.file_size_limit.unwrap_or(develop::size_fit::SizeLimit { on: false, ..self.export_options.file_size_limit });
        if limit != self.export_options.file_size_limit {
            self.export_options.file_size_limit = limit;
            if let Ok(v) = serde_json::to_value(&self.export_options) {
                library::settings::set("exportOptions", v);
            }
        }
        // metadata, GPS, Foveon, sharpening (templates before 1.9.4 have none: the current choice stays)
        let options_before = self.export_options.clone();
        if let Some(m) = t.metadata {
            self.export_options.metadata = m;
        }
        if let Some(g) = t.gps {
            self.export_options.gps = g;
        }
        if self.export_options != options_before {
            if let Ok(v) = serde_json::to_value(&self.export_options) {
                library::settings::set("exportOptions", v);
            }
        }
        if let Some(e) = t.engine {
            self.export_engine = e;
        }
        if let Some(x) = t.sharpen {
            self.export_sharpen = x;
            if let Ok(v) = serde_json::to_value(x) {
                library::settings::set("exportSharpen", v);
            }
        }
        // the watermark: a template of an earlier version has none (off)
        let mark = match &t.watermark {
            Some(w) => w.clone(),
            None => watermark::Spec { on: false, ..self.export_watermark.spec.clone() },
        };
        self.export_watermark.set(mark);
        self.export_watermark.chosen = None;
        self.export_names_ui.chosen = Some(t.name.clone());
        self.export_names_ui.message = folder_note.unwrap_or_default();
    }
}
