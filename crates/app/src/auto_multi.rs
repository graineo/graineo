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
    auto: Auto,
    rx: Receiver<Msg>,
    cancel: Arc<AtomicBool>,
    total: usize,
    done: usize,
    targets: Vec<Target>,
    unchanged: usize,
    skipped: Vec<(String, String)>,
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

    /// (setting, measured, of) while measuring.
    pub fn progress(&self) -> Option<(Auto, usize, usize)> {
        self.run.as_ref().map(|r| (r.auto, r.done, r.total))
    }
}

impl Drop for AutoMulti {
    fn drop(&mut self) {
        if let Some(r) = &self.run {
            r.cancel.store(true, Ordering::Relaxed);
        }
    }
}

/// Settings as stored (the view is not part of them).
fn stored(s: &Settings) -> Settings {
    Settings { view: View::Developed, ..s.clone() }
}

/// Result text of an auto setting for a selection: how many photos changed, how many were skipped and why (the first
/// reasons with the file names).
pub fn summary(title: &str, changed: usize, unchanged: usize, skipped: &[(String, String)]) -> String {
    let mut t = if changed == 0 { crate::trf!("{t} · keine Änderung", t = title) } else { crate::trf!("{t} · {n} Fotos geändert", t = title, n = changed) };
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

/// Measure `items` on a helper thread; results arrive in the receiver, `cancel` stops before the next photo.
fn measure(auto: Auto, items: Vec<Item>, cancel: Arc<AtomicBool>, ctx: egui::Context) -> Receiver<Msg> {
    let (tx, rx) = channel();
    let spawned = std::thread::Builder::new().name("auto-selection".into()).spawn({
        let tx = tx.clone();
        let cancel = cancel.clone();
        move || {
            // the user waits for it (progress in the status): one thread, not throttled like background work
            library::platform::set_priority(library::platform::Priority::Utility);
            for it in items {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let (mut before, ..) = crate::sidecar::load_entry(&it.path, it.copy.as_deref());
                rawdev::film_profiles::remember_reference(&mut before);
                let keep_going = || !cancel.load(Ordering::Relaxed);
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::jobs::auto_for_file(auto, &it.path, &before, keep_going)));
                let msg = match r {
                    Ok(Ok(after)) if stored(&after) != stored(&before) => Msg::Changed(Target { image: it.image, copy: it.copy, path: it.path, set: Some(stored(&after)) }),
                    Ok(Ok(_)) => Msg::Unchanged,
                    Ok(Err(e)) => Msg::Skipped(it.name, e),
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
                targets.push(Target { image: e.image, copy: e.copy.clone(), path: e.path.clone(), set: Some(stored(&after)) });
            }
            Ok(_) => unchanged += 1,
            Err(why) => skipped.push((self.entries[index].name.clone(), why)),
        }
        if a == Auto::Perspective {
            self.straighten = false;
            self.persp_grid_until = now + 1.2;
        }
        let items: Vec<Item> = others.iter().map(|&i| &self.entries[i]).map(|e| Item { image: e.image, copy: e.copy.clone(), path: e.path.clone(), name: e.name.clone() }).collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let total = items.len() + 1;
        let rx = measure(a, items, cancel.clone(), self.worker.ctx().clone());
        if crate::env::var_os("GRAINEO_DATA_DIR").is_some() {
            eprintln!("hist auto {a:?}: selection of {total} photos");
        }
        self.auto_multi.run = Some(Run { auto: a, rx, cancel, total, done: 1, targets, unchanged, skipped });
    }

    /// Every frame: results of the helper thread; when all photos are measured, the new settings go to the background
    /// writer as one undoable command and the status says what happened.
    pub(crate) fn auto_selection_follow(&mut self, now: f64) {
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
        let changed = r.targets.len();
        if changed > 0 {
            let cmd = crate::history::Command::new(crate::history::Hint::auto_of(r.auto.area()));
            self.multi_submit(Vec::new(), r.targets, true, Some((cmd, false)));
            self.lib.rating_not_recent();
        }
        for (name, why) in &r.skipped {
            crate::log(&format!("auto {:?} for the selection: {name} skipped ({why})", r.auto));
        }
        let text = summary(crate::tr(r.auto.title()), changed, r.unchanged, &r.skipped);
        if crate::env::var_os("GRAINEO_DATA_DIR").is_some() {
            eprintln!("hist auto {:?}: {text}", r.auto);
        }
        self.notes.done(text, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::i18n::{locale::TestLanguage, Language};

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
            Item { image: 1, copy: None, path: dir.join("missing-1.X3F"), name: "missing-1.X3F".into() },
            Item { image: 2, copy: None, path: dir.join("missing-2.NEF"), name: "missing-2.NEF".into() },
        ];
        let rx = measure(Auto::Tone, items, Arc::new(AtomicBool::new(false)), egui::Context::default());
        let msgs: Vec<Msg> = rx.iter().collect();
        assert!(matches!(msgs.last(), Some(Msg::End)));
        let skipped: Vec<&str> = msgs.iter().filter_map(|m| if let Msg::Skipped(n, _) = m { Some(n.as_str()) } else { None }).collect();
        assert_eq!(skipped, ["missing-1.X3F", "missing-2.NEF"]);
        // cancelled before the first photo: nothing measured, still an end
        let rx = measure(Auto::Tone, vec![Item { image: 3, copy: None, path: dir.join("x.X3F"), name: "x.X3F".into() }], Arc::new(AtomicBool::new(true)), egui::Context::default());
        let msgs: Vec<Msg> = rx.iter().collect();
        assert_eq!(msgs.len(), 1);
        assert!(matches!(msgs[0], Msg::End));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
