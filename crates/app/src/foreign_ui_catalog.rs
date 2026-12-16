//! The window "Capture-One-Katalog übernehmen" (scenario C of `docs/feature-ideen/umgesetzt/fremdbestand-uebernehmen.html`), opened
//! from the import window's source switch. One flow like the Lightroom import:
//! 1. choose the catalog (system dialog on a helper thread, `file_dialog.rs`),
//! 2. scan in the background (the reader copies the catalog to a snapshot and refuses one being written), cancellable,
//!    with a compact summary,
//! 3. every decision on one page: label mapping (`foreign_ui_mapping.rs`), managed originals, moved folders, albums,
//!    keywords, title and caption, variants as virtual copies,
//! 4. the takeover in the background (`foreign_ui_jobs.rs`, activity list with pause and cancel), the result in one
//!    line with "Details".
//!
//! No ⌘Z for the takeover (running it again reconciles); develop settings are not taken over.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui;
use foreign_catalog::{ForeignScan, ReadOptions, SourceKind, Storage};
use library::foreign_import::{Managed, Plan};
use library::foreign_label_map::Program;
use library::foreign_questions::Choice;

use crate::dialog;
use crate::foreign_ui_mapping::{self as mapping, Edit};
use crate::foreign_ui_model::{self as model, Target};
use crate::lr;

/// What the scan found (beyond the reader's summary).
#[derive(Clone)]
pub struct Found {
    pub name: String,
    pub scan: ForeignScan,
    pub counts: Vec<model::Count>,
    pub saved: HashMap<String, Choice>,
    /// photos the library has already (same origin or same file)
    pub present: usize,
    /// managed originals that are reachable (without virtual copies, which share their file; `scan.managed` counts
    /// those too)
    pub managed: usize,
    /// bytes of the managed originals
    pub managed_bytes: u64,
    /// suggested moves for originals not at their old place
    pub moves: Vec<library::foreign_place::Move>,
    pub offline: usize,
    pub with_titles: usize,
}

#[derive(Clone, Default)]
enum Scan {
    #[default]
    None,
    Running,
    Done(Box<Found>),
    Failed(String),
}

/// What happens to originals inside the catalog.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ManagedChoice {
    Copy,
    InPlace,
    Skip,
}

/// The window's state (owned by the library view).
pub struct Window {
    path: Option<PathBuf>,
    scan: Arc<Mutex<Scan>>,
    cancel: Arc<AtomicBool>,
    answers: HashMap<String, Target>,
    expanded: bool,
    managed: ManagedChoice,
    target: Option<PathBuf>,
    use_moves: bool,
    collections: bool,
    keywords: bool,
    titles: bool,
    variants: bool,
    /// the takeover was started from this window
    started: bool,
    scan_done_at: Option<sysdirs::clock::Instant>,
    started_at: Option<sysdirs::clock::Instant>,
    test_paused: bool,
}

impl Window {
    /// A new window; `target`: the import's main folder (where managed originals are copied).
    pub fn new(target: Option<PathBuf>) -> Window {
        let mut w = Window {
            path: None,
            scan: Arc::default(),
            cancel: Arc::default(),
            answers: HashMap::new(),
            expanded: crate::foreign_ui_test::has("table"),
            managed: ManagedChoice::Copy,
            target,
            use_moves: true,
            collections: true,
            keywords: true,
            titles: true,
            variants: true,
            started: false,
            scan_done_at: None,
            started_at: None,
            test_paused: false,
        };
        // a takeover still running (window closed meanwhile): show it
        if crate::foreign_ui_jobs::takeover_progress().is_some() || crate::foreign_ui_jobs::take_unshown_report().is_some() {
            w.started = true;
        }
        if let Some(p) = crate::foreign_ui_test::values("catalog").into_iter().next() {
            w.choose(PathBuf::from(p));
        }
        for a in crate::foreign_ui_test::values("answer") {
            if let Some((v, t)) = a.split_once(':') {
                let t = match t {
                    "k" => Target::Keyword,
                    "m" => Target::RememberOnly,
                    "i" => Target::Ignore,
                    n => Target::Label(n.parse().unwrap_or(0)),
                };
                w.answers.insert(v.to_string(), t);
            }
        }
        w
    }

    /// Take this catalog and scan it in the background.
    fn choose(&mut self, path: PathBuf) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        self.path = Some(path.clone());
        self.answers.clear();
        self.scan_done_at = None;
        crate::foreign_ui_jobs::clear_takeover();
        self.started = false;
        *self.scan.lock().unwrap_or_else(|e| e.into_inner()) = Scan::Running;
        let (slot, cancel) = (self.scan.clone(), self.cancel.clone());
        sysdirs::thread::background("foreign-scan", move || {
            pools::platform::set_priority(pools::platform::Priority::Utility);
            let r = scan(&path, &cancel);
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = match r {
                Ok(f) => Scan::Done(Box::new(f)),
                Err(e) => Scan::Failed(e),
            };
        });
    }

    fn rows(&self, f: &Found) -> Vec<model::Row> {
        let names = crate::label_names_ui::names();
        let answers = &self.answers;
        model::rows(Program::CaptureOne, &f.counts, |v| match answers.get(v) {
            Some(t) => t.choice(),
            None => f.saved.get(v).copied(),
        }, &names)
    }
}

/// One line for a reader error, without paths.
pub fn error_line(e: &foreign_catalog::Error) -> String {
    use foreign_catalog::Error as E;
    match e {
        E::CatalogBusy { .. } => crate::tr("Capture One schreibt gerade. Bitte Capture One beenden.").to_string(),
        E::ChangedWhileReading { .. } => crate::tr("Der Katalog hat sich beim Lesen geändert. Bitte Capture One beenden und erneut versuchen.").to_string(),
        E::NotRecognized { .. } => crate::tr("Das ist kein Capture-One-Katalog.").to_string(),
        E::MissingSchema { .. } => crate::tr("Diese Capture-One-Version kennt graineo noch nicht.").to_string(),
        E::TooLarge { .. } | E::Malformed { .. } | E::Sqlite(_) => crate::tr("Der Katalog lässt sich nicht lesen.").to_string(),
        E::Io { .. } => crate::tr("Der Katalog ist nicht erreichbar.").to_string(),
    }
}

/// Read the catalog and compare it with the library (reads only).
fn scan(path: &Path, cancel: &AtomicBool) -> Result<Found, String> {
    let source = foreign_catalog::read(path, SourceKind::CaptureOneCatalog, &ReadOptions { all_variants: true, ..ReadOptions::default() }).map_err(|e| {
        crate::log(&format!("capture one scan: {e}"));
        error_line(&e)
    })?;
    if cancel.load(Ordering::Relaxed) {
        return Err(String::new());
    }
    let s = ForeignScan::of(&source);
    let db = library::db::Db::read_only(&library::db_path()).map_err(|e| e.to_string())?;
    let catalog_id = source.source.catalog_id.clone().unwrap_or_default();
    let mut paths = library::foreign_place::Paths::new(&db);
    let mut present = 0;
    let mut managed = 0;
    let mut managed_bytes = 0;
    let mut missing = Vec::new();
    let mut with_titles = 0;
    for p in source.photos.iter().filter(|p| !p.is_virtual_copy && p.variant_index.unwrap_or(0) == 0) {
        if cancel.load(Ordering::Relaxed) {
            return Err(String::new());
        }
        if library::foreign_place::known(&db, &mut paths, Program::CaptureOne, &catalog_id, &p.source_key, &p.path).ok().flatten().is_some() {
            present += 1;
        }
        if p.storage == Storage::Managed && p.online {
            managed += 1;
            managed_bytes += sysdirs::vfs::metadata(&p.path).map(|m| m.len()).unwrap_or(0);
        }
        if !p.online {
            missing.push(p.path.clone());
        }
        with_titles += usize::from(p.title.is_some() || p.caption.is_some());
    }
    // folders that moved: looked for below the library's root folders
    let roots: Vec<PathBuf> = {
        let mut st = db.conn.prepare("SELECT path FROM root_folder").map_err(|e| e.to_string())?;
        let v = st.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?.flatten().map(PathBuf::from).collect();
        v
    };
    let moves = if missing.is_empty() { Vec::new() } else { library::foreign_place::suggest_moves(&missing, &roots) };
    let mut saved = HashMap::new();
    let counts = model::scan_counts(&s);
    for (v, _) in &counts {
        if let Ok(Some(c)) = library::foreign_questions::saved(&db.conn, Program::CaptureOne, v) {
            saved.insert(v.clone(), c);
        }
    }
    let name = path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    Ok(Found { name, offline: missing.len(), scan: s, counts, saved, present, managed, managed_bytes, moves, with_titles })
}

/// "18 392 Fotos übernehmen": photos the takeover reaches (those not found and, when chosen, skipped managed
/// originals are left out).
fn reach(f: &Found, w: &Window) -> usize {
    let originals = f.scan.photos - f.scan.virtual_copies;
    let found_again: usize = if w.use_moves { f.moves.iter().map(|m| m.found).sum() } else { 0 };
    let not_found = f.offline.saturating_sub(found_again);
    // copying without a destination leaves the managed originals out (the row says so)
    let skipped = if w.managed == ManagedChoice::Skip || (w.managed == ManagedChoice::Copy && w.target.is_none()) { f.managed } else { 0 };
    originals.saturating_sub(not_found + skipped)
}

impl crate::library_ui::LibraryView {
    /// Open the window (the import window's source "Capture-One-Katalog").
    pub fn foreign_catalog_open(&mut self) {
        if self.foreign_catalog.is_none() {
            self.foreign_catalog = Some(Window::new(self.import_main_folder()));
        }
    }

    /// The window, when open.
    pub(crate) fn foreign_catalog_dialog(&mut self, ctx: &egui::Context) {
        if self.foreign_catalog.is_none() && !crate::foreign_ui_test::values("catalog").is_empty() && !TEST_OPENED.swap(true, Ordering::Relaxed) {
            self.foreign_catalog_open();
        }
        let Some(w) = self.foreign_catalog.as_mut() else { return };
        if let Some(p) = crate::file_dialog::fetch_one("c1-catalog") {
            w.choose(p);
        }
        if let Some(d) = crate::file_dialog::fetch_one("c1-managed-target") {
            w.target = Some(d);
        }
        let scan = w.scan.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let running = crate::foreign_ui_jobs::takeover_progress();
        let report = if w.started { crate::foreign_ui_jobs::takeover_report() } else { None };
        if report.is_some() {
            crate::foreign_ui_jobs::mark_shown();
        }
        if matches!(scan, Scan::Running) || running.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        let now = sysdirs::clock::Instant::now();
        if matches!(scan, Scan::Done(_)) && w.scan_done_at.is_none() {
            w.scan_done_at = Some(now);
        }
        let mut choose = false;
        let mut choose_target = false;
        let mut edits = Vec::new();
        let found = match &scan {
            Scan::Done(f) => Some(f.clone()),
            _ => None,
        };
        let rows = found.as_ref().map(|f| w.rows(f)).unwrap_or_default();
        let width = dialog::fit_width(ctx, 600.0);
        let primary: Option<String> = match (&scan, running, &report) {
            (_, Some(_), _) | (_, _, Some(_)) => None,
            (Scan::None, ..) | (Scan::Failed(_), ..) => Some(crate::tr("Katalog wählen …").to_string()),
            (Scan::Running, ..) => None,
            (Scan::Done(f), ..) => Some(crate::trf!("{a} übernehmen", a = dialog::count(reach(f, w), "Foto", "Fotos"))),
        };
        let cancel = if running.is_some() {
            crate::tr("Im Hintergrund fortsetzen")
        } else if matches!(scan, Scan::Running) {
            crate::tr("Abbrechen")
        } else if report.is_some() {
            crate::tr("Schließen")
        } else {
            crate::tr("Abbrechen")
        };
        let answer = dialog::show_closing(
            ctx,
            "capture-one",
            crate::tr("Capture-One-Katalog übernehmen"),
            width,
            |ui| {
                dialog::text(ui, crate::tr("graineo liest den Katalog nur."));
                ui.add_space(4.0);
                // ── catalog
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(crate::tr("Katalog")).color(lr::TEXT_DIM()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if w.path.is_some() && running.is_none() && report.is_none() && lr::secondary_button(ui, None, "Ändern …").clicked() {
                            choose = true;
                        }
                        let shown = w.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string());
                        lr::value_field(ui, shown.as_deref(), crate::tr("Noch nichts gewählt"));
                    });
                });
                ui.add_space(6.0);
                if let Some((d, n, paused)) = running {
                    let f = if n > 0 { Some(d as f32 / n as f32) } else { None };
                    let t = if paused { crate::tr("Angehalten").to_string() } else { crate::trf!("{d} von {n}", d = dialog::number(d), n = dialog::number(n)) };
                    dialog::progress(ui, f, &t);
                    dialog::hint(ui, crate::tr("Läuft im Hintergrund weiter; Anhalten und Abbrechen in der Aktivitätsliste."));
                    return;
                }
                if let Some(r) = &report {
                    match r {
                        Ok(r) => {
                            let verdict = if r.cancelled || r.photos.not_found > 0 || r.conflict_count > 0 || r.open_labels > 0 { dialog::Verdict::Yellow } else { dialog::Verdict::Green };
                            dialog::outcome(ui, verdict, &model::result_line(r), &[]);
                            egui::CollapsingHeader::new(egui::RichText::new(crate::tr("Details")).small().color(lr::TEXT_DIM()))
                                .id_salt("c1-details")
                                .default_open(crate::foreign_ui_test::has("details"))
                                .show(ui, |ui| {
                                    for l in model::detail_lines(r) {
                                        ui.add(egui::Label::new(egui::RichText::new(l).small().color(lr::TEXT_DIM())).wrap());
                                    }
                                });
                            if r.open_labels > 0 {
                                dialog::hint(ui, crate::tr("Offene Farben lassen sich jederzeit zuordnen: Einstellungen → Bibliothek → Fremdbestand."));
                            }
                        }
                        Err(e) => dialog::outcome(ui, dialog::Verdict::Red, &crate::trf!("Übernahme fehlgeschlagen: {e}", e = e), &[]),
                    }
                    return;
                }
                match &scan {
                    Scan::None => dialog::hint(ui, crate::tr("Katalogdatei (.cocatalog) – Capture One vorher beenden")),
                    Scan::Running => dialog::pending(ui, crate::tr("Liest den Katalog …")),
                    Scan::Failed(e) if !e.is_empty() => dialog::outcome(ui, dialog::Verdict::Red, e, &[]),
                    Scan::Failed(_) => {}
                    Scan::Done(f) => decisions(ui, w, f, &rows, &mut edits, &mut choose_target),
                }
            },
            dialog::Buttons { cancel, primary: primary.as_deref().map(|p| (p, dialog::Style::Normal, true)), enter: dialog::Enter::Auto },
            if running.is_some() { dialog::Closing::EscOnly } else { dialog::Closing::Anywhere },
        );
        for e in edits {
            match e {
                Edit::Set { native, target } => {
                    w.answers.insert(native, target);
                }
                Edit::Reset => {
                    if let Some(f) = &found {
                        for v in f.saved.keys() {
                            w.answers.insert(v.clone(), Target::Open);
                        }
                    }
                    w.answers.retain(|_, t| *t == Target::Open);
                }
                Edit::Rename(names) => {
                    let mut n = crate::label_names_ui::names();
                    for (i, name) in names.iter().enumerate().filter(|(_, n)| !n.is_empty()) {
                        n.set_custom(i as u8 + 1, name, crate::label_names_ui::word);
                    }
                    crate::label_names_ui::save_names(n);
                }
            }
        }
        if choose_target {
            crate::file_dialog::folder(ctx, "c1-managed-target", |d| d.set_title(crate::tr("Ziel für die Originale aus dem Katalog")));
        }
        // test aid: the main button after the scan, pause in the activity list
        let test_go = found.is_some() && running.is_none() && report.is_none() && crate::foreign_ui_test::seconds("go").is_some_and(|s| w.scan_done_at.is_some_and(|t| t.elapsed().as_secs_f64() >= s)) && !w.started;
        if let (Some(s), Some(t)) = (crate::foreign_ui_test::seconds("pause"), w.started_at) {
            if !w.test_paused && t.elapsed().as_secs_f64() >= s {
                w.test_paused = true;
                crate::foreign_ui_jobs::pause_takeover(true);
            }
        }
        match answer {
            dialog::Answer::Cancel => {
                w.cancel.store(true, Ordering::Relaxed);
                self.foreign_catalog = None;
            }
            dialog::Answer::Primary if found.is_none() => choose = true,
            dialog::Answer::Primary => go(w, found.as_deref()),
            dialog::Answer::Open if test_go => go(w, found.as_deref()),
            dialog::Answer::Open => {}
        }
        if choose {
            crate::file_dialog::file(ctx, "c1-catalog", |d| d.set_title(crate::tr("Capture-One-Katalog wählen")).add_filter(crate::tr("Capture-One-Katalog"), &["cocatalog", "cocatalogdb"]));
        }
    }

    /// Where managed originals go: the import's remembered main folder, else the largest root folder.
    fn import_main_folder(&self) -> Option<PathBuf> {
        library::settings::value("importDest").as_str().filter(|p| !p.is_empty()).map(PathBuf::from).filter(|p| crate::path_check::folder_exists(p)).or_else(|| self.largest_root())
    }
}

static TEST_OPENED: AtomicBool = AtomicBool::new(false);

/// Start the takeover with the window's choices.
fn go(w: &mut Window, found: Option<&Found>) {
    let (Some(path), Some(f)) = (w.path.clone(), found) else { return };
    let managed = match (w.managed, &w.target) {
        (ManagedChoice::Copy, Some(t)) => Managed::Copy { target: t.clone() },
        (ManagedChoice::Copy, None) | (ManagedChoice::Skip, _) => Managed::Skip,
        (ManagedChoice::InPlace, _) => Managed::InPlace,
    };
    let mut plan = Plan::new(path, SourceKind::CaptureOneCatalog, managed);
    plan.variants_as_copies = w.variants;
    plan.collections = w.collections;
    plan.keywords = w.keywords;
    plan.titles = w.titles;
    if w.use_moves {
        plan.moves = f.moves.clone();
    }
    let answers: Vec<(Program, String, Option<Choice>)> = w.answers.iter().map(|(v, t)| (Program::CaptureOne, v.clone(), t.choice())).collect();
    if crate::foreign_ui_jobs::start_takeover(plan, f.name.clone(), answers) {
        w.started = true;
        w.started_at = Some(sysdirs::clock::Instant::now());
    }
}

/// A row of the decisions: head on the left, the rest beside it.
fn line(ui: &mut egui::Ui, head: &str, body: impl FnOnce(&mut egui::Ui)) {
    lr::split_row(ui, 26.0, 110.0, |ui| {
        ui.allocate_ui_with_layout(egui::vec2(110.0, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(110.0);
            // the heads share their keys with counted words ("Fotos" → "photos"): capitalised for the head
            let t = crate::tr(head);
            let mut c = t.chars();
            let t = c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default();
            ui.label(egui::RichText::new(t).color(lr::TEXT_DIM()));
        });
    }, body);
}

/// The summary of the scan and every decision, on one page.
fn decisions(ui: &mut egui::Ui, w: &mut Window, f: &Found, rows: &[model::Row], edits: &mut Vec<Edit>, choose_target: &mut bool) {
    // ── summary
    for (head, text) in model::scan_lines(&f.scan) {
        line(ui, head, |ui| {
            ui.add(egui::Label::new(egui::RichText::new(text).color(lr::TEXT())).truncate());
        });
    }
    if f.present > 0 {
        line(ui, "Schon da", |ui| {
            let r = ui.add(egui::Label::new(egui::RichText::new(crate::trf!("{a} schon in der Bibliothek: werden abgeglichen, nicht doppelt angelegt", a = dialog::count(f.present, "Foto", "Fotos"))).color(lr::TEXT())).truncate());
            lr::hover_tip(ui, &r, "Vorhandene graineo-Werte bleiben, Leeres wird gefüllt. Bei jeder Wiederholung gilt die Abgleichregel wie bei Lightroom.");
        });
    }
    lr_separator(ui);
    // ── labels
    if !rows.is_empty() {
        edits.extend(mapping::show(ui, "c1", rows, f.scan.without_label, &mut w.expanded, true, &|_| Vec::new()));
        lr_separator(ui);
    }
    // ── managed originals
    if f.managed > 0 {
        line(ui, "Verwaltet", |ui| {
            ui.label(egui::RichText::new(crate::trf!("{a} im Katalog · {b}", a = dialog::count(f.managed, "Original", "Originale"), b = dialog::size(f.managed_bytes))).color(lr::TEXT()));
        });
        line(ui, "", |ui| {
            lr::segmented(ui, &mut w.managed, &[(ManagedChoice::Copy, "Geprüft kopieren"), (ManagedChoice::InPlace, "Im Katalog lassen"), (ManagedChoice::Skip, "Auslassen")]);
        });
        if w.managed == ManagedChoice::Copy {
            line(ui, "", |ui| {
                let shown = w.target.as_ref().and_then(|t| t.file_name()).map(|n| n.to_string_lossy().to_string());
                let r = ui.allocate_ui(egui::vec2(220.0, 24.0), |ui| lr::value_field(ui, shown.as_deref(), crate::tr("Kein Ziel"))).inner;
                if let Some(t) = &w.target {
                    lr::hover_tip(ui, &r, &t.display().to_string());
                }
                if lr::secondary_button(ui, None, if w.target.is_some() { "Ändern …" } else { "Ziel wählen …" }).clicked() {
                    *choose_target = true;
                }
                if let Some(free) = w.target.as_deref().and_then(library::platform::free_bytes) {
                    let colour = if free < f.managed_bytes { lr::STATE_WARN() } else { lr::TEXT_DIM() };
                    ui.label(egui::RichText::new(crate::trf!("frei {a}", a = dialog::size(free))).small().color(colour));
                }
            });
        }
    }
    // ── moved folders
    if f.offline > 0 {
        let found_again: usize = f.moves.iter().map(|m| m.found).sum();
        line(ui, "Dateiorte", |ui| {
            let t = crate::trf!("{a} nicht am alten Ort · {b} wiedergefunden", a = dialog::number(f.offline), b = dialog::number(found_again));
            ui.add(egui::Label::new(egui::RichText::new(t).color(lr::TEXT())).truncate());
        });
        if found_again > 0 {
            line(ui, "", |ui| {
                lr::switch_text(ui, &mut w.use_moves, crate::tr("Verschobene Ordner verwenden"));
            });
        }
        let rest = f.offline - if w.use_moves { found_again } else { 0 };
        if rest > 0 {
            line(ui, "", |ui| {
                ui.label(egui::RichText::new(crate::trf!("{a} nicht gefunden: im Bericht, nicht aufgenommen", a = dialog::number(rest))).small().color(lr::TEXT_DIM()));
            });
        }
    }
    // ── what comes along
    line(ui, "Übernehmen", |ui| {
        ui.vertical(|ui| {
            if f.scan.albums > 0 {
                lr::switch_text(ui, &mut w.collections, &crate::trf!("{a} als Sammlungen (Satz „Capture One“)", a = dialog::count(f.scan.albums, "Album", "Alben")));
            }
            if f.scan.keywords > 0 {
                lr::switch_text(ui, &mut w.keywords, crate::tr("Stichwörter"));
            }
            if f.with_titles > 0 {
                let r = lr::switch_text(ui, &mut w.titles, crate::tr("Titel und Beschreibung"));
                lr::hover_tip(ui, &r, "Nur wo das Foto in graineo noch keinen hat; bei Wiederholung gilt die Abgleichregel");
            }
            let variants = f.scan.virtual_copies;
            if variants > 0 {
                lr::switch_text(ui, &mut w.variants, &crate::trf!("{a} als virtuelle Kopien", a = dialog::count(variants, "Variante", "Varianten")));
            }
        });
    });
    dialog::hint(ui, crate::tr("Bearbeitungen werden nicht übernommen; deine Fassungen in Capture One bleiben unberührt. Kein Rückgängig – eine Wiederholung gleicht ab."));
}

fn lr_separator(ui: &mut egui::Ui) {
    ui.add_space(4.0);
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 5.0), egui::Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, egui::Stroke::new(1.0, lr::RULE()));
    ui.add_space(2.0);
}
