//! Camera defaults: own start values per camera (maker + model) and the two global start-value preferences
//! ("lens correction on by default", default of "Lichter neutral").
//!
//! Order on the first opening of an unedited photo: graineo's start values → global preferences → camera default
//! (only the groups it contains, chosen as for "Copy settings", see [`crate::paste`]). Photos with own settings,
//! Lightroom handovers, SIGMA Photo Pro start values, merged (HDR) photos and virtual copies stay as they are.
//! "Reset" stays neutral; "Reset to camera default" applies the chain on top of the neutral values.
//!
//! Finished images (JPEG/HEIC/TIFF, e.g. from a phone) have their own default per camera, separate from the RAWs of
//! the same camera ([`Camera::finished`]): the camera already rendered them, so a RAW default (lens correction,
//! noise reduction, sharpening) would act twice. The global preferences (lens switch, "Lichter neutral") do not apply
//! to them; only their own default does.
//!
//! Stored in `camera-defaults.json` in the data folder. Reading happens once (small file), writing in a helper
//! thread, so the UI thread never waits for the disk.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use develop::Settings;
use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::{lr, paste};

const FILE: &str = "camera-defaults.json";

/// Key of the global setting "lens correction on by default" (Bayer/X-Trans RAWs with a profile found).
const LENS_KEY: &str = "lensCorrectionDefault";
/// Key of the global default of "Lichter neutral" (0 … 1).
const HN_KEY: &str = "highlightNeutralDefault";

/// A camera as a key of the defaults: its name and whether the default is for its finished images.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Camera {
    /// Normalized like the library's camera column ("Canon EOS RP", "SIGMA DP2 Merrill", "Apple iPhone 15 Pro")
    pub name: String,
    /// Default for the camera's finished images (JPEG/HEIC/TIFF), not for its RAWs
    pub finished: bool,
}

impl Camera {
    pub fn raw(name: &str) -> Self {
        Self { name: name.to_string(), finished: false }
    }

    /// Name shown in dialogs and the preferences: finished images carry the format class.
    pub fn label(&self) -> String {
        label(&self.name, self.finished)
    }
}

fn label(name: &str, finished: bool) -> String {
    if finished { crate::trf!("{c} (JPEG/HEIC)", c = name).to_string() } else { name.to_string() }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// One camera default.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    /// Display name, normalized like the library's camera column ("Canon EOS RP", "SIGMA DP2 Merrill")
    pub camera: String,
    /// Default for the camera's finished images (JPEG/HEIC/TIFF); missing (older files) = RAWs
    #[serde(default, skip_serializing_if = "is_false")]
    pub finished: bool,
    /// Names of the chosen groups ([`paste::GROUPS`])
    pub groups: Vec<String>,
    /// Settings the groups are taken from
    pub settings: Settings,
}

impl Entry {
    pub fn groups(&self) -> paste::Groups {
        paste::Groups::from_names(self.groups.iter().map(String::as_str))
    }

    pub fn key(&self) -> Camera {
        Camera { name: self.camera.clone(), finished: self.finished }
    }

    fn is(&self, c: &Camera) -> bool {
        same(&self.camera, &c.name) && self.finished == c.finished
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Store {
    /// 2 from 1.8 on: a missing `sharpenNoise` means "off" (0 is not stored); before (no field), it means the
    /// field did not exist yet, and the camera default gets the start value "Auto" ([`read_text`]).
    /// 3 since clarity and texture have their own group "Klarheit & Struktur" (section "Details"); before, the group
    /// "Präsenz" carried them, so an older "Präsenz" is read as both groups ([`read_text`])
    #[serde(default)]
    format: u32,
    #[serde(default)]
    cameras: Vec<Entry>,
}

/// Current [`Store::format`].
const FORMAT: u32 = 3;

static STORE: Mutex<Option<Vec<Entry>>> = Mutex::new(None);
static GLOBALS: Mutex<Option<(bool, f32)>> = Mutex::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn path() -> Option<std::path::PathBuf> {
    crate::app_file(FILE)
}

fn read_file(p: &std::path::Path) -> Vec<Entry> {
    sysdirs::vfs::read_to_string(p).ok().map(|t| read_text(&t)).unwrap_or_default()
}

/// The entries of a stored file. Files of 1.7 and before knew no noise threshold: their sharpening reads as the
/// start value of new edits ("Auto"), not as "off", so a camera default does not switch it off for new photos.
fn read_text(t: &str) -> Vec<Entry> {
    let Ok(raw) = serde_json::from_str::<serde_json::Value>(t) else { return Vec::new() };
    let Ok(mut store) = serde_json::from_value::<Store>(raw.clone()) else { return Vec::new() };
    if store.format < 3 {
        for e in &mut store.cameras {
            if e.groups.iter().any(|g| g == "Präsenz") && !e.groups.iter().any(|g| g == "Klarheit & Struktur") {
                e.groups.push("Klarheit & Struktur".into());
            }
        }
    }
    if store.format < 2 {
        let listed = raw.get("cameras").and_then(|c| c.as_array());
        for (i, e) in store.cameras.iter_mut().enumerate() {
            let has = listed.and_then(|l| l.get(i)).and_then(|c| c.get("settings")).is_some_and(|s| s.get("sharpenNoise").is_some());
            if !has {
                e.settings.sharpen_noise = develop::detail_sharpen::NOISE_AUTO;
            }
        }
    }
    store.cameras
}

fn with_store<R>(f: impl FnOnce(&mut Vec<Entry>) -> R) -> R {
    let mut g = STORE.lock().unwrap_or_else(|e| e.into_inner());
    let v = g.get_or_insert_with(|| path().map(|p| read_file(&p)).unwrap_or_default());
    f(v)
}

/// Write the current list in a helper thread; an older write that comes late is skipped.
fn save(list: Vec<Entry>) {
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let Some(p) = path() else { return };
    sysdirs::thread::background("camera-defaults", move || {
        static WRITE: Mutex<()> = Mutex::new(());
        let _w = WRITE.lock().unwrap_or_else(|e| e.into_inner());
        if GENERATION.load(Ordering::SeqCst) != generation {
            return;
        }
        let text = serde_json::to_string_pretty(&Store { format: FORMAT, cameras: list }).unwrap_or_default();
        if let Err(e) = library::files::write_atomic(&p, text.as_bytes()) {
            engine::log(&format!("camera defaults not saved: {e}"));
        }
    });
}

/// Camera name from maker and model, as the library stores it: the model alone if it already starts with the maker.
pub fn camera_key(maker: &str, model: &str) -> String {
    let (maker, model) = (maker.trim(), model.trim());
    // "NIKON CORPORATION" + "NIKON D300" → "NIKON D300": the model already names the maker (first word)
    let first = maker.split_whitespace().next().unwrap_or("").to_ascii_uppercase();
    let upper = model.to_ascii_uppercase();
    let name = if maker.is_empty() || upper.starts_with(&maker.to_ascii_uppercase()) || (!first.is_empty() && upper.starts_with(&format!("{first} "))) { model.to_string() } else { format!("{maker} {model}") };
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// Camera of a loaded photo for the defaults; `None` when the photo names no camera (EXIF without maker and model).
/// Finished images (JPEG, HEIC, TIFF …) get the class of their own default.
pub fn camera_of(loaded: &engine::docs::Loaded) -> Option<Camera> {
    let (name, finished) = match &loaded.facts {
        Some(doc) => (camera_key(&doc.maker, &doc.model), doc.finished),
        None if loaded.kind == engine::image_kind::ImageKind::Foveon => (camera_key("SIGMA", &loaded.cal.camera), false),
        None => return None,
    };
    (!name.is_empty()).then_some(Camera { name, finished })
}

pub fn all() -> Vec<Entry> {
    with_store(|v| v.clone())
}

pub fn find(camera: &Camera) -> Option<Entry> {
    with_store(|v| v.iter().find(|e| e.is(camera)).cloned())
}

pub fn set(entry: Entry) {
    let list = with_store(|v| {
        let key = entry.key();
        match v.iter_mut().find(|e| e.is(&key)) {
            Some(e) => *e = entry,
            None => {
                v.push(entry);
                v.sort_by_key(|e| (e.camera.to_lowercase(), e.finished));
            }
        }
        v.clone()
    });
    save(list);
}

pub fn remove(camera: &Camera) {
    let list = with_store(|v| {
        v.retain(|e| !e.is(camera));
        v.clone()
    });
    save(list);
}

// ─────────────────────────────────────────────── global start-value preferences

fn globals() -> (bool, f32) {
    let mut g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
    *g.get_or_insert_with(|| {
        let lens = library::settings::value(LENS_KEY).as_bool().unwrap_or(true);
        let hn = library::settings::value(HN_KEY).as_f64().unwrap_or(0.0).clamp(0.0, 1.0) as f32;
        (lens, hn)
    })
}

/// Lens correction on by default for Bayer/X-Trans RAWs (today's behaviour: on).
pub fn lens_default() -> bool {
    globals().0
}

/// Default of "Lichter neutral" for new photos, 0 … 1 (today's value: 0).
pub fn highlight_neutral_default() -> f32 {
    globals().1
}

pub fn set_lens_default(on: bool) {
    let mut g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
    let hn = g.map_or_else(|| library::settings::value(HN_KEY).as_f64().unwrap_or(0.0) as f32, |x| x.1);
    *g = Some((on, hn));
    sysdirs::thread::background("camera-defaults", move || library::settings::set(LENS_KEY, serde_json::json!(on)));
}

pub fn set_highlight_neutral_default(v: f32) {
    let v = v.clamp(0.0, 1.0);
    let mut g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
    let lens = g.map_or_else(|| library::settings::value(LENS_KEY).as_bool().unwrap_or(true), |x| x.0);
    *g = Some((lens, v));
    sysdirs::thread::background("camera-defaults", move || library::settings::set(HN_KEY, serde_json::json!(v)));
}

/// graineo's own start values of a finished image (`Settings::finished_start`: no noise reduction).
pub fn finished_start(s: Settings) -> Settings {
    s.finished_start()
}

/// The neutral settings a photo's sliders and resets go back to: graineo's defaults, for a finished image with
/// [`finished_start`].
pub fn neutral(finished: bool) -> Settings {
    if finished {
        finished_start(Settings::default())
    } else {
        Settings::default()
    }
}

/// The settings of a photo without its own development (never edited): [`neutral`] for its format. Saving them is no
/// change of the user (`raw_app::load_settings` remembers them as the start values).
pub fn unedited(path: &std::path::Path) -> Settings {
    neutral(engine::image_kind::of(path) == engine::image_kind::ImageKind::Done)
}

/// Start values of a photo: `base` (graineo's start values or the neutral reset) → global preferences → camera
/// default of `camera`. `foreign_raw`: Bayer/X-Trans RAW (the lens switch only applies there).
pub fn start_values(base: &Settings, camera: Option<&Camera>, foreign_raw: bool) -> Settings {
    let entry = camera.and_then(find);
    // finished images: only their own default, no global preferences (see the module comment)
    if camera.is_some_and(|c| c.finished) {
        return chain(&finished_start(base.clone()), entry.as_ref(), false, false, 0.0);
    }
    chain(base, entry.as_ref(), foreign_raw, lens_default(), highlight_neutral_default())
}

fn chain(base: &Settings, entry: Option<&Entry>, foreign_raw: bool, lens: bool, hn: f32) -> Settings {
    let mut s = base.clone();
    if foreign_raw {
        s.raw.lens = lens;
    }
    if hn > 0.0 && s.highlight_neutralize == 0.0 {
        s.highlight_neutralize = hn;
    }
    if let Some(e) = entry {
        s = paste::merge(&s, &e.settings, &e.groups());
    }
    Settings { view: base.view, ..s }
}

/// Start values of this photo without a camera default: graineo's values (binning standard of the photo) and the
/// global preferences. "Unchanged" in the dialog is measured against these.
pub fn photo_base(loaded: &engine::docs::Loaded) -> Settings {
    let mut s = Settings::default();
    crate::binning_ui::apply_standard(&loaded.path, &mut s);
    if loaded.facts.as_ref().is_some_and(|d| d.finished) {
        return finished_start(s);
    }
    let foreign_raw = loaded.facts.is_some();
    chain(&s, None, foreign_raw, lens_default(), highlight_neutral_default())
}

/// Start values without a camera default for the format class of `camera` (no photo at hand, "Change" in the
/// preferences): Sigma's Foveon cameras develop as Sigma photos, all others as Bayer/X-Trans RAWs (what a camera
/// default is mostly used for).
fn class_base(camera: &Camera) -> Settings {
    if camera.finished {
        return neutral(true);
    }
    chain(&Settings::default(), None, !foveon_camera(&camera.name), lens_default(), highlight_neutral_default())
}

/// Sigma camera with a Foveon sensor (every Sigma camera with its own raw format except the fp series).
fn foveon_camera(camera: &str) -> bool {
    let c = camera.to_ascii_lowercase();
    c.starts_with("sigma") && !c.split_whitespace().any(|w| w == "fp" || w == "bf")
}

/// What the first showing of an unedited photo puts on top of its settings (see [`plan`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Apply {
    Nothing,
    /// Lightroom handover: only "Lichter neutral" (Lightroom has no such control, so no Lightroom value is
    /// overridden); lens switch and camera default stay as Lightroom left them
    HighlightOnly,
    /// global preferences (camera unknown: no camera default to look up)
    Prefs,
    /// global preferences and the camera default
    PrefsAndCamera,
    /// finished image (JPEG/HEIC/TIFF): only its own camera default
    CameraOnly,
}

/// Start values for the first showing of a photo: `Some(new settings)` when something changes. Only a photo opened
/// for the first time without own settings and SIGMA Photo Pro start values, not merged photos and virtual copies.
/// Finished images (JPEG/HEIC/TIFF) get only their own camera default.
pub fn first_show(loaded: &engine::docs::Loaded, stored: bool, entry_loaded: bool, copy: bool, path: &std::path::Path, current: &Settings) -> Option<Settings> {
    let foreign_raw = loaded.facts.as_ref().is_some_and(|d| !d.finished);
    let finished = loaded.facts.as_ref().is_some_and(|d| d.finished);
    let developable = foreign_raw || (loaded.facts.is_none() && loaded.kind == engine::image_kind::ImageKind::Foveon);
    let camera = camera_of(loaded);
    let has_default = camera.as_ref().and_then(find).is_some();
    let new = match plan(stored, entry_loaded, copy, loaded.start_values_from_spp, loaded.lr_start.is_some(), library::merge::has_merge_name(path), developable, finished, camera.is_some(), has_default) {
        Apply::Nothing => return None,
        Apply::HighlightOnly => with_highlight(current, highlight_neutral_default()),
        Apply::Prefs => chain(current, None, foreign_raw, lens_default(), highlight_neutral_default()),
        Apply::PrefsAndCamera | Apply::CameraOnly => start_values(current, camera.as_ref(), foreign_raw),
    };
    (new != *current).then_some(new)
}

/// The rule of [`first_show`] on its own (tested).
#[allow(clippy::too_many_arguments)]
fn plan(stored: bool, entry_loaded: bool, copy: bool, from_spp: bool, from_lightroom: bool, merged: bool, developable: bool, finished: bool, camera_known: bool, has_default: bool) -> Apply {
    if !entry_loaded || stored || copy || from_spp || merged {
        Apply::Nothing
    } else if finished {
        // a finished image with Lightroom values keeps them; otherwise only its own default, if there is one
        // (graineo's own start values of a finished image come with loading it, `raw_app::load_settings`)
        if !from_lightroom && camera_known && has_default { Apply::CameraOnly } else { Apply::Nothing }
    } else if !developable {
        Apply::Nothing
    } else if from_lightroom {
        Apply::HighlightOnly
    } else if camera_known {
        Apply::PrefsAndCamera
    } else {
        Apply::Prefs
    }
}

fn with_highlight(base: &Settings, hn: f32) -> Settings {
    let mut s = base.clone();
    if hn > 0.0 && s.highlight_neutralize == 0.0 {
        s.highlight_neutralize = hn;
    }
    s
}

/// Readable values of a default ("Exposure +0.30", "Lens corrections on"), for chips and tooltips.
pub fn chips(e: &Entry) -> Vec<String> {
    let d = Settings::default();
    let only = paste::merge(&d, &e.settings, &e.groups());
    let mut out = crate::history::chips(&d, &only);
    // chosen groups that equal graineo's values still belong to the default
    for (name, _) in paste::GROUPS.iter().filter(|(n, _)| e.groups.iter().any(|g| paste::canonical(g) == *n)) {
        let g = paste::Groups::from_names([*name]);
        if paste::merge(&d, &e.settings, &g) == d {
            out.push(crate::trf!("{g}: Standard", g = crate::tr(name)));
        }
    }
    out
}

// ─────────────────────────────────────────────── dialog "Set as default for …"

/// What the dialog does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    /// no default yet: take the chosen groups of the open photo
    New,
    /// a default exists: the chosen groups are replaced by the photo's values, the others stay as they were
    Replace,
    /// "Change" in the preferences: only the choice of groups of the stored values
    Change,
}

struct Edit {
    camera: Camera,
    mode: Mode,
    /// values of the open photo (New/Replace) or the stored values (Change)
    settings: Settings,
    /// the existing default (Replace)
    old: Option<Entry>,
    /// start values without camera default ("unchanged" is measured against them)
    base: Settings,
    groups: paste::Groups,
    /// groups of the existing default that stay (Replace; × takes one out)
    kept: paste::Groups,
}

static EDIT: Mutex<Option<Edit>> = Mutex::new(None);

/// Groups that are usually photo-dependent and are never preselected.
const PHOTO_DEPENDENT: [&str; 2] = ["Weißabgleich", "Freistellen & Drehen"];

/// Group with index `i` only.
fn one(i: usize) -> paste::Groups {
    paste::Groups::from_names([paste::GROUPS[i].0])
}

/// Values of group `i` in `s` against the start values `d`; empty when the group equals them.
fn group_values(d: &Settings, s: &Settings, i: usize) -> Vec<String> {
    let only = paste::merge(d, s, &one(i));
    if only == *d {
        return Vec::new();
    }
    let name = paste::GROUPS[i].0;
    // a chip that only repeats the group's name ("Lokale Korrekturen", "Weißabgleich" …) says nothing in its row:
    // local corrections count their masks, otherwise the remaining chips or "verändert"
    let mut c: Vec<String> = crate::history::chips(d, &only).into_iter().filter(|t| t != crate::tr(name)).collect();
    if name == "Lokale Korrekturen" {
        let n = only.local.as_ref().map_or(0, |l| l.layers.len());
        c.insert(0, match n {
            0 => crate::tr("keine Masken").to_string(),
            1 => crate::tr("1 Maske").to_string(),
            n => crate::trf!("{n} Masken", n = n),
        });
    }
    c.dedup();
    if c.is_empty() { vec![crate::tr("verändert").to_string()] } else { c }
}

fn changed(d: &Settings, s: &Settings, i: usize) -> bool {
    paste::merge(d, s, &one(i)) != *d
}

/// Word for a group without changes: camera-dependent groups start from the camera's values.
fn unchanged_word(i: usize) -> &'static str {
    if matches!(paste::GROUPS[i].0, "Profil" | "Weißabgleich" | "Objektivkorrekturen") { crate::tr("Startwert") } else { crate::tr("neutral") }
}

/// Groups preselected for a new default: the changed groups of the photo, without the photo-dependent ones.
fn preselect(base: &Settings, s: &Settings) -> paste::Groups {
    let mut g = paste::Groups::default();
    for (i, (n, _)) in paste::GROUPS.iter().enumerate() {
        g.0[i] = changed(base, s, i) && !PHOTO_DEPENDENT.contains(n);
    }
    g
}

/// Groups preselected when no photo values are known: everything but white balance and crop.
pub fn new_groups() -> paste::Groups {
    let mut g = paste::Groups::default();
    for (i, (n, _)) in paste::GROUPS.iter().enumerate() {
        if PHOTO_DEPENDENT.contains(n) {
            g.0[i] = false;
        }
    }
    g
}

/// Open the dialog for the current photo's settings (new or replacing an existing default); `loaded` is the photo.
pub fn open_set(camera: &Camera, settings: &Settings, loaded: &engine::docs::Loaded) {
    open_set_with(camera, settings, photo_base(loaded));
}

fn open_set_with(camera: &Camera, settings: &Settings, base: Settings) {
    let old = find(camera);
    let (mode, groups, kept) = match &old {
        // replacing: preselect the existing groups whose values differ from the photo
        Some(e) => {
            let mut g = paste::Groups::default();
            let kept = e.groups();
            for i in 0..paste::GROUPS.len() {
                g.0[i] = kept.0[i] && paste::merge(&base, &e.settings, &one(i)) != paste::merge(&base, settings, &one(i));
            }
            (Mode::Replace, g, kept)
        }
        None => (Mode::New, preselect(&base, settings), paste::Groups::default()),
    };
    *EDIT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Edit { camera: camera.clone(), mode, settings: settings.clone(), old, groups, kept, base });
}

/// Open the dialog for an existing default ("Change" in the preferences): only the choice of groups.
pub fn open_change(camera: &Camera) {
    if let Some(e) = find(camera) {
        *EDIT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Edit { base: class_base(camera), camera: e.key(), mode: Mode::Change, groups: e.groups(), kept: paste::Groups::default(), settings: e.settings, old: None });
    }
}

pub fn dialog_open() -> bool {
    EDIT.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// Result of the dialog: groups and settings of the new entry.
fn result(e: &Edit) -> (paste::Groups, Settings) {
    match (&e.mode, &e.old) {
        (Mode::Replace, Some(old)) => {
            let mut g = paste::Groups::default();
            for i in 0..paste::GROUPS.len() {
                g.0[i] = e.groups.0[i] || e.kept.0[i];
            }
            (g, paste::merge(&old.settings, &e.settings, &e.groups))
        }
        _ => (e.groups, e.settings.clone()),
    }
}

/// One row: checkbox, (× for a kept group), values; `dim` for unchanged groups.
fn row(ui: &mut egui::Ui, e: &mut Edit, i: usize, dim: bool) {
    let name = paste::GROUPS[i].0;
    let d = e.base.clone();
    let text = match (&e.mode, &e.old) {
        (Mode::Replace, Some(old)) => {
            let was = if e.kept.0[i] { group_values(&d, &old.settings, i) } else { Vec::new() };
            let now = group_values(&d, &e.settings, i);
            let before = if !e.kept.0[i] { crate::tr("nicht im Standard").to_string() } else if was.is_empty() { unchanged_word(i).to_string() } else { was.join(" · ") };
            let after = if now.is_empty() { unchanged_word(i).to_string() } else { now.join(" · ") };
            if !e.kept.0[i] && now.is_empty() {
                unchanged_word(i).to_string()
            } else if e.kept.0[i] && paste::merge(&d, &old.settings, &one(i)) == paste::merge(&d, &e.settings, &one(i)) {
                format!("{before} ({})", crate::tr("unverändert"))
            } else {
                format!("{before} → {after}")
            }
        }
        _ => {
            let v = group_values(&d, &e.settings, i);
            if v.is_empty() { unchanged_word(i).to_string() } else { v.join(" · ") }
        }
    };
    let color = if dim { lr::TEXT_DIM() } else { lr::TEXT() };
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(egui::vec2(220.0, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_width(220.0);
            crate::lr::checkbox(ui, &mut e.groups.0[i], egui::RichText::new(crate::tr(name)).color(color));
            if e.mode == Mode::Replace && e.kept.0[i] {
                let x = ui.add(egui::Button::new(egui::RichText::new("×").color(lr::TEXT_DIM())).frame(false));
                lr::hover_tip(ui, &x, crate::tr("Gruppe aus dem Standard nehmen"));
                if x.clicked() {
                    e.kept.0[i] = false;
                    e.groups.0[i] = false;
                }
            }
        });
        ui.vertical(|ui| {
            ui.add_space(2.0);
            ui.add(egui::Label::new(egui::RichText::new(text).color(if dim { lr::TEXT_DIM() } else { crate::lr::gray(0xc8) })).wrap());
            if PHOTO_DEPENDENT.contains(&name) && !dim && e.mode != Mode::Change {
                ui.label(egui::RichText::new(crate::tr("meist fotoabhängig")).small().color(lr::TEXT_DIM()));
            }
        });
    });
    ui.add_space(2.0);
}

/// Is group `i` worth showing at the top (changed, or part of the existing default)?
fn relevant(e: &Edit, i: usize) -> bool {
    match (&e.mode, &e.old) {
        (Mode::Replace, Some(old)) => changed(&e.base, &e.settings, i) || e.kept.0[i] || changed(&e.base, &old.settings, i),
        (Mode::Change, _) => changed(&e.base, &e.settings, i) || e.groups.0[i],
        _ => changed(&e.base, &e.settings, i),
    }
}

/// Draw the dialog if open (every frame, after the preferences window so it lies above it).
pub fn dialog_ui(ctx: &egui::Context) {
    let mut g = EDIT.lock().unwrap_or_else(|e| e.into_inner());
    let Some(edit) = g.as_mut() else { return };
    use crate::dialog;
    let cam = edit.camera.label();
    let title = crate::trf!("Standard für {c}", c = cam);
    let n = edit.groups.count() + edit.kept.count();
    let (top, rest): (Vec<usize>, Vec<usize>) = (0..paste::GROUPS.len()).filter(|&i| paste::offered(i)).partition(|&i| relevant(edit, i));
    let head = match edit.mode {
        Mode::New => crate::trf!("Übernimmt die angehakten Einstellungen dieses Fotos als Startwerte für neue, unbearbeitete Fotos der {c}.", c = cam),
        Mode::Replace => crate::trf!("Für die {c} gibt es schon einen Standard. Angehakte Gruppen werden ersetzt, nicht angehakte bleiben wie bisher.", c = cam),
        Mode::Change => crate::trf!("Die angehakten Gruppen gelten als Startwerte für neue Fotos der {c}.", c = cam),
    };
    let primary = match edit.mode {
        Mode::New => "Festlegen",
        Mode::Replace => "Ersetzen",
        Mode::Change => "Speichern",
    };
    let a = dialog::show_scrolling(
        ctx,
        "camera-default",
        &title,
        700.0,
        24.0,
        |ui, part| match part {
            dialog::Part::Header => {}
            dialog::Part::Body => {
                dialog::text(ui, &head);

                ui.add_space(8.0);
                for &i in &top {
                    row(ui, edit, i, false);
                }
                if !rest.is_empty() {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(crate::tr("Unverändert")).small().color(lr::TEXT_DIM()));
                        let r = ui.available_rect_before_wrap();
                        let y = r.center().y;
                        ui.painter().hline(r.left() + 4.0..=r.right(), y, egui::Stroke::new(1.0, crate::lr::gray(0x33)));
                    });
                    ui.add_space(2.0);
                    for &i in &rest {
                        row(ui, edit, i, true);
                    }
                }
            }
            dialog::Part::Footer => {
                ui.horizontal(|ui| {
                    if lr::secondary_button(ui, None, "Alle").clicked() {
                        edit.groups.0 = [true; paste::GROUPS.len()];
                    }
                    if lr::secondary_button(ui, None, "Keine").clicked() {
                        edit.groups.0 = [false; paste::GROUPS.len()];
                    }
                });
            }
        },
        dialog::Buttons::confirm(primary, n > 0),
    );
    match a {
        dialog::Answer::Open => {}
        dialog::Answer::Primary => {
            let e = g.take().unwrap();
            let (groups, settings) = result(&e);
            set(Entry { camera: e.camera.name, finished: e.camera.finished, groups: groups.names().into_iter().map(str::to_string).collect(), settings: Settings { view: develop::View::Developed, ..settings } });
        }
        dialog::Answer::Cancel => *g = None,
    }
}

// ─────────────────────────────────────────────── preferences page

/// Section "Camera defaults" of the preferences: one tile per camera with its values as chips.
pub fn settings_page(ui: &mut egui::Ui) {
    let list = all();
    crate::prefs::group(ui, &crate::trf!("Eigene Standardwerte · {n} Kameras", n = list.len()), |ui| {
        if list.is_empty() {
            ui.add_space(4.0);
            let empty = ui.add(egui::Label::new(egui::RichText::new(crate::tr("Keine Kamera-Standards")).color(lr::TEXT_DIM())).wrap());
            // the way to create one stays reachable as a tooltip
            lr::hover_tip(ui, &empty, crate::tr("Noch keine Kamera eingetragen. In Bearbeiten über „⋮“ → „Als Kamera-Standard festlegen …“ die Werte des geöffneten Fotos als Standard seiner Kamera übernehmen."));
            ui.add_space(4.0);
        }
        let mut remove_cam = None;
        for (i, e) in list.iter().enumerate() {
            if i > 0 {
                crate::prefs::separator(ui);
            }
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 30.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(e.key().label()).font(lr::semibold(lr::UI_SIZE)).color(lr::TEXT()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if lr::secondary_button(ui, None, "Entfernen").clicked() {
                        remove_cam = Some(e.key());
                    }
                    ui.add_space(6.0);
                    if lr::secondary_button(ui, None, "Ändern").clicked() {
                        open_change(&e.key());
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                for c in chips(e) {
                    egui::Frame::new().fill(crate::lr::gray(0x2a)).inner_margin(egui::Margin::symmetric(7, 2)).show(ui, |ui| {
                        ui.label(egui::RichText::new(c).small().color(crate::lr::gray(0xc8)));
                    });
                }
            });
            ui.add_space(4.0);
        }
        if let Some(c) = remove_cam {
            remove(&c);
        }
    });
}

/// Tooltip text of the mark "Camera default" in the Edit panel.
pub fn tooltip(e: &Entry) -> String {
    let mut t = crate::trf!("Kamera-Standard für {c}:", c = e.key().label());
    for c in chips(e) {
        t.push_str("\n• ");
        t.push_str(&c);
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(groups: &[&str], s: Settings) -> Entry {
        Entry { camera: "Canon EOS RP".into(), finished: false, groups: groups.iter().map(|g| g.to_string()).collect(), settings: s }
    }

    #[test]
    fn rows_never_repeat_the_group_name() {
        let d = Settings::default();
        let radial = |x: f32| masks::Layer::new(masks::Mask::Radial { center: [x, 0.5], radii: [0.2, 0.2], angle: 0.0, feather: 0.5 }, masks::Adjustments { exposure: 0.5, ..Default::default() });
        let s = Settings { local: Some(masks::Document { version: 2, layers: vec![radial(0.3), radial(0.6), radial(0.8)] }), ..d.clone() };
        let i = paste::GROUPS.iter().position(|(n, _)| *n == "Lokale Korrekturen").unwrap();
        let v = group_values(&d, &s, i);
        assert_eq!(v.first().map(String::as_str), Some(crate::trf!("{n} Masken", n = 3).as_str()), "{v:?}");
        // no group's row repeats its own name as its value
        for (k, (name, _)) in paste::GROUPS.iter().enumerate() {
            assert!(!group_values(&d, &s, k).iter().any(|t| t == crate::tr(name)), "{name}");
        }
    }

    #[test]
    fn key_follows_the_library() {
        assert_eq!(camera_key("Canon", "Canon EOS RP"), "Canon EOS RP");
        assert_eq!(camera_key("FUJIFILM", "X-T2"), "FUJIFILM X-T2");
        assert_eq!(camera_key("SIGMA", "SIGMA DP2 Merrill"), "SIGMA DP2 Merrill");
        assert_eq!(camera_key(" Canon ", " EOS  RP "), "Canon EOS RP");
        assert_eq!(camera_key("NIKON CORPORATION", "NIKON D300"), "NIKON D300");
        assert!(same("canon eos rp", "Canon EOS RP"));
    }

    /// The display name of a camera (`raw::camera_display`) never touches the key of the camera defaults: it stays on
    /// the raw maker and model text of the file, so defaults saved before keep applying.
    #[test]
    fn key_ignores_the_display_name() {
        let key = camera_key("RICOH IMAGING COMPANY, LTD.", "PENTAX K-1");
        assert_eq!(key, "RICOH IMAGING COMPANY, LTD. PENTAX K-1");
        assert_ne!(key, raw::camera_display("RICOH IMAGING COMPANY, LTD.", "PENTAX K-1"));
        assert_eq!(camera_key("SONY", "ILCE-7M3"), "SONY ILCE-7M3");
        let stored = Entry { camera: key.clone(), finished: false, groups: vec![], settings: Settings::default() };
        assert!(stored.is(&Camera { name: key, finished: false }));
        assert!(!stored.is(&Camera { name: "Pentax K-1".into(), finished: false }));
    }

    #[test]
    fn chain_order_and_only_chosen_groups() {
        let base = Settings::default();
        let src = Settings { exposure: 0.7, highlight_neutralize: 0.9, sharpen: 0.4, ..Settings::default() };
        // global: lens off, Lichter neutral 0.5; the camera default contains only "Farbstiche" → wins for that field
        let e = entry(&["Farbstiche"], src.clone());
        let s = chain(&base, Some(&e), true, false, 0.5);
        assert!(!s.raw.lens);
        assert_eq!(s.highlight_neutralize, 0.9);
        assert_eq!(s.exposure, 0.0, "group not chosen");
        assert_eq!(s.sharpen, base.sharpen);
        // without camera default: the global value
        assert_eq!(chain(&base, None, true, true, 0.5).highlight_neutralize, 0.5);
        // Sigma: the lens switch is for Bayer/X-Trans only
        assert_eq!(chain(&base, None, false, false, 0.0).raw.lens, base.raw.lens);
        // today's defaults change nothing
        assert_eq!(chain(&base, None, true, true, 0.0), base);
    }

    #[test]
    fn only_new_unedited_photos() {
        use Apply::*;
        // stored, entry_loaded, copy, from_spp, from_lightroom, merged, developable, finished, camera_known, has_default
        assert_eq!(plan(false, true, false, false, false, false, true, false, true, true), PrefsAndCamera);
        assert_eq!(plan(true, true, false, false, false, false, true, false, true, true), Nothing, "already edited");
        assert_eq!(plan(false, false, false, false, false, false, true, false, true, true), Nothing, "settings not read yet");
        assert_eq!(plan(false, true, true, false, false, false, true, false, true, true), Nothing, "virtual copy");
        assert_eq!(plan(false, true, false, true, false, false, true, false, true, true), Nothing, "SIGMA Photo Pro start values");
        assert_eq!(plan(false, true, false, false, false, true, true, false, true, true), Nothing, "merged (HDR) photo");
        // EricDN: "Lichter neutral" was missing on photos with Lightroom data and on RAWs without a camera name
        assert_eq!(plan(false, true, false, false, true, false, true, false, true, true), HighlightOnly, "Lightroom handover");
        assert_eq!(plan(false, true, false, false, false, false, true, false, false, false), Prefs, "RAW without camera name");
        // Philipp (forum): phone JPEG/HEIC get their own camera default, nothing else
        assert_eq!(plan(false, true, false, false, false, false, false, true, true, true), CameraOnly, "finished image with a default");
        assert_eq!(plan(false, true, false, false, false, false, false, true, true, false), Nothing, "finished image without a default");
        assert_eq!(plan(false, true, false, false, false, false, false, true, false, false), Nothing, "finished image without camera");
        assert_eq!(plan(false, true, false, false, true, false, false, true, true, true), Nothing, "finished image with Lightroom values");
        assert_eq!(plan(true, true, false, false, false, false, false, true, true, true), Nothing, "edited finished image");
    }

    /// A phone's JPEG default and its RAW (ProRAW DNG) default are separate entries; files without the field are RAW.
    #[test]
    fn finished_images_have_their_own_default() {
        let jpeg = Entry { camera: "Apple iPhone 15 Pro".into(), finished: true, groups: vec!["Tonwert".into()], settings: Settings { exposure: 0.4, ..Settings::default() } };
        let raw = Entry { finished: false, settings: Settings { exposure: -0.2, ..Settings::default() }, ..jpeg.clone() };
        assert!(jpeg.is(&Camera { name: "apple iphone 15 pro".into(), finished: true }));
        assert!(!jpeg.is(&Camera::raw("Apple iPhone 15 Pro")));
        assert!(raw.is(&Camera::raw("Apple iPhone 15 Pro")));
        let text = serde_json::to_string(&Store { format: FORMAT, cameras: vec![jpeg.clone(), raw.clone()] }).unwrap();
        assert_eq!(text.matches("finished").count(), 1, "false is not written: {text}");
        assert_eq!(read_text(&text), vec![jpeg.clone(), raw]);
        // the chain for a finished image: the default's groups, no global preferences
        let s = chain(&Settings::default(), Some(&jpeg), false, false, 0.0);
        assert_eq!(s.exposure, 0.4);
        assert_eq!(s.raw.lens, Settings::default().raw.lens);
        assert_eq!(s.highlight_neutralize, 0.0);
    }

    #[test]
    fn highlight_on_lightroom_start() {
        let lr = Settings { exposure: 0.3, ..Settings::default() };
        let s = with_highlight(&lr, 1.0);
        assert_eq!(s.highlight_neutralize, 1.0);
        assert_eq!(s.exposure, 0.3);
        assert_eq!(s.raw.lens, lr.raw.lens, "lens stays as Lightroom left it");
        assert_eq!(with_highlight(&lr, 0.0), lr);
        assert!(library::merge::has_merge_name(std::path::Path::new("/x/IMG_1-HDR.dng")));
    }

    /// A camera default of 1.7 (no format, no `sharpenNoise`) gives new photos the noise threshold "Auto", not "off";
    /// one stored by 1.8 with the threshold off stays off.
    #[test]
    fn old_camera_default_keeps_noise_threshold_auto() {
        let e = entry(&["Schärfen"], Settings { sharpen: 0.6, sharpen_noise: 0.0, ..Settings::default() });
        let mut old = serde_json::to_value(&Store { format: FORMAT, cameras: vec![e.clone()] }).unwrap();
        old.as_object_mut().unwrap().remove("format");
        let back = read_text(&old.to_string());
        assert_eq!(back[0].settings.sharpen_noise, develop::detail_sharpen::NOISE_AUTO);
        assert_eq!(back[0].settings.sharpen, 0.6);
        let new = serde_json::to_string(&Store { format: FORMAT, cameras: vec![e] }).unwrap();
        assert_eq!(read_text(&new)[0].settings.sharpen_noise, 0.0);
    }

    /// Clarity and texture moved from "Präsenz" to the group "Klarheit & Struktur" (section "Details"): a camera
    /// default stored before still applies them; one stored since applies only what was chosen.
    #[test]
    fn old_presence_group_keeps_clarity() {
        let e = entry(&["Präsenz"], Settings { clarity: 0.3, vibrance: 0.2, ..Settings::default() });
        for format in [0, 2] {
            let old = serde_json::to_string(&Store { format, cameras: vec![e.clone()] }).unwrap();
            let back = read_text(&old);
            assert_eq!(back[0].groups, vec!["Präsenz", "Klarheit & Struktur"]);
            let s = paste::merge(&Settings::default(), &back[0].settings, &back[0].groups());
            assert_eq!((s.clarity, s.vibrance), (0.3, 0.2), "format {format}");
        }
        let new = read_text(&serde_json::to_string(&Store { format: FORMAT, cameras: vec![e] }).unwrap());
        assert_eq!(new[0].groups, vec!["Präsenz"]);
        assert_eq!(paste::merge(&Settings::default(), &new[0].settings, &new[0].groups()).clarity, 0.0);
    }

    #[test]
    fn store_round_trip() {
        let e = entry(&["Tonwert", "Objektivkorrekturen"], Settings { exposure: 0.3, ..Settings::default() });
        let text = serde_json::to_string(&Store { format: FORMAT, cameras: vec![e.clone()] }).unwrap();
        let back: Store = serde_json::from_str(&text).unwrap();
        assert_eq!(back.cameras, vec![e]);
        let d = sysdirs::temp_dir().join(format!("graineo-camdef-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&d).unwrap();
        let p = d.join(FILE);
        assert!(read_file(&p).is_empty());
        sysdirs::vfs::write(&p, text).unwrap();
        assert_eq!(read_file(&p).len(), 1);
        sysdirs::vfs::write(&p, "{broken").unwrap();
        assert!(read_file(&p).is_empty());
        let _ = sysdirs::vfs::remove_dir_all(&d);
    }

    #[test]
    fn new_dialog_leaves_white_balance_and_crop_out() {
        let n = new_groups().names();
        assert!(!n.contains(&"Weißabgleich") && !n.contains(&"Freistellen & Drehen"));
        assert!(n.contains(&"Tonwert") && n.contains(&"Objektivkorrekturen"));
    }

    #[test]
    fn replace_keeps_unchecked_groups() {
        let old = entry(&["Tonwert", "Präsenz"], Settings { exposure: 0.3, vibrance: 0.1, ..Settings::default() });
        let photo = Settings { exposure: 0.8, vibrance: 0.2, ..Settings::default() };
        let e = Edit { camera: old.key(), mode: Mode::Replace, settings: photo, groups: paste::Groups::from_names(["Präsenz"]), kept: old.groups(), old: Some(old), base: Settings::default() };
        let (g, s) = result(&e);
        assert_eq!(g.names(), vec!["Tonwert", "Präsenz"]);
        assert_eq!(s.exposure, 0.3, "unchecked group stays");
        assert_eq!(s.vibrance, 0.2, "checked group replaced");
        // preselection of a new default: changed groups without the photo-dependent ones
        let p = preselect(&Settings::default(), &Settings { exposure: 0.5, ..Settings::default() });
        assert_eq!(p.names(), vec!["Tonwert"]);
    }

    #[test]
    fn chips_name_the_values() {
        let e = entry(&["Tonwert", "Farbstiche"], Settings { exposure: 0.3, highlight_neutralize: 1.0, ..Settings::default() });
        let c = chips(&e);
        assert!(c.iter().any(|x| x.starts_with("Belichtung")), "{c:?}");
        assert!(c.iter().any(|x| x.starts_with("Lichter neutral")), "{c:?}");
    }

    /// "Unchanged" is measured against the photo's start values: lens corrections switched on by the global
    /// preference are not a change of the photo, the exposure is.
    #[test]
    fn unchanged_against_start_values() {
        // global preferences: lens corrections off, "Lichter neutral" 0.5
        let base = chain(&Settings::default(), None, true, false, 0.5);
        let mut photo = base.clone();
        photo.exposure = 0.4;
        let idx = |g: &str| paste::GROUPS.iter().position(|(n, _)| *n == g).unwrap();
        let (lens, cast, tone) = (idx("Objektivkorrekturen"), idx("Ausgebrannte Lichter"), idx("Tonwert"));
        assert!(changed(&Settings::default(), &photo, lens) && changed(&Settings::default(), &photo, cast), "against neutral values they differ");
        assert!(!changed(&base, &photo, lens) && !changed(&base, &photo, cast));
        assert!(group_values(&base, &photo, lens).is_empty());
        assert!(changed(&base, &photo, tone));
        assert_eq!(preselect(&base, &photo).names(), vec!["Tonwert"]);
    }

    #[test]
    fn format_class_of_a_camera() {
        assert!(foveon_camera("SIGMA DP2 Merrill") && foveon_camera("SIGMA sd Quattro H"));
        assert!(!foveon_camera("SIGMA fp L") && !foveon_camera("Canon EOS RP"));
        assert!(class_base(&Camera::raw("Canon EOS RP")).raw.lens == lens_default());
        assert_eq!(class_base(&Camera { name: "Apple iPhone 15 Pro".into(), finished: true }), finished_start(Settings::default()));
    }
}
