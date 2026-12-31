//! "Umbenennen …" for several photos: one pattern ([`crate::name_pattern_ui`]), the new names of all of them as a list,
//! and the rename itself in the background ([`library::batch_rename`]). One step of ⌘Z like every move and rename of the
//! library. For a single photo the menu keeps the dialog with the name to type.
//!
//! The photos are read once per window on a thread of its own, the names are worked out there as well; the list always
//! shows the names of the current pattern or none ("…").

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::{Action, Dialog, LibraryView};
use crate::name_pattern_ui::Names;
use crate::token_editor::pattern::Sample;
use crate::{dialog, lr};
use library::batch_rename::{self as br, Control, Needs, Plan, Source};
use library::db::Db;

const WIDTH: f32 = 620.0;
const ROW: f32 = 19.0;
/// Rows of the list seen at once.
const ROWS: usize = 12;
const SALT: &str = "batch-rename";
/// Pattern of the first use.
const FIRST: &str = "{YYYY}-{MM}-{DD}_{name}";

/// What the names were worked out for.
type Key = (String, u32);

/// The photos as read and their names for one pattern.
#[derive(Clone)]
struct Ready {
    key: Key,
    needs: Needs,
    names: Result<(Arc<Source>, Arc<Plan>), String>,
}

/// A rename under way.
struct Run {
    cancel: Arc<AtomicBool>,
    done: Arc<AtomicUsize>,
    all: Arc<AtomicUsize>,
}

pub(super) struct Batch {
    /// file ids in the order of the numbers
    files: Vec<i64>,
    names: Names,
    ready: Option<Ready>,
    /// filled by the thread
    result: Arc<Mutex<Option<Ready>>>,
    working: bool,
    run: Option<Run>,
    error: Option<String>,
}

impl Batch {
    fn new(files: Vec<i64>) -> Batch {
        let s = |k: &str| library::settings::value(k);
        let pattern = s("renamePattern").as_str().map_or_else(|| FIRST.to_string(), str::to_string);
        let start = s("renameStart").as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(1);
        Batch { files, names: Names::new(&pattern, start), ready: None, result: Default::default(), working: false, run: None, error: None }
    }

    fn key(&self) -> Key {
        (self.names.pattern().to_string(), self.names.start)
    }

    /// The names of the current pattern, if they are known.
    fn current(&self) -> Option<&Ready> {
        self.ready.as_ref().filter(|r| r.key == self.key())
    }

    /// Take over finished names and start working out the ones that are missing (one thread at a time).
    fn refresh(&mut self, ctx: &egui::Context) {
        if let Some(r) = self.result.lock().unwrap_or_else(|e| e.into_inner()).take() {
            self.ready = Some(r);
            self.working = false;
        }
        if self.working || self.run.is_some() || self.current().is_some() {
            return;
        }
        self.working = true;
        let key = self.key();
        let needs = Needs::of(&key.0);
        // the photos stay as read; only the camera is looked up when a pattern asks for it first
        let read = self.ready.as_ref().and_then(|r| Some((r.needs, r.names.as_ref().ok()?.0.clone()))).filter(|(n, _)| n.covers(needs));
        let (files, out, ctx) = (self.files.clone(), self.result.clone(), ctx.clone());
        let work = move || {
            let names = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let (needs, source) = match read {
                    Some(r) => r,
                    None => (needs, Arc::new(br::gather(&Db::standard().map_err(|e| e.to_string())?, &files, needs)?)),
                };
                let plan = Arc::new(source.plan(&key.0, key.1));
                Ok((needs, source, plan))
            }))
            .unwrap_or_else(|_| Err("interner Fehler beim Speichern".into()));
            let (needs, names) = match names {
                Ok((n, s, p)) => (n, Ok((s, p))),
                Err(e) => (needs, Err(e)),
            };
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ready { key, needs, names });
            ctx.request_repaint();
        };
        if sysdirs::thread::Builder::new().name("rename-names".into()).spawn(work).is_err() {
            self.working = false;
        }
    }

    /// First, last and an unusual photo for the editor, with their places.
    fn samples(&self) -> (Vec<Sample>, Vec<u32>) {
        let Some(Ok((source, _))) = self.ready.as_ref().map(|r| r.names.as_ref()) else { return Default::default() };
        let last = source.len().saturating_sub(1);
        let odd = (0..source.len()).find(|&i| source.sample(i).is_some_and(|s| s.1.is_none()));
        let mut at: Vec<usize> = Vec::new();
        for i in [Some(0), Some(last), odd].into_iter().flatten() {
            if !at.contains(&i) {
                at.push(i);
            }
        }
        at.into_iter()
            .filter_map(|i| {
                let (file, capture, camera) = source.sample(i)?;
                Some((Sample { file: file.into(), capture: capture.map(Into::into), camera: camera.clone(), title: None, mono: false, chapter: None, creator: None, copyright: None }, i as u32))
            })
            .unzip()
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        if self.names.editor.is_some() {
            let (samples, places) = self.samples();
            self.names.edit(ui, &samples, &places);
            return;
        }
        ui.add_enabled_ui(self.run.is_none(), |ui| {
            let font = egui::FontId::monospace(lr::SMALL_SIZE);
            let lw = ["Muster", crate::name_pattern_ui::START].iter().map(|l| ui.painter().layout_no_wrap(crate::tr(l).to_string(), font.clone(), lr::TEXT_DIM()).size().x).fold(56.0, f32::max) + lr::ITEM_GAP;
            self.names.rows(ui, SALT, lw);
        });
        ui.add_space(4.0);
        // the place of the list stays while the names are worked out
        let shown = self.ready.as_ref().and_then(|r| r.names.as_ref().ok()).map(|(_, p)| p.clone());
        let fresh = self.current().is_some();
        let rows = self.files.len().clamp(3, ROWS);
        let h = rows as f32 * ROW;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h + 8.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, lr::RADIUS_INNER, lr::FIELD_FILL());
        let Some(plan) = shown else { return };
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(egui::vec2(8.0, 4.0))));
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("batch-rename-list").auto_shrink([false, false]).show_rows(&mut ui, ROW, plan.photos.len(), |ui, range| {
            for n in &plan.photos[range] {
                name_row(ui, n, fresh);
            }
        });
    }

    /// Counts, progress or what stands in the way.
    fn footer(&self, ui: &mut egui::Ui) {
        if let Some(r) = &self.run {
            let (done, all) = (r.done.load(Ordering::Relaxed), r.all.load(Ordering::Relaxed));
            dialog::progress(ui, (all > 0).then(|| done as f32 / all as f32), "");
            return;
        }
        let failed = self.error.as_deref().or_else(|| self.current().and_then(|r| r.names.as_ref().err()).map(String::as_str));
        if let Some(e) = failed {
            let t = crate::menu::i18n::tr_msg(e);
            let r = ui.add(egui::Label::new(egui::RichText::new(&*t).small().color(lr::STATE_WARN())).truncate());
            lr::hover_tip(ui, &r, &t);
            return;
        }
        let Some(Ok((_, plan))) = self.current().map(|r| r.names.as_ref()) else {
            ui.label(egui::RichText::new("…").small().color(lr::TEXT_DIM()));
            return;
        };
        let same = plan.photos.len() - plan.changed();
        let mut t = vec![dialog::count(plan.photos.len(), crate::tr("Foto"), crate::tr("Fotos"))];
        if same > 0 {
            t.push(crate::trf!("{a} unverändert", a = dialog::number(same)));
        }
        if plan.evaded() > 0 {
            t.push(crate::trf!("{a} mit angehängter Nummer", a = dialog::number(plan.evaded())));
        }
        ui.label(egui::RichText::new(t.join(" · ")).small().color(lr::TEXT_DIM()));
    }

    fn can_start(&self) -> bool {
        self.names.editor.is_none() && self.run.is_none() && matches!(self.current().map(|r| &r.names), Some(Ok((_, p))) if p.changed() > 0)
    }
}

/// "DP3M0454.X3F → 2026-12-24_001.X3F": two columns, a name that changes stands out, an added number is marked.
fn name_row(ui: &mut egui::Ui, n: &br::Named, fresh: bool) {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, ROW), egui::Sense::hover());
    let font = egui::FontId::monospace(lr::SMALL_SIZE);
    let mid = rect.left() + (w * 0.4).round();
    let new_color = match (fresh && n.old != n.new, n.evaded) {
        (false, _) => lr::TEXT_DIM(),
        (true, true) => lr::STATE_WARN(),
        (true, false) => lr::TEXT_STRONG(),
    };
    let mut cut = false;
    for (text, x, right, color) in [(n.old.as_str(), rect.left(), mid - 8.0, lr::TEXT_DIM()), ("→", mid, mid + 16.0, lr::TEXT_DIM()), (n.new.as_str(), mid + 20.0, rect.right(), new_color)] {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font.clone(), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(8.0));
        let g = ui.painter().layout_job(job);
        cut |= g.elided;
        ui.painter().galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, color);
    }
    if n.evaded {
        lr::hover_tip(ui, &resp, &crate::trf!("Name schon vergeben: {a}", a = n.new));
    } else if cut {
        lr::hover_tip(ui, &resp, &format!("{} → {}", n.old, n.new));
    }
}

/// The run has ended.
struct Finished {
    title: String,
    id: String,
    moved: Vec<(PathBuf, PathBuf)>,
}

impl LibraryView {
    /// "Umbenennen …" for the chosen photos: the numbers follow the order of the grid.
    pub(super) fn batch_rename_open(&mut self, images: &[i64]) {
        let chosen: std::collections::HashSet<i64> = images.iter().copied().collect();
        let mut order: Vec<i64> = self.visible_images().into_iter().filter(|i| chosen.contains(i)).collect();
        let seen: std::collections::HashSet<i64> = order.iter().copied().collect();
        order.extend(images.iter().copied().filter(|i| !seen.contains(i)));
        let mut files: Vec<i64> = Vec::with_capacity(order.len());
        let mut known = std::collections::HashSet::new();
        for i in order {
            // a virtual copy is the same file as its original
            if let Some(f) = self.index.get(&i).map(|&k| self.rows[k].file).filter(|f| known.insert(*f)) {
                files.push(f);
            }
        }
        if !files.is_empty() {
            self.batch_rename = Some(Batch::new(files));
        }
    }

    pub(super) fn batch_rename_frame(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let Some(mut b) = self.batch_rename.take() else { return };
        b.refresh(ctx);
        test_hook(ctx, &mut b);
        let running = b.run.is_some();
        let count = match b.ready.as_ref().map(|r| &r.names) {
            Some(Ok((s, _))) => s.len(),
            _ => b.files.len(),
        };
        let title = crate::trf!("{a} umbenennen", a = dialog::count(count, crate::tr("Foto"), crate::tr("Fotos")));
        let buttons = if running { dialog::Buttons::stop("Abbrechen") } else { dialog::Buttons::confirm("Umbenennen", b.can_start()) };
        // while the placeholder editor is open Esc and "Abbrechen" only leave the editor
        let editing = b.names.editor.is_some();
        let before = b.key();
        let answer = dialog::show_scrolling(
            ctx,
            SALT,
            &title,
            WIDTH,
            18.0,
            |ui, part| match part {
                dialog::Part::Header => {}
                dialog::Part::Body => b.body(ui),
                dialog::Part::Footer => b.footer(ui),
            },
            buttons,
        );
        if b.key() != before {
            b.error = None;
        }
        let answer = if test_go(ctx, b.can_start()) { dialog::Answer::Primary } else { answer };
        match answer {
            dialog::Answer::Cancel if running => {
                if let Some(r) = &b.run {
                    r.cancel.store(true, Ordering::Relaxed);
                }
            }
            dialog::Answer::Cancel if editing => b.names.editor = None,
            dialog::Answer::Cancel => return,
            // the app saves the open photo first, then calls `batch_rename_start`
            dialog::Answer::Primary if b.can_start() => actions.push(Action::BatchRename),
            _ => {}
        }
        self.batch_rename = Some(b);
    }

    /// Rename as the window shows it (called by the app once the open photo is saved).
    pub(crate) fn batch_rename_start(&mut self, ctx: &egui::Context) {
        let Some(b) = self.batch_rename.as_mut().filter(|b| b.can_start()) else { return };
        let Some(Ok((source, plan))) = b.current().map(|r| r.names.clone()) else { return };
        let (files, (pattern, start)) = (b.files.clone(), b.key());
        library::settings::set("renamePattern", serde_json::json!(pattern));
        library::settings::set("renameStart", serde_json::json!(start));
        b.error = None;
        let run = Run { cancel: Default::default(), done: Default::default(), all: Default::default() };
        let (cancel, done, all, ctx) = (run.cancel.clone(), run.done.clone(), run.all.clone(), ctx.clone());
        b.run = Some(run);
        self.last_was_rating = false;
        self.ops += 1;
        let ticket = self.load_ticket();
        let started = self.in_background(
            move |db| {
                let progress = |d: usize, a: usize| {
                    done.store(d, Ordering::Relaxed);
                    all.store(a, Ordering::Relaxed);
                    ctx.request_repaint();
                };
                let c = Control { cancel: &cancel, progress: &progress, ..Control::default() };
                let op = br::rename(db, &files, &pattern, start, &source, &plan, &c)?;
                Ok((Finished { title: op.title.clone(), moved: br::moved_paths(&op), id: op.id }, ticket.load(db).ok()))
            },
            |v, actions, r| match r {
                Ok((f, loaded)) => {
                    v.batch_rename = None;
                    actions.push(Action::PathsChanged(f.moved));
                    actions.push(Action::ActivityDone { text: f.title.into(), target: None });
                    v.moves.push((crate::undo_order::tick(), f.id));
                    v.adopt_or_reload(loaded);
                }
                Err(e) => match v.batch_rename.as_mut() {
                    Some(b) => {
                        // the files may have changed: read them again
                        (b.run, b.ready) = (None, None);
                        b.error = (!e.is_empty() && e != library::relocate::CANCELLED).then_some(e);
                    }
                    None => v.dialog = Some(Dialog::Error(e)),
                },
            },
        );
        if !started {
            self.batch_rename = None;
        }
    }
}

/// `GRAINEO_BATCH_RENAME="pattern=<pattern>;start=<n>;editor=1;go@<s>"` (only with `GRAINEO_DATA_DIR`), see
/// AGENTS.md; the window itself opens with `GRAINEO_DIALOG=batch-rename`.
fn hook() -> Option<String> {
    engine::env::var_os("GRAINEO_DATA_DIR")?;
    engine::env::var("GRAINEO_BATCH_RENAME").ok()
}

fn test_hook(ctx: &egui::Context, b: &mut Batch) {
    let Some(v) = hook() else { return };
    let id = egui::Id::unique("batch-rename-test");
    if ctx.data(|d| d.get_temp::<f64>(id)).is_some() {
        return;
    }
    let now = ctx_time(ctx);
    ctx.data_mut(|d| d.insert_temp(id, now));
    let (mut pattern, mut start, mut editor) = (b.names.stored(), b.names.start, false);
    for part in v.split(';') {
        match part.split_once('=') {
            Some(("pattern", p)) => pattern = p.to_string(),
            Some(("start", n)) => start = n.parse().unwrap_or(1),
            Some(("editor", "1")) => editor = true,
            _ => {}
        }
    }
    b.names = Names::new(&pattern, start);
    if editor {
        b.names.open_editor(SALT);
    }
}

fn ctx_time(ctx: &egui::Context) -> f64 {
    ctx.input(|i| i.time)
}

/// "go@<s>": press the main button s seconds after the window opened, once.
fn test_go(ctx: &egui::Context, can: bool) -> bool {
    let Some(at) = hook().and_then(|v| v.split(';').find_map(|p| p.strip_prefix("go@").and_then(|s| s.parse::<f64>().ok()))) else { return false };
    let Some(open) = ctx.data(|d| d.get_temp::<f64>(egui::Id::unique("batch-rename-test"))) else { return false };
    let id = egui::Id::unique("batch-rename-test-go");
    ctx.request_repaint_after(std::time::Duration::from_millis(200));
    if !can || ctx_time(ctx) < open + at || ctx.data(|d| d.get_temp::<bool>(id)).is_some() {
        return false;
    }
    ctx.data_mut(|d| d.insert_temp(id, true));
    true
}
