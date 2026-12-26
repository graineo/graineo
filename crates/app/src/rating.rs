//! Rating without waiting: stars, flag and label apply immediately to the **active** image
//! (the one shown in the grid or film strip) or the selection – never to the image whose full
//! resolution finished last. The UI changes in the same frame; database and
//! sidecars are written by a dedicated thread in the order of the key presses.
//!
//! Keys are processed in the order of their events (←, X, ←, X … even within
//! one frame), see [`App::shortcuts_ordered`].

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};

use eframe::egui;

use crate::{page_nav, sidecar, App};

/// Image ID, stars, flag, label.
pub type Value = (i64, u8, i8, u8);

/// A write job (in key order).
pub enum Task {
    /// Library images: database, then the sidecars of these files
    Library { values: Vec<Value>, sidecar: Vec<i64> },
    /// "Browse folder" (no database): sidecar directly (original or virtual copy)
    File { image: i64, path: PathBuf, format: String, copy: Option<String>, value: (u8, i8, u8) },
}

/// Background writer with its own database connection.
pub struct Writer {
    tx: Option<mpsc::Sender<Task>>,
    error: Arc<Mutex<Vec<String>>>,
    /// Image → still pending jobs (while any exist, the rating in memory applies, not the file)
    pending: Arc<Mutex<HashMap<i64, usize>>>,
    db_path: Option<PathBuf>,
    /// no thread could be started: every job runs at the next frame instead (`sysdirs::thread::background`)
    inline: bool,
}

impl Writer {
    pub fn new(db_path: Option<PathBuf>) -> Self {
        Writer { tx: None, error: Arc::default(), pending: Arc::default(), db_path, inline: false }
    }

    pub fn send(&mut self, a: Task) {
        let images: Vec<i64> = match &a {
            Task::Library { values, .. } => values.iter().map(|w| w.0).collect(),
            Task::File { image, .. } => vec![*image],
        };
        {
            let mut o = self.pending.lock().unwrap();
            for b in &images {
                *o.entry(*b).or_default() += 1;
            }
        }
        if self.tx.is_none() && !self.inline {
            let (tx, rx) = mpsc::channel::<Task>();
            let (error, pending, path) = (self.error.clone(), self.pending.clone(), self.db_path.clone());
            let spawned = sysdirs::thread::Builder::new().name("bewertung".into()).spawn(move || {
                let _user = library::conn::as_user();
                let mut db: Option<library::db::Db> = None;
                for a in rx {
                    run_one(a, &mut db, path.as_deref(), &error, &pending);
                }
            });
            match spawned {
                Ok(_) => self.tx = Some(tx),
                // no threads (the browser's interface module, which writes sidecars to memory): after this frame
                Err(_) => self.inline = true,
            }
        }
        match &self.tx {
            Some(tx) => {
                let _ = tx.send(a);
            }
            None => {
                let (error, pending, path) = (self.error.clone(), self.pending.clone(), self.db_path.clone());
                sysdirs::thread::background("bewertung", move || run_one(a, &mut None, path.as_deref(), &error, &pending));
            }
        }
    }

    /// Is this image still being written?
    pub fn writing(&self, image: i64) -> bool {
        self.pending.lock().unwrap().contains_key(&image)
    }

    pub fn all_written(&self) -> bool {
        // the job currently running also still counts as pending
        self.pending.lock().unwrap().is_empty()
    }

    /// Error messages since the last pickup.
    pub fn error(&self) -> Vec<String> {
        std::mem::take(&mut *self.error.lock().unwrap())
    }
}

/// One job in key order: written, its error kept for the status line, its image no longer pending.
fn run_one(a: Task, db: &mut Option<library::db::Db>, path: Option<&std::path::Path>, error: &Mutex<Vec<String>>, pending: &Mutex<HashMap<i64, usize>>) {
    let images: Vec<i64> = match &a {
        Task::Library { values, .. } => values.iter().map(|w| w.0).collect(),
        Task::File { image, .. } => vec![*image],
    };
    // a panic in one job must not end the thread (all later ratings would be lost)
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| execute(a, db, path))).unwrap_or_else(|_| {
        *db = None;
        Err(crate::tr("Bewertung nicht gespeichert (interner Fehler)").to_string())
    });
    if let Err(e) = r {
        error.lock().unwrap_or_else(|x| x.into_inner()).push(e);
    }
    let mut o = pending.lock().unwrap_or_else(|x| x.into_inner());
    for b in images {
        if let Some(n) = o.get_mut(&b) {
            *n -= 1;
            if *n == 0 {
                o.remove(&b);
            }
        }
    }
}

fn execute(a: Task, db: &mut Option<library::db::Db>, path: Option<&std::path::Path>) -> Result<(), String> {
    match a {
        Task::Library { values, sidecar } => {
            if db.is_none() {
                let p = path.ok_or(crate::tr("keine Bibliothek"))?;
                *db = Some(library::db::Db::open(p).map_err(|e| e.to_string())?);
            }
            let d = db.as_ref().unwrap();
            // files on an unreachable location: remember their sidecar state before the change (queue, merging later)
            library::location::note_before_change(d, &sidecar);
            d.set_ratings(&values).map_err(|e| crate::trf!("Bewertung nicht gespeichert: {e}", e = e))?;
            for file in sidecar {
                library::sync::write_sidecar(d, file).map_err(|e| crate::trf!("Begleitdatei nicht geschrieben: {e}", e = e))?;
            }
            Ok(())
        }
        Task::File { path, format, copy, value, .. } => {
            let raw = library::sync::raw_beside(&path, &format);
            let mut w = match library::sidecar::read(&path, &format, raw).0 {
                library::xmp::ReadResult::Ok(w) => w,
                _ => library::xmp::Values::default(),
            };
            match copy {
                None => (w.stars, w.flag, w.label) = value,
                Some(k) => {
                    let mut copies = library::sidecar::read_copies(w.copies_json.as_deref());
                    let Some(x) = copies.iter_mut().find(|x| x.name == k) else { return Err(crate::trf!("Kopie „{k}“ fehlt in der Begleitdatei", k = k)) };
                    (x.stars, x.flag, x.label) = value;
                    w.copies_json = library::sidecar::copies_text(&copies);
                }
            }
            w.rating_time = Some(library::now());
            library::sidecar::write(&path, &format, raw, &w).map(|_| ()).map_err(|e| crate::trf!("Begleitdatei nicht geschrieben: {e}", e = e))
        }
    }
}

/// Key → rating change (without ⌘).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    Stars(u8),
    Flag(i8),
    Label(u8),
}

/// A flag change that takes the flag off when every target already has it (`all(n)`: do all targets have flag n?).
pub(crate) fn toggled(a: Change, all: impl FnOnce(i8) -> bool) -> Change {
    match a {
        Change::Flag(n) if n != 0 && all(n) => Change::Flag(0),
        a => a,
    }
}

pub(crate) fn change(k: egui::Key) -> Option<Change> {
    use egui::Key::*;
    Some(match k {
        Num0 => Change::Stars(0),
        Num1 => Change::Stars(1),
        Num2 => Change::Stars(2),
        Num3 => Change::Stars(3),
        Num4 => Change::Stars(4),
        Num5 => Change::Stars(5),
        Num6 => Change::Label(1),
        Num7 => Change::Label(2),
        Num8 => Change::Label(3),
        Num9 => Change::Label(4),
        P => Change::Flag(1),
        X => Change::Flag(-1),
        U => Change::Flag(0),
        _ => return None,
    })
}

impl App {
    /// Arrows and rating keys in event order (before all other
    /// shortcuts, which then no longer see these keys). Applies in the grid and single image.
    pub(crate) fn shortcuts_ordered(&mut self, ctx: &egui::Context) {
        if self.lib.import_open() || self.lib.catalog_window_open() || ctx.egui_wants_keyboard_input() || self.show_export || self.show_shortcuts {
            return;
        }
        // people view: only stars, flags, labels and B (on the chosen face's photo); arrows, ↩ … belong to the view
        let people = self.in_people();
        // comparison: arrows, ⇧X and ↩ belong to the view; rating keys apply to the focused photo
        let review = self.lib.compare_open();
        let raster = self.in_grid();
        let loupe = self.lib.loupe;
        // Crop: X rotates the aspect, digits stay free → only the old paths there
        let rating_allowed = self.crop_mode.is_none();
        let print_room = self.print_room.open;
        let mut queue: Vec<(egui::Key, egui::Modifiers)> = Vec::new();
        // read before `input_mut`: the focus checks ask the context (pass number), which would wait on its own write
        // lock inside the closure (deadlock: the 1.8 window tests hung here)
        let panel_keys = crate::tone_eq_ui::keyboard_focus(ctx) || crate::color_band::keyboard_focus(ctx) || crate::detail_graph::keyboard_focus(ctx);
        ctx.input_mut(|i| {
            i.events.retain(|e| {
                let egui::Event::Key { physical_key, key, pressed: true, modifiers, .. } = e else { return true };
                let k = physical_key.unwrap_or(*key);
                if modifiers.command || modifiers.ctrl {
                    return true;
                }
                // (the tone equalizer graph with keyboard focus keeps the arrow keys)
                let arrow = !panel_keys && !people && !review && (matches!(k, egui::Key::ArrowLeft | egui::Key::ArrowRight) || (raster && !loupe && matches!(k, egui::Key::ArrowUp | egui::Key::ArrowDown)));
                // Home/End/Page Up/Page Down: first/last photo and a page (page_nav.rs); a page needs the rows of the
                // grid, so not in the loupe; the print room has its own pages
                let jump = !panel_keys && !people && !review && !print_room && !modifiers.alt && page_nav::Jump::of(k).is_some_and(|j| !(j.is_page() && raster && loupe));
                let value = rating_allowed && !modifiers.alt && change(k).is_some() && !(review && modifiers.shift);
                // B: quick collection
                let quick = k == egui::Key::B && !modifiers.alt && !modifiers.shift;
                if arrow || jump || value || quick {
                    queue.push((k, *modifiers));
                    return false;
                }
                true
            });
        });
        for (k, m) in queue {
            match k {
                egui::Key::ArrowLeft | egui::Key::ArrowRight | egui::Key::ArrowUp | egui::Key::ArrowDown => {
                    let prefill = matches!(k, egui::Key::ArrowRight | egui::Key::ArrowDown);
                    let horizontal = matches!(k, egui::Key::ArrowLeft | egui::Key::ArrowRight);
                    // ⌥←/→: through the photos of the series too, a collapsed one opens for it (library_series.rs);
                    // in Develop with the zoom kept
                    if m.alt && !m.shift && horizontal && self.lib.series_step(prefill) {
                        if !raster {
                            self.strip_follow_lib = Some(true);
                        }
                        continue;
                    }
                    if raster && !horizontal {
                        self.lib.step_row_external(prefill, m.shift && !m.alt);
                    } else if raster {
                        let d = if prefill { 1 } else { -1 };
                        if m.shift && !m.alt {
                            self.lib.extend_external(d);
                        } else {
                            self.lib.step_external(d);
                        }
                    } else if m.shift && !m.alt && matches!(k, egui::Key::ArrowLeft | egui::Key::ArrowRight) {
                        self.extend_strip(prefill);
                    } else {
                        self.step(prefill, m.alt);
                    }
                }
                egui::Key::Home | egui::Key::End | egui::Key::PageUp | egui::Key::PageDown => {
                    let Some(jump) = page_nav::Jump::of(k) else { continue };
                    if raster {
                        self.lib.jump_external(jump, m.shift);
                    } else {
                        self.jump_strip(jump, m.shift);
                    }
                }
                egui::Key::B => self.quick_key(),
                _ => {
                    if let Some(a) = change(k) {
                        self.rate_with(a, m.shift && !people && !review, !people && !review);
                    }
                }
            }
        }
    }

    /// Target images of a rating: the selection if the active image belongs to it, otherwise the active one.
    fn rating_target(&self) -> Vec<i64> {
        // people view: the chosen face's photo, nothing else (the grid's own choice stays as it is)
        if self.in_people() {
            return self.lib.people_focus().into_iter().collect();
        }
        // comparison (library and Develop): the focused field
        if let Some(f) = self.lib.compare_focus() {
            return vec![f];
        }
        let active = self.lib.active_image().or_else(|| self.active_entry().and_then(|i| self.entries.get(i)).map(|e| e.image));
        let Some(active) = active else { return Vec::new() };
        let mut selection: Vec<i64> = self.lib.selection();
        selection.extend(self.entries.iter().filter(|e| e.selected).map(|e| e.image));
        selection.sort();
        selection.dedup();
        if selection.len() > 1 && selection.contains(&active) {
            selection
        } else {
            vec![active]
        }
    }

    /// B: add target images to the quick collection or – if all are already in it – remove them.
    fn quick_key(&mut self) {
        let target = self.rating_target();
        if let Some(t) = self.lib.quick_toggle(&target) {
            self.status = t;
        }
    }

    /// Set the rating immediately (UI), write in the background. `advance`: ⇧ = advance afterwards.
    pub(crate) fn rate(&mut self, a: Change, advance: bool) {
        self.rate_with(a, advance, false);
    }

    /// As [`Self::rate`]; `auto`: a rating key of the single view, which may move on by itself when "advance after
    /// flagging" is on (clicks in the toolbar and the menu never do).
    pub(crate) fn rate_with(&mut self, a: Change, advance: bool, auto: bool) {
        let target = self.rating_target();
        // P and X switch: on photos that all carry this flag already they take it off again (issue #8), as the
        // buttons of the toolbar and the colour labels do
        let a = toggled(a, |n| self.lib.all_flagged(&target, n));
        let (s, m, e) = match a {
            Change::Stars(n) => (Some(n), None, None),
            Change::Flag(n) => (None, Some(n), None),
            Change::Label(n) => (None, None, Some(n)),
        };
        let new = self.lib.rate_images(&target, s, m, e);
        self.turn_undo.other_action();
        engine::log(&format!("rate {a:?}: images {target:?}"));
        self.adopt_values(&new);
        if let Some(t) = feedback(a, &new) {
            self.status = t;
        }
        match crate::auto_advance::after_rating(crate::auto_advance::enabled_for(crate::auto_advance::Kind::of(a)) && auto, advance, target.len()) {
            Some(crate::auto_advance::Move::Auto) => self.auto_advance(a),
            Some(crate::auto_advance::Move::Step) => {
                if self.in_grid() {
                    self.lib.step_external(1);
                } else {
                    self.step(true, false);
                }
            }
            None => {}
        }
    }

    /// "Advance after flagging": from the photo just rated to the next one (auto_advance.rs), in the order and
    /// filter of the view; the photo shown next is preloaded like any step.
    fn auto_advance(&mut self, a: Change) {
        let goal = crate::auto_advance::goal(a);
        let (flags, from) = if self.in_grid() {
            let Some(v) = self.lib.view_flags() else { return };
            v
        } else {
            let Some(cur) = self.active_entry() else { return };
            (self.entries.iter().map(|e| e.meta.flag.as_i8()).collect(), cur)
        };
        match crate::auto_advance::next(&flags, from, goal) {
            crate::auto_advance::Outcome::To(n) => {
                engine::log(&format!("auto advance: {a:?} {from} -> {n} of {}", flags.len()));
                if self.in_grid() {
                    self.lib.step_external(n as isize - from as isize);
                } else {
                    self.step_to(n);
                }
            }
            crate::auto_advance::Outcome::End => engine::log(&format!("auto advance: {a:?} at the end ({from})")),
            crate::auto_advance::Outcome::NoneLeft { any_before } => {
                engine::log(&format!("auto advance: {a:?} none undecided after {from}"));
                self.status = crate::auto_advance::none_left_text(any_before);
            }
        }
    }

    /// Apply new values to the film strip (entries by image ID).
    pub(crate) fn adopt_values(&mut self, values: &[Value]) {
        let w: HashMap<i64, (u8, i8, u8)> = values.iter().map(|&(b, s, m, e)| (b, (s, m, e))).collect();
        for e in self.entries.iter_mut() {
            if let Some(&(s, m, l)) = w.get(&e.image) {
                e.meta = engine::meta::Meta { rating: s, flag: engine::meta::Flag::from_i8(m), label: l };
            }
        }
    }

    /// ⌘Z after a rating: undo the last rating. `false` if the last action
    /// was not a rating (then the existing undo applies).
    pub(crate) fn undo_rating(&mut self) -> bool {
        let Some(alt) = self.lib.undo_rating_change() else { return false };
        self.adopt_values(&alt);
        self.status = crate::trf!("Rückgängig: Bewertung ({a} {b})", a = alt.len(), b = if alt.len() == 1 { crate::tr("Foto") } else { crate::tr("Fotos") });
        true
    }
}

/// Visible feedback in the status bar (e.g. "Rejected").
pub(crate) fn feedback(a: Change, new: &[Value]) -> Option<String> {
    let n = new.len();
    if n == 0 {
        return None;
    }
    let what = match a {
        Change::Flag(1) => crate::tr("Markiert").to_string(),
        Change::Flag(-1) => crate::tr("Abgelehnt").to_string(),
        Change::Flag(_) => crate::tr("Markierung entfernt").to_string(),
        Change::Stars(0) => crate::tr("Sterne entfernt").to_string(),
        Change::Stars(s) => format!("{s} {}", if s == 1 { crate::tr("Stern") } else { crate::tr("Sterne") }),
        Change::Label(_) if new[0].3 == 0 => crate::tr("Etikett entfernt").to_string(),
        Change::Label(e) => crate::label_names_ui::tip(e, false),
    };
    Some(if n == 1 { what } else { crate::trf!("{what} ({n} Fotos)", what = what, n = n) })
}

// ───────────────────────────────────────────── Test hook

/// Test hook `GRAINEO_REJECT="<n>[@<ms>]"`: from 3 s after start, n times ←, X at intervals of
/// `ms` (default 20 ms) – due keys may also come several in one frame. Afterwards, once everything
/// is written, it checks memory and database/sidecars and writes the result to the
/// log ("ablehnen-test: …").
struct TestSequence {
    n: usize,
    interval: f64,
    start: Option<f64>,
    sent: usize,
    expected: Vec<(i64, PathBuf, String, Option<String>)>,
    /// Time at which the last key was injected
    last: Option<f64>,
    finished: bool,
}

static TEST_SEQUENCE: Mutex<Option<TestSequence>> = Mutex::new(None);

impl App {
    pub(crate) fn test_sequence(&mut self, ctx: &egui::Context) {
        let mut g = TEST_SEQUENCE.lock().unwrap();
        if g.is_none() {
            let Ok(v) = engine::env::var("GRAINEO_REJECT") else { return };
            let (n, ms) = v.split_once('@').map_or((v.as_str(), "20"), |(a, b)| (a, b));
            *g = Some(TestSequence { n: n.trim().parse().unwrap_or(10), interval: ms.trim().parse::<f64>().unwrap_or(20.0) / 1000.0, start: None, sent: 0, expected: Vec::new(), last: None, finished: false });
        }
        let Some(t) = g.as_mut() else { return };
        if t.finished {
            return;
        }
        let now = ctx.input(|i| i.time);
        ctx.request_repaint();
        let start = match t.start {
            Some(s) => s,
            None if now > 3.0 && !self.entries.is_empty() => {
                // from the last image of the list; expected: its n predecessors
                let a = self.entries.len() - 1;
                if self.lib.active_image() != Some(self.entries[a].image) {
                    let b = self.entries[a].image;
                    self.lib.set_active(b);
                    return;
                }
                t.expected = (1..=t.n).filter_map(|k| a.checked_sub(k)).map(|i| {
                    let e = &self.entries[i];
                    (e.image, e.path.clone(), e.format.clone(), e.copy.clone())
                }).collect();
                engine::log(&format!("ablehnen-test: start at image {a}, {} steps ← X every {:.0} ms, {}", t.expected.len(), t.interval * 1000.0, if self.in_grid() { crate::tr("Raster") } else { crate::tr("Einzelbild") }));
                t.start = Some(now);
                now
            }
            None => return,
        };
        // inject due keys (2 per step) in this order
        let due = (((now - start) / t.interval).floor() as usize + 1).min(2 * t.expected.len());
        let mut new = 0;
        while t.sent < due {
            let key = if t.sent % 2 == 0 { egui::Key::ArrowLeft } else { egui::Key::X };
            ctx.input_mut(|i| i.events.push(egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }));
            t.sent += 1;
            new += 1;
        }
        if new > 1 {
            engine::log(&format!("ablehnen-test: {new} keys in one frame"));
        }
        if t.sent < 2 * t.expected.len() {
            return;
        }
        let last = *t.last.get_or_insert(now);
        // check only in the next frame (the last key is processed then) and when everything is written
        if now - last < 0.1 || !self.lib.ratings_written() {
            return;
        }
        t.finished = true;
        let n = t.expected.len();
        let storage = t.expected.iter().filter(|(b, ..)| self.entries.iter().any(|e| e.image == *b && e.meta.flag == engine::meta::Flag::Reject)).count();
        // persistent: database (library) or sidecar (browse folder)
        let db = library::db::Db::open(&library::db_path()).ok();
        let persistent = t
            .expected
            .iter()
            .filter(|(b, path, format, copy)| {
                let in_db = *b > 0 && db.as_ref().and_then(|d| d.conn.query_row("SELECT flag FROM image WHERE id=?1", [b], |r| r.get::<_, i64>(0)).ok()) == Some(-1);
                let raw = library::sync::raw_beside(path, format);
                let in_file = match library::sidecar::read(path, format, raw).0 {
                    library::xmp::ReadResult::Ok(w) => match copy {
                        None => w.flag == -1,
                        Some(k) => library::sidecar::read_copies(w.copies_json.as_deref()).iter().any(|x| &x.name == k && x.flag == -1),
                    },
                    _ => false,
                };
                in_db || in_file
            })
            .count();
        engine::log(&format!("ablehnen-test: {n} expected, {storage} rejected in memory, {persistent} persistent (database/sidecar) – {}", if storage == n && persistent == n { "OK" } else { crate::tr("FEHLER") }));
    }
}

#[cfg(test)]
mod toggle_tests {
    use super::*;

    #[test]
    fn p_and_x_take_their_own_flag_off_again() {
        assert_eq!(toggled(Change::Flag(1), |n| n == 1), Change::Flag(0));
        assert_eq!(toggled(Change::Flag(-1), |n| n == -1), Change::Flag(0));
        // not all carry it (or another flag): set it
        assert_eq!(toggled(Change::Flag(1), |_| false), Change::Flag(1));
        assert_eq!(toggled(Change::Flag(0), |_| true), Change::Flag(0));
        assert_eq!(toggled(Change::Stars(3), |_| true), Change::Stars(3));
    }
}
