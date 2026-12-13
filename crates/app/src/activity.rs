//! One status for all work, in the title bar right next to logo and app name: running work (a small spinner and
//! the most important job, "+2" when more are running), short successes ("Export fertig · 12 Fotos", a few seconds)
//! and errors of actions (red dot, "Export fehlgeschlagen" / "2 Fehler", until closed). It has a fixed width, so
//! nothing moves when it appears or disappears. A click opens a small window attached to it: the errors with cause,
//! file and buttons, then the running work.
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
    Previews,
}

impl Rank {
    pub fn tier(self) -> u8 {
        match self {
            Rank::Import | Rank::Export | Rank::Move | Rank::Delete | Rank::ContactPrint | Rank::Merge | Rank::Started | Rank::Scoring | Rank::FaceModel => 1,
            Rank::Photo | Rank::Visible => 2,
            // halted: nothing runs, a calm line (the list has "Fortsetzen")
            Rank::ImportHalted => 3,
            _ => 3,
        }
    }

    /// Harmless background work that is not shown in the bar (only in the list) unless it takes very long.
    pub fn quiet(self) -> bool {
        matches!(self, Rank::Backup | Rank::Settings | Rank::Faces | Rank::Series | Rank::ScoringBackground | Rank::Vectors | Rank::Previews)
    }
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
    all.iter().filter(|t| !t.rank.quiet() || seen.get(&t.rank).is_some_and(|s| now.duration_since(*s) >= QUIET_SHOWN_AFTER)).cloned().collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub rank: Rank,
    /// the full status (title bar, its tooltip)
    pub text: String,
    /// the row of the list when the work describes itself; else it is made from `text` ([`Task::list_row`])
    pub row: Option<crate::activity_row::Row>,
}

impl Task {
    pub fn new(rank: Rank, text: String) -> Task {
        Task { rank, text, row: None }
    }

    pub fn with_row(mut self, row: crate::activity_row::Row) -> Task {
        self.row = Some(row);
        self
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
        if self.exporting && !self.export_status.is_empty() {
            v.push(Task::new(Rank::Export, crate::trf!("Export: {a}", a = crate::menu::i18n::tr_msg(&self.export_status))));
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
        v.extend(crate::scoring_activity::tasks());
        v.extend(crate::bg_pause::task());
        if let Some(t) = crate::prefs::work_status() {
            v.push(Task::new(Rank::Settings, t));
        }
        if let Some(t) = reread_text() {
            v.push(Task::new(Rank::Started, t));
        }
        if let Some((done, total)) = library::sidecar_import::progress() {
            v.push(Task::new(Rank::Library, crate::trf!("Begleitdateien einlesen: noch {n}", n = crate::library_ui::thousands(total - done))));
        }
        let waiting = self.lib.sidecars_waiting();
        if waiting > 0 {
            v.push(Task::new(Rank::Previews, crate::trf!("Begleitdateien: noch {n}", n = crate::library_ui::thousands(waiting))));
        }
        if let Some((done, total)) = crate::sigma_refresh::progress() {
            let n = crate::library_ui::thousands(total - done);
            v.push(crate::bg_pause::mark(Task::new(Rank::Previews, if crate::sigma_refresh::film_stage_running() { crate::trf!("Film-Vorschauen erneuern: noch {n}", n = n) } else if crate::sigma_refresh::look_stage_running() { crate::trf!("Kamera-Look-Vorschauen erneuern: noch {n}", n = n) } else if crate::sigma_refresh::color_stage_running() { crate::trf!("Farb-Vorschauen erneuern: noch {n}", n = n) } else { crate::trf!("Foveon-Vorschauen erneuern: noch {n}", n = n) })));
        }
        if let Some((busy, text)) = crate::remote_access::activity() {
            // on: a calm line; computing for a device: with progress like other work
            v.push(Task::new(if busy { Rank::Started } else { Rank::Library }, text));
        }
        if crate::delete::running() {
            v.push(Task::new(Rank::Delete, crate::delete::status_text()));
        }
        if self.lib.pairs_running() {
            v.push(Task::new(Rank::Delete, crate::tr("Doppelte JPEGs entfernen").to_string()));
        }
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
        if let Some(t) = crate::ai_denoise_ui::activity(current.as_deref()) {
            v.push(Task::new(Rank::Photo, t));
        }
        if !self.in_grid() {
            if let Some(e) = self.loading.and_then(|i| self.entries.get(i)) {
                v.push(Task::new(Rank::Photo, crate::trf!("Lädt {a}", a = e.name)));
            }
        }
        v.sort_by_key(|t| t.rank);
        v
    }

    /// The status in the title bar (fixed width). Order: errors (red dot, stay until closed) → a short success (a few
    /// seconds) → running work → the activity symbol (idle; with a dot while only quiet work runs). A click opens a
    /// small window attached to it with the errors (cause, file, buttons) and the running work.
    pub(crate) fn activity_status(&mut self, ui: &mut egui::Ui) {
        crate::bg_pause::test_tick(ui.ctx());
        let all = self.activities();
        let tasks = top_tasks(&all, &mut self.notes.seen, sysdirs::clock::Instant::now());
        let now = ui.input(|i| i.time);
        // the series search: its display changes by itself (shown after a second of work, gone after the hold); a long
        // search says once that it is over and how many series wait for review
        if crate::series_job::display_active() {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
        }
        if crate::series_job::take_finished() {
            let n = self.lib.unreviewed_series();
            let text = if n > 0 { crate::trf!("Serien gesucht · {n} ungesichtet", n = crate::library_ui::thousands(n)) } else { crate::tr("Serien gesucht · keine ungesichtet").to_string() };
            self.notes.done(text, now);
        }
        let done = self.notes.done.clone().filter(|(_, t)| now - t < DONE_SECS);
        if done.is_none() {
            self.notes.done = None;
        } else {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
        let faults = self.notes.faults.len();
        // a finished import not looked at yet: stays until clicked (E3)
        let import_note = self.lib.import_note();
        // never wider than the room before the module tabs: in a narrow window a text that does not fit whole is left
        // out (dot and tooltip only). Always clickable: idle, the symbol opens the list ("Nichts läuft"); then only the
        // symbol takes clicks, the empty rest of the place stays part of the bar
        let symbol_only = faults == 0 && import_note.is_none() && done.is_none() && tasks.is_empty();
        let (rect, area) = ui.allocate_exact_size(egui::vec2(WIDTH.min(ui.available_width().max(0.0)), 18.0), if symbol_only { egui::Sense::hover() } else { egui::Sense::click() });
        let resp = if symbol_only {
            let hit = egui::Rect::from_min_max(egui::pos2(rect.left() - 4.0, rect.center().y - 12.0), egui::pos2(rect.left() + SYMBOL + 4.0, rect.center().y + 12.0));
            let r = ui.interact(hit, ui.id().with("activity-symbol"), egui::Sense::click());
            // the symbol's hit area lies over the place on purpose (a little larger than the symbol)
            crate::ui_overlap::cover(ui.layer_id(), r.id);
            r
        } else {
            area
        };
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        child.spacing_mut().item_spacing.x = 6.0;
        let hover = resp.hovered();
        if faults > 0 {
            // one error: its reason stays visible beside the title (shortened to the room there, all of it in the list)
            // one error: its title (short); the reason in the tooltip and the list
            let (label, full) = match self.notes.faults.as_slice() {
                [f] if !f.cause.is_empty() => (short_text(&f.title), format!("{}: {}", f.title, f.cause)),
                [f] => (short_text(&f.title), f.title.clone()),
                _ => (crate::trf!("{a} Fehler", a = faults), self.notes.faults.iter().map(|f| f.title.clone()).collect::<Vec<_>>().join("\n")),
            };
            dot(&mut child, lr::STATE_ERROR());
            fit_label(&mut child, label, if hover { crate::lr::TEXT_STRONG() } else { lr::TEXT() });
            let mut tip = full;
            if let Some(t) = short_summary(&tasks) {
                work_after(&mut child, t, true);
                tip.push('\n');
                tip.push_str(&brief_texts(&tasks));
            }
            tip_closed(ui, &resp, &tip, self.notes.open);
        } else if let Some((verdict, text)) = &import_note {
            let c = match verdict {
                crate::dialog::Verdict::Green => lr::STATE_OK(),
                crate::dialog::Verdict::Yellow => lr::STATE_WARN(),
                crate::dialog::Verdict::Red => lr::STATE_ERROR(),
            };
            dot(&mut child, c);
            fit_label(&mut child, short_text(text), if hover { crate::lr::TEXT_STRONG() } else { lr::TEXT() });
            let mut tip = text.clone();
            if let Some(t) = short_summary(&tasks) {
                tip.push('\n');
                tip.push_str(&brief_texts(&tasks));
                // quiet work (tier 3) without a spinner, like on its own
                let spinner = tasks.first().is_some_and(|x| x.rank.tier() < 3);
                work_after(&mut child, t, spinner);
            }
            tip_closed(ui, &resp, &tip, self.notes.open);
        } else if let Some((text, since)) = &done {
            // fades out during the last half second
            let fade = ((DONE_SECS - (now - since)) / 0.5).clamp(0.0, 1.0) as f32;
            dot(&mut child, lr::STATE_OK().gamma_multiply(fade));
            fit_label(&mut child, short_text(text), lr::TEXT().gamma_multiply(fade));
            // the place has a fixed width: a longer message is cut there, all of it in the tooltip
            tip_closed(ui, &resp, text, self.notes.open);
        } else if let Some(text) = short_summary(&tasks) {
            // background only: a calm, dimmed line without a spinner; work of the user or of what is visible: spinner.
            // The tooltip: the time still to go and the other work (and the step the computing job is at).
            let background = tasks.first().is_some_and(|t| t.rank.tier() == 3);
            let mut tip = running_tip(&tasks);
            if background {
                // the user's pause: the pause symbol in front, so the state reads at a glance
                if tasks.first().is_some_and(|t| t.rank == Rank::BackgroundPaused) {
                    let (r, _) = child.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                    lr::paint_icon(child.painter(), r, lr::Icon::Pause, lr::TEXT_DIM());
                }
                fit_label(&mut child, text, if hover { lr::TEXT_DIM() } else { lr::TEXT_DIM().gamma_multiply(0.75) });
            } else {
                calm_spinner(&mut child, 9.0, lr::TEXT_DIM().gamma_multiply(0.8));
                fit_label(&mut child, text, if hover { crate::lr::TEXT_STRONG() } else { lr::TEXT() });
                if let Some(step) = crate::work_step::describe() {
                    tip.push('\n');
                    tip.push_str(&step);
                }
            }
            tip_closed(ui, &resp, &tip, self.notes.open);
        } else {
            // idle, or only quiet background work (as text only after QUIET_SHOWN_AFTER): the grey activity symbol,
            // with a small static dot while quiet work runs (no spinner, no redraws); what runs is the tooltip
            let quiet = !all.is_empty();
            symbol(&mut child, hover, quiet, self.notes.open);
            let mut tip = lr::with_shortcut("Aktivitäten", SHORTCUT);
            if quiet {
                tip.push('\n');
                tip.push_str(&brief_texts(&all));
            }
            tip_closed(ui, &resp, &tip, self.notes.open);
        }
        if resp.clicked() {
            // only an import result: the click opens it at once
            if faults == 0 && all.is_empty() && import_note.is_some() {
                self.lib.import_note_open();
            } else {
                self.notes.open = !self.notes.open;
            }
        }
        self.notes.open = requested_open(self.notes.open, LIST_REQUEST.swap(0, std::sync::atomic::Ordering::SeqCst));
        let auto_text = self.auto_text();
        // Test hook: GRAINEO_ACTIVITY_OPEN=1 opens the window as soon as there is an error, `=auto` as soon as an automatic
        // setting for a selection runs, `=upkeep` as soon as the post-processing runs, `=scoring` as soon as the aesthetic
        // scoring runs, `=pause` as soon as the background work is paused, `=work` as soon as three kinds of work run (screenshots)
        let test_open = engine::env::var("GRAINEO_ACTIVITY_OPEN").ok().map(|v| match v.as_str() {
            "auto" => auto_text.is_some(),
            "upkeep" => self.lib.post_processing(),
            "scoring" => all.iter().any(|t| crate::scoring_activity::is_scoring(t.rank)),
            "pause" => crate::bg_pause::paused(),
            "work" => all.len() >= 3,
            _ => faults > 0,
        });
        if test_open == Some(true) && engine::env::var_os("GRAINEO_DATA_DIR").is_some() && !self.notes.test_opened {
            self.notes.test_opened = true;
            self.notes.open = true;
        }
        let mut open = self.notes.open;
        let mut action = None;
        let mut close_list = false;
        egui::Popup::from_response(&resp)
            .open_bool(&mut open)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .align(egui::RectAlign::BOTTOM_START)
            .width(LIST_WIDTH)
            .show(|ui| {
                ui.set_min_width(LIST_WIDTH);
                ui.spacing_mut().item_spacing.y = 4.0;
                // the head: title and one symbol button for all background work (`bg_pause.rs`)
                crate::bg_pause::list_head(ui);
                for (n, f) in self.notes.faults.iter().enumerate() {
                    if n > 0 {
                        ui.add_space(4.0);
                        ui.separator();
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        dot(ui, lr::STATE_ERROR());
                        ui.label(egui::RichText::new(&f.title).font(lr::semibold(12.5)).color(crate::lr::gray(0xf0)));
                    });
                    if !f.cause.is_empty() {
                        ui.add(egui::Label::new(egui::RichText::new(&f.cause).font(lr::sans(12.0)).color(lr::TEXT())).wrap());
                    }
                    if !f.subject.is_empty() {
                        ui.add(egui::Label::new(egui::RichText::new(&f.subject).small().color(lr::TEXT_DIM())).wrap());
                    }
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        if f.retry.is_some() && crate::lr::secondary_button(ui, None, "Erneut versuchen").clicked() {
                            action = Some(Click::Retry(n));
                        }
                        if f.reveal.is_some() && crate::lr::secondary_button(ui, None, crate::system::show_label()).clicked() {
                            action = Some(Click::Reveal(n));
                        }
                        if crate::lr::secondary_button(ui, None, "Schließen").clicked() {
                            action = Some(Click::Close(n));
                        }
                    });
                }
                // the imports of the service: rows with their buttons, the queue, results
                let before = ui.min_rect().bottom();
                if self.lib.import_list_ui(ui) {
                    close_list = true;
                }
                // opened from the symbol, the menu or the shortcut while nothing runs: a calm line, never an empty box
                if faults == 0 && all.is_empty() && ui.min_rect().bottom() <= before {
                    ui.label(egui::RichText::new(crate::tr("Nichts läuft")).small().color(lr::TEXT_DIM()));
                }
                ui.spacing_mut().item_spacing.y = 0.0;
                for t in &all {
                    // the pause of all background work is the head's button; the import service's orders are above
                    if matches!(t.rank, Rank::BackgroundPaused | Rank::Import | Rank::ImportHalted) {
                        continue;
                    }
                    let row = t.list_row();
                    let cancel = [(lr::Icon::X, crate::tr("Abbrechen"))];
                    // "Metadaten neu einlesen", automatic settings for a selection: cancellable (what is done stays, ⌘Z)
                    if t.rank == Rank::Started && Some(&t.text) == reread_text().as_ref() {
                        if crate::activity_row::show(ui, &row, &cancel).is_some() {
                            action = Some(Click::CancelReread);
                        }
                    } else if t.rank == Rank::Started && Some(&t.text) == auto_text.as_ref() {
                        if crate::activity_row::show(ui, &row, &cancel).is_some() {
                            action = Some(Click::CancelAuto);
                        }
                    } else if matches!(t.rank, Rank::Library | Rank::Started) && self.lib.post_processing() && t.text.starts_with(crate::tr("Aufnahmedaten")) {
                        // post-processing after a sync: "Jetzt fertig rechnen" (full pace, E3) while it can be pressed
                        let (enabled, tip) = crate::upkeep::button_state();
                        let buttons: &[(lr::Icon, &str)] = if enabled { &[(lr::Icon::Flash, tip)] } else { &[] };
                        if crate::activity_row::show(ui, &row, buttons).is_some() {
                            crate::upkeep::request_fast();
                        }
                    } else if crate::scoring_activity::is_scoring(t.rank) {
                        crate::scoring_activity::list_row(ui, t);
                    } else if t.rank == Rank::Merge {
                        if crate::activity_row::show(ui, &row, &cancel).is_some() {
                            action = Some(Click::CancelMerge);
                        }
                    } else {
                        crate::activity_row::show(ui, &row, &[]);
                    }
                }
            });
        self.notes.open = open && !close_list;
        match action {
            Some(Click::Close(n)) => {
                self.notes.faults.remove(n);
            }
            Some(Click::CancelReread) => crate::library_ui::metadata_reread_ui::cancel(),
            Some(Click::CancelAuto) => self.auto_multi.cancel(),
            Some(Click::CancelMerge) => {
                crate::hdr_ui::cancel_all();
                develop::sfd::cancel_all();
            }
            Some(Click::Reveal(n)) => {
                if let Some(p) = self.notes.faults[n].reveal.clone() {
                    crate::system::show(&p);
                }
            }
            Some(Click::Retry(n)) => {
                let f = self.notes.faults.remove(n);
                match f.retry {
                    Some(Retry::Export(paths)) => {
                        let indices: Vec<usize> = paths.iter().filter_map(|p| self.entries.iter().position(|e| e.path == *p)).collect();
                        if !indices.is_empty() {
                            self.export(indices);
                        }
                    }
                    None => {}
                }
                self.notes.open = false;
            }
            None => {}
        }
    }
}

enum Click {
    /// show the window of an import running in the background
    /// cancel the running merges (HDR)
    CancelMerge,
    /// cancel "Metadaten neu einlesen"
    CancelReread,
    /// cancel an automatic setting for a selection (auto_multi.rs)
    CancelAuto,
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

/// How long a success stays in the status (seconds).
const DONE_SECS: f64 = 5.0;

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
    /// errors, oldest first; they stay until closed
    pub faults: Vec<Fault>,
    /// last success and when it came
    pub done: Option<(String, f64)>,
    /// the window below the status is open
    pub open: bool,
    test_opened: bool,
    /// since when each kind of quiet work runs (see [`top_tasks`])
    seen: std::collections::HashMap<Rank, sysdirs::clock::Instant>,
}

impl Notes {
    /// Record an error (an identical one is not repeated; at most 20 are kept).
    pub fn fault(&mut self, f: Fault) {
        self.faults.retain(|x| *x != f);
        self.faults.push(f);
        if self.faults.len() > 20 {
            self.faults.remove(0);
        }
    }

    pub fn done(&mut self, text: impl Into<String>, now: f64) {
        self.done = Some((text.into(), now));
    }

    /// A free message from the app (`App::status`): errors stay, everything else is a short success. File names
    /// and "Loading …" are not messages.
    pub fn message(&mut self, text: &str, name: &str, now: f64) {
        let s = text.trim();
        if s.is_empty() || s == name || s.starts_with("Lade ") || s.starts_with("Load ") {
            return;
        }
        let s = crate::menu::i18n::tr_msg(s).to_string();
        if is_error(&s) {
            self.fault(Fault::from_message(&s));
        } else {
            self.done(s, now);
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
    use super::*;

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
    fn messages_errors_stay_success_is_short() {
        let mut n = Notes::default();
        n.message("Lade X.X3F …", "", 1.0);
        n.message("X.X3F", "X.X3F", 1.0);
        assert!(n.faults.is_empty() && n.done.is_none());
        n.message("3 Bilder: ★★★", "", 1.0);
        assert_eq!(n.done.as_ref().map(|d| d.0.as_str()), Some("3 Bilder: ★★★"));
        n.message("Einstellungen nicht gespeichert: keine Schreibrechte", "", 2.0);
        n.message("Einstellungen nicht gespeichert: keine Schreibrechte", "", 3.0);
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
