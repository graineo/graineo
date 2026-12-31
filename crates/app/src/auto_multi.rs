//! The auto row under the histogram (`hist_block.rs`) for several selected photos: each photo gets **its own**
//! automatic result (white balance, tone, tone curve, perspective measured on that photo), not the values of the open
//! one.
//!
//! The open photo is measured by the engine on its loaded previews (`Job::Auto` with `AutoTask::Selection`, its
//! histogram as shown). The settings of the others are read away from the interface (`sysdirs::thread::background`),
//! then the engine loads and measures them one after the other at utility priority, like for their grid previews
//! (`Job::AutoFiles`); the UI thread only collects the results (progress in the status, never waits). When all are measured, the
//! new settings go to the background writer of "Apply to the selection" (`multi_apply.rs`) as exact settings per
//! photo: saved block by block, one step of the develop history per photo, one ⌘Z for all. A photo the setting cannot
//! act on (no automatic white balance, no lines for the perspective, a merged photo not computed yet, a file that does
//! not load) is skipped and named in the result.
//!
//! The library offers the same for the selection without an open photo (context menu "Auto anwenden ▸", one or all
//! four settings at once, [`App::run_auto_library`]): every photo is measured on the helper thread, several settings
//! in the order of the auto row on the photo loaded once. The run shows "n von m" in the activities, can be cancelled
//! there (what was measured is applied, one ⌘Z) and counts photos that cannot be reached or loaded without stopping.

use crate::hist_block::AutoUi as _;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use develop::{Settings, View};
use eframe::egui;

use engine::auto::{Auto, AutoTask};
use crate::multi_apply::Target;
use crate::App;

/// A photo to measure on the helper thread.
pub struct Item {
    pub image: i64,
    pub copy: Option<String>,
    pub path: PathBuf,
    pub name: String,
    /// settings held in memory (the open photo); `None`: read from the library
    pub settings: Option<Settings>,
}

/// The settings of the photos of a run (in the order of its items), once read from the library.
type Prepared = Arc<Mutex<Option<Vec<Settings>>>>;

/// A running auto setting for a selection.
struct Run {
    autos: Vec<Auto>,
    /// the photos the engine measures (position = `n` of `JobResult::AutoFile`)
    items: Vec<Item>,
    /// their settings as measured, once read ([`prepare`])
    prepared: Prepared,
    befores: Vec<Settings>,
    /// `Job::AutoFiles` sent
    sent: bool,
    cancel: engine::live::Cancel,
    /// the open photo is still being measured (`Job::Auto`), with the settings it was sent with
    open: Option<usize>,
    /// the engine ended `Job::AutoFiles`
    files_ended: bool,
    total: usize,
    done: usize,
    targets: Vec<Target>,
    unchanged: usize,
    skipped: Vec<(String, String)>,
    cancelled: bool,
}

/// State of the auto row for a selection (one per app).
#[derive(Default)]
pub struct AutoMulti {
    run: Option<Run>,
}

impl AutoMulti {
    /// Is an auto setting for a selection being measured?
    pub fn busy(&self) -> bool {
        self.run.is_some()
    }

    /// (title, measured, of) while measuring.
    pub fn progress(&self) -> Option<(String, usize, usize)> {
        self.run.as_ref().map(|r| (title_of(&r.autos), r.done, r.total))
    }

    /// Stop after the photo being measured; what was measured is applied.
    pub fn cancel(&mut self) {
        if let Some(r) = self.run.as_mut() {
            r.cancel.cancel();
            r.cancelled = true;
        }
    }

    /// One photo of `Job::AutoFiles` measured.
    pub fn file_done(&mut self, n: usize, result: Result<Settings, String>) {
        let Some(r) = self.run.as_mut() else { return };
        let (Some(it), Some(before)) = (r.items.get(n), r.befores.get(n)) else { return };
        match result {
            // only what the auto setting changed, laid onto the photo's settings when they are saved (edits made
            // during the run stay)
            Ok(after) if stored(&after) != stored(before) => r.targets.push(Target { image: it.image, copy: it.copy.clone(), path: it.path.clone(), set: None, patch: Some(Arc::new(crate::multi_apply::patch_of(before, &after))), own: None }),
            Ok(_) => r.unchanged += 1,
            Err(why) => r.skipped.push((it.name.clone(), why)),
        }
        r.done += 1;
    }

    /// `Job::AutoFiles` ended.
    pub fn files_end(&mut self) {
        if let Some(r) = self.run.as_mut() {
            r.files_ended = true;
        }
    }

    /// The open photo measured (`Job::Auto` with `AutoTask::Selection`, sent with the settings `before`).
    fn open_done(&mut self, index: usize, image: (i64, Option<String>, PathBuf, String), before: &Settings, outcome: Result<Settings, String>) {
        let Some(r) = self.run.as_mut().filter(|r| r.open == Some(index)) else { return };
        r.open = None;
        let before = stored(before);
        match outcome {
            Ok(after) if stored(&after) != before => {
                let (image, copy, path, _) = image;
                r.targets.push(Target { image, copy, path, set: None, patch: Some(Arc::new(crate::multi_apply::patch_of(&before, &after))), own: None });
            }
            Ok(_) => r.unchanged += 1,
            Err(why) => r.skipped.push((image.3, why)),
        }
        r.done += 1;
    }
}

impl Drop for AutoMulti {
    fn drop(&mut self) {
        if let Some(r) = &self.run {
            r.cancel.cancel();
        }
    }
}

/// Name of the areas of `autos` in the history ("Weißabgleich, Tonwerte"; German, each part translated on display).
pub fn area_of(autos: &[Auto]) -> String {
    autos.iter().map(|a| a.area()).collect::<Vec<_>>().join(", ")
}

/// Title of `autos` in the status (translated): the title of a single one, "Auto: Weißabgleich, Tonwerte …" for several.
pub fn title_of(autos: &[Auto]) -> String {
    match autos {
        [a] => crate::tr(a.title()).to_string(),
        _ => crate::trf!("Auto: {name}", name = autos.iter().map(|a| crate::tr(a.area())).collect::<Vec<_>>().join(", ")),
    }
}

fn title_text(autos: &[Auto]) -> engine::text::Text {
    use engine::text::Text;
    match autos {
        [a] => Text::of(a.title()),
        _ => {
            let mut parts = Vec::new();
            for (i, a) in autos.iter().enumerate() {
                if i > 0 { parts.push(Text::Verbatim(", ".into())); }
                parts.push(Text::of(a.area()));
            }
            engine::text!("Auto: {name}", name = Text::Parts(parts))
        }
    }
}

fn result_text(autos: &[Auto], changed: usize, unchanged: usize, skipped: &[(String, String)], cancelled: bool, done: usize, total: usize) -> engine::text::Text {
    use engine::text::Text;
    let title = title_text(autos);
    let summary = match changed {
        0 => engine::text!("{t} · keine Änderung", t = title),
        1 => engine::text!("{t} · 1 Foto geändert", t = title),
        n => engine::text!("{t} · {n} Fotos geändert", t = title, n = n),
    };
    let short = match changed { 0 => Text::of("Keine Änderung"), 1 => Text::of("1 Foto geändert"), n => engine::text!("{n} Fotos geändert", n = n) };
    let short = if cancelled { engine::text!("{a} · abgebrochen", a = short) } else { short };
    let mut parts = vec![short, Text::Verbatim(" – ".into()), summary];
    if unchanged > 0 && changed > 0 { parts.push(engine::text!(", {n} unverändert", n = unchanged)); }
    if !skipped.is_empty() {
        let mut reasons = Vec::new();
        for (i, (name, why)) in skipped.iter().take(2).enumerate() {
            if i > 0 { reasons.push(Text::Verbatim("; ".into())); }
            reasons.push(Text::Verbatim(format!("{name}: ")));
            reasons.push(Text::message(why));
        }
        parts.push(engine::text!(" · {n} übersprungen ({a}{m})", n = skipped.len(), a = Text::Parts(reasons), m = if skipped.len() > 2 { " …" } else { "" }));
    }
    if cancelled {
        parts.push(Text::Verbatim(" · ".into()));
        parts.push(engine::text!("abgebrochen nach {i} von {total}", i = done, total = total));
    }
    Text::Parts(parts)
}

/// Settings as stored (the view is not part of them).
fn stored(s: &Settings) -> Settings {
    Settings { view: View::Developed, ..s.clone() }
}

/// Result text of an auto setting for a selection: how many photos changed, how many were skipped and why (the first
/// reasons with the file names).
pub fn summary(title: &str, changed: usize, unchanged: usize, skipped: &[(String, String)]) -> String {
    let mut t = if changed == 0 { crate::trf!("{t} · keine Änderung", t = title) } else { if changed == 1 { crate::trf!("{t} · 1 Foto geändert", t = title) } else { crate::trf!("{t} · {n} Fotos geändert", t = title, n = changed) } };
    if unchanged > 0 && changed > 0 {
        t.push_str(&crate::trf!(", {n} unverändert", n = unchanged));
    }
    if !skipped.is_empty() {
        let first: Vec<String> = skipped.iter().take(2).map(|(name, why)| format!("{name}: {}", crate::menu::i18n::tr_msg(why))).collect();
        let more = if skipped.len() > 2 { " …" } else { "" };
        t.push_str(&crate::trf!(" · {n} übersprungen ({a}{m})", n = skipped.len(), a = first.join("; "), m = more));
    }
    t
}

/// Short result of an auto setting for a selection, for the title bar: "3 Fotos geändert · abgebrochen".
pub fn short_result(changed: usize, cancelled: bool) -> String {
    let mut t = match changed {
        0 => crate::tr("Keine Änderung").to_string(),
        1 => crate::tr("1 Foto geändert").to_string(),
        n => crate::trf!("{n} Fotos geändert", n = n),
    };
    if cancelled {
        t = crate::trf!("{a} · abgebrochen", a = t);
    }
    t
}

/// Read the settings of `items` away from the interface (natively a thread, in the browser at the next frame): the
/// open photo's are held in memory, the others come from the library.
fn prepare(items: &[Item], cancel: engine::live::Cancel, ctx: egui::Context) -> Prepared {
    let slot = Prepared::default();
    let list: Vec<(PathBuf, Option<String>, Option<Settings>)> = items.iter().map(|it| (it.path.clone(), it.copy.clone(), it.settings.clone())).collect();
    let out = slot.clone();
    sysdirs::thread::background("auto-selection", move || {
        let mut befores = Vec::with_capacity(list.len());
        for (path, copy, held) in list {
            if cancel.is_cancelled() {
                break;
            }
            let mut before = held.unwrap_or_else(|| crate::sidecar::load_entry(&path, copy.as_deref()).0);
            rawdev::film_profiles::remember_reference(&mut before);
            befores.push(before);
        }
        *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(befores);
        ctx.request_repaint();
    });
    slot
}

impl App {
    /// The other photos an auto button acts on besides the open one: the selected developable photos when more than
    /// one is selected (as "Apply to n photos"), otherwise none.
    pub(crate) fn auto_selection(&self) -> Vec<usize> {
        let Some(cur) = self.current.as_ref().map(|c| c.index) else { return Vec::new() };
        if self.selection_count() <= 1 {
            return Vec::new();
        }
        self.multi_targets(cur)
    }

    /// Run the automatic setting `a` on the open photo and the photos `others`, each with its own result. The open
    /// photo is measured now, the others in the background; see the module text.
    pub(crate) fn run_auto_selection(&mut self, a: Auto, others: Vec<usize>, now: f64) {
        let Some(index) = self.current.as_ref().map(|c| c.index) else { return };
        let mut skipped = Vec::new();
        // the open photo: measured by the engine on its loaded previews
        let open = if self.run_auto_task(AutoTask::Selection(a)) {
            Some(index)
        } else {
            skipped.push((self.entries[index].name.clone(), "abgebrochen".to_string()));
            None
        };
        if a == Auto::Perspective {
            self.straighten = false;
            self.persp_grid_until = now + 1.2;
        }
        let items: Vec<Item> = others.iter().map(|&i| &self.entries[i]).map(|e| Item { image: e.image, copy: e.copy.clone(), path: e.path.clone(), name: e.name.clone(), settings: None }).collect();
        let total = items.len() + 1;
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() {
            eprintln!("hist auto {a:?}: selection of {total} photos");
        }
        self.start_run(vec![a], items, open, total, skipped);
    }

    /// Start a run over `items` (and the open photo when `open`): their settings are read, then measured by the engine.
    fn start_run(&mut self, autos: Vec<Auto>, items: Vec<Item>, open: Option<usize>, total: usize, skipped: Vec<(String, String)>) {
        let cancel = engine::live::Cancel::new();
        let prepared = prepare(&items, cancel.clone(), self.egui_ctx.clone());
        let done = skipped.len();
        self.auto_multi.run = Some(Run { autos, items, prepared, befores: Vec::new(), sent: false, cancel, open, files_ended: false, total, done, targets: Vec::new(), unchanged: 0, skipped, cancelled: false });
    }

    /// Answer of `Job::Auto` with `AutoTask::Selection` for the open photo `index`.
    pub(crate) fn auto_selection_open_done(&mut self, index: usize, before: &Settings, outcome: Result<engine::auto::AutoOutcome, engine::text::Text>) {
        let Some(e) = self.entries.get(index) else { return };
        let image = (e.image, e.copy.clone(), e.path.clone(), e.name.clone());
        self.auto_multi.open_done(index, image, before, outcome.map(|o| o.settings).map_err(|why| why.untranslated()));
    }

    /// Library, context menu "Auto anwenden ▸": run `autos` (in the order of the auto row) on every selected photo,
    /// each measured on itself in the background. Photos whose original cannot be reached are counted as skipped.
    pub(crate) fn run_auto_library(&mut self, autos: Vec<Auto>, now: f64) {
        let files = self.lib.target_files();
        self.run_auto_on(autos, files, now);
    }

    /// `files`: (image, virtual copy, path, file name, reachable) of the photos to measure.
    fn run_auto_on(&mut self, autos: Vec<Auto>, files: Vec<(i64, Option<String>, PathBuf, String, bool)>, now: f64) {
        if self.auto_multi.busy() || autos.is_empty() {
            self.notes.complete(crate::tr("Läuft gerade für die Auswahl").to_string(), now, None);
            return;
        }
        // the open photo: its settings in memory are the current ones
        let open = self.current.as_ref().map(|c| &self.entries[c.index]).map(|e| (e.image, e.copy.clone(), stored(&e.settings)));
        let mut skipped = Vec::new();
        let mut items = Vec::new();
        for (image, copy, path, name, reachable) in files {
            if !engine::image_kind::from_extension(path.extension().and_then(|x| x.to_str()).unwrap_or("")).editable() {
                continue;
            }
            if !reachable {
                skipped.push((name, "Original nicht erreichbar".to_string()));
                continue;
            }
            let settings = open.as_ref().filter(|(i, c, _)| *i == image && *c == copy).map(|(.., s)| s.clone());
            items.push(Item { image, copy, path, name, settings });
        }
        let total = items.len() + skipped.len();
        if total == 0 {
            return;
        }
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() {
            eprintln!("library auto {autos:?}: selection of {total} photos");
        }
        self.start_run(autos, items, None, total, skipped);
    }

    /// Every frame: results of the helper thread; when all photos are measured, the new settings go to the background
    /// writer as one undoable command and the status says what happened.
    pub(crate) fn auto_selection_follow(&mut self, now: f64) {
        // test hook (only with GRAINEO_DATA_DIR): GRAINEO_AUTO_LIBRARY="<bits of Auto::ALL>@<s>" runs "Auto anwenden" on
        // the selection once (GRAINEO_LIBRARY_TEST="select=1+2"), s seconds after the start (screenshots of the progress, with
        // GRAINEO_ACTIVITY_OPEN=auto; GRAINEO_AUTO_LIBRARY_DELAY_MS slows each photo down)
        static ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() && !ONCE.load(Ordering::Relaxed) {
            if let Some((m, t)) = engine::env::var("GRAINEO_AUTO_LIBRARY").ok().and_then(|v| {
                let (m, t) = v.split_once('@')?;
                Some((m.trim().parse::<u8>().ok()?, t.trim().parse::<f64>().ok()?))
            }) {
                if now >= t && !self.lib.target_files().is_empty() {
                    ONCE.store(true, Ordering::Relaxed);
                    let autos = Auto::ALL.into_iter().enumerate().filter(|(i, _)| m & (1 << i) != 0).map(|(_, a)| a).collect();
                    let files = self.lib.target_files();
                    self.run_auto_on(autos, files, now);
                } else {
                    self.egui_ctx.request_repaint_after(std::time::Duration::from_millis(250));
                }
            }
        }
        let Some(r) = self.auto_multi.run.as_mut() else { return };
        // the settings are read: the engine measures the photos
        if !r.sent {
            let Some(befores) = r.prepared.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
            r.sent = true;
            r.befores = befores;
            if r.befores.is_empty() || r.cancel.is_cancelled() {
                r.files_ended = true;
            } else {
                let items = r.items.iter().zip(&r.befores).map(|(it, b)| (it.path.clone(), b.clone())).collect();
                let job = engine::jobs::Job::AutoFiles { autos: r.autos.clone(), items, cancel: r.cancel.clone() };
                self.worker.send(job);
            }
        }
        let Some(r) = self.auto_multi.run.as_ref() else { return };
        if !r.files_ended || r.open.is_some() {
            return;
        }
        let Some(r) = self.auto_multi.run.take() else { return };
        let mut r = r;
        let changed = r.targets.len();
        // the open photo: its settings in memory are the freshest (edits not saved yet); the measured values go onto them
        if let Some(e) = self.current.as_ref().map(|c| &self.entries[c.index]) {
            for t in r.targets.iter_mut().filter(|t| t.image == e.image && t.copy == e.copy) {
                if let Some(p) = t.patch.take() {
                    t.set = Some(stored(&crate::multi_apply::apply_patch(&e.settings, &p)));
                }
            }
        }
        if changed > 0 {
            let cmd = crate::history::Command::new(crate::history::Hint::auto_of(&area_of(&r.autos)));
            self.multi_submit(Vec::new(), r.targets, true, Some((cmd, false)));
            // the result line below says what happened; the saving job adds no message of its own (it replaced this one)
            self.multi_quiet_last();
            self.lib.rating_not_recent();
        }
        for (name, why) in &r.skipped {
            engine::log(&format!("auto {:?} for the selection: {name} skipped ({why})", r.autos));
        }
        let text = result_text(&r.autos, changed, r.unchanged, &r.skipped, r.cancelled, r.done, r.total);
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() {
            eprintln!("hist auto {:?}: {}", r.autos, crate::show_text(&text));
        }
        self.notes.complete(text, now, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::i18n::{locale::TestLanguage, Language};

    /// The title bar shows how many changed and that it was cancelled (before: only a green dot, the saving
    /// job's longer line had replaced the result and did not fit).
    #[test]
    fn the_title_bar_shows_the_count_and_the_cancel() {
        let _de = TestLanguage::set(Language::De);
        let full = format!("{} – {}", short_result(3, true), summary("Auto: Weißabgleich", 3, 0, &[]));
        assert_eq!(crate::activity::short_text(&full), "3 Fotos geändert · abgebrochen");
        assert_eq!(crate::activity::short_text(&format!("{} – x", short_result(0, false))), "Keine Änderung");
        assert_eq!(short_result(1, false), "1 Foto geändert");
    }

    #[test]
    fn summary_counts_and_names_the_skipped_photos() {
        let _de = TestLanguage::set(Language::De);
        let t = summary("Weißabgleich: Automatisch", 3, 1, &[]);
        assert_eq!(t, "Weißabgleich: Automatisch · 3 Fotos geändert, 1 unverändert");
        let skipped = vec![
            ("A.X3F".to_string(), "Diese Kamera hat keinen automatischen Weißabgleich".to_string()),
            ("B.X3F".to_string(), "Diese Kamera hat keinen automatischen Weißabgleich".to_string()),
            ("C.X3F".to_string(), "x".to_string()),
        ];
        assert_eq!(summary("Weißabgleich: Automatisch", 1, 0, &[]), "Weißabgleich: Automatisch · 1 Foto geändert");
        let t = summary("Weißabgleich: Automatisch", 0, 0, &skipped);
        assert!(t.starts_with("Weißabgleich: Automatisch · keine Änderung · 3 übersprungen (A.X3F: "), "{t}");
        assert!(t.contains("B.X3F") && !t.contains("C.X3F") && t.ends_with(" …)"), "{t}");
    }

    /// A synthetic photo: several settings at once give the same as the buttons pressed one after the other, each
    /// single one is the function of the button (`auto_settings` on the loaded photo); a missing file is an error.
    #[test]
    fn several_settings_equal_the_buttons_one_after_the_other() {
        let dir = sysdirs::temp_dir().join(format!("graineo-auto-chain-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        let p = dir.join("synthetic.jpg");
        let img = image::RgbImage::from_fn(640, 427, |x, y| {
            let v = (x * 160 / 640 + y * 40 / 427) as u8;
            image::Rgb([v / 2 + 40, v / 2 + 30, v / 3 + 20])
        });
        img.save(&p).unwrap();
        let base = Settings::default();
        let go = || true;
        let mut step = base.clone();
        for a in Auto::ALL {
            if let Ok(n) = engine::jobs::auto_for_file(&[a], &p, &step, go) {
                step = n;
            }
        }
        let all = engine::jobs::auto_for_file(&Auto::ALL, &p, &base, go).unwrap();
        assert_eq!(stored(&all), stored(&step));
        let tone = engine::jobs::auto_for_file(&[Auto::Tone], &p, &base, go).unwrap();
        assert_ne!(stored(&tone), stored(&base), "the dark synthetic photo gets an automatic tone");
        assert!(engine::jobs::auto_for_file(&Auto::ALL, &dir.join("missing.jpg"), &base, go).is_err());
        assert_eq!(area_of(&[Auto::WhiteBalance, Auto::Tone]), "Weißabgleich, Tonwerte");
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }

    /// Time per photo for "Alle vier" (measurement, not a check): `GRAINEO_AUTO_TIMING_FILES="a.X3F;b.jpg"`.
    #[test]
    #[ignore]
    fn timing_per_photo() {
        let files = std::env::var("GRAINEO_AUTO_TIMING_FILES").unwrap_or_default();
        for f in files.split(';').filter(|f| !f.is_empty()) {
            let p = PathBuf::from(f);
            for a in [&[Auto::WhiteBalance][..], &[Auto::Tone], &[Auto::Curve], &[Auto::Perspective], &Auto::ALL] {
                let t = sysdirs::clock::Instant::now();
                let r = engine::jobs::auto_for_file(a, &p, &Settings::default(), || true);
                eprintln!("timing {} {:?}: {:.0} ms ({})", p.display(), a, t.elapsed().as_secs_f64() * 1000.0, if r.is_ok() { "ok" } else { "err" });
            }
        }
    }
}
