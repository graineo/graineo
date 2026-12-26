//! The import service ([`library::import_service`]) in the app. The service owns the queue, the runs and the journals;
//! this module only shows them and passes the user's clicks on:
//!
//! - the status in the title bar and the activity list (pause, resume, cancel with a question, remove from the queue,
//!   go on after a crash, discard),
//! - the result as a message in the title bar (green/yellow/red) that stays until it is clicked – also over a restart
//!   (setting `importResults`); the result window only on that click (E3),
//! - previews and a throttled reload of the library while batches come in, the develop preset at the end,
//! - the question when quitting during an import and the system notice when graineo is not in front (E4).
//!
//! The service is started once per run of the app; test runs (`GRAINEO_DATA_DIR`) load the open journals only with
//! `GRAINEO_IMPORT_RESUME` (screenshots of other views stay without an import).

use std::collections::HashMap;
use std::time::Duration;
use sysdirs::clock::Instant;

use super::*;
use library::import_service::{self as svc, Event, Halt, OrderView, Service, Status as St, Wait};

/// The reload of the library while orders run comes at most this often (the end reloads at once).
const RELOAD_EVERY: Duration = Duration::from_secs(15);
/// Above this many photos only the small previews go first; the large ones wait in the quiet background (G14).
const BIG_ORDER: usize = 2000;

/// A finished order the user has not looked at yet.
#[derive(Clone)]
pub(super) struct Note {
    id: String,
    line: String,
    time: String,
    source: String,
    finished: Finished,
}

/// Where the results not looked at yet are kept over a restart (settings key).
const NOTES_KEY: &str = "importResults";

fn verdict_key(v: dialog::Verdict) -> &'static str {
    match v {
        dialog::Verdict::Green => "green",
        dialog::Verdict::Yellow => "yellow",
        dialog::Verdict::Red => "red",
    }
}

impl Note {
    fn to_json(&self) -> serde_json::Value {
        let f = &self.finished;
        serde_json::json!({
            "id": self.id, "line": self.line, "time": self.time, "source": self.source, "verdict": verdict_key(f.verdict), "summary": f.summary, "rows": f.rows,
            "details": f.details, "card": f.card, "twins": f.twins, "twins_new": f.twins_new,
        })
    }

    fn from_json(v: &serde_json::Value) -> Option<Note> {
        let strings = |k: &str| v[k].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default();
        let verdict = match v["verdict"].as_str()? {
            "red" => dialog::Verdict::Red,
            "yellow" => dialog::Verdict::Yellow,
            _ => dialog::Verdict::Green,
        };
        let finished = Finished {
            photos: 0,
            verdict,
            summary: v["summary"].as_str()?.to_string(),
            rows: strings("rows"),
            details: strings("details"),
            card: v["card"].as_str().map(PathBuf::from),
            ejected: None,
            twins: v["twins"].as_array().map(|a| a.iter().filter_map(|x| x.as_i64()).collect()).unwrap_or_default(),
            twins_new: v["twins_new"].as_u64().unwrap_or(0) as usize,
        };
        Some(Note { id: v["id"].as_str()?.to_string(), line: v["line"].as_str()?.to_string(), time: v["time"].as_str().unwrap_or("").to_string(), source: v["source"].as_str().unwrap_or("").to_string(), finished })
    }
}

/// The results not looked at yet from the last run of the app.
fn load_notes() -> Vec<Note> {
    library::settings::value(NOTES_KEY).as_array().map(|a| a.iter().filter_map(Note::from_json).collect()).unwrap_or_default()
}

/// A question asked before a click takes effect.
#[derive(Clone)]
enum Ask {
    Cancel(String),
    Dismiss(String),
}

/// State of the import service in the app (owned by [`LibraryView`]).
#[derive(Default)]
pub(crate) struct ImportStatus {
    service: Option<Service>,
    snapshot: svc::Snapshot,
    /// per order: staged thumbnails of the window (source → JPEG of the small level), taken when queued (G8)
    staged: HashMap<String, HashMap<PathBuf, PathBuf>>,
    /// photos of batches waiting for the next reload (copy, original), and their orders
    waiting: Vec<(String, PathBuf, PathBuf)>,
    reloaded: Option<Instant>,
    notes: Vec<Note>,
    /// Completed results available for this session's activity history.
    session_results: Vec<Note>,
    /// the result window (clicked in the title bar)
    shown: Option<Note>,
    ask: Option<Ask>,
    /// develop presets applied in the background after an order: (order, name, redevelop list) when done
    presets: Arc<Mutex<Vec<(String, String, Vec<(i64, i64, PathBuf, develop::Settings)>)>>>,
    /// test aid `GRAINEO_IMPORT_LIST_TEST`: steps already done
    test_done: Vec<String>,
    started_at: Option<Instant>,
}

impl ImportStatus {
    fn service(&self) -> Option<&Service> {
        self.service.as_ref()
    }

    /// Keep the results not looked at yet over a restart (E3).
    fn save_notes(&self) {
        library::settings::set(NOTES_KEY, serde_json::Value::Array(self.notes.iter().map(Note::to_json).collect()));
    }

    /// The order working or waiting now, else the first halted one (the ring of the import symbol).
    pub(super) fn current(&self) -> Option<&OrderView> {
        self.snapshot.current()
    }

    /// The order of the window (`id`) as it is now.
    pub(super) fn view(&self, id: &str) -> Option<&OrderView> {
        self.snapshot.orders.iter().find(|o| o.id == id)
    }

    /// Another order works or waits (the window queues behind it: "Startet nach dem laufenden Import").
    pub(super) fn busy(&self) -> bool {
        self.snapshot.orders.iter().any(|o| matches!(o.status, St::Running | St::Waiting(_) | St::Queued | St::Halted(_)))
    }
}

/// Keep the staged thumbnails of an order beyond the window (the window clears its staging folder when it opens next):
/// hard links in a folder of the order.
fn keep_staged(id: &str, candidates: &[Candidate]) -> HashMap<PathBuf, PathBuf> {
    let dir = thumbs::staging_folder().join(format!("order-{id}"));
    let mut out = HashMap::new();
    for k in candidates {
        let Some(p) = thumbs::staged(&k.path) else { continue };
        let _ = sysdirs::vfs::create_dir_all(&dir);
        let to = dir.join(p.file_name().unwrap_or_default());
        if sysdirs::vfs::hard_link(&p, &to).is_ok() || sysdirs::vfs::copy(&p, &to).is_ok() {
            out.insert(k.path.clone(), to);
        }
    }
    out
}

/// Staged thumbnails of orders that ended long ago (own cache files).
fn tidy_staged() {
    for e in sysdirs::vfs::read_dir(thumbs::staging_folder()).into_iter().flatten().flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d > Duration::from_secs(24 * 3600));
        if old && e.file_name().to_string_lossy().starts_with("order-") {
            let _ = sysdirs::vfs::remove_dir_all(e.path());
        }
    }
}

/// Test aids of the service, only with `GRAINEO_DATA_DIR` (see AGENTS.md).
fn hooks() -> svc::Hooks {
    let mut h = svc::Hooks::default();
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return h;
    }
    let var = |k: &str| engine::env::var(k).ok();
    h.slow_ms = var("GRAINEO_IMPORT_SLOW_MS").and_then(|v| v.parse().ok()).unwrap_or(0);
    h.full_after = var("GRAINEO_IMPORT_FULL_AFTER").and_then(|v| v.parse().ok());
    h.crash = var("GRAINEO_IMPORT_CRASH").and_then(|v| v.split_once('@').and_then(|(p, n)| Some((p.to_string(), n.parse().ok()?))));
    h.source_gone = var("GRAINEO_IMPORT_SOURCE_GONE").and_then(|v| {
        let (spec, swap) = match v.split_once(';') {
            Some((a, b)) => (a.to_string(), b == "swap"),
            None => (v.clone(), false),
        };
        let (n, s) = spec.split_once('@')?;
        Some((n.parse().ok()?, s.parse().ok()?, swap))
    });
    h
}

impl LibraryView {
    /// Every frame: start the service once, take its events, reload while batches come in, the result window and the
    /// questions.
    pub(crate) fn import_service_frame(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        // the import enters photos into the catalogue: without it (browser) there is no service
        if !library::db::CATALOG {
            return;
        }
        if self.import_status.service.is_none() && library::backup_view::active().is_none() {
            let test = engine::env::var_os("GRAINEO_DATA_DIR").is_some();
            let c2 = ctx.clone();
            let system = |d: &[PathBuf]| crate::delete::to_trash_files(d);
            let dispose: svc::Dispose = Arc::new(move |files: &[PathBuf], root: Option<&Path>| ci::dispose_originals(files, root, &library::network_trash::is_network, &system));
            // test aid (only with GRAINEO_DATA_DIR): GRAINEO_IMPORT_FAIL=<text> lets entering into the library fail
            let fail = test.then(|| engine::env::var("GRAINEO_IMPORT_FAIL").ok()).flatten();
            let open: Arc<dyn Fn() -> Result<Db, String> + Send + Sync> = Arc::new(move || match &fail {
                Some(x) => Err(x.clone()),
                None => Db::standard().map_err(|e| e.to_string()),
            });
            let dir = if test && engine::env::var_os("GRAINEO_IMPORT_RESUME").is_none() {
                // a fresh folder per test run: journals of earlier test runs are not taken up
                library::import_journal::folder().join(format!("test-{}", sysdirs::process::id()))
            } else {
                library::import_journal::folder()
            };
            let mut cfg = svc::Config::new(dir, open, dispose, Arc::new(move || c2.request_repaint()));
            cfg.hooks = hooks();
            self.import_status.service = Some(Service::start(cfg));
            self.import_status.started_at = Some(Instant::now());
            // results not looked at before the last quit (test runs only with GRAINEO_IMPORT_RESUME, like the journals)
            if !test || engine::env::var_os("GRAINEO_IMPORT_RESUME").is_some() {
                self.import_status.notes = load_notes();
                self.import_status.session_results = library::settings::value("importHistory").as_array().map(|a| a.iter().filter_map(Note::from_json).collect()).unwrap_or_default();
            }
            sysdirs::thread::Builder::new().name("import-staging".into()).spawn(tidy_staged).ok();
        }
        let Some(s) = self.import_status.service.clone() else { return };
        self.import_status.snapshot = s.snapshot();
        if self.import_status.snapshot.orders.iter().any(|o| matches!(o.status, St::Running | St::Waiting(_))) {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        for e in s.take_events() {
            match e {
                Event::Registered { id, files } => {
                    for (copy, source, _) in files {
                        self.import_status.waiting.push((id.clone(), copy, source));
                    }
                }
                Event::Finished { id, outcome, extra, source, source_name } => self.import_order_finished(ctx, &id, *outcome, extra, source, source_name, actions),
                Event::Halted { id, why } => {
                    let text = match why {
                        Halt::TargetFull => crate::tr("Import angehalten: Ziel voll"),
                        Halt::Library => crate::tr("Import angehalten: Bibliothek gesperrt"),
                        _ => crate::tr("Import angehalten"),
                    };
                    let _ = id;
                    crate::system_notice::show(ctx, text);
                }
            }
        }
        // the photos of new batches: reload (at most every 15 s), then their previews
        let due = self.import_status.reloaded.is_none_or(|t| t.elapsed() >= RELOAD_EVERY);
        if !self.import_status.waiting.is_empty() && due {
            self.import_reload_with_previews();
        }
        // develop presets done in the background
        let done: Vec<_> = std::mem::take(&mut *self.import_status.presets.lock().unwrap_or_else(|e| e.into_inner()));
        for (id, name, redevelop) in done {
            let n = redevelop.len();
            let row = crate::trf!("Vorgabe „{n}“ auf {m} angewendet", n = crate::tr(&name), m = dialog::count(n, crate::tr("Foto"), crate::tr("Fotos")));
            if let Some(note) = self.import_status.notes.iter_mut().chain(self.import_status.shown.as_mut()).find(|x| x.id == id) {
                note.finished.rows.push(row.clone());
                self.import_status.save_notes();
            }
            if let Some(note) = self.import_status.session_results.iter_mut().find(|n| n.id == id) {
                note.finished.rows.push(row.clone());
            }
            if let Some(f) = self.import.window_mut().and_then(|i| i.finished.as_mut()) {
                f.rows.push(row);
            }
            if !redevelop.is_empty() {
                actions.push(Action::Redevelop(redevelop));
            }
        }
        self.import_questions(ctx, &s);
        self.import_result_window(ctx);
        self.import_list_test(ctx, &s);
    }

    /// Reload the library, then queue the previews of the photos of the batches that came in.
    fn import_reload_with_previews(&mut self) {
        self.import_status.reloaded = Some(Instant::now());
        let waiting = std::mem::take(&mut self.import_status.waiting);
        let mut by_order: HashMap<String, (Vec<PathBuf>, Vec<PathBuf>)> = HashMap::new();
        for (id, copy, source) in waiting {
            let e = by_order.entry(id).or_default();
            e.0.push(copy);
            e.1.push(source);
        }
        let staged: HashMap<String, HashMap<PathBuf, PathBuf>> = by_order.keys().map(|id| (id.clone(), self.import_status.staged.get(id).cloned().unwrap_or_default())).collect();
        let big: HashMap<String, bool> = by_order.keys().map(|id| (id.clone(), self.import_status.view(id).is_some_and(|o| o.photos > BIG_ORDER))).collect();
        self.reload_then(move |b, _| {
            for (id, (targets, sources)) in &by_order {
                b.import_previews(targets, sources, &staged[id], big[id]);
            }
        });
    }

    /// Queue an import (copy or move) with the service; returns the id of the order.
    pub(crate) fn import_enqueue(&mut self, order: svc::Order) -> Result<String, String> {
        let s = self.import_status.service.clone().ok_or_else(|| crate::tr("Import nicht bereit").to_string())?;
        let candidates = order.candidates.clone();
        let id = s.enqueue(order)?;
        let staged = keep_staged(&id, &candidates);
        self.import_status.staged.insert(id.clone(), staged);
        self.import_status.snapshot = s.snapshot();
        Ok(id)
    }

    fn import_order_finished(&mut self, ctx: &egui::Context, id: &str, e: ci::Outcome, extra: serde_json::Value, source: Option<PathBuf>, source_name: String, actions: &mut Vec<Action>) {
        let mode = Mode::from_key(extra["mode"].as_str().unwrap_or("copy"));
        let errors = files_failed(&e.copy_file);
        crate::import_bench::run_finished(e.added, errors);
        // the develop preset (looks, film recipes) on the photos just imported, in the background
        if let Some(p) = extra["preset"].as_str().and_then(apply::chosen) {
            let jpeg = extra["preset_jpeg"].as_bool().unwrap_or(false);
            let (files, images) = (e.files.clone(), e.images.clone());
            let out = self.import_status.presets.clone();
            let (id, ctx2) = (id.to_string(), ctx.clone());
            sysdirs::thread::Builder::new()
                .name("import-preset".into())
                .spawn(move || {
                    let _job = library::conn::as_job();
                    let changed = apply::apply(&p, jpeg, &files, &images);
                    out.lock().unwrap_or_else(|e| e.into_inner()).push((id, p.name.clone(), changed));
                    ctx2.request_repaint();
                })
                .ok();
        }
        self.not_in_catalog.trigger_research();
        self.import_runs.stale();
        if e.added > 0 {
            self.duplicates_stale();
        }
        // the rest of the photos and the previews: at once
        self.import_reload_with_previews();
        // "Hinzufügen": the folder added is expanded, selected and in view in FOLDERS after the reload (folder model F2;
        // not while a folder is viewed: a selection from "Ansehen" stays in the viewed folder)
        if mode == Mode::InPlace && e.added > 0 && self.viewed_folder().is_none() {
            if let Some(src) = source.clone().filter(|q| q.is_dir()) {
                self.reveal_after_reload(src);
            }
        }
        let finished = finished_view(mode, source.as_deref(), &e, None, &extra);
        let line = notice_line(mode, &e, errors, extra["details"].as_bool().unwrap_or(false));
        let seconds = sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let local = library::platform::local_time(seconds);
        let time = format!("{:04}-{:02}-{:02} {:02}:{:02}", local.year, local.month, local.tag, local.hour, local.minute);
        let note = Note { id: id.to_string(), line: line.clone(), time, source: source_name.clone(), finished: finished.clone() };
        if !e.copy_file.cancelled {
            self.import_status.session_results.push(note.clone());
            if self.import_status.session_results.len() > 20 { self.import_status.session_results.remove(0); }
            library::settings::set("importHistory", serde_json::Value::Array(self.import_status.session_results.iter().map(Note::to_json).collect()));
            actions.push(Action::ActivityDone { text: notice_text(mode, &e, errors, extra["details"].as_bool().unwrap_or(false)), target: Some(crate::activity_done::Target::Import(id.to_string())) });
        }
        crate::system_notice::show_if(ctx, &line, extra["notify"].as_bool().unwrap_or_else(crate::system_notice::enabled));
        if let Some(s) = self.import_status.service() {
            s.forget(id);
        }
        self.import_status.staged.remove(id);
        // the window of this order is open: it shows the result as before; otherwise a message in the title bar
        let keep_note = note.finished.verdict != dialog::Verdict::Green || note.finished.twins_new > 0 || e.copy_file.cancelled;
        if let Some(imp) = self.import.window_mut().filter(|i| i.order.as_deref() == Some(id)) {
            imp.finished = Some(finished);
            // plain success is in the window; everything else also leaves the message (title bar, activity)
            if !keep_note {
                return;
            }
        }
        self.import_status.notes.push(note);
        self.import_status.save_notes();
    }

    /// The questions before cancelling and discarding (a stray click never stops a long import, G10).
    fn import_questions(&mut self, ctx: &egui::Context, s: &Service) {
        let Some(ask) = self.import_status.ask.clone() else { return };
        let (id, title, text, button) = match &ask {
            Ask::Cancel(id) => (id, crate::tr("Import abbrechen?"), crate::tr("Kopiertes bleibt in der Bibliothek, der Rest wird nicht importiert."), crate::tr("Abbrechen")),
            Ask::Dismiss(id) => (id, crate::tr("Import verwerfen?"), crate::tr("Schon Kopiertes bleibt in der Bibliothek, der Rest wird nicht importiert."), crate::tr("Verwerfen")),
        };
        let answer = dialog::show(ctx, "import-frage", title, 380.0, |ui| dialog::text(ui, text), Buttons { cancel: crate::tr("Weiter importieren"), primary: Some((button, dialog::Style::Destructive, true)), enter: crate::dialog::Enter::Auto });
        let answer = match self.import_list_answer() {
            Some(a) => a,
            None => answer,
        };
        match answer {
            Answer::Primary => {
                match &ask {
                    Ask::Cancel(id) => s.cancel(id),
                    Ask::Dismiss(id) => s.dismiss(id),
                }
                self.import_status.ask = None;
            }
            Answer::Cancel => self.import_status.ask = None,
            Answer::Open => {}
        }
        let _ = id;
    }

    /// The result window, opened by a click on the message in the title bar.
    fn import_result_window(&mut self, ctx: &egui::Context) {
        let Some(note) = self.import_status.shown.as_ref() else { return };
        let twin_ids = note.finished.twins.clone();
        let mut eject = false;
        let mut twins = false;
        let answer = dialog::show_closing(
            ctx,
            "import-ergebnis",
            crate::tr("Import fertig"),
            520.0,
            |ui| {
                ui.set_min_height(160.0);
                (eject, twins) = result_view(ui, &note.finished);
            },
            Buttons { cancel: crate::tr("Schließen"), primary: Some((crate::tr("Zuletzt importiert zeigen"), dialog::Style::Normal, true)), enter: crate::dialog::Enter::Auto },
            dialog::Closing::EscOnly,
        );
        if eject {
            if let Some(n) = self.import_status.shown.as_mut() {
                n.finished.ejected = n.finished.card.as_deref().map(eject_card);
            }
        }
        if twins {
            self.show_twins(twin_ids);
        }
        match answer {
            Answer::Primary => {
                self.import_status.shown = None;
                self.set_source(Source::Recent);
            }
            Answer::Cancel => self.import_status.shown = None,
            Answer::Open => {}
        }
    }

    /// The import work for the title bar and the list: the orders of the service (every mode). Halted orders count as
    /// calm (no spinner).
    pub fn import_tasks(&self) -> Vec<crate::activity::Task> {
        use crate::activity::{Rank, Task};
        let mut v = Vec::new();
        if let Some(o) = self.import_status.snapshot.current() {
            let halted = matches!(o.status, St::Halted(_));
            v.push(Task::new(if halted { Rank::ImportHalted } else { Rank::Import }, order_text(o)));
        }
        v
    }

    /// The newest result not looked at yet, for the title bar (traffic light and one line).
    pub fn import_note(&self) -> Option<(dialog::Verdict, String)> {
        self.import_status.notes.last().map(|n| (n.finished.verdict, n.line.clone()))
    }

    /// Show the newest result (a click on the message in the title bar).
    /// Stable key of the newest unread result, including across a restart.
    pub(crate) fn import_note_id(&self) -> Option<&str> {
        self.import_status.notes.last().map(|n| n.id.as_str())
    }

    pub fn import_note_open(&mut self) {
        if let Some(n) = self.import_status.notes.pop() {
            self.import_status.shown = Some(n);
            self.import_status.save_notes();
        }
    }

    pub(crate) fn show_session_import_result(&mut self, id: &str) {
        if let Some(result) = self.import_status.session_results.iter().chain(self.import_status.notes.iter()).find(|n| n.id == id).cloned() {
            self.import_status.shown = Some(result);
            if let Some(i) = self.import_status.notes.iter().position(|n| n.id == id) {
                self.import_status.notes.remove(i);
                self.import_status.save_notes();
            }
        }
    }

    /// The import lines of the activity list: the running or halted order with its buttons, the queue, the results.
    /// Returns whether the list should close.
    pub fn import_list_ui(&mut self, ui: &mut egui::Ui, include_results: bool) -> bool {
        let Some(s) = self.import_status.service.clone() else { return false };
        let snap = self.import_status.snapshot.clone();
        let mut close = false;
        let mut shown_any = false;
        let small = |ui: &mut egui::Ui, t: &str, c: Color32| {
            ui.add(egui::Label::new(egui::RichText::new(t).small().color(c)).wrap());
        };
        if let Some(o) = snap.current() {
            shown_any = true;
            // one row like every other work: "Import" with the count, its bar and the time still to go; the tooltip only
            // what the row does not show (why it waits or stopped, where from and to); symbol buttons at its end
            let fraction = if o.bytes_total > 0 { o.bytes as f32 / o.bytes_total as f32 } else { o.copied as f32 / o.photos.max(1) as f32 };
            let tip = match &o.status {
                St::Waiting(_) | St::Halted(Halt::TargetFull | Halt::Library) => format!("{} · {}", order_text(o), route_text(o)),
                _ => route_text(o),
            };
            let rest = matches!(o.status, St::Running).then(|| remaining_secs(o).map(remaining_time)).flatten();
            let mut row = crate::activity_row::Row::new(crate::tr("Import")).of(o.copied, o.photos).rest(rest);
            row.fraction = Some(fraction.clamp(0.0, 1.0));
            row = match &o.status {
                St::Halted(_) => row.paused().tip(tip),
                St::Waiting(_) => row.waiting(tip),
                _ => row.tip(tip),
            };
            match &o.status {
                St::Halted(_) => match crate::activity_row::show(ui, &row, &[(lr::Icon::Play, crate::tr("Fortsetzen")), (lr::Icon::X, crate::tr("Verwerfen …"))]) {
                    Some(0) => s.resume(&o.id),
                    Some(_) => {
                        self.import_status.ask = Some(Ask::Dismiss(o.id.clone()));
                        close = true;
                    }
                    None => {}
                },
                _ => match crate::activity_row::show(ui, &row, &[(lr::Icon::Pause, crate::tr("Anhalten")), (lr::Icon::X, crate::tr("Abbrechen …"))]) {
                    Some(0) => s.pause(&o.id),
                    Some(_) => {
                        self.import_status.ask = Some(Ask::Cancel(o.id.clone()));
                        close = true;
                    }
                    None => {}
                },
            }
        }
        let queued: Vec<OrderView> = snap.queued().cloned().collect();
        for o in &queued {
            shown_any = true;
            let row = crate::activity_row::Row::new(crate::tr("Import")).left(o.photos).waiting(format!("{} · {}", crate::tr("Startet nach dem laufenden Import."), o.source_name));
            let buttons: &[(lr::Icon, &str)] = if o.copied == 0 { &[(lr::Icon::X, crate::tr("Aus der Warteschlange nehmen"))] } else { &[] };
            if crate::activity_row::show(ui, &row, buttons).is_some() {
                s.remove(&o.id);
            }
        }
        if include_results && !self.import_status.notes.is_empty() {
            if shown_any {
                ui.separator();
            }
            let mut open = None;
            let mut forget = None;
            for (i, n) in self.import_status.notes.iter().enumerate().rev() {
                ui.horizontal(|ui| {
                    dot(ui, verdict_color(n.finished.verdict));
                    small(ui, &n.line, lr::TEXT());
                });
                ui.horizontal(|ui| {
                    if lr::secondary_button_sized(ui, None, crate::tr("Ergebnis zeigen"), 0.0, 20.0).clicked() {
                        open = Some(i);
                    }
                    if lr::icon_button_sized(ui, lr::Icon::X, false, crate::tr("Schließen"), egui::vec2(22.0, 20.0), 13.0) {
                        forget = Some(i);
                    }
                });
            }
            if let Some(i) = open {
                self.import_status.shown = Some(self.import_status.notes.remove(i));
                self.import_status.save_notes();
                close = true;
            } else if let Some(i) = forget {
                self.import_status.notes.remove(i);
                self.import_status.save_notes();
            }
        }
        close
    }

    /// For the quit question: (photos copied and entered, photos of the order) of the order working now; `None` when
    /// none works (a waiting or halted order stays in its journal without a question).
    pub fn import_quit_info(&self) -> Option<(usize, usize)> {
        let o = self.import_status.snapshot.orders.iter().find(|o| matches!(o.status, St::Running | St::Waiting(_)))?;
        Some((o.registered, o.photos))
    }

    /// graineo quits: the running order notes it and goes on at the next start (E1).
    pub fn import_quit(&self) {
        if let Some(s) = self.import_status.service() {
            s.quit();
        }
    }

    /// The window's order: halt or cancel from the window ("Abbrechen …" asks first).
    pub(crate) fn import_ask_cancel(&mut self, id: &str) {
        self.import_status.ask = Some(Ask::Cancel(id.to_string()));
    }

    /// Test aid (only with `GRAINEO_DATA_DIR`): `GRAINEO_IMPORT_LIST_TEST="pause@<s>;resume@<s>;cancel@<s>;confirm@<s>;
    /// remove=<i>@<s>;result@<s>;list@<s>"` presses the buttons of the activity list or the question like a click
    /// (seconds after the service started).
    fn import_list_test(&mut self, ctx: &egui::Context, s: &Service) {
        if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
            return;
        }
        let Ok(v) = engine::env::var("GRAINEO_IMPORT_LIST_TEST") else { return };
        let t = self.import_status.started_at.map_or(0.0, |t| t.elapsed().as_secs_f64());
        ctx.request_repaint_after(Duration::from_millis(200));
        for step in v.split(';') {
            let Some((what, at)) = step.rsplit_once('@') else { continue };
            let Ok(at) = at.parse::<f64>() else { continue };
            if t < at || self.import_status.test_done.iter().any(|d| d == step) {
                continue;
            }
            self.import_status.test_done.push(step.to_string());
            engine::log(&format!("import test: {what}"));
            eprintln!("import test: {what}");
            let current = self.import_status.snapshot.current().map(|o| o.id.clone());
            match what.split_once('=').map_or((what, ""), |(a, b)| (a, b)) {
                ("pause", _) => current.iter().for_each(|id| s.pause(id)),
                ("resume", _) => current.iter().for_each(|id| s.resume(id)),
                ("cancel", _) => self.import_status.ask = current.map(Ask::Cancel),
                ("dismiss", _) => self.import_status.ask = current.map(Ask::Dismiss),
                ("remove", i) => {
                    let q: Vec<String> = self.import_status.snapshot.queued().map(|o| o.id.clone()).collect();
                    if let Some(id) = i.parse::<usize>().ok().and_then(|i| q.get(i)) {
                        s.remove(id);
                    }
                }
                ("result", _) => self.import_note_open(),
                ("list", _) => crate::activity::open_list(),
                _ => {}
            }
        }
    }

    /// Test aid: an answer to the question pressed by `GRAINEO_IMPORT_LIST_TEST` (`confirm@<s>` / `keep@<s>`).
    fn import_list_answer(&mut self) -> Option<Answer> {
        if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
            return None;
        }
        let v = engine::env::var("GRAINEO_IMPORT_LIST_TEST").ok()?;
        let t = self.import_status.started_at.map_or(0.0, |t| t.elapsed().as_secs_f64());
        for (key, a) in [("confirm", Answer::Primary), ("keep", Answer::Cancel)] {
            for step in v.split(';').filter(|s| s.starts_with(key)) {
                let at = step.rsplit_once('@').and_then(|(_, a)| a.parse::<f64>().ok())?;
                if t >= at && !self.import_status.test_done.iter().any(|d| d == step) {
                    self.import_status.test_done.push(step.to_string());
                    eprintln!("import test: {key}");
                    return Some(a);
                }
            }
        }
        None
    }
}

/// The order in one line, without paths: progress, what it waits for, why it stopped.
pub(super) fn order_text(o: &OrderView) -> String {
    match &o.status {
        St::Waiting(Wait::Source { camera: true, .. }) => crate::tr("Import wartet auf die Kamera").to_string(),
        St::Waiting(Wait::Source { network: true, .. }) => crate::tr("Import wartet auf das Laufwerk").to_string(),
        St::Waiting(Wait::Source { .. }) => crate::tr("Import wartet auf die Karte").to_string(),
        St::Waiting(Wait::OtherSource) => crate::tr("Import wartet: andere Karte eingelegt").to_string(),
        St::Waiting(Wait::Target) => crate::tr("Import wartet auf das Ziel").to_string(),
        St::Waiting(Wait::MoveJob) => crate::tr("Import wartet auf „Verschieben nach …“").to_string(),
        St::Halted(Halt::TargetFull) => crate::tr("Import angehalten: Ziel voll").to_string(),
        St::Halted(Halt::Library) => crate::tr("Import angehalten: Bibliothek gesperrt").to_string(),
        St::Halted(Halt::Crash) => crate::trf!("Import unterbrochen · {a} von {b}", a = dialog::number(o.copied), b = dialog::number(o.photos)),
        St::Halted(Halt::CrashLoop) => crate::trf!("Import angehalten · {a} von {b}", a = dialog::number(o.copied), b = dialog::number(o.photos)),
        St::Halted(_) => crate::trf!("Import angehalten · {a} von {b}", a = dialog::number(o.copied), b = dialog::number(o.photos)),
        St::Queued => crate::tr("Import wartet").to_string(),
        St::Running | St::Finished if o.mode == Mode::InPlace => crate::trf!("Hinzufügen · {a}", a = dialog::count(o.photos, crate::tr("Foto"), crate::tr("Fotos"))),
        St::Running | St::Finished => {
            let mut t = crate::trf!("Import · {a} von {b}", a = dialog::number(o.copied), b = dialog::number(o.photos));
            if let Some(rest) = remaining_secs(o) {
                t += &format!(" · {}", crate::trf!("noch etwa {a}", a = remaining_time(rest)));
            }
            t
        }
    }
}

/// Where from, where to: source and target by name, never a path.
fn route_text(o: &OrderView) -> String {
    if o.mode == Mode::InPlace {
        return o.source_name.clone();
    }
    format!("{} → {}", o.source_name, o.target_name)
}

/// Seconds still needed by the speed since the order works in this process.
pub(super) fn remaining_secs(o: &OrderView) -> Option<f64> {
    let (since, at) = o.since?;
    let secs = since.elapsed().as_secs_f64();
    let done = o.bytes.saturating_sub(at);
    let speed = if secs > 3.0 { done as f64 / secs } else { 0.0 };
    (speed > 0.0).then(|| o.bytes_total.saturating_sub(o.bytes) as f64 / speed)
}

/// The result in one line for the title bar and the system notice, without paths: what happened, not only that it
/// ended. `details`: collection, keywords, rating, label or copyright were chosen.
pub(super) fn notice_line(mode: Mode, e: &ci::Outcome, errors: usize, details: bool) -> String {
    crate::show_text(&notice_text(mode, e, errors, details))
}

fn notice_text(mode: Mode, e: &ci::Outcome, errors: usize, details: bool) -> engine::text::Text {
    let count = |n: usize| crate::activity_done::count(n, "Foto", "Fotos");
    let photos = finished_photos(e);
    if errors > 0 || e.catalog_error.is_some() {
        engine::text!("Import fertig · {a} · {b} Fehler", a = count(photos), b = dialog::number(errors.max(1)))
    } else if e.copy_file.cancelled {
        engine::text!("Import abgebrochen · {a}", a = count(photos))
    } else if e.added == 0 && e.copy_file.copied == 0 {
        match photos {
            0 => engine::text::Text::of("Keine Fotos importiert"),
            n if details => engine::text!("Angaben übernommen · {a}", a = count(n)),
            n => engine::text!("0 neu · {a} schon da", a = dialog::number(n)),
        }
    } else if mode == Mode::InPlace {
        engine::text!("{a} hinzugefügt", a = count(e.added))
    } else {
        engine::text!("Import fertig · {a}", a = count(photos))
    }
}

fn verdict_color(v: dialog::Verdict) -> Color32 {
    match v {
        dialog::Verdict::Green => lr::STATE_OK(),
        dialog::Verdict::Yellow => lr::STATE_WARN(),
        dialog::Verdict::Red => lr::STATE_ERROR(),
    }
}

/// A secondary button with a short tooltip.
fn dot(ui: &mut egui::Ui, c: Color32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
    ui.painter().circle_filled(r.center(), 3.5, c);
}

/// Progress of the window's order in its middle column.
pub(super) fn order_progress(ui: &mut egui::Ui, o: &OrderView) {
    // a halted or waiting order (target full, library locked, card gone …) must not claim to run
    heading(
        ui,
        match o.status {
            St::Halted(_) => "Import angehalten",
            St::Waiting(_) => "Import wartet",
            _ => "Import läuft",
        },
    );
    ui.add_space(6.0);
    let waiting = !matches!(o.status, St::Running | St::Finished);
    if waiting {
        dialog::progress(ui, None, &order_text(o));
        ui.ctx().request_repaint_after(Duration::from_millis(500));
        return;
    }
    if o.mode == Mode::InPlace {
        dialog::progress(ui, None, crate::tr("Die Ordner werden hinzugefügt …"));
        // many thousands of photos take minutes: the time shows that it is still going
        if let Some((t, _)) = o.since.filter(|(t, _)| t.elapsed().as_secs() >= 5) {
            ui.label(egui::RichText::new(crate::trf!("läuft seit {a}", a = remaining_time(t.elapsed().as_secs_f64()))).color(lr::TEXT_DIM()));
        }
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        return;
    }
    let fraction = if o.bytes_total > 0 { o.bytes as f32 / o.bytes_total as f32 } else { o.copied as f32 / o.photos.max(1) as f32 };
    dialog::progress(ui, Some(fraction), &crate::trf!("{a} von {b} Fotos", a = dialog::number(o.copied), b = dialog::number(o.photos)));
    let mut line = String::new();
    if let (Some((since, at)), Some(rest)) = (o.since, remaining_secs(o)) {
        let speed = o.bytes.saturating_sub(at) as f64 / since.elapsed().as_secs_f64().max(0.1);
        line = crate::trf!("{a}/s · noch etwa {b}", a = dialog::size(speed as u64), b = remaining_time(rest));
    }
    if o.errors > 0 {
        if !line.is_empty() {
            line += " · ";
        }
        line += &dialog::count(o.errors, crate::tr("Fehler"), crate::tr("Fehler"));
    }
    if !line.is_empty() {
        ui.label(egui::RichText::new(line).color(lr::TEXT_DIM()));
    }
    ui.label(egui::RichText::new(crate::tr("Fotos erscheinen laufend in der Bibliothek.")).color(lr::TEXT()));
    ui.ctx().request_repaint_after(Duration::from_millis(250));
}

#[cfg(test)]
mod session_result_tests {
    use super::*;

    #[test]
    fn session_import_result_can_be_reopened_and_marks_the_notice_read() {
        let _lock = crate::ui_test::app_lock();
        let ctx = egui::Context::default();
        let mut view = LibraryView::new(&ctx);
        let result = Note {
            id: "test-order".into(),
            line: "Imported 3".into(),
            time: String::new(),
            source: String::new(),
            finished: Finished { photos: 0, verdict: dialog::Verdict::Green, summary: "Done".into(), rows: Vec::new(), details: Vec::new(), card: None, ejected: None, twins: Vec::new(), twins_new: 0 },
        };
        view.import_status.notes.push(result.clone());
        view.import_status.session_results.push(result);
        assert_eq!(view.import_note_id(), Some("test-order"));
        view.show_session_import_result("test-order");
        assert!(view.import_note_id().is_none());
        assert_eq!(view.import_status.shown.as_ref().map(|n| n.id.as_str()), Some("test-order"));
        assert_eq!(view.import_status.session_results.len(), 1);
    }
}
