//! HDR rendition of a photo (gain map on export, see `gainmap` and `rawdev::export::hdr_scene`):
//! - the slider row "HDR-Leuchtkraft" at the end of "Tonwert" (headroom in stops, switch right after the name);
//! - the map of the preview, computed in the background from the rendered preview like the export does: shown in EDR
//!   on an HDR display (`photo_display`), otherwise as the overlay "Leuchtende Bereiche" (steps +0.5/+1/+2 EV).
//!
//! Sigma photos get the gain map on export; their preview has no HDR rendition yet.

use std::sync::Arc;

use develop::{HdrOutput, Settings};
use eframe::egui;
use rawdev::doc::HdrMap;

use crate::lr;

/// Hint of the slider (chooses its help card in `help::for_slider`).
pub const GLOW_HINT: &str = "Lichter über Weiß auf HDR-Bildschirmen, in Blenden";

/// Shortcut: glowing areas / HDR display on and off.
pub const SHORTCUT: &str = "hdr_glow";

/// The "HDR" group of the Edit panel. `auto_source`: the photo is HDR by nature (merged HDR, gain map of its own).
pub fn section(ui: &mut egui::Ui, s: &mut Settings, auto_source: bool) {
    let film = s.film.is_active();
    // Test hook (own data folder only): `GRAINEO_HDR_ON=1` turns the HDR rendition on at first sight (screenshots)
    if s.hdr.on.is_none() && engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var("GRAINEO_HDR_ON").as_deref() == Ok("1") {
        s.hdr.on = Some(true);
    }
    // the browser version has no HDR rendition: the row stays (no jump), off and greyed with the reason
    let missing = crate::web_limits::reason(crate::web_limits::Feature::HdrOutput);
    let mut on = s.hdr.is_on(auto_source, film) && missing.is_none();
    // automatic and off because of the film look: the switch is shown greyed, the reason in its tooltip
    let film_off = s.hdr.on.is_none() && auto_source && film;
    // one slider row "HDR-Leuchtkraft", track and value field like every slider; the switch has its own cell right
    // after the name and its "?" (lr::slider_switch_cell), clear of the value field at the right end
    let top = ui.cursor().top();
    let left = ui.cursor().left();
    let cell = lr::slider_switch_cell(ui.painter(), left, top, "HDR-Leuchtkraft", true);
    let separate = cell.right() + 60.0 + lr::ITEM_GAP > left + ui.available_width();
    let mut separate_response = None;
    if separate {
        separate_response = Some(ui.add_enabled_ui(!film_off && missing.is_none(), |ui| lr::switch_text(ui, &mut on, "HDR-Leuchtkraft")).inner);
    }
    let lock = missing.clone().or_else(|| (!on).then(|| crate::lock_reason::off("HDR-Leuchtkraft")));
    lr::locked_around(ui, lock.as_deref(), if separate { egui::Rect::NOTHING } else { cell }, |ui| {
        let mut v = s.hdr.headroom as f64;
        // the row with its switch cell; as a favourite the register draws the slider alone ("tone.hdr_headroom")
        if crate::slider_registry::at_origin(ui, "tone.hdr_headroom", |ui| if separate { lr::slider_hint(ui, "HDR", &mut v, 0.0..=HdrOutput::MAX_HEADROOM as f64, HdrOutput::DEFAULT_HEADROOM as f64, 0.1, GLOW_HINT) } else { lr::slider_hint_switch(ui, "HDR-Leuchtkraft", &mut v, 0.0..=HdrOutput::MAX_HEADROOM as f64, HdrOutput::DEFAULT_HEADROOM as f64, 0.1, GLOW_HINT, cell) }) {
            s.hdr.headroom = v as f32;
            if ui.input(|i| i.pointer.any_down()) {
                ui.ctx().data_mut(|d| d.insert_temp(drag_id(), true));
            }
        }
    });
    let resp = separate_response.unwrap_or_else(|| lr::switch_cell(ui, cell, ui.scope_id().with("hdr-switch"), on, !film_off && missing.is_none()));
    if let Some(why) = missing {
        lr::hover_tip(ui, &resp, &why);
        return;
    }
    if resp.clicked() {
        if !separate { on = !on; }
        s.hdr.on = Some(on);
    }
    let tip = if film_off { crate::tr("HDR aus bei Film-Look – klicken zum Einschalten") } else if on { crate::tr("HDR ausschalten") } else { crate::tr("HDR einschalten") };
    lr::hover_tip(ui, &resp, tip);
}

fn drag_id() -> egui::Id {
    egui::Id::unique("hdr-glow-drag")
}

/// Is the slider "HDR-Leuchtkraft" being dragged? (The overlay shows itself meanwhile and goes on release.)
pub fn dragging(ctx: &egui::Context) -> bool {
    let down = ctx.input(|i| i.pointer.any_down());
    let flag = ctx.data(|d| d.get_temp::<bool>(drag_id())).unwrap_or(false);
    if flag && !down {
        ctx.data_mut(|d| d.remove::<bool>(drag_id()));
    }
    flag && down
}

/// Colours of the steps of "Leuchtende Bereiche" (theme colours, slightly transparent), premultiplied RGBA: chosen
/// by the interface and handed to the engine with `Job::HdrPreview`.
pub fn glow_levels() -> [[u8; 4]; 3] {
    lr::GLOW_LEVELS().map(|c| egui::Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 200).to_array())
}

use engine::hdr_preview::{compute, Done};

struct Job {
    index: usize,
    id: engine::DocId,
    settings: Settings,
    w: usize,
    h: usize,
    rgb: Vec<u8>,
}

/// A finished preview map: the app shows it in EDR (`photo_display::State::new_hdr_preview`) with the same 8-bit
/// preview it was computed from.
pub struct Ready {
    pub index: usize,
    pub settings: Settings,
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
    pub map: Arc<HdrMap>,
    /// full-resolution image (crop or whole) of the same photo and settings that arrived before this map
    pub detail: Option<DetailSrc>,
}

/// 8-bit image at full resolution (a crop or the whole image of the zoomed view) whose HDR version needs the map of
/// the same settings. The map is computed once per settings state; zoom and pan only cut and scale it.
pub struct DetailSrc {
    pub index: usize,
    pub settings: Settings,
    pub region: [usize; 4],
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
    /// size of the whole image at full resolution
    pub full: [usize; 2],
}

/// Preview maps of the open photo: one computation at a time (a job of the engine), the newest request waits.
#[derive(Default)]
pub struct Preview {
    /// answers of the engine not yet taken by [`Preview::poll`]
    inbox: Vec<Done>,
    busy: bool,
    pending: Option<Job>,
    current: Option<(usize, Settings, Arc<HdrMap>)>,
    glow: Option<(usize, Settings, egui::TextureHandle)>,
    /// histogram of the HDR rendition of photo `index` (the latest one, like the overlay)
    hist: Option<(usize, Arc<engine::hdr_preview::HdrHistogram>)>,
    /// full-resolution image waiting for its map (the map was still being computed when it arrived)
    detail_waiting: Option<DetailSrc>,
    /// "Leuchtende Bereiche" switched on (sun button / shortcut without an HDR display)
    pub show_glow: bool,
}

impl Preview {
    pub fn new() -> Self {
        Preview { show_glow: engine::env::var_os("GRAINEO_HDR_GLOW").is_some(), ..Default::default() }
    }

    /// A new 8-bit preview of photo `index` (engine entry `id`) arrived: compute its HDR map (if HDR is on) in the
    /// engine. `hdr_auto`: [`rawdev::RawFacts::hdr_auto`] of the photo.
    #[allow(clippy::too_many_arguments)]
    pub fn request(&mut self, worker: &engine::jobs::Worker<crate::photo_display::Received>, index: usize, id: engine::DocId, hdr_auto: bool, settings: &Settings, w: usize, h: usize, rgb: &[u8]) {
        if settings.hdr.effective(hdr_auto, settings.film.is_active()).is_none() {
            self.pending = None;
            self.current = None;
            self.glow = None;
            self.hist = None;
            self.detail_waiting = None;
            return;
        }
        let job = Job { index, id, settings: settings.clone(), w, h, rgb: rgb.to_vec() };
        if self.busy {
            self.pending = Some(job);
        } else {
            self.start(worker, job);
        }
    }

    fn start(&mut self, worker: &engine::jobs::Worker<crate::photo_display::Received>, j: Job) {
        self.busy = true;
        worker.send(engine::jobs::Job::HdrPreview { index: j.index, id: j.id, settings: j.settings, w: j.w, h: j.h, rgb: j.rgb, glow: glow_levels() });
    }

    /// The engine's answer to `Job::HdrPreview` (`None`: the photo is no longer open, nothing computed).
    pub fn arrived(&mut self, done: Option<Done>) {
        match done {
            Some(d) => self.inbox.push(d),
            None => self.busy = false,
        }
    }

    /// Every frame: take a finished map; returns it for the EDR display.
    pub fn poll(&mut self, worker: &engine::jobs::Worker<crate::photo_display::Received>, ctx: &egui::Context) -> Option<Ready> {
        let mut out = None;
        for d in std::mem::take(&mut self.inbox) {
            self.busy = false;
            self.hist = d.hist.map(|h| (d.index, Arc::new(h)));
            match (d.map.map(Arc::new), d.glow) {
                (Some(map), Some(glow)) => {
                    let tex = ctx.load_texture("hdr-glow", crate::render_display::pixels_image(&glow), egui::TextureOptions::NEAREST);
                    self.glow = Some((d.index, d.settings.clone(), tex));
                    self.current = Some((d.index, d.settings.clone(), map.clone()));
                    let detail = self.detail_waiting.take_if(|s| s.index == d.index && s.settings == d.settings);
                    out = Some(Ready { index: d.index, settings: d.settings, w: d.w, h: d.h, rgb: d.rgb, map, detail });
                }
                _ => {
                    self.current = None;
                    self.glow = None;
                }
            }
        }
        if !self.busy {
            if let Some(j) = self.pending.take() {
                self.start(worker, j);
            }
        }
        out
    }

    /// Map of photo `index` for these settings (crops at full resolution use it too).
    pub fn map_for(&self, index: usize, settings: &Settings) -> Option<Arc<HdrMap>> {
        self.current.as_ref().filter(|(i, s, _)| *i == index && s == settings).map(|(_, _, m)| m.clone())
    }

    /// A full-resolution image of photo `src.index` arrived: with the map of its settings at hand it is returned for
    /// the HDR conversion right away; while that map is still being computed it waits and comes with [`Ready`].
    pub fn detail(&mut self, src: DetailSrc) -> Option<(DetailSrc, Arc<HdrMap>)> {
        if let Some(map) = self.map_for(src.index, &src.settings) {
            return Some((src, map));
        }
        if self.busy || self.pending.is_some() {
            self.detail_waiting = Some(src);
        }
        None
    }

    /// Overlay texture of photo `index`: the latest one (while a slider moves the previous map stays until the next).
    pub fn glow_texture(&self, index: usize) -> Option<egui::TextureId> {
        self.glow.as_ref().filter(|(i, ..)| *i == index).map(|(.., t)| t.id())
    }

    /// HDR histogram of photo `index`: the latest one (while a slider moves the previous one stays until the next).
    pub fn histogram(&self, index: usize) -> Option<&engine::hdr_preview::HdrHistogram> {
        self.hist.as_ref().filter(|(i, _)| *i == index).map(|(_, h)| &**h)
    }

    /// Another photo: nothing of the previous one may show.
    pub fn clear(&mut self) {
        self.detail_waiting = None;
        self.pending = None;
        self.current = None;
        self.glow = None;
        self.hist = None;
    }
}

#[cfg(test)]
mod job_tests {
    use super::*;

    /// The HDR preview as a job of the engine (photo by register entry) equals the former computation in the
    /// interface's own thread (now [`compute`] on the document): same map and histogram. DSCF7106 with HDR switched on.
    #[test]
    fn hdr_preview_job_equals_direct_computation() {
        let Some(dir) = engine::env::var_os("GRAINEO_TEST_AUTO_DIR").map(std::path::PathBuf::from) else { return };
        let path = dir.join("DSCF7106.RAF");
        let doc = Arc::new(rawdev::RawDoc::open(&path, &|| true).unwrap().unwrap());
        let mut s = Settings::default();
        s.hdr.on = Some(true);
        s.hdr.headroom = 2.0;
        let img = doc.render_preview(&s);
        let rgb = img.to_rgb8();
        let id = engine::DocId::new();
        let _h = engine::docs::add(id, engine::docs::Entry { session: None, foreign: Some(doc.clone()), ..Default::default() });
        let want = compute(&doc, 3, s.clone(), img.width, img.height, rgb.clone(), glow_levels());
        let got = std::sync::Mutex::new(None);
        engine::jobs::run_inner(engine::jobs::Job::HdrPreview { index: 3, id, settings: s.clone(), w: img.width, h: img.height, rgb, glow: glow_levels() }, &|r| {
            if let engine::jobs::JobResult::HdrPreview { done } = r {
                *got.lock().unwrap() = done;
            }
        });
        let got = got.into_inner().unwrap().expect("answer");
        assert_eq!(got.index, 3);
        assert_eq!(got.map.as_ref().map(|m| (m.w, m.h, m.log2.clone(), m.headroom)), want.map.as_ref().map(|m| (m.w, m.h, m.log2.clone(), m.headroom)));
        let hist = |d: &Done| d.hist.as_ref().map(|h| (h.sdr.clone(), h.above.clone(), h.headroom));
        assert_eq!(hist(&got), hist(&want));
        assert!(want.hist.is_some(), "HDR on: histogram");
        assert_eq!(got.glow, want.glow);
        // the overlay as pixels gives the texture the former `ColorImage` gave (same colours, same steps)
        if let (Some(g), Some(m)) = (&want.glow, &want.map) {
            let [c0, c1, c2] = lr::GLOW_LEVELS().map(|c| egui::Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 200));
            let px: Vec<egui::Color32> = (0..img.width * img.height).map(|i| {
                let (x, y) = (i % img.width, i / img.width);
                let gg = m.log2[(y * m.h / img.height).min(m.h - 1) * m.w + (x * m.w / img.width).min(m.w - 1)];
                if gg >= 2.0 { c2 } else if gg >= 1.0 { c1 } else if gg >= 0.5 { c0 } else { egui::Color32::TRANSPARENT }
            }).collect();
            assert!(crate::render_display::pixels_image(&g).pixels == px);
        }
        // plain data: crosses a message boundary unchanged
        let back: Done = serde_json::from_str(&serde_json::to_string(&got).unwrap()).unwrap();
        assert_eq!(back.glow, got.glow);
        assert_eq!(back.hist, got.hist);
        eprintln!("DSCF7106 HDR preview: map {:?}", want.map.as_ref().map(|m| (m.w, m.h, m.headroom)));
    }
}
