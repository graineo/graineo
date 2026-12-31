//! One status for all work: running work (a small spinner and the most important job, "+2" when more are running) and
//! errors of actions (red dot, "Export fehlgeschlagen" / "2 Fehler", until closed). A click opens the list (the
//! compartment "Aktivität" in Photos, elsewhere a small window): the errors with cause, file and buttons, the running
//! work and what was done, which includes every message of the app ([`Notes::message`]; no other surface shows them).
//!
//! When nothing is to be shown the place holds a grey activity symbol (no spinner), so the list can always be found:
//! a click, Window → Activities or [`SHORTCUT`] opens it, then with "Nichts läuft".
//!
//! Only what concerns the user or slows things down shows up in the title bar (always with progress); quiet background
//! work (previews, faces, backup, settings jobs) is listed in the window only, and shows in the bar as text after
//! [`QUIET_SHOWN_AFTER`]. Before that the symbol carries a small static dot: something runs, nothing to watch (no
//! spinner, no moving text, no redraws).
//!
//! Conditions of a single photo (damaged, Sigma-exact unavailable …) are not messages: see `photo_state`.

use eframe::egui;

use crate::{lr, App};

/// Order of importance (first = shown). Three tiers ([`Rank::tier`]): 1 started by the user (export, import,
/// moving, deleting, contact print, a check started by hand), 2 what is visible right now (the opened photo, the
/// previews of the shown folder), 3 background (sync, previews, faces, sidecars, backup).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum Rank {
    Import,
    Export,
    Move,
    Delete,
    ContactPrint,
    /// merging photos (HDR): progress, time still to go, cancellable from the list
    Merge,
    /// work the user started in the settings or the library menu (check, rebuild …)
    Started,
    /// "Beste Fotos" scoring the photos of a view (`scoring_activity.rs`)
    Scoring,
    /// the face model download started with "Laden" (progress, ready, cause of a failure): always visible in the bar
    FaceModel,
    /// the opened photo is loading
    Photo,
    /// previews of the photos visible in the grid
    Visible,
    /// an import halted or waiting for the user (calm: no spinner, still shown in the bar)
    ImportHalted,
    /// the aesthetic scoring is paused (calm, shown in the bar; the list has "Fortsetzen")
    ScoringPaused,
    /// the user paused all background work (calm, always shown in the bar; `bg_pause.rs`)
    BackgroundPaused,
    Library,
    Backup,
    Settings,
    Faces,
    /// detecting series (signatures, grouping)
    Series,
    /// the quiet aesthetic scoring of the library (reading photos in, scoring, learning)
    ScoringBackground,
    /// search vectors of the library (CLIP, quiet background round)
    Vectors,
    /// bitmap masks of pasted settings computed in the background (`raster_fill.rs`)
    Masks,
    /// neural denoising of photos the user left (`ai_denoise_ui.rs`)
    Denoise,
    Previews,
    /// the existing cache is carried to another place (`cache_move_ui.rs`)
    CacheMove,
}

impl Rank {
    pub fn tier(self) -> u8 {
        match self {
            Rank::Import | Rank::Export | Rank::Move | Rank::Delete | Rank::ContactPrint | Rank::Merge | Rank::Started | Rank::Scoring | Rank::FaceModel | Rank::CacheMove => 1,
            Rank::Photo | Rank::Visible => 2,
            // halted: nothing runs, a calm line (the list has "Fortsetzen")
            Rank::ImportHalted => 3,
            _ => 3,
        }
    }

    /// Harmless background work that is not shown in the bar (only in the list) unless it takes very long.
    pub fn quiet(self) -> bool {
        matches!(self, Rank::Backup | Rank::Settings | Rank::Faces | Rank::Series | Rank::ScoringBackground | Rank::Vectors | Rank::Masks | Rank::Denoise | Rank::Previews)
    }
}

/// The section that owns a task in the activity tray.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TaskGroup { Import, Running, Background, Pause }

fn task_group(rank: Rank) -> TaskGroup {
    match rank {
        Rank::Import | Rank::ImportHalted => TaskGroup::Import,
        Rank::BackgroundPaused => TaskGroup::Pause,
        _ if rank.tier() < 3 => TaskGroup::Running,
        _ => TaskGroup::Background,
    }
}

/// What the rail animates: only foreground and visible work pulse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RailSignal { Idle, Background, Running }

pub(crate) fn rail_signal(tasks: &[Task]) -> RailSignal {
    if tasks.iter().any(|t| t.rank.tier() < 3) { RailSignal::Running }
    else if tasks.iter().any(|t| !t.idle()) { RailSignal::Background }
    else { RailSignal::Idle }
}

/// Alpha and requested repaint interval for the rail icon.
pub(crate) fn rail_pulse(signal: RailSignal, time: f64) -> (f32, Option<std::time::Duration>) {
    if signal != RailSignal::Running { return (1.0, None); }
    let phase = time * std::f64::consts::TAU / 1.2;
    (0.8 + 0.2 * (0.5 + 0.5 * phase.sin()) as f32, Some(std::time::Duration::from_millis(100)))
}

/// Shortcut of Window → Activities (`shortcuts.rs`): opens or closes the list behind the status.
pub const SHORTCUT: &str = "activities";

/// What the next frame does with the list behind the status (0: nothing, [`LIST_OPEN`], [`LIST_TOGGLE`]).
static LIST_REQUEST: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
const LIST_OPEN: u8 = 1;
const LIST_TOGGLE: u8 = 2;

/// Open the list behind the status at the next frame (test aid `GRAINEO_IMPORT_LIST_TEST=list@<s>`).
pub fn open_list() {
    LIST_REQUEST.store(LIST_OPEN, std::sync::atomic::Ordering::SeqCst);
}

/// Window → Activities and its shortcut: open the list, or close it when it is open.
pub fn toggle_list() {
    LIST_REQUEST.store(LIST_TOGGLE, std::sync::atomic::Ordering::SeqCst);
}

/// The list's open state after a request of the menu or a test aid.
fn requested_open(open: bool, request: u8) -> bool {
    match request {
        LIST_OPEN => true,
        LIST_TOGGLE => !open,
        _ => open,
    }
}

/// Quiet work that runs longer than this shows in the bar anyway (with its progress).
pub const QUIET_SHOWN_AFTER: std::time::Duration = std::time::Duration::from_secs(300);

/// What the bar shows of all running work: everything except quiet work, which only counts after
/// [`QUIET_SHOWN_AFTER`]. `seen` remembers since when a kind of quiet work has been running.
pub fn top_tasks(all: &[Task], seen: &mut std::collections::HashMap<Rank, sysdirs::clock::Instant>, now: sysdirs::clock::Instant) -> Vec<Task> {
    seen.retain(|r, _| all.iter().any(|t| t.rank == *r));
    for t in all.iter().filter(|t| t.rank.quiet()) {
        seen.entry(t.rank).or_insert(now);
    }
    // (what waits or is paused does not run: only in the list)
    all.iter().filter(|t| !t.idle()).filter(|t| !t.rank.quiet() || seen.get(&t.rank).is_some_and(|s| now.duration_since(*s) >= QUIET_SHOWN_AFTER)).cloned().collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub rank: Rank,
    /// the full status (title bar, its tooltip)
    pub text: String,
    /// the row of the list when the work describes itself; else it is made from `text` ([`Task::list_row`])
    pub row: Option<crate::activity_row::Row>,
    /// the chore of the planner it shows: its state (waits, paused) and its buttons come from there (`bg_pause.rs`)
    pub chore: Option<library::upkeep::Chore>,
}

impl Task {
    pub fn new(rank: Rank, text: String) -> Task {
        Task { rank, text, row: None, chore: None }
    }

    pub fn with_row(mut self, row: crate::activity_row::Row) -> Task {
        self.row = Some(row);
        self
    }

    pub fn of(mut self, chore: library::upkeep::Chore) -> Task {
        self.chore = Some(chore);
        self
    }

    /// Does the row say that nothing runs right now (waits, paused)?
    fn idle(&self) -> bool {
        self.chore.is_some() && self.list_row().state != crate::activity_row::State::Running
    }

    /// The row of the activity list.
    pub fn list_row(&self) -> crate::activity_row::Row {
        self.row.clone().unwrap_or_else(|| crate::activity_row::Row::from_text(&self.text))
    }
}

/// Width of the status in the title bar (points): a symbol and a short word with the progress; the full text is the
/// tooltip and the list behind a click (1.7: no long sentences next to import and export).
const WIDTH: f32 = 230.0;
/// Width of the window that opens on a click (the full texts).
const LIST_WIDTH: f32 = 420.0;

/// Short word for a kind of work in the title bar.
fn rank_word(rank: Rank) -> &'static str {
    match rank {
        Rank::Import | Rank::ImportHalted => "Import",
        Rank::Export => "Export",
        Rank::Move => "Verschieben",
        Rank::CacheMove => "Zwischenspeicher",
        Rank::Delete => "Löschen",
        Rank::ContactPrint => "Papiervergleich",
        Rank::Merge => "Zusammenfügen",
        Rank::Started => "Arbeit läuft",
        Rank::FaceModel => "Gesichtsmodell",
        Rank::Photo => "Foto lädt",
        Rank::Visible | Rank::Previews => "Vorschauen",
        Rank::Library => "Bibliothek",
        Rank::Backup => "Sicherung",
        Rank::Settings => "Einstellungen",
        Rank::Faces => "Gesichter",
        Rank::Series => "Serien",
        Rank::Vectors => "Suchvektoren",
        Rank::Masks => "Masken",
        Rank::Denoise => "KI-Entrauschen",
        Rank::Scoring | Rank::ScoringBackground => "Bewertung",
        Rank::ScoringPaused => "Bewertung pausiert",
        Rank::BackgroundPaused => "Hintergrundarbeit pausiert",
    }
}

/// The progress inside a status text, short: "12 von 400" → "12/400", "noch 37" → "37", "45 %" → "45 %"
/// (numbers keep their thousands spaces); `None` without one.
pub fn progress_of(text: &str) -> Option<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    // a lone separator ("·") is no number (it would hide the count after it)
    let num = |w: &str| {
        let t = w.trim_end_matches([',', ':', '·']);
        !t.is_empty() && t.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '\u{202f}' || c == '\u{a0}')
    };
    // a number may be written in groups with spaces ("39 165"): join the groups that follow
    let number_at = |i: usize| -> (String, usize) {
        let mut out = words[i].trim_end_matches([',', ':', '·']).to_string();
        let mut j = i + 1;
        while j < words.len() && words[j].len() == 3 && words[j].chars().all(|c| c.is_ascii_digit()) {
            out.push(' ');
            out.push_str(words[j]);
            j += 1;
        }
        (out, j)
    };
    for (i, w) in words.iter().enumerate() {
        if num(w) && (i == 0 || !num(words[i - 1])) {
            let (a, j) = number_at(i);
            if j + 1 < words.len() && matches!(words[j], "von" | "of" | "de" | "sur" | "/") && num(words[j + 1]) {
                let (b, _) = number_at(j + 1);
                return Some(format!("{a}/{b}"));
            }
            if words.get(j).is_some_and(|x| x.starts_with('%')) {
                return Some(format!("{a} %"));
            }
            if i > 0 && matches!(words[i - 1], "noch" | "left:" | "restantes:") || words.get(j).is_some_and(|x| matches!(*x, "left" | "restantes")) {
                return Some(a);
            }
        }
    }
    None
}

/// A message shortened for the title bar: the part before a long explanation (" … ", " – ", ": "); the full text
/// is the tooltip. Never cut inside: what does not fit is left out by `fit_label` (only the dot stays).
pub fn short_text(text: &str) -> String {
    let mut t = text.trim().to_string();
    for sep in [" … ", " – ", ": "] {
        if let Some((head, _)) = t.split_once(sep) {
            t = if sep == " … " { format!("{head} …") } else { head.to_string() };
            break;
        }
    }
    t
}

/// A label of the status that is shown whole or not at all: in a narrow window only the dot (or spinner) stays and
/// the tooltip carries the text, never a text shortened with "…".
fn fit_label(ui: &mut egui::Ui, text: impl Into<String>, color: egui::Color32) {
    let rich = egui::RichText::new(text.into()).small().color(color);
    let galley = egui::WidgetText::from(rich.clone()).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Small);
    if galley.size().x <= ui.available_width() + 0.5 {
        ui.add(egui::Label::new(rich).selectable(false));
    }
}

/// Width of a small label of the status.
fn label_width(ui: &egui::Ui, text: &str) -> f32 {
    let rich = egui::RichText::new(text).small();
    egui::WidgetText::from(rich).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Small).size().x
}

/// The running work after a message, separated by "·" (and a spinner): both or neither – never a lone "·" when the text
/// does not fit whole.
fn work_after(ui: &mut egui::Ui, text: String, spinner: bool) {
    let gap = ui.spacing().item_spacing.x;
    let need = label_width(ui, "·") + gap + if spinner { 9.0 + gap } else { 0.0 } + label_width(ui, &text);
    if need > ui.available_width() + 0.5 {
        return;
    }
    ui.add(egui::Label::new(egui::RichText::new("·").small().color(lr::TEXT_DIM())).selectable(false));
    if spinner {
        calm_spinner(ui, 9.0, lr::TEXT_DIM().gamma_multiply(0.8));
    }
    fit_label(ui, text, lr::TEXT_DIM());
}

/// The running work in the title bar: the word of the first task with its progress, "+n" for the others.
pub fn short_summary(tasks: &[Task]) -> Option<String> {
    let first = tasks.first()?;
    let mut t = crate::tr(rank_word(first.rank)).to_string();
    // paused: the word says it all (no numbers that do not move)
    let progress = if matches!(first.rank, Rank::ScoringPaused | Rank::BackgroundPaused) { None } else { progress_of(&first.text) };
    match progress {
        Some(p) => {
            t.push(' ');
            t.push_str(&p);
        }
        // an import without numbers says what it waits for or why it stopped ("Import angehalten: Ziel voll"); a job
        // the user started says its step ("Ordner werden gelesen …" instead of a bare "Arbeit läuft", report
        // 1.9.3-test.1: the step of "+" was only in the log)
        None if matches!(first.rank, Rank::Import | Rank::ImportHalted | Rank::Started) => t = short_text(&first.text),
        None => {}
    }
    if tasks.len() > 1 {
        t.push_str(&format!("  +{}", tasks.len() - 1));
    }
    Some(t)
}

/// The running work for the title bar's tooltip, one short line each: name, and the time still to go when known
/// ("Bewertung · noch etwa 41 min"). The long texts are the list's.
fn brief_texts(tasks: &[Task]) -> String {
    tasks.iter().map(|t| t.list_row().brief()).collect::<Vec<_>>().join("\n")
}

/// The tooltip of the status while it shows running work: only what the status does not show itself, i.e. the time
/// still to go of the first task and the other tasks behind "+n"; else just what a click does.
fn running_tip(tasks: &[Task]) -> String {
    let rows: Vec<_> = tasks.iter().map(Task::list_row).collect();
    if rows.len() == 1 && rows[0].brief() == rows[0].name {
        return lr::with_shortcut("Aktivitäten", SHORTCUT);
    }
    rows.iter().map(|r| r.brief()).collect::<Vec<_>>().join("\n")
}

/// The status's tooltip, only while the list is closed: the open list already says all of it.
fn tip_closed(ui: &egui::Ui, resp: &egui::Response, tip: &str, open: bool) {
    if !open {
        lr::hover_tip(ui, resp, tip);
    }
}

/// Messages of the library sync name the whole path of a root folder ("Abgleich /Volumes/…/Pictures/ …"):
/// shortened to the name the library shows for it ("Abgleich · Pictures (NAS)"), then translated.
pub fn short_message(msg: &str, roots: &[(&str, &str)]) -> String {
    let hit = roots
        .iter()
        .filter(|(p, _)| !p.is_empty())
        .filter_map(|(p, n)| {
            let bare = p.trim_end_matches('/');
            [*p, bare].into_iter().find(|x| !x.is_empty() && msg.contains(x)).map(|x| (x, *n))
        })
        .max_by_key(|(x, _)| x.len());
    match hit {
        Some((path, name)) => {
            if let Some(rest) = msg.strip_prefix("Abgleich ") {
                if rest.trim_end_matches(" …").trim_end_matches('/') == path.trim_end_matches('/') {
                    return crate::trf!("Abgleich · {a}", a = name);
                }
            }
            crate::menu::i18n::tr_msg(&msg.replacen(path, name, 1)).into_owned()
        }
        None => crate::menu::i18n::tr_msg(msg).into_owned(),
    }
}

/// Text in the title bar: the first task, "+n" for the others.
pub fn summary(tasks: &[Task]) -> Option<String> {
    let first = tasks.first()?;
    Some(if tasks.len() > 1 { format!("{}  +{}", first.text, tasks.len() - 1) } else { first.text.clone() })
}

impl App {
    /// All background work that is running right now, most important first.
    pub(crate) fn activities(&self) -> Vec<Task> {
        let mut v = self.lib.activities();
        // previews of the visible grid only count while the grid is shown
        let grid = self.in_grid();
        v.retain(|t| t.rank != Rank::Visible || grid);
        if let Some(t) = self.export_task() {
            v.push(t);
        }
        if let Some((done, total)) = self.multi.progress() {
            v.push(Task::new(Rank::Started, crate::trf!("Einstellungen übertragen: {k} von {n}", k = crate::library_ui::thousands(done), n = crate::library_ui::thousands(total))));
        }
        if let Some(t) = self.auto_text() {
            v.push(Task::new(Rank::Started, t));
        }
        let previews = self.thumbnails_waiting();
        if previews > 0 {
            v.push(Task::new(Rank::Previews, crate::trf!("Vorschauen nach Bearbeitung: noch {n}", n = crate::library_ui::thousands(previews))));
        }
        let edited = crate::edited_thumbs::open();
        if edited > 0 {
            v.push(Task::new(Rank::Previews, crate::trf!("Vorschauen nach Bearbeitung: noch {n}", n = crate::library_ui::thousands(edited))).of(library::upkeep::Chore::Developed));
        }
        v.extend(crate::scoring_activity::tasks());
        v.extend(crate::raster_fill::tasks());
        v.extend(crate::cache_move_ui::tasks());
        v.extend(crate::foreign_ui_jobs::tasks());
        v.extend(crate::apple_photos_off::tasks());
        v.extend(crate::bg_pause::task());
        if let Some(t) = crate::prefs::work_status() {
            v.push(Task::new(Rank::Settings, t));
        }
        if let Some(t) = reread_text() {
            v.push(Task::new(Rank::Started, t));
        }
        if let Some((done, total)) = library::sidecar_import::progress() {
            v.push(Task::new(Rank::Library, crate::trf!("Begleitdateien einlesen: noch {n}", n = crate::library_ui::thousands(total - done))).of(library::upkeep::Chore::Sidecars));
        }
        let waiting = self.lib.sidecars_waiting();
        if waiting > 0 {
            v.push(Task::new(Rank::Previews, crate::trf!("Begleitdateien: noch {n}", n = crate::library_ui::thousands(waiting))));
        }
        crate::embed_ui::activity_tasks(&mut v);
        let changed = crate::preview_renew::open();
        if changed > 0 {
            v.push(Task::new(Rank::Previews, crate::trf!("Vorschauen: noch {a}", a = crate::library_ui::thousands(changed))).of(library::upkeep::Chore::Developed));
        }
        let small = crate::preview_regrow::open();
        if small > 0 {
            v.push(Task::new(Rank::Previews, crate::trf!("Vorschauen vergrößern: noch {n}", n = crate::library_ui::thousands(small))).of(library::upkeep::Chore::Developed));
        }
        if let Some((done, total)) = crate::sigma_refresh::progress() {
            let n = crate::library_ui::thousands(total - done);
            v.push(Task::new(Rank::Previews, if crate::sigma_refresh::film_stage_running() { crate::trf!("Film-Vorschauen erneuern: noch {n}", n = n) } else if crate::sigma_refresh::look_stage_running() { crate::trf!("Kamera-Look-Vorschauen erneuern: noch {n}", n = n) } else if crate::sigma_refresh::color_stage_running() { crate::trf!("Farb-Vorschauen erneuern: noch {n}", n = n) } else { crate::trf!("Foveon-Vorschauen erneuern: noch {n}", n = n) }).of(library::upkeep::Chore::Developed));
        }
        if let Some((true, text)) = crate::remote_access::activity() {
            v.push(Task::new(Rank::Started, text));
        }
        if crate::delete::running() {
            v.push(Task::new(Rank::Delete, crate::delete::status_text()));
        }
        if self.lib.pairs_running() {
            v.push(Task::new(Rank::Delete, crate::tr("Doppelte JPEGs entfernen").to_string()));
        }
        v.extend(crate::hdr_ui::checking_text().map(|t| Task::new(Rank::Merge, t)));
        v.extend(crate::photo_copy::working_text().map(|t| Task::new(Rank::Export, t)));
        for (t, _, row) in crate::hdr_ui::activities() {
            v.push(Task::new(Rank::Merge, t).with_row(row));
        }
        // SFD bracket (X3I) being merged while the photo opens
        for j in develop::sfd::jobs() {
            let name = j.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let p = (j.progress * 100.0).floor() as u32;
            let rest = j.remaining_secs().map(|r| crate::dialog::duration(std::time::Duration::from_secs_f32(r.max(1.0))));
            let t = match &rest {
                Some(r) => crate::trf!("SFD {a} {p} % · noch etwa {t}", a = name, p = p, t = r),
                None => crate::trf!("SFD {a} {p} %", a = name, p = p),
            };
            let row = crate::activity_row::Row::new(crate::tr("Zusammenfügen")).percent(j.progress).rest(rest).tip(name);
            v.push(Task::new(Rank::Merge, t).with_row(row));
        }
        if self.darkroom.contact.an && self.darkroom.contact.computing() {
            v.push(Task::new(Rank::ContactPrint, crate::tr("Papiervergleich wird berechnet").to_string()));
        }
        // neural denoising of the photo on screen (percent, time still to go), also with the panel closed
        let current = self.current.as_ref().and_then(|c| self.entries.get(c.index)).map(|e| e.path.clone());
        v.extend(crate::ai_denoise_ui::tasks(current.as_deref()));
        if !self.in_grid() {
            if let Some(e) = self.loading.and_then(|i| self.entries.get(i)) {
                v.push(Task::new(Rank::Photo, crate::trf!("Lädt {a}", a = e.name)));
            }
        }
        let mut v = crate::bg_pause::with_state(v);
        v.sort_by_key(|t| t.rank);
        v
    }

    /// Run once per frame, even when the activity tray is closed.
    pub(crate) fn activity_tick(&mut self, ctx: &egui::Context) {
        crate::bg_pause::test_tick(ctx);
        let now = ctx.input(|i| i.time);
        self.lib.cache_place_tick(now);
        crate::cache_move_ui::tick(ctx, now);
        if crate::series_job::take_finished() {
            let n = self.lib.unreviewed_series();
            let text = if n > 0 { engine::text!("Serien gesucht · {n} ungesichtet", n = crate::library_ui::thousands(n)) } else { engine::text::Text::of("Serien gesucht · keine ungesichtet") };
            self.notes.complete(text, now, None);
        }
        while let Some((result, cancelled)) = crate::apple_photos_off::take_activity_result() {
            match result {
                Ok(n) => {
                    let photos = crate::activity_done::count(n, "Foto", "Fotos");
                    let text = if cancelled { engine::text!("Apple Fotos: Entfernen nach {a} abgebrochen", a = photos) } else { engine::text!("Apple Fotos: {a} aus graineo entfernt", a = photos) };
                    self.notes.complete(text, now, None);
                }
                Err(error) => self.notes.fault(Fault::new(crate::tr("Apple-Fotos-Entfernen fehlgeschlagen"), error)),
            }
        }
        while let Some(result) = crate::foreign_ui_jobs::take_activity_report() {
            match result {
                Ok(report) => self.notes.complete(crate::foreign_ui_model::result_text(&report), now, None),
                Err(error) => self.notes.fault(Fault::new(crate::tr("Übernahme fehlgeschlagen"), error)),
            }
        }
        let request = LIST_REQUEST.swap(0, std::sync::atomic::Ordering::SeqCst);
        let all = self.activities();
        let test_open = engine::env::var("GRAINEO_ACTIVITY_OPEN").ok().map(|v| match v.as_str() {
            "auto" => self.auto_text().is_some(),
            "upkeep" => self.lib.post_processing(),
            "scoring" => all.iter().any(|t| crate::scoring_activity::is_scoring(t.rank)),
            "pause" => crate::bg_pause::paused(),
            "work" => all.len() >= 3,
            _ => !self.notes.faults.is_empty(),
        }) == Some(true) && engine::env::var_os("GRAINEO_DATA_DIR").is_some() && !self.notes.test_opened;
        // the areas (darkroom, Print) have the Activity fach on their left rail like Photos
        let view = self.area_view();
        let state = self.placement.view(view);
        let side = state.side(crate::workspace::ToolTab::Activity);
        let visible = if side == crate::panel_zones::Side::Left {
            let open = if view.is_area() { self.rail_left_open() } else { state.left_open() };
            open && state.left_tool() == Some(crate::workspace::ToolTab::Activity)
        } else {
            self.show_right && state.right_tool() == crate::workspace::ToolTab::Activity
        };
        if test_open { self.notes.test_opened = true; }
        if request == LIST_TOGGLE && visible && !test_open {
            if side == crate::panel_zones::Side::Left { if view.is_area() { self.toggle_left_rail(); } else { self.set_left_open(false); } } else { self.set_right_open(false); }
        } else if (request != 0 || test_open) && !visible {
            self.leave_full_preview(ctx, "activity");
            if view.is_area() { self.choose_area_tool(Some(crate::workspace::ToolTab::Activity)); } else { self.choose_tool(crate::workspace::ToolTab::Activity); }
        }
    }
}

/// A completed row changes only at the next minute, hour, or day boundary.
fn done_time(elapsed: f64) -> (String, f64) {
    let seconds = elapsed.max(0.0);
    let (text, unit) = if seconds < 60.0 {
        (crate::tr("gerade eben").to_string(), 60.0)
    } else if seconds < 3600.0 {
        (crate::trf!("vor {n} Min.", n = (seconds / 60.0) as u64), 60.0)
    } else if seconds < 86400.0 {
        (crate::trf!("vor {n} Std.", n = (seconds / 3600.0) as u64), 3600.0)
    } else if seconds < 172800.0 {
        (crate::tr("vor 1 Tag").to_string(), 86400.0)
    } else {
        (crate::trf!("vor {n} Tagen", n = (seconds / 86400.0) as u64), 86400.0)
    };
    (text, unit - seconds % unit)
}

/// Collapse consecutive equal messages, keeping the latest time and target.
fn grouped_done(entries: impl IntoIterator<Item = crate::activity_done::Entry>) -> Vec<(crate::activity_done::Entry, usize)> {
    let mut groups: Vec<(crate::activity_done::Entry, usize)> = Vec::new();
    for entry in entries {
        if let Some((last, count)) = groups.last_mut().filter(|(last, _)| last.text == entry.text) {
            *last = entry;
            *count += 1;
        } else {
            groups.push((entry, 1));
        }
    }
    groups
}

fn activity_section(ui: &mut egui::Ui, key: &'static str, title: &'static str, card: bool, add: impl FnOnce(&mut egui::Ui)) {
    if card {
        // a card of the column of the fach (`activity_panel`), like the sections of Info
        crate::sections::Section::local(key, title).card().show(ui, add);
    } else {
        crate::sections::Section::local(key, title).default_open(true).show(ui, add);
    }
}

impl App {
    /// Activity rows are shared by the existing popup and the new tray.
    fn activity_content(&mut self, ui: &mut egui::Ui, all: &[Task], include_import_results: bool) -> bool {
        let mut action = None;
        let mut close_list = false;
        let auto_text = self.auto_text();
        let running = all.iter().filter(|t| matches!(task_group(t.rank), TaskGroup::Running | TaskGroup::Import)).count();
        let mut section = crate::sections::Section::local("activity-running", "Läuft").value(running.to_string());
        if !include_import_results { section = section.card(); }
        if running == 0 { section = section.default_open(false); }
        section.show(ui, |ui| {
            if self.lib.import_list_ui(ui, include_import_results) { close_list = true; }
            for t in all.iter().filter(|t| task_group(t.rank) == TaskGroup::Running) {
                self.activity_task_row(ui, t, auto_text.as_ref(), &mut action, true);
            }
        });
        if all.iter().any(|t| task_group(t.rank) == TaskGroup::Background) || crate::bg_pause::paused() {
        activity_section(ui, "activity-background", "Hintergrund", !include_import_results, |ui| {
            for t in all.iter().filter(|t| task_group(t.rank) == TaskGroup::Background) {
                let top = ui.cursor().top();
                self.activity_task_row(ui, t, auto_text.as_ref(), &mut action, true);
                let rect = egui::Rect::from_min_max(egui::pos2(ui.min_rect().left(), top), egui::pos2(ui.min_rect().right(), ui.cursor().top()));
                if t.rank == Rank::Series && ui.is_rect_visible(rect) && crate::series_job::display_active() {
                    ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
                }
            }
            if crate::bg_pause::paused() { ui.label(egui::RichText::new(crate::tr("Hintergrundarbeit pausiert")).small().color(lr::TEXT_DIM())); }
        });
        }
        let cache_missing = crate::cache_place::missing();
        if !self.notes.faults.is_empty() || cache_missing.is_some() {
        activity_section(ui, "activity-errors", "Fehler", !include_import_results, |ui| {
            // the chosen place of the cache is not there: one line, one way out; gone as soon as the drive is back
            if let Some(drive) = &cache_missing {
                let line = if crate::cache_place::mismatch() { crate::tr("Zwischenspeicher gehört zu einer anderen Bibliothek").to_string() } else { format!("{} · {}", crate::tr("Zwischenspeicher nicht erreichbar"), drive) };
                ui.label(egui::RichText::new(line).font(lr::semibold(12.5)).color(lr::TEXT_STRONG()));
                if lr::secondary_button(ui, None, "Ort ändern …").clicked() { action = Some(Click::ChangeCachePlace); }
            }
            for (n, f) in self.notes.faults.iter().enumerate() {
                ui.label(egui::RichText::new(&f.title).font(lr::semibold(12.5)).color(lr::TEXT_STRONG()));
                if !f.cause.is_empty() { ui.add(egui::Label::new(egui::RichText::new(&f.cause).color(lr::TEXT())).wrap()); }
                if !f.subject.is_empty() { ui.add(egui::Label::new(egui::RichText::new(&f.subject).small().color(lr::TEXT_DIM())).wrap()); }
                ui.horizontal_wrapped(|ui| {
                    if f.retry.is_some() && lr::secondary_button(ui, None, "Erneut versuchen").clicked() { action = Some(Click::Retry(n)); }
                    if f.reveal.is_some() && lr::secondary_button(ui, None, crate::system::show_label()).clicked() { action = Some(Click::Reveal(n)); }
                    if lr::secondary_button(ui, None, "Schließen").clicked() { action = Some(Click::Close(n)); }
                });
            }
        });
        }
        if self.notes.history.entries().next().is_some() {
            let entries = grouped_done(self.notes.history.entries().cloned());
            let mut section = crate::sections::Section::local("activity-done", "Erledigt").menu_entries(&["Leeren"]);
            if !include_import_results { section = section.card(); }
            let response = section.show(ui, |ui| {
                for (i, (entry, count)) in entries.iter().rev().enumerate() {
                    if i > 0 { ui.separator(); }
                    let elapsed = (ui.input(|i| i.time) - entry.at).max(0.0);
                    let (when, next) = done_time(elapsed);
                    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(next.max(0.01)));
                    let shown = crate::show_text(&entry.text);
                    let text = if *count > 1 { format!("{} ×{}", shown, count) } else { shown };
                    let time_width = ui.painter().layout_no_wrap(when.clone(), egui::TextStyle::Small.resolve(ui.style()), lr::TEXT_DIM()).size().x;
                    let left_width = (ui.available_width() - time_width - 12.0).max(30.0);
                    let mut show = false;
                    lr::split_row(ui, 22.0, left_width, |ui| {
                        ui.horizontal(|ui| {
                            dot(ui, lr::TEXT_DIM());
                            let label = egui::Label::new(&text).wrap();
                            let response = ui.add(if entry.target.is_some() { label.sense(egui::Sense::click()) } else { label });
                            if entry.target.is_some() { lr::hover_tip(ui, &response, crate::tr("Zeigen")); }
                            show = response.clicked();
                        });
                    }, |ui| { ui.label(egui::RichText::new(&when).small().color(lr::TEXT_DIM())); });
                    if show {
                        match &entry.target {
                            Some(crate::activity_done::Target::Import(id)) => self.lib.show_session_import_result(id),
                            Some(crate::activity_done::Target::Directory(path)) => crate::system::show(path),
                            None => {}
                        }
                    }
                }
            });
            if response.menu_entry == Some(0) { self.notes.history.clear(); }
        }
        let retry = matches!(&action, Some(Click::Retry(_)));
        self.activity_apply_action(action);
        close_list || retry
    }

    /// The exports waiting in the queue, one row each: "Wartet · Ziel: …" and ✕ to take it out of the queue.
    fn export_waiting_rows(&self, ui: &mut egui::Ui, action: &mut Option<Click>) {
        for o in self.export_queue.waiting() {
            let count = if o.count == 1 { crate::tr("1 Foto").to_string() } else { crate::trf!("{n} Fotos", n = o.count) };
            let row = crate::activity_row::Row { count: Some(count), ..crate::activity_row::Row::new(o.label.clone()).waiting(crate::trf!("Wartet · Ziel: {d}", d = sysdirs::display_path(&o.dir))) };
            if crate::activity_row::show(ui, &row, &[(lr::Icon::X, crate::tr("Aus der Warteschlange nehmen"))]).is_some() {
                *action = Some(Click::CancelExportOrder(o.id));
            }
        }
    }

    fn activity_apply_action(&mut self, action: Option<Click>) {
        match action {
            Some(Click::Close(n)) => { self.notes.faults.remove(n); }
            Some(Click::CancelReread) => crate::library_ui::metadata_reread_ui::cancel(),
            Some(Click::CancelAuto) => self.auto_multi.cancel(),
            Some(Click::CancelExport) => self.export_cancel(None),
            Some(Click::CancelExportOrder(id)) => self.export_cancel(Some(id)),
            Some(Click::PauseExport(paused)) => {
                self.export_queue.set_paused(paused);
                self.export_start_next();
            }
            Some(Click::CancelMerge) => { crate::hdr_ui::cancel_all(); develop::sfd::cancel_all(); }
            Some(Click::CancelMasks) => crate::raster_fill::cancel(),
            Some(Click::CancelDenoise) => rawdev::ai_denoise::cancel_left(),
            Some(Click::CacheToggle) => crate::cache_move_ui::toggle(),
            Some(Click::CacheCancel) => crate::cache_move_ui::ask_cancel(),
            Some(Click::ChangeCachePlace) => crate::prefs::open_row("Speicher", crate::tr("Ort")),
            Some(Click::Reveal(n)) => if let Some(p) = self.notes.faults[n].reveal.clone() { crate::system::show(&p); },
            Some(Click::Retry(n)) => {
                let f = self.notes.faults.remove(n);
                if let Some(Retry::Export(paths)) = f.retry {
                    let indices: Vec<_> = paths.iter().filter_map(|p| self.entries.iter().position(|e| e.path == *p)).collect();
                    if !indices.is_empty() {
                        self.export_names_ui.again = true;
                        self.export(indices);
                    }
                }
                self.notes.open = false;
            }
            None => {}
        }
    }

    fn activity_task_row(&mut self, ui: &mut egui::Ui, task: &Task, auto_text: Option<&String>, action: &mut Option<Click>, export_cancel: bool) {
        let row = task.list_row();
        let cancel = [(lr::Icon::X, crate::tr("Abbrechen"))];
        if task.rank == Rank::Export {
            // the queue's pause and the running export's cancel (export_queue.rs)
            let cancelling = engine::jobs::EXPORT_CANCEL.load(std::sync::atomic::Ordering::SeqCst);
            let paused = self.export_queue.paused();
            let pause = if paused { (lr::Icon::Play, crate::tr("Export fortsetzen")) } else { (lr::Icon::Pause, crate::tr("Export pausieren")) };
            let buttons: Vec<(lr::Icon, &str)> = if !export_cancel { Vec::new() } else if cancelling { vec![pause] } else { vec![pause, cancel[0]] };
            match crate::activity_row::show(ui, &row, &buttons) {
                Some(0) => *action = Some(Click::PauseExport(!paused)),
                Some(_) => *action = Some(Click::CancelExport),
                None => {}
            }
            // the orders waiting behind it, each with ✕ (in the fach; the list of the popup has no buttons)
            if export_cancel {
                self.export_waiting_rows(ui, action);
            }
        } else if task.rank == Rank::Started && Some(&task.text) == reread_text().as_ref() {
            if crate::activity_row::show(ui, &row, &cancel).is_some() { *action = Some(Click::CancelReread); }
        } else if task.rank == Rank::Started && Some(&task.text) == auto_text {
            if crate::activity_row::show(ui, &row, &cancel).is_some() { *action = Some(Click::CancelAuto); }
        } else if matches!(task.rank, Rank::Library | Rank::Started) && self.lib.post_processing() && task.text.starts_with(crate::tr("Aufnahmedaten")) {
            let (enabled, tip) = crate::upkeep::button_state();
            let buttons: &[(lr::Icon, &str)] = if enabled { &[(lr::Icon::Flash, tip)] } else { &[] };
            if crate::bg_pause::chore_row(ui, task, &row, buttons).is_some() { crate::upkeep::request_fast(); }
        } else if crate::scoring_activity::is_scoring(task.rank) {
            crate::scoring_activity::list_row(ui, task);
        } else if crate::foreign_ui_jobs::is_ours(task) {
            crate::foreign_ui_jobs::list_row(ui, task);
        } else if crate::library_ui::photo_copy_ui::is_ours(task) {
            self.lib.photo_copy_row(ui, task);
        } else if crate::apple_photos_off::is_ours(task) {
            crate::apple_photos_off::list_row(ui, task);
        } else if task.rank == Rank::Merge {
            if crate::activity_row::show(ui, &row, &cancel).is_some() { *action = Some(Click::CancelMerge); }
        } else if task.rank == Rank::CacheMove {
            match crate::activity_row::show(ui, &row, &crate::cache_move_ui::buttons()) {
                Some(0) => *action = Some(Click::CacheToggle),
                Some(_) => *action = Some(Click::CacheCancel),
                None => {}
            }
        } else if task.rank == Rank::Masks {
            if crate::bg_pause::chore_row(ui, task, &row, &cancel).is_some() { *action = Some(Click::CancelMasks); }
        } else if task.rank == Rank::Denoise {
            if crate::bg_pause::chore_row(ui, task, &row, &cancel).is_some() { *action = Some(Click::CancelDenoise); }
        } else {
            crate::bg_pause::chore_row(ui, task, &row, &[]);
        }
    }

    pub(crate) fn activity_panel(&mut self, ui: &mut egui::Ui, side: crate::panel_zones::Side) {
        let all = self.activities();
        let import = self.lib.import_note_id().map(str::to_owned);
        self.notes.mark_seen(import);
        // the parts are cards of one column (as the sections of Info), one scroll bar for all of them
        // with the quiet fill below the last card down to the bottom, as in Develop
        let host = crate::sections::host::TrayHost::new(ui).id_salt(("activity-tray", side == crate::panel_zones::Side::Left)).no_sticky().home(side, 0.0);
        host.show(ui, |ui| {
            self.activity_content(ui, &all, false);
            ((), false)
        });
    }
}

enum Click {
    /// show the window of an import running in the background
    /// cancel the running merges (HDR)
    CancelMerge,
    /// cancel "Metadaten neu einlesen"
    CancelReread,
    /// cancel the masks computed in the background (raster_fill.rs)
    CancelMasks,
    /// give up the neural denoising of the photos left
    CancelDenoise,
    /// open Settings → Storage (the place of the cache)
    ChangeCachePlace,
    /// pause / go on with the move of the cache
    CacheToggle,
    /// cancel the move of the cache (asks first)
    CacheCancel,
    /// cancel an automatic setting for a selection (auto_multi.rs)
    CancelAuto,
    CancelExport,
    /// take one waiting export out of the queue (its order id)
    CancelExportOrder(u64),
    /// pause (true) or resume the export queue
    PauseExport(bool),
    Retry(usize),
    Reveal(usize),
    Close(usize),
}

impl App {
    /// Status text of a running automatic setting for a selection (`None`: none runs).
    fn auto_text(&self) -> Option<String> {
        let (title, done, total) = self.auto_multi.progress()?;
        Some(crate::trf!("{t}: {k} von {n}", t = title, k = crate::library_ui::thousands(done), n = crate::library_ui::thousands(total)))
    }
}

/// Status text of a running "Metadaten neu einlesen" (`None`: none runs).
fn reread_text() -> Option<String> {
    let (done, total) = crate::library_ui::metadata_reread_ui::progress()?;
    Some(crate::trf!("Metadaten neu einlesen: {k} von {n}", k = crate::library_ui::thousands(done), n = crate::library_ui::thousands(total)))
}

/// Width of the activity symbol (points).
const SYMBOL: f32 = 16.0;

/// The activity symbol of the idle status: grey like the other symbols of the top bar, brighter under the pointer or
/// while its list is open; `quiet`: a small dot at its upper right (quiet background work runs).
fn symbol(ui: &mut egui::Ui, hover: bool, quiet: bool, open: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(SYMBOL, SYMBOL), egui::Sense::hover());
    let color = if hover || open { lr::TEXT() } else { lr::TEXT_DIM() };
    lr::paint_icon(ui.painter(), rect, lr::Icon::Pulse, color);
    if quiet {
        ui.painter().circle_filled(rect.right_top() + egui::vec2(-1.0, 2.0), 2.5, color);
    }
}

/// Small filled dot in a row (red: error, green: done).
fn dot(ui: &mut egui::Ui, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(7.0, 7.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
}

/// What "Try again" repeats.
#[derive(Clone, Debug, PartialEq)]
pub enum Retry {
    /// export these photos again (same settings and destination)
    Export(Vec<std::path::PathBuf>),
}

/// A failed piece of work started by the user (export, moving …).
#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    /// short, e.g. "Export fehlgeschlagen"
    pub title: String,
    /// one sentence: why
    pub cause: String,
    /// affected file, folder or count
    pub subject: String,
    /// "Show in Finder"
    pub reveal: Option<std::path::PathBuf>,
    pub retry: Option<Retry>,
}

impl Fault {
    pub fn new(title: impl Into<String>, cause: impl Into<String>) -> Fault {
        Fault { title: title.into(), cause: cause.into(), subject: String::new(), reveal: None, retry: None }
    }

    /// From a free message ("Einstellungen nicht gespeichert: <Grund>"): before the first colon the title, after it
    /// the cause.
    pub fn from_message(text: &str) -> Fault {
        match text.split_once(": ") {
            Some((title, cause)) if title.chars().count() <= 48 && !cause.trim().is_empty() => Fault::new(title.trim(), first_upper(cause.trim())),
            _ => Fault::new(text.trim(), ""),
        }
    }
}

fn first_upper(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Develop settings or ratings that could not be written to the library: a fault in the status (once per error
/// text), another try every 30 s.
pub fn watch_unsaved(notes: &mut Notes) {
    static SEEN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    static LAST_TRY: std::sync::Mutex<Option<sysdirs::clock::Instant>> = std::sync::Mutex::new(None);
    let n = library::store::unsaved();
    let mut seen = SEEN.lock().unwrap_or_else(|x| x.into_inner());
    if n == 0 {
        *seen = None;
        return;
    }
    let e = library::store::last_error().unwrap_or_default();
    if seen.as_deref() != Some(e.as_str()) {
        *seen = Some(e.clone());
        notes.fault(Fault::new(crate::tr("Bearbeitung nicht gespeichert"), crate::trf!("{n} Änderungen warten, graineo versucht es erneut. {e}", n = n, e = crate::menu::i18n::tr_msg(&e))));
    }
    let mut last = LAST_TRY.lock().unwrap_or_else(|x| x.into_inner());
    if last.is_none_or(|t| t.elapsed().as_secs() >= 30) {
        *last = Some(sysdirs::clock::Instant::now());
        library::store::retry_unsaved();
    }
}

/// Results of work for the status in the title bar.
#[derive(Default)]
pub struct Notes {
    pub(crate) history: crate::activity_done::History,
    pub(crate) unseen_fault: bool,
    seen_import: Option<String>,
    /// errors, oldest first; they stay until closed
    pub faults: Vec<Fault>,
    /// the window below the status is open
    pub open: bool,
    test_opened: bool,
    /// since when each kind of quiet work runs (see [`top_tasks`])
    seen: std::collections::HashMap<Rank, sysdirs::clock::Instant>,
}

impl Notes {
    pub(crate) fn unseen(&self, import: Option<&str>) -> bool {
        self.unseen_fault || self.history.unseen() || import.is_some_and(|s| self.seen_import.as_deref() != Some(s))
    }
    /// The newest entry under "Erledigt", as shown.
    #[cfg(test)]
    pub(crate) fn last_done(&self) -> Option<String> {
        self.history.entries().next_back().map(|e| crate::show_text(&e.text))
    }
    pub(crate) fn mark_seen(&mut self, import: Option<String>) {
        self.unseen_fault = false;
        self.history.mark_seen();
        self.seen_import = import;
    }

    /// Record an error (an identical one is not repeated; at most 20 are kept).
    pub fn fault(&mut self, f: Fault) {
        if !self.faults.contains(&f) { self.unseen_fault = true; }
        self.faults.retain(|x| *x != f);
        self.faults.push(f);
        if self.faults.len() > 20 {
            self.faults.remove(0);
        }
    }

    pub(crate) fn complete(&mut self, text: impl Into<engine::text::Text>, now: f64, target: Option<crate::activity_done::Target>) {
        let text = text.into();
        self.history.push(crate::activity_done::Entry { text, at: now, target });
    }

    /// A free message from the app (`App::status`): errors stay under "Fehler", everything else is listed under
    /// "Erledigt". Every message is seen there, so only what the surface does not show anyway is worth one (why nothing
    /// happened, what was left out, what the app did by itself) – never progress and no mere confirmation.
    pub fn message(&mut self, text: &str, now: f64) {
        let s = text.trim();
        if s.is_empty() {
            return;
        }
        let s = crate::menu::i18n::tr_msg(s).to_string();
        if is_error(&s) {
            self.fault(Fault::from_message(&s));
        } else {
            self.complete(s, now, None);
        }
    }
}

/// Is a free message an error? ("0 errors" in count lines is not one.)
pub fn is_error(s: &str) -> bool {
    let small = s.to_lowercase().replace(" 0 fehler", "").replace(" 0 errors", "");
    ["nicht ", "fehler", "fehlgeschlagen", "error", "failed", "locked", "belegt", "unable", "could not", "not "].iter().any(|w| small.contains(w))
}

#[cfg(test)]
mod tests {
    #[test]
    fn completed_times_change_at_coarse_boundaries() {
        for (elapsed, next) in [(0.0, 60.0), (59.0, 1.0), (60.0, 60.0), (3599.0, 1.0), (3600.0, 3600.0), (86399.0, 1.0), (86400.0, 86400.0)] {
            assert_eq!(super::done_time(elapsed).1, next);
        }
    }

    #[test]
    fn completed_groups_keep_latest_entry() {
        use crate::activity_done::Entry;
        let make = |text: &str, at| Entry { text: text.to_string().into(), at, target: None };
        let groups = super::grouped_done([make("a", 1.0), make("a", 2.0), make("b", 3.0), make("a", 4.0)]);
        assert_eq!(groups.len(), 3);
        assert_eq!((groups[0].0.at, groups[0].1), (2.0, 2));
    }

    use super::*;

    #[test]
    fn activity_groups_and_pulse_follow_task_tiers() {
        assert_eq!(task_group(Rank::Import), TaskGroup::Import);
        assert_eq!(task_group(Rank::ImportHalted), TaskGroup::Import);
        assert_eq!(task_group(Rank::Export), TaskGroup::Running);
        assert_eq!(task_group(Rank::Photo), TaskGroup::Running);
        assert_eq!(task_group(Rank::Previews), TaskGroup::Background);
        assert_eq!(task_group(Rank::BackgroundPaused), TaskGroup::Pause);
        let task = |rank| Task::new(rank, "test".into());
        assert_eq!(rail_signal(&[]), RailSignal::Idle);
        assert_eq!(rail_signal(&[task(Rank::Previews)]), RailSignal::Background);
        assert_eq!(rail_signal(&[task(Rank::Previews), task(Rank::Export)]), RailSignal::Running);
        assert_eq!(rail_signal(&[task(Rank::Photo)]), RailSignal::Running);
        for signal in [RailSignal::Idle, RailSignal::Background] {
            assert_eq!(rail_pulse(signal, 0.0), (1.0, None));
        }
        let (a, delay) = rail_pulse(RailSignal::Running, 0.0);
        let (b, _) = rail_pulse(RailSignal::Running, 0.3);
        assert_ne!(a, b);
        assert_eq!(delay, Some(std::time::Duration::from_millis(100)));
    }

    #[test]
    fn seen_marker_clears_and_new_events_set_it_again() {
        let mut notes = Notes::default();
        assert!(!notes.unseen(None));
        notes.fault(Fault::new("Error", "Reason"));
        assert!(notes.unseen(None));
        notes.mark_seen(None);
        assert!(!notes.unseen(None));
        assert_eq!(notes.faults.len(), 1);
        notes.fault(Fault::new("Error", "Reason"));
        assert!(!notes.unseen(None));
        notes.complete("Export complete", 1.0, None);
        assert!(notes.unseen(None));
        notes.mark_seen(None);
        assert!(!notes.unseen(None));
        assert_eq!(notes.history.entries().count(), 1);
        assert!(notes.unseen(Some("Earlier import")));
        notes.mark_seen(Some("Earlier import".into()));
        assert!(!notes.unseen(Some("Earlier import")));
        assert!(notes.unseen(Some("Another import")));
    }

    #[test]
    fn requested_activity_opens_on_either_side_and_respects_space() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let _lock = crate::ui_test::app_lock();
        let mut app = App::new(&cc);
        app.tab = crate::Tab::Develop;
        app.set_left_open(false);
        app.set_right_open(true);
        let frame = |width: f32, app: &mut App| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.0))), ..Default::default() };
            let _ = crate::ui_test::run(&ctx, input, |_| { open_list(); app.activity_tick(&ctx); });
        };
        frame(700.0, &mut app);
        assert!(!app.left_open());
        frame(1500.0, &mut app);
        assert!(app.left_open());
        assert_eq!(app.placement.view(app.placement_view()).left_tool(), Some(crate::workspace::ToolTab::Activity));
        let view = app.placement_view();
        assert!(app.placement.move_to(view, crate::workspace::ToolTab::Activity, crate::panel_zones::Side::Right));
        app.set_right_open(false);
        frame(1500.0, &mut app);
        assert!(app.show_right);
        assert_eq!(app.placement.view(app.placement_view()).right_tool(), crate::workspace::ToolTab::Activity);
        assert!(app.current.is_none());
    }

    #[test]
    fn export_cancel_action_uses_the_export_worker_flag() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let _lock = crate::ui_test::app_lock();
        let mut app = App::new(&cc);
        engine::jobs::EXPORT_CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
        app.activity_apply_action(Some(Click::CancelExport));
        assert!(engine::jobs::EXPORT_CANCEL.load(std::sync::atomic::Ordering::SeqCst));
        engine::jobs::EXPORT_CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
    }

    #[test]
    fn print_room_opens_the_activity_fach_on_its_rail() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let _lock = crate::ui_test::app_lock();
        let mut app = App::new(&cc);
        app.print_room.open = true;
        open_list();
        app.activity_tick(&ctx);
        assert_eq!(app.placement.view(crate::tool_placement::View::Print).left_tool(), Some(crate::workspace::ToolTab::Activity));
    }

    #[test]
    fn activity_panel_draws_without_a_photo() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let _lock = crate::ui_test::app_lock();
        let mut app = App::new(&cc);
        for n in 0..12 { app.notes.fault(Fault::new(format!("Error {n}"), "Example")); }
        for side in [crate::panel_zones::Side::Left, crate::panel_zones::Side::Right] {
            let mut output = None;
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 250.0))), ..Default::default() };
                output = Some(crate::ui_test::run(&ctx, input, |ui| {
                    ui.set_width(200.0);
                    app.activity_panel(ui, side);
                }));
            }
            let output = output.unwrap();
            assert!(!output.shapes.is_empty());
        }
        assert!(app.current.is_none());
    }

    /// 1.7: the title bar shows a short word with the progress, the full text only in the tooltip.
    #[test]
    fn short_status_words_and_progress() {
        assert_eq!(progress_of("Metadaten neu einlesen: 12 von 400").as_deref(), Some("12/400"));
        assert_eq!(progress_of("Lightroom-Bearbeitungen übernehmen … 1 600 von 39 165").as_deref(), Some("1 600/39 165"));
        assert_eq!(progress_of("Begleitdateien: noch 37").as_deref(), Some("37"));
        assert_eq!(progress_of("SFD DP2M0001.X3I 45 % · noch etwa 3 s").as_deref(), Some("45 %"));
        assert_eq!(progress_of("Doppelte JPEGs entfernen"), None);
        assert_eq!(progress_of("Beste Fotos: bewerten mit Persönlich · 1 000 von 40 000 · noch etwa 3 min").as_deref(), Some("1 000/40 000"));
        assert_eq!(short_text("Serien werden gesucht … sie erscheinen links unter „Serien“"), "Serien werden gesucht …");
        assert_eq!(short_text("Export fertig · 12 Fotos"), "Export fertig · 12 Fotos");
        assert_eq!(short_text("Ein sehr langer Satz ohne jede Trennstelle darin"), "Ein sehr langer Satz ohne jede Trennstelle darin");
        let tasks = vec![Task::new(Rank::Series, "Serien suchen: 3 von 9".into()), Task::new(Rank::Previews, "x".into())];
        assert_eq!(short_summary(&tasks).as_deref(), Some("Serien 3/9  +1"));
        // "+" of FOLDERS: its step instead of a bare "Arbeit läuft"
        let tasks = vec![Task::new(Rank::Started, "Ordner werden gelesen: 18 Ordner, 16000 neue Fotos …".into())];
        assert_eq!(short_summary(&tasks).as_deref(), Some("Ordner werden gelesen"));
    }

    #[test]
    fn sync_path_becomes_root_name() {
        let roots = [("/Volumes/nas/Photos/RAW/Pictures/", "Pictures (NAS)"), ("/Volumes/nas/Photos/", "Backup")];
        assert_eq!(short_message("Abgleich /Volumes/nas/Photos/RAW/Pictures/ …", &roots), "Abgleich · Pictures (NAS)");
        assert_eq!(short_message("Abgleich /Volumes/nas/Photos/RAW/Pictures …", &roots), "Abgleich · Pictures (NAS)");
        assert_eq!(short_message("Abgleich /Volumes/nas/Photos/RAW/Pictures/: wird gerade verschoben, später", &roots), "Abgleich Pictures (NAS): wird gerade verschoben, später");
        assert_eq!(short_message("Begleitdateien abgleichen …", &roots), "Begleitdateien abgleichen …");
    }

    #[test]
    fn every_message_is_listed_errors_stay() {
        let mut n = Notes::default();
        n.message(" ", 1.0);
        assert!(n.faults.is_empty() && n.last_done().is_none());
        n.message("Erst ein Foto auswählen", 1.0);
        assert_eq!(n.last_done().as_deref(), Some("Erst ein Foto auswählen"));
        assert!(n.unseen(None), "the rail marks it");
        n.message("Einstellungen nicht gespeichert: keine Schreibrechte", 2.0);
        n.message("Einstellungen nicht gespeichert: keine Schreibrechte", 3.0);
        assert_eq!(n.history.entries().count(), 1, "an error is no success");
        assert_eq!(n.faults.len(), 1);
        assert_eq!(n.faults[0].title, "Einstellungen nicht gespeichert");
        assert_eq!(n.faults[0].cause, "Keine Schreibrechte");
        assert!(!is_error("Import fertig · 0 Fehler"));
    }

    #[test]
    fn menu_toggles_the_list_and_the_test_aid_opens_it() {
        assert!(requested_open(false, LIST_TOGGLE));
        assert!(!requested_open(true, LIST_TOGGLE));
        assert!(requested_open(true, LIST_OPEN));
        assert!(requested_open(false, LIST_OPEN));
        assert!(!requested_open(false, 0));
        assert!(requested_open(true, 0));
        // Window → Activities has its own shortcut, bound once (shortcuts.rs checks for doubles)
        assert!(crate::shortcuts::find(SHORTCUT).is_some());
    }

    #[test]
    fn tiers_user_visible_background() {
        assert_eq!(Rank::Export.tier(), 1);
        assert_eq!(Rank::Delete.tier(), 1);
        assert_eq!(Rank::ContactPrint.tier(), 1);
        assert_eq!(Rank::Visible.tier(), 2);
        assert_eq!(Rank::Photo.tier(), 2);
        assert_eq!(Rank::Library.tier(), 3);
        assert_eq!(Rank::Previews.tier(), 3);
        // ordering follows the tiers: anything of the user before anything visible before the background
        let mut v = vec![Task::new(Rank::Faces, "f".into()), Task::new(Rank::Visible, "v".into()), Task::new(Rank::Delete, "d".into())];
        v.sort_by_key(|t| t.rank);
        assert_eq!(v.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["d", "v", "f"]);
        let all = [Rank::Import, Rank::Export, Rank::Move, Rank::Delete, Rank::ContactPrint, Rank::Started, Rank::FaceModel, Rank::Photo, Rank::Visible, Rank::ImportHalted, Rank::Library, Rank::Backup, Rank::Settings, Rank::Faces, Rank::Series, Rank::Previews];
        assert!(all.windows(2).all(|w| w[0].tier() <= w[1].tier()));
    }

    #[test]
    fn quiet_work_only_in_list_until_five_minutes() {
        use std::time::Duration;
use sysdirs::clock::Instant;
        let all = vec![Task::new(Rank::Import, "Import · 1 von 2".into()), Task::new(Rank::Previews, "Vorschauen: noch 5".into()), Task::new(Rank::Faces, "Gesichter".into())];
        let mut seen = std::collections::HashMap::new();
        let t0 = Instant::now();
        let top = top_tasks(&all, &mut seen, t0);
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].rank, Rank::Import);
        assert_eq!(top_tasks(&all, &mut seen, t0 + Duration::from_secs(299)).len(), 1);
        assert_eq!(top_tasks(&all, &mut seen, t0 + Duration::from_secs(301)).len(), 3);
        // work that ended is forgotten
        assert!(top_tasks(&[], &mut seen, t0 + Duration::from_secs(400)).is_empty() && seen.is_empty());
    }

    #[test]
    fn most_important_first_with_count() {
        assert_eq!(summary(&[]), None);
        let mut v = vec![Task::new(Rank::Previews, "Vorschauen: noch 12".into()), Task::new(Rank::Library, "Abgleich · Pictures".into()), Task::new(Rank::Faces, "Gesichter".into())];
        v.sort_by_key(|t| t.rank);
        assert_eq!(summary(&v).as_deref(), Some("Abgleich · Pictures  +2"));
    }
}

/// Frames per second of [`calm_spinner`].
const CALM_FPS: f64 = 8.0;

/// Turning arc like `egui::Spinner`, but drawn only a few times a second: background work often runs for minutes, and
/// the egui spinner redraws the whole window in every display frame (up to 120 per second) for it.
pub(crate) fn calm_spinner(ui: &mut egui::Ui, size: f32, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let time = (ui.input(|i| i.time) * CALM_FPS).floor() / CALM_FPS;
    let radius = rect.height().min(rect.width()) * 0.5 - 2.0;
    let n_points = (radius.round() as u32).clamp(8, 128);
    let start = time * std::f64::consts::TAU;
    let end = start + 240f64.to_radians() * time.sin();
    let points: Vec<egui::Pos2> = (0..n_points)
        .map(|i| {
            let a = egui::emath::lerp(start..=end, i as f64 / n_points as f64);
            let (s, c) = a.sin_cos();
            rect.center() + radius * egui::vec2(c as f32, s as f32)
        })
        .collect();
    ui.painter().add(egui::Shape::line(points, egui::Stroke::new(3.0, color)));
    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(1.0 / CALM_FPS));
}
