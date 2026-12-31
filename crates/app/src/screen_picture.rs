//! Photos in the size of a screen, for views that show a photo large without the Develop view: the slideshow
//! (`slideshow.rs`) and the second window (`second_window.rs`). One way for both, nothing is developed twice:
//!
//! 1. a version already here (enough pixels, same settings),
//! 2. a version stored in the preview store that shows exactly the current development ([`crate::stored_view`]),
//! 3. else the photo is developed once in the size needed, in the background, one photo at a time, and stored as its
//!    large version – the next view that needs it finds it at step 2.
//!
//! The owner decides which photos it wants and in which order; it shows the library's previews until a version is here.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::mpsc;

use eframe::egui;
use engine::live::Cancel;

use crate::library_ui::LibraryView;

/// Versions kept (the slideshow: current and next slide, also pairs, and the one before for paging back).
const KEEP: usize = 6;

/// A photo in the size of the screen (all settings, the same way as the copy for the clipboard).
pub(crate) struct Picture {
    pub tex: egui::TextureHandle,
    level: u32,
    fingerprint: u64,
    /// arrival (fade-in over the preview)
    pub at: f64,
}

struct Done {
    image: i64,
    level: u32,
    fingerprint: u64,
    result: Result<image::RgbImage, String>,
    ms: u128,
    name: String,
}

/// A photo wanted in the size of the screen.
pub(crate) struct Request<'a> {
    pub image: i64,
    pub name: &'a str,
    pub path: &'a Path,
    /// name of the virtual copy
    pub copy: Option<&'a str>,
    pub settings: &'a develop::Settings,
    /// own settings stored for the photo (`Entry::stored`)
    pub stored: bool,
    /// long edge in physical pixels
    pub need: u32,
    /// how long (s) a stored version being read is waited for before the photo is developed after all
    pub wait: f64,
    pub lane: engine::threads::Lane,
    /// develop the photo when no stored version fits (else only what is stored)
    pub develop: bool,
}

#[derive(Default)]
pub(crate) struct ScreenPictures {
    /// name of the view in log lines, textures and threads
    label: &'static str,
    ready: HashMap<i64, Picture>,
    /// most recently used first
    order: Vec<i64>,
    failed: HashSet<i64>,
    /// one photo is developed at a time: which, and how to stop it
    running: Option<(i64, Cancel)>,
    rx: Option<mpsc::Receiver<Done>>,
    tx: Option<mpsc::Sender<Done>>,
    /// since when a stored version is being read
    waiting: HashMap<i64, f64>,
}

impl ScreenPictures {
    /// The view opens: results of an earlier showing no longer arrive, failed photos are tried again.
    pub fn open(&mut self, label: &'static str) {
        let (tx, rx) = mpsc::channel();
        self.label = label;
        self.tx = Some(tx);
        self.rx = Some(rx);
        self.failed.clear();
        self.waiting.clear();
    }

    /// The view closes: every texture is given back, a render still running is dropped when it arrives.
    pub fn close(&mut self) {
        self.ready.clear();
        self.order.clear();
        self.rx = None;
        self.tx = None;
        self.running = None;
    }

    pub fn get(&self, image: i64) -> Option<&Picture> {
        self.ready.get(&image)
    }

    /// The version that shows exactly the settings with this fingerprint, large enough for `need`.
    pub fn exact(&self, image: i64, fingerprint: u64, need: u32) -> Option<&Picture> {
        self.get(image).filter(|p| p.fingerprint == fingerprint && p.level * 100 >= need * 92)
    }

    /// Memory is short: every version but that of `image` goes.
    pub fn trim(&mut self, image: Option<i64>) {
        self.ready.retain(|i, _| Some(*i) == image);
        self.order.retain(|i| Some(*i) == image);
    }

    /// Nothing more to wait for: the version is here, or there will be none.
    pub fn settled(&self, image: i64) -> bool {
        self.ready.contains_key(&image) || self.failed.contains(&image)
    }

    pub fn failed(&self, image: i64) -> bool {
        self.failed.contains(&image)
    }

    /// The photo cannot be had in this showing (not in the list any more).
    pub fn give_up(&mut self, image: i64) {
        self.failed.insert(image);
    }

    /// A photo is being developed (at most one at a time).
    pub fn busy(&self) -> bool {
        self.running.is_some()
    }

    /// Only this photo is wanted from now on: the development of another one stops, and how long another stored
    /// version was waited for no longer counts.
    pub fn only(&mut self, image: Option<i64>) {
        self.waiting.retain(|i, _| Some(*i) == image);
        if let Some((_, cancel)) = self.running.as_ref().filter(|(i, c)| Some(*i) != image && !c.is_cancelled()) {
            cancel.cancel();
        }
    }

    /// The running development stops; the photo stays wanted.
    pub fn stop(&mut self) {
        if let Some((_, cancel)) = self.running.as_ref().filter(|(_, c)| !c.is_cancelled()) {
            cancel.cancel();
        }
    }

    /// A stored version of the photo is being read.
    pub fn reading(&self, image: i64) -> bool {
        self.waiting.contains_key(&image)
    }

    /// Every frame: take what was developed in the background.
    pub fn receive(&mut self, ctx: &egui::Context, now: f64) {
        let done: Vec<Done> = self.rx.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default();
        for d in done {
            let stopped = self.running.take().is_some_and(|(_, c)| c.is_cancelled());
            match d.result {
                Ok(img) => {
                    engine::log(&format!("{} sharp: {} {}x{} (level {}) in {} ms", self.label, d.name, img.width(), img.height(), d.level, d.ms));
                    let size = [img.width() as usize, img.height() as usize];
                    let tex = ctx.load_texture(format!("{}-sharp-{}", self.label, d.image), egui::ColorImage::from_rgb(size, img.as_raw()), egui::TextureOptions::LINEAR);
                    self.keep(d.image, Picture { tex, level: d.level, fingerprint: d.fingerprint, at: now });
                }
                // (it can be wanted again)
                Err(_) if stopped => engine::log(&format!("{} sharp: {} stopped after {} ms", self.label, d.name, d.ms)),
                Err(e) => {
                    engine::log(&format!("{} sharp: {} failed: {e}", self.label, d.name));
                    self.failed.insert(d.image);
                }
            }
            ctx.request_repaint();
        }
    }

    /// Get one photo: kept, from the store, or (only while not [`Self::busy`]) developed. Returns whether a render was
    /// started; then nothing else can be until it has arrived.
    pub fn want(&mut self, ctx: &egui::Context, now: f64, lib: &mut LibraryView, r: &Request) -> bool {
        let (image, need) = (r.image, r.need);
        let fingerprint = engine::fingerprint::settings_fp(r.settings);
        // a version a little smaller than measured (within the Ken Burns reserve) is kept: no second render
        if self.ready.get(&image).is_some_and(|x| x.level * 100 >= need * 92 && x.fingerprint == fingerprint) {
            lru_touch(&mut self.order, image, KEEP);
            return false;
        }
        // a stored version showing the current development, large enough (offline copy, developed large level, a
        // render of an earlier showing): no development
        let expected = crate::browse::expected(r.settings, r.stored, r.path, r.copy);
        match lib.stored_version(image, expected, need) {
            crate::stored_view::Version::Ready(tex) => {
                crate::log(&format!("{} stored: {} {}x{} for level {need}", self.label, r.name, tex.size()[0], tex.size()[1]));
                self.waiting.remove(&image);
                self.keep(image, Picture { tex, level: need, fingerprint, at: now });
                return false;
            }
            // being read: a moment, then developed after all (a file gone meanwhile never blocks the view)
            crate::stored_view::Version::Loading if now - *self.waiting.entry(image).or_insert(now) < r.wait => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                return false;
            }
            crate::stored_view::Version::Loading => {}
            crate::stored_view::Version::Missing => {
                self.waiting.remove(&image);
            }
        }
        if !r.develop || self.busy() {
            return false;
        }
        let target = lib.stored_target(image, expected);
        if target.is_none() {
            crate::log(&format!("{} sharp: {} not stored (virtual copy or no preview store)", self.label, r.name));
        }
        let Some(tx) = self.tx.clone() else { return true };
        let cancel = Cancel::new();
        self.running = Some((image, cancel.clone()));
        let (path, settings, stored, name, ctx2, label) = (r.path.to_path_buf(), r.settings.clone(), r.stored, r.name.to_owned(), ctx.clone(), self.label);
        crate::ui_threads::spawn(r.lane, move || {
            let t0 = sysdirs::clock::Instant::now();
            let mut result = crate::photo_copy::develop_level(&path, &settings, stored, need, None, &cancel);
            let ms = t0.elapsed().as_millis();
            let keep = result.as_ref().ok().cloned();
            // no long computation is started here: a photo whose neural denoising is missing shows without it, as in
            // Develop, and that picture is not stored
            if result.as_ref().err().is_some_and(|e| e == crate::large_preview::DENOISE_NOT_READY) {
                result = crate::photo_copy::develop_level(&path, &engine::jobs::without_denoising(&settings), stored, need, None, &cancel);
            }
            let _ = tx.send(Done { image, level: need, fingerprint, result, ms, name });
            ctx2.request_repaint();
            // stored as the photo's large version: the next view with the same state does not develop it again
            if let (Some(img), Some(t)) = (keep, target) {
                // a thread of its own (the background pool may be busy with offline copies for minutes), "utility":
                // one JPEG of ≈ 1 MB; at background priority it took 10–20 s and was often lost when the show ended
                let _ = sysdirs::thread::Builder::new().name(format!("{label}-store")).spawn(move || {
                    pools::platform::set_priority(pools::platform::Priority::Utility);
                    crate::stored_view::store(&t, img);
                });
            }
        });
        true
    }

    fn keep(&mut self, image: i64, picture: Picture) {
        self.ready.insert(image, picture);
        for old in lru_touch(&mut self.order, image, KEEP) {
            self.ready.remove(&old);
        }
    }
}

/// Least recently used order: `image` to the front; returns the images that fall out beyond `keep`.
fn lru_touch(order: &mut Vec<i64>, image: i64, keep: usize) -> Vec<i64> {
    order.retain(|&b| b != image);
    order.insert(0, image);
    if order.len() > keep {
        order.split_off(keep)
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_keeps_the_newest() {
        let mut o = Vec::new();
        for b in 1..=4 {
            assert!(lru_touch(&mut o, b, 4).is_empty());
        }
        // paging back to 2: it moves to the front, nothing falls out
        assert!(lru_touch(&mut o, 2, 4).is_empty());
        assert_eq!(o, vec![2, 4, 3, 1]);
        assert_eq!(lru_touch(&mut o, 5, 4), vec![1]);
        assert_eq!(o, vec![5, 2, 4, 3]);
    }

    #[test]
    fn a_new_showing_tries_failed_photos_again() {
        let mut p = ScreenPictures::default();
        p.open("test");
        assert!(!p.settled(7));
        p.give_up(7);
        assert!(p.settled(7) && p.failed(7));
        p.close();
        p.open("test");
        assert!(!p.settled(7) && !p.busy());
    }

    #[test]
    fn only_the_photo_wanted_is_developed_on() {
        let ctx = egui::Context::default();
        let mut p = ScreenPictures::default();
        p.open("test");
        let cancel = Cancel::new();
        p.running = Some((7, cancel.clone()));
        p.waiting = HashMap::from([(7, 1.0), (8, 1.0)]);
        p.only(Some(7));
        assert!(!cancel.is_cancelled() && p.reading(7) && !p.reading(8));
        p.only(Some(9));
        // it still runs until it has stopped: nothing else starts beside it
        assert!(cancel.is_cancelled() && p.busy() && !p.reading(7));
        // stopped for the main window: the photo stays wanted
        let cancel = Cancel::new();
        p.running = Some((7, cancel.clone()));
        p.waiting = HashMap::from([(7, 1.0)]);
        p.stop();
        assert!(cancel.is_cancelled() && p.busy() && p.reading(7) && !p.failed(7));
        let done = Done { image: 7, level: 9, fingerprint: 0, result: Err("stopped".into()), ms: 1, name: String::new() };
        p.tx.as_ref().unwrap().send(done).unwrap();
        p.receive(&ctx, 2.0);
        assert!(!p.busy() && !p.failed(7), "it can be wanted again");
    }
}
