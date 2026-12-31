//! "Entwicklung ▸" of the photo menu: a look, black and white, AI denoise, lens correction or the reset on every photo
//! the menu acts on, and virtual copies of all of them.
//!
//! The changes run through the one way for settings of several photos (`settings_group::settings_command_each`: one ⌘Z,
//! many photos in the background); more than [`CONFIRM_FROM`] photos are asked for first, as "Apply to n photos" does.
//! Photos a change cannot act on are left out and counted in the result.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use develop::Settings;
use eframe::egui;
use engine::image_kind::ImageKind;

use crate::history::{Command, Hint};
use crate::multi_apply::Step;
use crate::multi_edit::{CONFIRM_FROM, RIGHT_AWAY_MAX};
use crate::recent_picks::{self, RecentLook};
use crate::App;

/// An entry of the menu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Treat {
    /// the look at this place of [`recent_picks::looks_for`]
    Look(u8),
    Mono,
    Denoise(bool),
    Lens(bool),
    Reset,
}

/// What is to be done, with everything it needs.
#[derive(Clone)]
enum Work {
    Look(RecentLook),
    Mono,
    Denoise(bool),
    Lens(bool),
    Reset,
    Copies,
}

/// The question before a command on many photos.
static ASK: Mutex<Option<(Work, Vec<i64>)>> = Mutex::new(None);

impl Work {
    fn name(&self) -> String {
        let of = |what: &str, on: bool| format!("{}: {}", crate::tr(what), if on { crate::tr("An") } else { crate::tr("Aus") });
        match self {
            Work::Look(r) => crate::trf!("Look: {name}", name = r.label()),
            Work::Mono => crate::tr("Schwarzweiß").to_string(),
            Work::Denoise(on) => of("KI-Entrauschen", *on),
            Work::Lens(on) => of("Objektivkorrektur", *on),
            Work::Reset => crate::tr("Einstellungen zurücksetzen").to_string(),
            Work::Copies => crate::tr("Virtuelle Kopien anlegen").to_string(),
        }
    }

    fn hint(&self) -> Hint {
        match self {
            Work::Look(r) => r.hint(),
            Work::Mono => Hint::switched("monochrome", "Schwarzweiß"),
            Work::Denoise(_) => Hint::switched("raw.ai_denoise", "KI-Entrauschen"),
            Work::Lens(_) => Hint::switched("raw.lens", "Objektivkorrekturen"),
            Work::Reset | Work::Copies => Hint::reset(),
        }
    }
}

/// AI denoise on or off as its switch in Edit does it: on with the strength for the photo's ISO (one that is on keeps
/// its own), for Sigma photos only where the stage works (in colour, with noise reduction on).
fn denoise(s: &Settings, on: bool, foveon: bool, iso: Option<f32>) -> Settings {
    let mut t = s.clone();
    if !on {
        t.raw.ai_denoise = 0.0;
    } else if rawdev::ai_denoise::percent(s) == 0 && !(foveon && (s.monochrome || !s.denoise)) {
        t.raw.ai_denoise = rawdev::ai_denoise::default_strength_for_iso(iso);
    }
    t
}

/// The profile switch of the lens correction: RAWs graineo decodes itself keep it apart from the other photos.
fn lens(s: &Settings, on: bool, kind: ImageKind) -> Settings {
    let mut t = s.clone();
    if kind == ImageKind::Raw {
        t.raw.lens = on;
    } else {
        t.raw.lens_image = Some(on);
    }
    t
}

impl App {
    /// An entry of "Entwicklung ▸" on the photos the menu acts on.
    pub(crate) fn treat_photos(&mut self, t: Treat) {
        let images = self.lib.target_images();
        let work = match t {
            Treat::Look(k) => {
                let Some(r) = self.lib.recent_looks_of(&images).into_iter().nth(k as usize) else { return };
                Work::Look(r)
            }
            Treat::Mono => Work::Mono,
            Treat::Denoise(on) => Work::Denoise(on),
            Treat::Lens(on) => Work::Lens(on),
            Treat::Reset => Work::Reset,
        };
        self.treat_or_ask(work, images);
    }

    /// Virtual copies: of one photo as always (it opens), of several one of each.
    pub(crate) fn copies_of_photos(&mut self, clicked: i64) {
        let images = self.lib.target_images();
        if images.len() < 2 {
            return self.create_virtual_copy(Some(clicked));
        }
        self.treat_or_ask(Work::Copies, images);
    }

    /// ⌘' and the menu bar: the same as the entry of the photo menu, on the active photo or the selection.
    pub(crate) fn virtual_copy_command(&mut self) {
        match self.active_entry().map(|i| (self.entries.get(i).map(|e| e.image), self.menu_images(i))) {
            Some((Some(image), images)) if images.len() > 1 => {
                self.lib.set_selection(image, &images);
                self.copies_of_photos(image);
            }
            _ => self.create_virtual_copy(None),
        }
    }

    fn treat_or_ask(&mut self, work: Work, images: Vec<i64>) {
        if images.len() > CONFIRM_FROM {
            *ASK.lock().unwrap_or_else(|e| e.into_inner()) = Some((work, images));
        } else {
            self.treat_now(work, images);
        }
    }

    /// The question before a command on many photos (only while open).
    pub(crate) fn treat_dialog(&mut self, ctx: &egui::Context) {
        let Some((work, images)) = ASK.lock().unwrap_or_else(|e| e.into_inner()).clone() else { return };
        let title = crate::trf!("Auf {n} Fotos anwenden?", n = crate::library_ui::thousands(images.len()));
        let answer = crate::dialog::show(ctx, "photo-treat", &title, 480.0, |ui| crate::dialog::text(ui, &work.name()), crate::dialog::Buttons::confirm(crate::tr("Anwenden"), true));
        if answer == crate::dialog::Answer::Open {
            return;
        }
        *ASK.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if answer == crate::dialog::Answer::Primary {
            self.treat_now(work, images);
        }
    }

    fn treat_now(&mut self, work: Work, images: Vec<i64>) {
        // what was just changed on the open photo is part of the state before
        self.save_current();
        if matches!(work, Work::Copies) {
            return self.create_copies(images);
        }
        if self.in_grid() {
            self.sync_source(true);
        }
        let at: HashMap<i64, usize> = self.entries.iter().enumerate().map(|(i, e)| (e.image, i)).collect();
        let chosen: Vec<usize> = images.iter().filter_map(|b| at.get(b).copied()).collect();
        let (reachable, unreachable) = self.paste_targets(chosen);
        let mut unfit = 0;
        let mut targets: Vec<(usize, Step)> = Vec::new();
        for i in reachable {
            match self.step_for(&work, i) {
                Some(f) => targets.push((i, f)),
                None => unfit += 1,
            }
        }
        let indices: Vec<usize> = targets.iter().map(|t| t.0).collect();
        let background = targets.len() > RIGHT_AWAY_MAX;
        let changed = self.settings_command_each(targets, Command::new(work.hint()));
        self.note_offline_edits(&indices);
        if let Work::Look(r) = work {
            recent_picks::note_look(Some(r));
        }
        // (many photos: the background tells how many it changed)
        let mut text = match changed {
            _ if background => String::new(),
            0 => crate::tr("Keine Änderung").to_string(),
            1 => crate::tr("1 Foto geändert").to_string(),
            n => crate::trf!("{n} Fotos geändert", n = n),
        };
        for (n, why) in [(unreachable, crate::tr("Original nicht erreichbar")), (unfit, crate::tr("wirkt dort nicht"))] {
            if n > 0 {
                text.push_str(&crate::trf!(" · {n} übersprungen ({a}{m})", n = n, a = why, m = ""));
            }
        }
        if !text.is_empty() {
            self.status = text.trim_start_matches(" · ").to_string();
        }
    }

    /// What `work` does to photo `i`; `None` where it cannot act.
    fn step_for(&self, work: &Work, i: usize) -> Option<Step> {
        let e = &self.entries[i];
        let kind = recent_picks::kind_by_name(&e.path);
        if !kind.editable() {
            return None;
        }
        let row = self.lib.row_of_image(e.image);
        match work {
            Work::Look(r) => {
                if !r.suits(kind, row.and_then(|r| r.camera.as_deref())) {
                    return None;
                }
                r.step(&self.presets)
            }
            Work::Mono => Some(Arc::new(|s: &Settings| {
                let mut t = s.clone();
                develop::process::set_monochrome(&mut t, true);
                t
            })),
            Work::Denoise(on) => {
                // the network needs the photo's own sensor data (a merged photo has none)
                if !denoises(kind, e.state) {
                    return None;
                }
                let (on, foveon, iso) = (*on, kind == ImageKind::Foveon, row.and_then(|r| r.iso).map(|v| v as f32));
                rawdev::ai_denoise::retry(&e.path);
                Some(Arc::new(move |s: &Settings| denoise(s, on, foveon, iso)))
            }
            Work::Lens(on) => {
                let on = *on;
                Some(Arc::new(move |s: &Settings| lens(s, on, kind)))
            }
            Work::Reset => Some(self.reset_step(i)),
            Work::Copies => None,
        }
    }

    /// One virtual copy of each photo, in one go in the background ([`Self::copies_done`]).
    fn create_copies(&mut self, images: Vec<i64>) {
        if let Some(why) = crate::web_limits::reason(crate::web_limits::Feature::VirtualCopy) {
            self.status = why;
        } else if crate::library_ui::needs_library(&images) {
            self.status = crate::library_ui::view_folder_guard::reason();
        } else if !self.lib.create_copies_for(images) {
            self.status = crate::trf!("Kopie: {e}", e = crate::tr("keine Bibliothek"));
        }
    }

    /// The copies are in the library ((original, copy) each): they take over the settings of their originals, in the
    /// grid they are the selection then.
    pub(crate) fn copies_done(&mut self, made: Vec<(i64, i64)>, error: Option<String>) {
        self.sync_source(true);
        let at: HashMap<i64, usize> = self.entries.iter().enumerate().map(|(i, e)| (e.image, i)).collect();
        let targets = made
            .iter()
            .filter_map(|(from, to)| Some((&self.entries[*at.get(from)?], &self.entries[*at.get(to)?])))
            .map(|(from, to)| {
                let (path, copy) = (from.path.clone(), from.copy.clone());
                let take: Step = Arc::new(move |_: &Settings| {
                    let (mut s, ..) = crate::sidecar::load_entry(&path, copy.as_deref());
                    rawdev::film_profiles::remember_reference(&mut s);
                    s
                });
                crate::multi_apply::Target { image: to.image, copy: to.copy.clone(), path: to.path.clone(), set: None, patch: None, own: Some(take) }
            })
            .collect::<Vec<_>>();
        if !targets.is_empty() {
            self.multi_submit(Vec::new(), targets, false, None);
        }
        let copies: Vec<i64> = made.iter().map(|m| m.1).collect();
        if let (true, Some(first)) = (self.in_grid(), copies.first()) {
            self.lib.set_selection(*first, &copies);
        }
        self.status = match error {
            Some(e) => crate::trf!("Kopie: {e}", e = e),
            None => crate::trf!("{n} virtuelle Kopien angelegt", n = copies.len()),
        };
    }
}

/// Can AI denoise act on a photo of this kind and library state (by name; what the network does with the sensor is
/// decided when it is developed)?
pub fn denoises(kind: ImageKind, state: u8) -> bool {
    matches!(kind, ImageKind::Raw | ImageKind::Foveon) && state as i64 != library::merge::STATUS_VIRTUAL
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denoise_takes_the_strength_for_the_iso_and_keeps_a_chosen_one() {
        let s = Settings::default();
        assert_eq!(denoise(&s, true, false, Some(3200.0)).raw.ai_denoise, 1.0);
        assert_eq!(denoise(&s, true, false, Some(200.0)).raw.ai_denoise, 0.35);
        let mut own = s.clone();
        own.raw.ai_denoise = 0.2;
        assert_eq!(denoise(&own, true, false, Some(3200.0)).raw.ai_denoise, 0.2, "already on");
        assert_eq!(denoise(&own, false, false, None).raw.ai_denoise, 0.0);
        let mono = Settings { monochrome: true, denoise: true, ..s };
        assert!(denoise(&mono, true, true, None) == mono, "Sigma: only in colour");
        assert!(!denoises(ImageKind::Done, 0) && denoises(ImageKind::Raw, 0));
    }

    #[test]
    fn lens_correction_is_the_switch_of_the_photos_kind() {
        let s = Settings::default();
        let raw = lens(&s, false, ImageKind::Raw);
        assert_eq!((raw.raw.lens, raw.raw.lens_image), (false, s.raw.lens_image));
        let done = lens(&s, true, ImageKind::Done);
        assert_eq!((done.raw.lens, done.raw.lens_image), (s.raw.lens, Some(true)));
    }
}
