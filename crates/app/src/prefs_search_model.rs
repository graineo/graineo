//! Settings → Search → Search model: exactly one model applies; the page says which, whether the search
//! understands German with it, and what happens when another one is chosen.
//!
//! Structure: [`Snapshot`] holds everything the page shows (read in the background, never in the UI
//! thread; a test hook can replace it), [`Mode`] is derived from it by a pure function (one owner of the
//! state: ready / switching / first setup), the drawing only turns it into [`Cmd`]s which [`apply`] carries
//! out through the existing logic (module download, reading the photos in `library::search_model`).
//! Numbers (memory, hit rates, licence, origin) and the models nobody needs daily (half-installed
//! "Mehrsprachig", the large one) are folded under "Details". The new model becomes active only after all
//! photos are read in; until then the search keeps the old one.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use sysdirs::clock::Instant;

use eframe::egui;
use library::module::Status;
use library::search_model::{self as sm, Stage, STAGES};

use crate::lr;
use crate::prefs::Signal;

/// Facts read in the background (never in the UI thread): module states, vector progress per stage.
#[derive(Clone, Default)]
struct Facts {
    installed: Vec<(Stage, Status)>,
    vectors: Vec<(Stage, i64, i64)>,
    read: Option<Instant>,
}

static FACTS: Mutex<Option<Facts>> = Mutex::new(None);
static FACTS_RUNNING: AtomicBool = AtomicBool::new(false);

/// Running download: stage, done bytes, total, cancel, error of the last attempt.
#[derive(Clone)]
struct Download {
    stage: Stage,
    done: u64,
    total: u64,
    cancel: Arc<AtomicBool>,
    error: Option<String>,
    finished: bool,
}

static DOWNLOAD: Mutex<Option<Download>> = Mutex::new(None);

/// Stage whose removal is to be confirmed.
static REMOVE: Mutex<Option<Stage>> = Mutex::new(None);

fn refresh(force: bool) {
    let stale = FACTS.lock().unwrap().as_ref().is_none_or(|f| f.read.is_none_or(|t| t.elapsed() > Duration::from_secs(if sm::running() { 2 } else { 10 })));
    if !(force || stale) || FACTS_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    sysdirs::thread::background("prefs", || {
        let mut f = Facts { read: Some(Instant::now()), ..Default::default() };
        for s in sm::ALL_STAGES {
            let st = s.install_status(|d| library::module::status(d).0);
            // the CLIP stages also work with a text model found in a test cache
            let st = if s.text_model().is_some() && s.folder().is_some() && st != Status::Installed { Status::Installed } else { st };
            f.installed.push((s, st));
        }
        if let Ok(db) = library::db::Db::standard() {
            for s in sm::ALL_STAGES {
                if let Some((done, total)) = sm::progress_of(&db, s) {
                    f.vectors.push((s, done, total));
                }
            }
        }
        *FACTS.lock().unwrap() = Some(f);
        FACTS_RUNNING.store(false, Ordering::SeqCst);
    });
}

/// "etwa 2 Std. 10 Min." / "etwa 25 Min." / "unter 1 Min."
pub fn about(d: Duration) -> String {
    let m = (d.as_secs() + 30) / 60;
    if m < 1 {
        crate::tr("unter 1 Min.").to_string()
    } else if m < 60 {
        crate::trf!("etwa {m} Min.", m = m)
    } else {
        crate::trf!("etwa {h} Std. {m} Min.", h = m / 60, m = m % 60)
    }
}

fn mb(n: u32) -> String {
    crate::dialog::size(u64::from(n) * 1_000_000)
}

/// Activity display: reading the photos in for a new search model (or downloading it).
pub fn task() -> Option<crate::activity::Task> {
    use crate::activity::{Rank, Task};
    if let Some(p) = sm::progress() {
        let what = crate::tr(p.stage.info().title);
        let mut t = if p.part == "Fotos" {
            crate::trf!("Suchmodell „{m}“: {a} von {b} Fotos eingelesen", m = what, a = crate::dialog::number(p.done as usize), b = crate::dialog::number(p.total as usize))
        } else {
            crate::trf!("Suchmodell „{m}“: Beschreibungen {a} von {b}", m = what, a = crate::dialog::number(p.done as usize), b = crate::dialog::number(p.total as usize))
        };
        if let Some(r) = p.remaining() {
            t.push_str(&format!(" · {}", crate::trf!("noch {t}", t = about(r))));
        }
        return Some(Task::new(Rank::Settings, t));
    }
    let d = DOWNLOAD.lock().unwrap();
    let d = d.as_ref().filter(|d| !d.finished)?;
    Some(Task::new(Rank::Settings, crate::trf!("Suchmodell „{m}“ wird installiert · {p} %", m = crate::tr(d.stage.info().title), p = d.done * 100 / d.total.max(1))))
}


fn start_download(s: Stage, ctx: &egui::Context) {
    let cancel = Arc::new(AtomicBool::new(false));
    let total = s.download_bytes();
    *DOWNLOAD.lock().unwrap() = Some(Download { stage: s, done: 0, total, cancel: cancel.clone(), error: None, finished: false });
    let c = ctx.clone();
    sysdirs::thread::background("prefs", move || {
        pools::platform::background_priority();
        let mut before = 0u64;
        let mut r = Ok(());
        for d in s.modules() {
            r = library::module::install(
                d,
                &|a, _, _| {
                    if let Some(x) = DOWNLOAD.lock().unwrap().as_mut() {
                        x.done = before + a;
                    }
                    c.request_repaint_after(Duration::from_millis(250));
                },
                &cancel,
            );
            if r.is_err() {
                break;
            }
            before += d.files.iter().map(|f| f.size).sum::<u64>();
        }
        sm::modules_changed();
        // a newly installed text model may become the chosen one (library::semantic)
        library::semantic::text_model_changed();
        // "Einrichten" means: install, then switch (the photos are read in before the model applies)
        if r.is_ok() {
            choose_now(s);
        }
        if let Some(x) = DOWNLOAD.lock().unwrap().as_mut() {
            x.finished = true;
            x.error = r.err();
        }
        refresh(true);
        c.request_repaint();
    });
}

/// Modules several stages use (CLIP image encoder, standard text model): never removed from a card.
fn shared(d: &library::module::Definition) -> bool {
    d.id == library::module::IMAGE.id || d.id == library::module::TEXT.id
}

// ───────────────────────────────────────────── Snapshot and mode

/// The running reading of the photos in (copy of `sm::Progress` without the clock).
#[derive(Clone, Debug, PartialEq)]
struct Run {
    done: i64,
    total: i64,
    /// the photos themselves (not the descriptions)
    photos: bool,
    remaining: Option<Duration>,
    /// time since the last photo was finished
    idle: Duration,
}

/// Everything the page shows.
#[derive(Clone)]
struct Snapshot {
    /// the model the search uses now
    active: Stage,
    /// the self-test replaced the chosen model
    fallback: bool,
    /// the model being read in
    target: Option<Stage>,
    installed: Vec<(Stage, Status)>,
    vectors: Vec<(Stage, i64, i64)>,
    run: Option<Run>,
    download: Option<Download>,
    /// the background job stopped with an error
    read_error: Option<String>,
    /// facts not read yet
    loading: bool,
}

/// What the page is about.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    /// one model applies and works
    Ready,
    /// another model is being installed / read in
    Switching(Stage),
    /// only the model without German is there
    FirstSetup,
}

/// Command of the page, carried out by [`apply`].
#[derive(Clone, Copy, Debug, PartialEq)]
enum Cmd {
    Choose(Stage),
    Setup(Stage),
    Cancel,
    Remove(Stage),
}

impl Snapshot {
    fn live() -> Snapshot {
        let facts = FACTS.lock().unwrap().clone();
        let download = DOWNLOAD.lock().unwrap().clone();
        let run = sm::progress().map(|p| Run { done: p.done, total: p.total, photos: p.part == "Fotos", remaining: p.remaining(), idle: p.idle() });
        Snapshot {
            active: sm::active(),
            fallback: sm::fallback().is_some(),
            target: sm::target(),
            installed: facts.as_ref().map(|f| f.installed.clone()).unwrap_or_default(),
            vectors: facts.as_ref().map(|f| f.vectors.clone()).unwrap_or_default(),
            run,
            download,
            read_error: sm::last_error(),
            loading: facts.is_none(),
        }
    }

    fn status(&self, s: Stage) -> Option<Status> {
        self.installed.iter().find(|x| x.0 == s).map(|x| x.1.clone())
    }

    fn is_installed(&self, s: Stage) -> bool {
        self.status(s) == Some(Status::Installed)
    }

    fn vectors_of(&self, s: Stage) -> Option<(i64, i64)> {
        self.vectors.iter().find(|x| x.0 == s).map(|x| (x.1, x.2))
    }

    /// Number of photos in the library (largest total of any stage).
    fn photos(&self) -> i64 {
        self.vectors.iter().map(|v| v.2).max().unwrap_or(0)
    }

    fn downloading(&self) -> Option<&Download> {
        self.download.as_ref().filter(|d| !d.finished)
    }

    /// A model with German besides the quick one is installed.
    fn has_german(&self) -> bool {
        sm::ALL_STAGES.into_iter().any(|s| s != Stage::Fast && self.is_installed(s))
    }

    fn mode(&self) -> Mode {
        if let Some(d) = self.downloading() {
            return Mode::Switching(d.stage);
        }
        if let Some(t) = self.target {
            return Mode::Switching(t);
        }
        if self.active == Stage::Fast && !self.has_german() {
            return Mode::FirstSetup;
        }
        Mode::Ready
    }

    /// What the button of a stage's row does (none while switching or for the active one).
    fn action(&self, s: Stage) -> Option<Cmd> {
        if matches!(self.mode(), Mode::Switching(_)) || s == self.active {
            return None;
        }
        match self.status(s)? {
            Status::Installed => Some(Cmd::Choose(s)),
            Status::Missing | Status::Partial => Some(Cmd::Setup(s)),
        }
    }

    /// The models shown as radio rows: the two main ones plus the active / target one when it is another.
    fn main_stages(&self) -> Vec<Stage> {
        let mut v = vec![Stage::Fast, sm::RECOMMENDED];
        for s in [Some(self.active), self.target, self.downloading().map(|d| d.stage)].into_iter().flatten() {
            if !v.contains(&s) {
                v.push(s);
            }
        }
        v
    }

    /// Models folded under "Weitere Modelle": the rest of the offered ones; the large one only when it is there.
    fn more_stages(&self) -> Vec<Stage> {
        let main = self.main_stages();
        sm::ALL_STAGES.into_iter().filter(|s| !main.contains(s)).filter(|s| STAGES.contains(s) || self.status(*s).is_some_and(|x| x != Status::Missing)).collect()
    }

    /// Dot, sentence and second line of the head of the page.
    fn head(&self) -> (Signal, String, String) {
        let name = crate::tr(self.active.info().title);
        if let Mode::Switching(t) = self.mode() {
            return (Signal::Yellow, crate::trf!("Wechsel auf „{m}“ läuft", m = crate::tr(t.info().title)), crate::trf!("Bis dahin sucht graineo mit „{m}“.", m = name));
        }
        if self.mode() == Mode::FirstSetup {
            let sub = crate::trf!("Aktiv: {a}. Für deutsche Suchwörter das Modell „{m}“ einrichten.", a = name, m = crate::tr(sm::RECOMMENDED.info().title));
            return (Signal::Red, crate::tr("Die Suche versteht noch kein Deutsch").to_string(), sub);
        }
        let german = self.active != Stage::Fast;
        let title = if german { crate::tr("Suche auf Deutsch und Englisch") } else { crate::tr("Suche vor allem auf Englisch") };
        let mut sub = crate::trf!("Modell: {m}", m = name);
        let mut signal = if german { Signal::Green } else { Signal::Yellow };
        match self.vectors_of(self.active) {
            Some((done, total)) if total > 0 && done >= total && self.active.needs_reindex() => {
                sub += &format!(" · {}", crate::trf!("alle {n} Fotos eingelesen", n = crate::dialog::number(total as usize)));
            }
            Some((done, total)) if done < total => {
                sub += &format!(" · {}", crate::trf!("{a} von {b} Fotos eingelesen", a = crate::dialog::number(done as usize), b = crate::dialog::number(total as usize)));
                signal = Signal::Yellow;
            }
            _ => {}
        }
        if self.fallback {
            sub += &format!(" · {}", crate::tr("Ersatzmodell nach dem Selbsttest"));
            signal = Signal::Yellow;
        }
        (signal, title.to_string(), sub)
    }
}

// ───────────────────────────────────────────── Test hook

/// What the test hook sets besides the made-up state.
#[derive(Default)]
struct TestView {
    details: bool,
    more: bool,
    /// model the table shows
    table: Option<Stage>,
}

/// `GRAINEO_SEARCH_MODEL_TEST="ready|switching|first|download[;details][;more][;table=<stage key>]"` (own data folder
/// only): the page shows this made-up state instead of the real one (screenshots without models and downloads);
/// `details` / `more` open the folded parts, `table=` picks the model of the table (`clip-b32`, `mclip`, …).
fn test_state() -> Option<(Snapshot, TestView)> {
    engine::env::var_os("GRAINEO_DATA_DIR")?;
    let v = engine::env::var("GRAINEO_SEARCH_MODEL_TEST").ok()?;
    let has = |w: &str| v.split(';').any(|p| p == w);
    let all = |status: Status| sm::ALL_STAGES.into_iter().map(|s| (s, if s == Stage::Fast { Status::Installed } else { status.clone() })).collect::<Vec<_>>();
    let vectors = |b: Stage, done: i64| vec![(Stage::Fast, 552, 552), (Stage::Multilingual, 552, 552), (b, done, 552)];
    let base = Snapshot { active: Stage::Fast, fallback: false, target: None, installed: all(Status::Installed), vectors: vec![(Stage::Fast, 552, 552)], run: None, download: None, read_error: None, loading: false };
    let snap = if has("ready") {
        Snapshot { active: Stage::Balanced, vectors: vectors(Stage::Balanced, 552), ..base }
    } else if has("switching") {
        Snapshot { target: Some(Stage::Balanced), vectors: vectors(Stage::Balanced, 116), run: Some(Run { done: 116, total: 552, photos: true, remaining: Some(Duration::from_secs(12 * 60)), idle: Duration::ZERO }), ..base }
    } else if has("download") {
        let d = Download { stage: Stage::Balanced, done: 610_000_000, total: Stage::Balanced.download_bytes(), cancel: Arc::new(AtomicBool::new(false)), error: None, finished: false };
        Snapshot { download: Some(d), installed: all(Status::Missing), ..base }
    } else if has("first") {
        Snapshot { installed: all(Status::Missing), ..base }
    } else {
        return None;
    };
    let table = v.split(';').find_map(|p| p.strip_prefix("table=")).and_then(Stage::from_key);
    Some((snap, TestView { details: has("details"), more: has("more"), table }))
}

// ───────────────────────────────────────────── Page

/// The page (inside the group "Suchmodell" of the search settings).
pub fn show(ui: &mut egui::Ui, ctx: &egui::Context) {
    refresh(false);
    remove_question(ctx);
    let (snap, view) = test_state().unwrap_or_else(|| (Snapshot::live(), TestView::default()));
    if snap.run.is_some() || snap.downloading().is_some() {
        ctx.request_repaint_after(Duration::from_millis(500));
    }
    let mut cmds: Vec<Cmd> = Vec::new();
    head(ui, &snap, &mut cmds);
    ui.add_space(8.0);
    let mode = snap.mode();
    for s in snap.main_stages() {
        ui.add_space(4.0);
        model_row(ui, &snap, s, mode, &mut cmds);
    }
    ui.add_space(6.0);
    folded(ui, &snap, &view, &mut cmds);
    for c in cmds {
        apply(c, ctx);
    }
}

fn dot(ui: &mut egui::Ui, signal: Signal) {
    let c = match signal {
        Signal::Green => lr::STATE_OK(),
        Signal::Yellow => lr::STATE_WARN(),
        Signal::Red => lr::STATE_ERROR(),
        Signal::Gray => lr::gray(0x94),
    };
    let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 18.0), egui::Sense::hover());
    ui.painter().circle_filled(r.center(), 4.5, c);
}

/// Statement on top: dot, one sentence, the model and how far the photos are read in; while switching the bar.
fn head(ui: &mut egui::Ui, snap: &Snapshot, cmds: &mut Vec<Cmd>) {
    let (signal, title, sub) = snap.head();
    ui.horizontal(|ui| {
        dot(ui, signal);
        ui.label(egui::RichText::new(title).strong().color(lr::TEXT()));
    });
    if let Mode::Switching(_) = snap.mode() {
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if lr::secondary_button(ui, None, "Abbrechen").clicked() {
                    cmds.push(Cmd::Cancel);
                }
                ui.vertical(|ui| progress(ui, snap));
            });
        });
        ui.label(egui::RichText::new(sub).small().color(lr::TEXT_DIM()));
        return;
    }
    let l = ui.label(egui::RichText::new(sub).small().color(lr::TEXT_DIM()));
    if let Some(e) = snap.read_error.as_ref().filter(|_| snap.vectors_of(snap.active).is_some_and(|(d, t)| d < t)) {
        lr::hover_tip(ui, &l, &crate::trf!("Fehler beim Einlesen neuer Fotos: {e}", e = e));
        ui.label(egui::RichText::new(crate::tr("Einlesen gestoppt")).small().color(lr::STATE_WARN()));
    }
    if let Some(Download { error: Some(e), .. }) = snap.download.as_ref().filter(|d| d.finished) {
        ui.label(egui::RichText::new(crate::trf!("Installieren fehlgeschlagen: {e}", e = crate::menu::i18n::tr_msg(e))).small().color(lr::STATE_ERROR()));
    }
}

/// Bar and its caption for the download or the reading of the photos.
fn progress(ui: &mut egui::Ui, snap: &Snapshot) {
    if let Some(d) = snap.downloading() {
        crate::dialog::progress(ui, Some(d.done as f32 / d.total.max(1) as f32), &crate::trf!("{a} von {b}", a = crate::dialog::size(d.done), b = crate::dialog::size(d.total)));
        return;
    }
    match &snap.run {
        Some(p) => {
            let what = if p.photos {
                crate::trf!("{a} von {b} Fotos eingelesen", a = crate::dialog::number(p.done as usize), b = crate::dialog::number(p.total as usize))
            } else {
                crate::trf!("Beschreibungen {a} von {b}", a = crate::dialog::number(p.done as usize), b = crate::dialog::number(p.total as usize))
            };
            // standing still for a minute: say so instead of a time that cannot be true
            let rest = if p.idle > Duration::from_secs(60) {
                format!(" · {}", crate::tr("wartet auf freie Rechenzeit"))
            } else {
                p.remaining.map(|r| format!(" · {}", crate::trf!("noch {t}", t = about(r)))).unwrap_or_default()
            };
            crate::dialog::progress(ui, Some(p.done as f32 / p.total.max(1) as f32), &format!("{what}{rest}"));
        }
        None => crate::dialog::progress(ui, None, crate::tr("Einlesen beginnt …")),
    }
}

/// Short plain line under a model's name.
fn line(s: Stage) -> &'static str {
    match s {
        Stage::Fast => crate::tr("Sofort bereit, wenig Speicher"),
        Stage::Multilingual => crate::tr("Deutsch deutlich besser, Fotos bleiben eingelesen"),
        Stage::Balanced => crate::tr("109 Sprachen, auch Deutsch"),
        Stage::Best => crate::tr("Genauester Treffer, viel Arbeitsspeicher"),
    }
}

fn radio(ui: &mut egui::Ui, on: bool, enabled: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(egui::vec2(14.0, 18.0), if enabled { egui::Sense::click() } else { egui::Sense::hover() });
    let c = r.center();
    let ring = if on || (resp.hovered() && enabled) { lr::TEXT() } else { lr::gray(0x8c) };
    ui.painter().circle_stroke(c, 6.0, egui::Stroke::new(1.0, ring));
    if on {
        ui.painter().circle_filled(c, 3.0, lr::TEXT());
    }
    resp
}

/// One radio row: radio, name and tag, one plain line; at the right the button of the row.
fn model_row(ui: &mut egui::Ui, snap: &Snapshot, s: Stage, mode: Mode, cmds: &mut Vec<Cmd>) {
    let i = s.info();
    let is_active = s == snap.active;
    let switching_to = matches!(mode, Mode::Switching(t) if t == s);
    let action = snap.action(s);
    let frame = if is_active { lr::gray(0x55) } else { lr::gray(0x2e) };
    let status = snap.status(s);
    let picked = std::cell::Cell::new(None);
    egui::Frame::new().fill(lr::gray(0x19)).stroke(egui::Stroke::new(1.0, frame)).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::Sides::new().show(
            ui,
            |ui| {
                if radio(ui, is_active, matches!(action, Some(Cmd::Choose(_)))).clicked() {
                    if let Some(c) = action {
                        picked.set(Some(c));
                    }
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.horizontal(|ui| {
                        let title = ui.label(egui::RichText::new(crate::tr(i.title)).strong().color(lr::TEXT()));
                        lr::hover_tip(ui, &title, &format!("{}\n\n{}: {}\n{}: {}\n{}: {}", crate::tr(i.purpose), crate::tr("Für wen"), crate::tr(i.for_whom), crate::tr("Stärken"), crate::tr(i.strengths), crate::tr("Schwächen"), crate::tr(i.weaknesses)));
                        if switching_to {
                            ui.label(egui::RichText::new(crate::tr("wird eingerichtet")).small().color(lr::STATE_WARN()));
                        } else if is_active && matches!(mode, Mode::Switching(_)) {
                            ui.label(egui::RichText::new(crate::tr("aktiv bis zum Wechsel")).small().color(lr::STATE_OK()));
                        } else if is_active {
                            ui.label(egui::RichText::new(crate::tr("aktiv")).small().color(lr::STATE_OK()));
                        } else if s == Stage::Fast {
                            ui.label(egui::RichText::new(crate::tr("nur Englisch gut")).small().color(lr::TEXT_DIM()));
                        }
                        if s == sm::RECOMMENDED {
                            crate::dialog::chip(ui, crate::tr("empfohlen"));
                        }
                    });
                    let mut text = line(s).to_string();
                    if matches!(action, Some(Cmd::Setup(_))) {
                        text += &format!(" · {}", crate::trf!("Download {d}", d = crate::dialog::size(s.download_bytes())));
                        if s.needs_reindex() && snap.photos() > 0 {
                            text += &format!(" · {}", crate::trf!("Einlesen {t}", t = about(Duration::from_millis(u64::from(i.ms_photo) * snap.photos() as u64))));
                        }
                    }
                    ui.add(egui::Label::new(egui::RichText::new(text).small().color(lr::TEXT_DIM())).wrap());
                });
            },
            |ui| match action {
                Some(Cmd::Setup(_)) => {
                    // gold: the single main button, the recommended model while only the quick one is there
                    let label = if status == Some(Status::Partial) { "Fortsetzen" } else { "Einrichten" };
                    let gold = s == sm::RECOMMENDED && mode == Mode::FirstSetup;
                    let r = if gold { lr::main_button(ui, label, true) } else { lr::secondary_button(ui, None, label) };
                    if r.clicked() {
                        picked.set(Some(Cmd::Setup(s)));
                    }
                }
                Some(Cmd::Choose(_)) => {
                    if lr::secondary_button(ui, None, "Wählen").clicked() {
                        picked.set(Some(Cmd::Choose(s)));
                    }
                }
                _ => {
                    if status.is_none() && snap.loading {
                        crate::dialog::pending(ui, crate::tr("wird ermittelt …"));
                    }
                }
            },
        );
    });
    cmds.extend(picked.get());
}

fn fact(ui: &mut egui::Ui, name: &str, value: &str) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(150.0, 16.0), egui::Sense::hover());
        ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, crate::tr(name), egui::FontId::proportional(lr::UI_SIZE - 1.0), lr::TEXT_DIM());
        ui.add(egui::Label::new(egui::RichText::new(value).size(lr::UI_SIZE - 1.0).color(lr::TEXT())).wrap());
    });
}

/// Choice of the model the table shows: every model of the page. View state only (egui memory, not saved), the
/// model in use until another one is picked; nothing here changes the model in use.
fn table_stage(ui: &mut egui::Ui, snap: &Snapshot, preset: Option<Stage>) -> Stage {
    let offered: Vec<Stage> = snap.main_stages().into_iter().chain(snap.more_stages()).collect();
    let id = egui::Id::new("search-model-table");
    let stored = preset.or_else(|| ui.data(|d| d.get_temp::<Stage>(id)));
    let mut shown = stored.filter(|s| offered.contains(s)).unwrap_or(snap.active);
    let before = shown;
    if offered.len() <= 3 {
        let options: Vec<(Stage, &str)> = offered.iter().map(|s| (*s, s.info().title)).collect();
        lr::segmented(ui, &mut shown, &options);
    } else {
        lr::combo("search-model-table").selected_text(crate::tr(shown.info().title)).show_ui(ui, |ui| {
            for s in &offered {
                ui.selectable_value(&mut shown, *s, crate::tr(s.info().title));
            }
        });
    }
    if shown != before {
        ui.data_mut(|d| d.insert_temp(id, shown));
    }
    shown
}

/// "Details": the numbers of one model (the one in use, or another one picked above the table), removal of
/// unused models, the further models.
fn folded(ui: &mut egui::Ui, snap: &Snapshot, view: &TestView, cmds: &mut Vec<Cmd>) {
    let busy = matches!(snap.mode(), Mode::Switching(_));
    let head = egui::RichText::new(crate::tr("Details und weitere Modelle")).small().color(lr::TEXT_DIM());
    egui::CollapsingHeader::new(head).id_salt("search-model-details").default_open(view.details).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let s = table_stage(ui, snap, view.table);
        ui.add_space(4.0);
        let i = s.info();
        fact(ui, "Sprachen", crate::tr(i.languages));
        let installed = if snap.is_installed(s) { crate::tr("installiert") } else { crate::tr("nicht installiert") };
        fact(ui, "Download", &format!("{}, {}", crate::dialog::size(s.download_bytes()), installed));
        fact(ui, "Arbeitsspeicher", &crate::trf!("{a} beim Suchen, {b} beim Einlesen", a = mb(i.memory_search_mb), b = mb(i.memory_read_mb)));
        fact(ui, "Tempo", &crate::trf!("Anfrage {q} ms", q = i.ms_query));
        fact(ui, "Treffer auf Platz 1", &crate::trf!("{de} % deutsch · {en} % englisch", de = format!("{:.0}", i.r1_de), en = format!("{:.0}", i.r1_en)));
        fact(ui, "Herkunft", &crate::trf!("{m} · Lizenz {l}", m = crate::tr(i.maker), l = i.license));
        // unused models of the main rows can be removed here (the quick one stays)
        if !busy {
            for t in snap.main_stages().into_iter().filter(|t| *t != Stage::Fast && *t != snap.active && snap.status(*t).is_some_and(|x| x != Status::Missing)) {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(crate::tr(t.info().title)).small().color(lr::TEXT_DIM()));
                    if lr::secondary_button(ui, None, "Entfernen …").clicked() {
                        cmds.push(Cmd::Remove(t));
                    }
                });
            }
        }
        let others = snap.more_stages();
        if others.is_empty() {
            return;
        }
        ui.add_space(6.0);
        let head = egui::RichText::new(crate::tr("Weitere Modelle")).small().color(lr::TEXT_DIM());
        egui::CollapsingHeader::new(head).id_salt("search-model-more").default_open(view.more).show(ui, |ui| {
            for t in others {
                ui.add_space(4.0);
                egui::Sides::new().show(
                    ui,
                    |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(crate::tr(t.info().title)).color(lr::TEXT()));
                                let state = match snap.status(t) {
                                    Some(Status::Installed) => crate::tr("installiert").to_string(),
                                    Some(Status::Partial) => crate::trf!("unvollständig · {a}", a = crate::dialog::size(t.download_bytes())),
                                    _ => crate::dialog::size(t.download_bytes()),
                                };
                                ui.label(egui::RichText::new(state).small().color(lr::TEXT_DIM()));
                            });
                            ui.add(egui::Label::new(egui::RichText::new(line(t)).small().color(lr::TEXT_DIM())).wrap());
                        });
                    },
                    |ui| match snap.action(t) {
                        Some(Cmd::Choose(_)) => {
                            if lr::secondary_button(ui, None, "Wählen").clicked() {
                                cmds.push(Cmd::Choose(t));
                            }
                            if lr::secondary_button(ui, None, "Entfernen …").clicked() {
                                cmds.push(Cmd::Remove(t));
                            }
                        }
                        Some(Cmd::Setup(_)) => {
                            if lr::secondary_button(ui, None, "Einrichten").clicked() {
                                cmds.push(Cmd::Setup(t));
                            }
                        }
                        _ => {}
                    },
                );
            }
        });
    });
}

// ───────────────────────────────────────────── Actions

fn apply(c: Cmd, ctx: &egui::Context) {
    match c {
        Cmd::Choose(s) => {
            let c = ctx.clone();
            sysdirs::thread::background("prefs", move || {
                choose_now(s);
                refresh(true);
                c.request_repaint();
            });
        }
        Cmd::Setup(s) => start_download(s, ctx),
        Cmd::Cancel => {
            if let Some(d) = DOWNLOAD.lock().unwrap().as_ref().filter(|d| !d.finished) {
                d.cancel.store(true, Ordering::Relaxed);
            }
            sm::cancel_target();
            refresh(true);
        }
        Cmd::Remove(s) => *REMOVE.lock().unwrap() = Some(s),
    }
}

/// Switch to `s`: at once when its vectors are complete, otherwise start reading the photos in (not UI thread).
fn choose_now(s: Stage) {
    let _user = library::conn::as_user();
    if let Ok(db) = library::db::Db::standard() {
        if !sm::choose(&db, s) {
            sm::start(|| refresh(true));
        }
    }
}

fn remove_question(ctx: &egui::Context) {
    let Some(s) = *REMOVE.lock().unwrap() else { return };
    let a = crate::dialog::show(
        ctx,
        "suchmodell-entfernen",
        &crate::trf!("„{name}“ entfernen?", name = crate::tr(s.info().title)),
        crate::dialog::WIDTH,
        |ui| {
            crate::dialog::text(ui, crate::tr("Die Modelldateien werden gelöscht. Die schon eingelesenen Fotos bleiben in der Bibliothek; nach erneutem Installieren ist das Modell ohne Neu-Einlesen wieder bereit."));
            crate::dialog::chip(ui, &crate::dialog::size(s.download_bytes()));
        },
        crate::dialog::Buttons::destructive(crate::tr("Entfernen"), true),
    );
    match a {
        crate::dialog::Answer::Primary => {
            *REMOVE.lock().unwrap() = None;
            sysdirs::thread::background("prefs", move || {
                // only the stage's own model; the shared CLIP image and standard text modules stay
                for d in s.modules().iter().filter(|d| !shared(d)) {
                    let _ = library::module::remove(d);
                }
                sm::modules_changed();
                library::semantic::text_model_changed();
                refresh(true);
            });
        }
        crate::dialog::Answer::Cancel => *REMOVE.lock().unwrap() = None,
        crate::dialog::Answer::Open => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Snapshot {
        let all = |st: Status| sm::ALL_STAGES.into_iter().map(|s| (s, if s == Stage::Fast { Status::Installed } else { st.clone() })).collect::<Vec<_>>();
        Snapshot { active: Stage::Fast, fallback: false, target: None, installed: all(Status::Missing), vectors: vec![(Stage::Fast, 10, 10)], run: None, download: None, read_error: None, loading: false }
    }

    #[test]
    fn only_the_quick_model_is_the_first_setup() {
        let s = base();
        assert_eq!(s.mode(), Mode::FirstSetup);
        assert_eq!(s.head().0, Signal::Red);
        assert_eq!(s.action(sm::RECOMMENDED), Some(Cmd::Setup(sm::RECOMMENDED)));
        assert_eq!(s.action(Stage::Fast), None);
    }

    #[test]
    fn installed_models_are_ready_and_chosen_with_one_button() {
        let mut s = base();
        s.installed = sm::ALL_STAGES.into_iter().map(|x| (x, Status::Installed)).collect();
        assert_eq!(s.mode(), Mode::Ready);
        assert_eq!(s.head().0, Signal::Yellow); // quick model: German weak
        assert_eq!(s.action(Stage::Balanced), Some(Cmd::Choose(Stage::Balanced)));
        s.active = Stage::Balanced;
        s.vectors.push((Stage::Balanced, 10, 10));
        assert_eq!(s.head().0, Signal::Green);
        assert_eq!(s.action(Stage::Balanced), None);
        assert_eq!(s.action(Stage::Fast), Some(Cmd::Choose(Stage::Fast)));
    }

    #[test]
    fn switching_locks_every_button() {
        let mut s = base();
        s.target = Some(Stage::Balanced);
        assert_eq!(s.mode(), Mode::Switching(Stage::Balanced));
        assert!(sm::ALL_STAGES.into_iter().all(|x| s.action(x).is_none()));
        assert_eq!(s.head().0, Signal::Yellow);
        s.target = None;
        s.download = Some(Download { stage: Stage::Balanced, done: 1, total: 2, cancel: Arc::new(AtomicBool::new(false)), error: None, finished: false });
        assert_eq!(s.mode(), Mode::Switching(Stage::Balanced));
    }

    #[test]
    fn the_active_model_is_always_a_radio_row() {
        let mut s = base();
        s.installed = sm::ALL_STAGES.into_iter().map(|x| (x, Status::Installed)).collect();
        s.active = Stage::Multilingual;
        assert!(s.main_stages().contains(&Stage::Multilingual));
        assert!(!s.more_stages().contains(&Stage::Multilingual));
        s.active = Stage::Fast;
        assert!(s.more_stages().contains(&Stage::Multilingual));
    }

    #[test]
    fn incomplete_vectors_make_the_head_yellow() {
        let mut s = base();
        s.installed = sm::ALL_STAGES.into_iter().map(|x| (x, Status::Installed)).collect();
        s.active = Stage::Balanced;
        s.vectors.push((Stage::Balanced, 5, 10));
        assert_eq!(s.head().0, Signal::Yellow);
    }
}
