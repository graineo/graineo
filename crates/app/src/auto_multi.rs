//! The auto row under the histogram (`hist_block.rs`) for several selected photos: each photo gets **its own**
//! automatic result (white balance, tone, tone curve, perspective measured on that photo), not the values of the open
//! one.
//!
//! The open photo is measured right away in the UI thread (its previews and histogram are there). The others are
//! loaded one after the other on a helper thread at utility priority, like for their grid previews, and measured
//! there; the UI thread only collects the results (progress in the status, never waits). When all are measured, the
//! new settings go to the background writer of "Apply to the selection" (`multi_apply.rs`) as exact settings per
//! photo: saved block by block, one step of the develop history per photo, one ⌘Z for all. A photo the setting cannot
//! act on (no automatic white balance, no lines for the perspective, a merged photo not computed yet, a file that does
//! not load) is skipped and named in the result.
//!
//! The library offers the same for the selection without an open photo (context menu "Auto anwenden ▸", one or all
//! four settings at once, [`App::run_auto_library`]): every photo is measured on the helper thread, several settings
//! in the order of the auto row on the photo loaded once. The run shows "n von m" in the activities, can be cancelled
//! there (what was measured is applied, one ⌘Z) and counts photos that cannot be reached or loaded without stopping.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use develop::{Settings, View};
use eframe::egui;

use crate::hist_block::Auto;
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

enum Msg {
    /// new settings for this photo
    Changed(Target),
    /// measured, nothing to change
    Unchanged,
    /// (file name, reason in German)
    Skipped(String, String),
    End,
}

/// A running auto setting for a selection.
struct Run {
    autos: Vec<Auto>,
    rx: Receiver<Msg>,
    cancel: Arc<AtomicBool>,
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
            r.cancel.store(true, Ordering::Relaxed);
            r.cancelled = true;
        }
    }
}

impl Drop for AutoMulti {
    fn drop(&mut self) {
        if let Some(r) = &self.run {
            r.cancel.store(true, Ordering::Relaxed);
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

/// Measure `items` on a helper thread; results arrive in the receiver, `cancel` stops before the next photo.
fn measure(autos: Vec<Auto>, items: Vec<Item>, cancel: Arc<AtomicBool>, ctx: egui::Context) -> Receiver<Msg> {
    let (tx, rx) = channel();
    let spawned = std::thread::Builder::new().name("auto-selection".into()).spawn({
        let tx = tx.clone();
        let cancel = cancel.clone();
        move || {
            // the user waits for it (progress in the status): one thread, not throttled like background work
            library::platform::set_priority(library::platform::Priority::Utility);
            let delay = crate::env::var_os("GRAINEO_DATA_DIR").and(crate::env::var("GRAINEO_AUTO_LIBRARY_DELAY_MS").ok()).and_then(|v| v.parse::<u64>().ok());
            for it in items {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                if let Some(ms) = delay {
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                }
                let mut before = match it.settings {
                    Some(s) => s,
                    None => crate::sidecar::load_entry(&it.path, it.copy.as_deref()).0,
                };
                rawdev::film_profiles::remember_reference(&mut before);
                let keep_going = || !cancel.load(Ordering::Relaxed);
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::jobs::auto_for_file(&autos, &it.path, &before, keep_going)));
                let msg = match r {
                    // only what the auto setting changed, laid onto the photo's settings when they are saved (edits made
                    // during the run stay)
                    Ok(Ok(after)) if stored(&after) != stored(&before) => Msg::Changed(Target { image: it.image, copy: it.copy, path: it.path, set: None, patch: Some(Arc::new(crate::multi_apply::patch_of(&before, &after))) }),
                    Ok(Ok(_)) => Msg::Unchanged,
                    // cancelled while loading: not counted as a fault
                    Ok(Err(_)) if cancel.load(Ordering::Relaxed) => break,
                    // the reason without the path (one short line; the file name is named beside it)
                    Ok(Err(e)) => Msg::Skipped(it.name, e.replace(&format!("{}: ", it.path.display()), "")),
                    Err(_) => Msg::Skipped(it.name, "interner Fehler".into()),
                };
                let _ = tx.send(msg);
                ctx.request_repaint();
            }
            let _ = tx.send(Msg::End);
            ctx.request_repaint();
        }
    });
    if spawned.is_err() {
        let _ = tx.send(Msg::End);
    }
    rx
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
        let Some(c) = self.current.as_ref() else { return };
        let index = c.index;
        let before = stored(&self.entries[index].settings);
        let src = crate::hist_block::AutoSource { previews: &c.loaded.previews, cal: &c.loaded.cal, full_size: c.loaded.full_size, out_hist: c.out_hist.as_ref() };
        let (mut targets, mut unchanged, mut skipped) = (Vec::new(), 0, Vec::new());
        match crate::hist_block::auto_settings(a, &src, &before) {
            Ok(after) if stored(&after) != before => {
                let e = &self.entries[index];
                targets.push(Target { image: e.image, copy: e.copy.clone(), path: e.path.clone(), set: None, patch: Some(Arc::new(crate::multi_apply::patch_of(&before, &after))) });
            }
            Ok(_) => unchanged += 1,
            Err(why) => skipped.push((self.entries[index].name.clone(), why)),
        }
        if a == Auto::Perspective {
            self.straighten = false;
            self.persp_grid_until = now + 1.2;
        }
        let items: Vec<Item> = others.iter().map(|&i| &self.entries[i]).map(|e| Item { image: e.image, copy: e.copy.clone(), path: e.path.clone(), name: e.name.clone(), settings: None }).collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let total = items.len() + 1;
        let rx = measure(vec![a], items, cancel.clone(), self.worker.ctx().clone());
        if crate::env::var_os("GRAINEO_DATA_DIR").is_some() {
            eprintln!("hist auto {a:?}: selection of {total} photos");
        }
        self.auto_multi.run = Some(Run { autos: vec![a], rx, cancel, total, done: 1, targets, unchanged, skipped, cancelled: false });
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
            self.notes.done(crate::tr("Läuft gerade für die Auswahl").to_string(), now);
            return;
        }
        // the open photo: its settings in memory are the current ones
        let open = self.current.as_ref().map(|c| &self.entries[c.index]).map(|e| (e.image, e.copy.clone(), stored(&e.settings)));
        let mut skipped = Vec::new();
        let mut items = Vec::new();
        for (image, copy, path, name, reachable) in files {
            if !crate::image_kind::from_extension(path.extension().and_then(|x| x.to_str()).unwrap_or("")).editable() {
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
        let cancel = Arc::new(AtomicBool::new(false));
        let done = skipped.len();
        let rx = measure(autos.clone(), items, cancel.clone(), self.worker.ctx().clone());
        if crate::env::var_os("GRAINEO_DATA_DIR").is_some() {
            eprintln!("library auto {autos:?}: selection of {total} photos");
        }
        self.auto_multi.run = Some(Run { autos, rx, cancel, total, done, targets: Vec::new(), unchanged: 0, skipped, cancelled: false });
    }

    /// Every frame: results of the helper thread; when all photos are measured, the new settings go to the background
    /// writer as one undoable command and the status says what happened.
    pub(crate) fn auto_selection_follow(&mut self, now: f64) {
        // test hook (only with GRAINEO_DATA_DIR): GRAINEO_AUTO_LIBRARY="<bits of Auto::ALL>@<s>" runs "Auto anwenden" on
        // the selection once (GRAINEO_LIBRARY_TEST="select=1+2"), s seconds after the start (screenshots of the progress, with
        // GRAINEO_ACTIVITY_OPEN=auto; GRAINEO_AUTO_LIBRARY_DELAY_MS slows each photo down)
        static ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if crate::env::var_os("GRAINEO_DATA_DIR").is_some() && !ONCE.load(Ordering::Relaxed) {
            if let Some((m, t)) = crate::env::var("GRAINEO_AUTO_LIBRARY").ok().and_then(|v| {
                let (m, t) = v.split_once('@')?;
                Some((m.trim().parse::<u8>().ok()?, t.trim().parse::<f64>().ok()?))
            }) {
                if now >= t && !self.lib.target_files().is_empty() {
                    ONCE.store(true, Ordering::Relaxed);
                    let autos = Auto::ALL.into_iter().enumerate().filter(|(i, _)| m & (1 << i) != 0).map(|(_, a)| a).collect();
                    let files = self.lib.target_files();
                    self.run_auto_on(autos, files, now);
                } else {
                    self.worker.ctx().request_repaint_after(std::time::Duration::from_millis(250));
                }
            }
        }
        let Some(r) = self.auto_multi.run.as_mut() else { return };
        let mut ended = false;
        for m in r.rx.try_iter() {
            match m {
                Msg::Changed(t) => {
                    r.targets.push(t);
                    r.done += 1;
                }
                Msg::Unchanged => {
                    r.unchanged += 1;
                    r.done += 1;
                }
                Msg::Skipped(name, why) => {
                    r.skipped.push((name, why));
                    r.done += 1;
                }
                Msg::End => ended = true,
            }
        }
        if !ended {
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
            crate::log(&format!("auto {:?} for the selection: {name} skipped ({why})", r.autos));
        }
        let mut text = summary(&title_of(&r.autos), changed, r.unchanged, &r.skipped);
        if r.cancelled {
            text.push_str(&format!(" · {}", crate::trf!("abgebrochen nach {i} von {total}", i = r.done, total = r.total)));
        }
        // the title bar shows what comes before " – " (activity::short_text): how many changed, and that it was cancelled
        let text = format!("{} – {text}", short_result(changed, r.cancelled));
        if crate::env::var_os("GRAINEO_DATA_DIR").is_some() {
            eprintln!("hist auto {:?}: {text}", r.autos);
        }
        self.notes.done(text, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::i18n::{locale::TestLanguage, Language};

    /// The title bar shows how many changed and that it was cancelled (QA 1.8.0-test.4: only a green dot, the saving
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

    /// The helper thread measures every photo once, reports a photo that does not load as skipped and always ends.
    #[test]
    fn measuring_reports_every_photo_and_ends() {
        let dir = std::env::temp_dir().join(format!("graineo-auto-multi-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let items = vec![
            Item { image: 1, copy: None, path: dir.join("missing-1.X3F"), name: "missing-1.X3F".into(), settings: None },
            Item { image: 2, copy: None, path: dir.join("missing-2.NEF"), name: "missing-2.NEF".into(), settings: None },
        ];
        let rx = measure(vec![Auto::Tone], items, Arc::new(AtomicBool::new(false)), egui::Context::default());
        let msgs: Vec<Msg> = rx.iter().collect();
        assert!(matches!(msgs.last(), Some(Msg::End)));
        let skipped: Vec<&str> = msgs.iter().filter_map(|m| if let Msg::Skipped(n, _) = m { Some(n.as_str()) } else { None }).collect();
        assert_eq!(skipped, ["missing-1.X3F", "missing-2.NEF"]);
        // cancelled before the first photo: nothing measured, still an end
        let rx = measure(vec![Auto::Tone], vec![Item { image: 3, copy: None, path: dir.join("x.X3F"), name: "x.X3F".into(), settings: None }], Arc::new(AtomicBool::new(true)), egui::Context::default());
        let msgs: Vec<Msg> = rx.iter().collect();
        assert_eq!(msgs.len(), 1);
        assert!(matches!(msgs[0], Msg::End));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A synthetic photo: several settings at once give the same as the buttons pressed one after the other, each
    /// single one is the function of the button (`auto_settings` on the loaded photo); a missing file is an error.
    #[test]
    fn several_settings_equal_the_buttons_one_after_the_other() {
        let dir = std::env::temp_dir().join(format!("graineo-auto-chain-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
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
            if let Ok(n) = crate::jobs::auto_for_file(&[a], &p, &step, go) {
                step = n;
            }
        }
        let all = crate::jobs::auto_for_file(&Auto::ALL, &p, &base, go).unwrap();
        assert_eq!(stored(&all), stored(&step));
        let tone = crate::jobs::auto_for_file(&[Auto::Tone], &p, &base, go).unwrap();
        assert_ne!(stored(&tone), stored(&base), "the dark synthetic photo gets an automatic tone");
        assert!(crate::jobs::auto_for_file(&Auto::ALL, &dir.join("missing.jpg"), &base, go).is_err());
        assert_eq!(area_of(&[Auto::WhiteBalance, Auto::Tone]), "Weißabgleich, Tonwerte");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Time per photo for "Alle vier" (measurement, not a check): `GRAINEO_AUTO_TIMING_FILES="a.X3F;b.jpg"`.
    #[test]
    #[ignore]
    fn timing_per_photo() {
        let files = std::env::var("GRAINEO_AUTO_TIMING_FILES").unwrap_or_default();
        for f in files.split(';').filter(|f| !f.is_empty()) {
            let p = PathBuf::from(f);
            for a in [&[Auto::WhiteBalance][..], &[Auto::Tone], &[Auto::Curve], &[Auto::Perspective], &Auto::ALL] {
                let t = std::time::Instant::now();
                let r = crate::jobs::auto_for_file(a, &p, &Settings::default(), || true);
                eprintln!("timing {} {:?}: {:.0} ms ({})", p.display(), a, t.elapsed().as_secs_f64() * 1000.0, if r.is_ok() { "ok" } else { "err" });
            }
        }
    }
}
