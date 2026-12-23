//! The watermark of the export, the app's part: the setting (kept in `settings.json`, part of every export template),
//! the presets (`<data>/watermarks/<name>.json`) with the images they use (`<data>/watermarks/images/`), the
//! preparation per photo for the export job and the preview of the first photo in the export window.
//!
//! The drawing itself is the crate `watermark`; the export (`develop::export::finish_output`) and the preview call the
//! same function. The window's group is `export_watermark_ui`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use sysdirs::clock::Instant;

use eframe::egui;
use serde::{Deserialize, Serialize};
use watermark::{Assets, Kind, Logo, Prepared, Spec};

use crate::token_editor::TokenEditor;
use crate::App;

/// Format id of a preset file.
const FORMAT: &str = "graineo-watermark";
const VERSION: u32 = 1;
/// Folder of the presets inside the data folder, and the images inside it.
const FOLDER: &str = "watermarks";
const IMAGES: &str = "images";
/// Key in `settings.json`.
const KEY: &str = "exportWatermark";
/// Text a new text watermark starts with and that the editor's reset goes back to.
pub(crate) const DEFAULT_TEXT: &str = "{c} {year} {creator}";
/// Longest edge of the preview picture (pixels).
const PREVIEW_EDGE: u32 = 720;

/// A saved watermark.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preset {
    format: String,
    version: u32,
    pub name: String,
    pub spec: Spec,
}

impl Preset {
    fn new(name: &str, spec: &Spec) -> Preset {
        Preset { format: FORMAT.into(), version: VERSION, name: name.trim().to_string(), spec: Spec { on: true, ..spec.clone() } }
    }
}

pub(crate) fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join(FOLDER)
}

pub(crate) fn images_folder(data_dir: &Path) -> PathBuf {
    folder(data_dir).join(IMAGES)
}

fn preset_path(data_dir: &Path, name: &str) -> PathBuf {
    folder(data_dir).join(format!("{}.json", print::template::slug(name)))
}

/// The presets (sorted by name); unreadable or broken files are skipped.
pub(crate) fn load_presets(data_dir: &Path) -> Vec<(PathBuf, Preset)> {
    let mut ok = Vec::new();
    let dir = folder(data_dir);
    let Ok(names) = sysdirs::vfs::list_dir(&dir) else { return ok };
    for (name, is_dir) in names {
        let p = dir.join(name);
        if !is_dir && p.extension().is_some_and(|x| x == "json") && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
            let parsed = sysdirs::vfs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str::<Preset>(&t).map_err(|e| e.to_string()));
            if let Ok(mut preset) = parsed.and_then(|t| if t.format == FORMAT && t.version <= VERSION && !t.name.trim().is_empty() { Ok(t) } else { Err("not a watermark".to_string()) }) {
                preset.spec = preset.spec.clone().clamped();
                ok.push((p, preset));
            }
        }
    }
    ok.sort_by(|a, b| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()));
    ok
}

fn save_preset(data_dir: &Path, preset: &Preset) -> std::io::Result<PathBuf> {
    sysdirs::vfs::create_dir_all(&folder(data_dir))?;
    let path = preset_path(data_dir, &preset.name);
    library::files::write_atomic(&path, serde_json::to_string_pretty(preset).expect("preset serialises").as_bytes())?;
    Ok(path)
}

/// Copy the picture at `source` into the images folder (the setting stays valid when the original goes away) and return
/// the name it has there and the decoded picture (so that it is decoded once). PNG and JPEG only; a picture that is
/// already there with the same content is not copied again. Reads, decodes and writes: not for the interface thread.
pub(crate) fn import_image(data_dir: &Path, source: &Path) -> Result<(String, Logo), String> {
    let bytes = sysdirs::vfs::read(source).map_err(|e| e.to_string())?;
    let Some(logo) = Logo::decode(&bytes) else {
        return Err(crate::tr("Bild nicht lesbar (PNG oder JPEG)").to_string());
    };
    let dir = images_folder(data_dir);
    sysdirs::vfs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stem: String = source.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "watermark".into());
    let stem: String = stem.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ') { c } else { '_' }).collect();
    let ext = source.extension().map(|e| e.to_string_lossy().to_lowercase()).filter(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg")).unwrap_or_else(|| "png".into());
    for n in 0..1000 {
        let name = if n == 0 { format!("{stem}.{ext}") } else { format!("{stem}-{n}.{ext}") };
        let target = dir.join(&name);
        match sysdirs::vfs::read(&target) {
            Ok(existing) if existing == bytes => return Ok((name, logo)),
            Ok(_) => continue,
            Err(_) => {
                library::files::write_atomic(&target, &bytes).map_err(|e| e.to_string())?;
                return Ok((name, logo));
            }
        }
    }
    Err("too many images".into())
}

/// The decoded image of a spec, if it is there.
pub(crate) fn load_logo(data_dir: &Path, name: &str) -> Option<Logo> {
    if !is_plain_name(name) {
        return None;
    }
    Logo::decode(&sysdirs::vfs::read(images_folder(data_dir).join(name)).ok()?)
}

/// Is `name` one plain file name (no folder, no `..`, no drive prefix such as `C:x.png`, which `join` would take as the
/// new base)? A preset from elsewhere must not point out of the images folder.
fn is_plain_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!((parts.next(), parts.next()), (Some(std::path::Component::Normal(n)), None) if n == std::ffi::OsStr::new(name)) && !name.contains(['/', '\\', ':'])
}

/// The assets (font bytes, image) a spec needs; `logo` is the picture when it is already decoded. May read every font
/// file of the system and decode a picture: not for the interface thread.
pub(crate) fn assets_for(spec: &Spec, data_dir: &Path, logo: Option<Logo>) -> Assets {
    let logo = (spec.kind == Kind::Image).then(|| logo.or_else(|| load_logo(data_dir, &spec.image))).flatten();
    Assets::new(spec, logo)
}

/// What a watermark that is on cannot do yet or at all: the export does not start with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    /// font or picture are being read
    Preparing,
    /// an image watermark without a picture chosen
    NoImage,
    /// the picture of the setting is not in the images folder or not readable
    ImageMissing,
}

type AssetKey = (String, watermark::Style, String);

/// Assets being made on a helper thread for `key`.
struct Loading {
    key: AssetKey,
    slot: Arc<Mutex<Option<Arc<Assets>>>>,
}

type Imported = Arc<Mutex<Option<Result<(String, Logo), String>>>>;

/// File headers (capture time, camera) of a viewed folder being read before an export that needs them.
pub(crate) struct HeaderJob {
    /// every photo of the order (as path and virtual copy: the list of entries may change meanwhile)
    pub photos: Vec<(PathBuf, Option<String>)>,
    pub dir: PathBuf,
    slot: Arc<Mutex<Option<Vec<(PathBuf, (Option<String>, Option<String>))>>>>,
}

/// How long a changed setting waits before it is written to `settings.json` (a slider moves every frame).
const STORE_DELAY: Duration = Duration::from_millis(500);

/// State of the watermark group of the export window.
pub(crate) struct State {
    /// the setting as the window edits it
    pub spec: Spec,
    /// the preset the setting was taken from (shown in the menu until something is changed)
    pub chosen: Option<String>,
    presets: Option<Vec<(PathBuf, Preset)>>,
    /// the text editor (open while `Some`)
    pub editor: Option<TokenEditor>,
    /// a preset name being typed (`from`: renaming that preset)
    pub typing: Option<Typing>,
    pub message: String,
    /// `(font id, cut, image name)` the cached assets were made for
    assets: Option<(AssetKey, Arc<Assets>)>,
    /// assets being made on a helper thread
    loading: Option<Loading>,
    /// the built-in font and no picture: what stands in until the real assets are there
    provisional: Option<(watermark::Style, Arc<Assets>)>,
    /// the picture just imported, decoded (the assets take it instead of decoding the file again)
    logo_hint: Option<(String, Logo)>,
    /// a picture being copied into the images folder
    importing: Option<Imported>,
    /// the setting changed and is not written yet
    dirty: Option<Instant>,
    /// file headers being read before an export
    pub headers: Option<HeaderJob>,
    preview: Preview,
    /// the picture choice is waiting for the dialog
    pub picking: bool,
    /// creator and copyright per original, read from the library once (the examples of the text editor)
    pub authors: std::collections::HashMap<PathBuf, (Option<String>, Option<String>)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Typing {
    pub from: Option<String>,
    pub text: String,
}

#[derive(Default)]
struct Preview {
    texture: Option<egui::TextureHandle>,
    /// what the texture shows
    shown: Option<u64>,
    /// what the helper thread is working on
    running: Option<u64>,
    result: Arc<Mutex<Option<(u64, egui::ColorImage)>>>,
}

impl State {
    pub fn load() -> State {
        let spec = serde_json::from_value::<Spec>(library::settings::value(KEY)).unwrap_or_default().clamped();
        State { spec, chosen: None, presets: None, editor: None, typing: None, message: String::new(), assets: None, loading: None, provisional: None, logo_hint: None, importing: None, dirty: None, headers: None, preview: Preview::default(), picking: false, authors: Default::default() }
    }

    /// Take `spec` as the setting and remember it.
    pub fn set(&mut self, spec: Spec) {
        if spec != self.spec {
            self.spec = spec.clamped();
            self.dirty = None;
            self.store();
            self.editor = None;
        }
    }

    /// Remember the setting (after an edit in the window).
    pub fn store(&self) {
        if let Ok(v) = serde_json::to_value(&self.spec) {
            library::settings::set(KEY, v);
        }
    }

    /// Remember the setting soon (after an edit that repeats every frame while a slider moves): the file is written
    /// once the edits stop ([`Self::flush_due`], [`Self::flush`]).
    pub fn store_soon(&mut self) {
        self.dirty = Some(Instant::now());
    }

    /// Write a setting that waits to be written, now.
    pub fn flush(&mut self) {
        if self.dirty.take().is_some() {
            self.store();
        }
    }

    /// Once per frame: write the waiting setting when its time has come, else ask for a frame then.
    pub fn flush_due(&mut self, ctx: &egui::Context) {
        let Some(since) = self.dirty else { return };
        match STORE_DELAY.checked_sub(since.elapsed()) {
            Some(rest) => ctx.request_repaint_after(rest),
            None => self.flush(),
        }
    }

    pub fn presets(&mut self) -> Vec<(PathBuf, Preset)> {
        self.presets.get_or_insert_with(|| load_presets(&library::data_dir())).clone()
    }

    fn forget_presets(&mut self) {
        self.presets = None;
    }

    /// Does the setting draw something now?
    pub fn active(&self) -> bool {
        self.spec.active()
    }

    fn asset_key(&self) -> AssetKey {
        (self.spec.font.clone(), self.spec.style, if self.spec.kind == Kind::Image { self.spec.image.clone() } else { String::new() })
    }

    /// Are the assets of the current setting there (font and picture read)?
    pub fn ready(&self) -> bool {
        self.loading.is_none() && self.assets.as_ref().is_some_and(|(k, _)| *k == self.asset_key())
    }

    /// Shared assets for the current font and image. They are made on a helper thread when one of them changes (a
    /// system font means a scan of the font folders, a picture a decode): until then the built-in font without a
    /// picture stands in, and `wake` runs when the real ones are there ([`Self::ready`] says which one this is).
    pub fn assets(&mut self, wake: impl Fn() + Send + 'static) -> Arc<Assets> {
        let key = self.asset_key();
        if let Some((k, a)) = &self.assets {
            if *k == key {
                return a.clone();
            }
        }
        if let Some(l) = &self.loading {
            if l.key == key {
                let done = l.slot.lock().unwrap_or_else(|e| e.into_inner()).take();
                return match done {
                    Some(a) => {
                        self.loading = None;
                        self.assets = Some((key, a.clone()));
                        a
                    }
                    None => self.stand_in(),
                };
            }
        }
        let slot = Arc::new(Mutex::new(None));
        let (spec, data_dir, out) = (self.spec.clone(), library::data_dir(), slot.clone());
        let hint = self.logo_hint.as_ref().filter(|(n, _)| *n == spec.image).map(|(_, l)| l.clone());
        self.loading = Some(Loading { key, slot });
        sysdirs::thread::background("export-watermark-assets", move || {
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(assets_for(&spec, &data_dir, hint)));
            wake();
        });
        self.stand_in()
    }

    fn stand_in(&mut self) -> Arc<Assets> {
        let style = self.spec.style;
        if self.provisional.as_ref().is_none_or(|(s, _)| *s != style) {
            self.provisional = Some((style, Arc::new(Assets::new(&Spec { font: watermark::fonts::DEFAULT.into(), style, ..Spec::default() }, None))));
        }
        self.provisional.as_ref().map(|(_, a)| a.clone()).expect("set above")
    }

    /// What stops the export with this watermark (`None`: nothing, or the watermark is off). Starts the reading of
    /// font and picture when that is not done yet.
    pub fn problem(&mut self, wake: impl Fn() + Send + 'static) -> Option<Problem> {
        if !self.spec.on {
            return None;
        }
        let assets = self.assets(wake);
        if self.importing.is_some() || !self.ready() {
            return Some(Problem::Preparing);
        }
        match self.spec.kind {
            Kind::Text => None,
            Kind::Image if self.spec.image.is_empty() => Some(Problem::NoImage),
            Kind::Image if !assets.has_logo() => Some(Problem::ImageMissing),
            Kind::Image => None,
        }
    }

    /// Copy the picture at `source` into the images folder on a helper thread; [`Self::poll_import`] takes the result.
    pub fn import_in_background(&mut self, source: PathBuf, wake: impl Fn() + Send + 'static) {
        let slot: Imported = Arc::new(Mutex::new(None));
        let (out, dir) = (slot.clone(), library::data_dir());
        self.importing = Some(slot);
        sysdirs::thread::background("export-watermark-import", move || {
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(import_image(&dir, &source));
            wake();
        });
    }

    /// Once per frame: the picture import is done -> the setting points at the copy (or the message says why not).
    pub fn poll_import(&mut self) {
        let Some(slot) = &self.importing else { return };
        let Some(result) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        self.importing = None;
        match result {
            Ok((name, logo)) => {
                self.spec.image = name.clone();
                self.logo_hint = Some((name, logo));
                self.message.clear();
                self.store_soon();
            }
            Err(e) => self.message = e,
        }
    }

    /// Save the setting as preset `name`; false when a preset of that name exists and `replace` is off.
    pub fn save_preset(&mut self, name: &str, replace: bool) -> bool {
        let dir = library::data_dir();
        if name.trim().is_empty() || (!replace && preset_path(&dir, name).exists()) {
            return false;
        }
        match save_preset(&dir, &Preset::new(name, &self.spec)) {
            Ok(_) => {
                self.chosen = Some(name.trim().to_string());
                self.message.clear();
            }
            Err(e) => self.message = crate::trf!("Vorgabe nicht gesichert: {e}", e = e),
        }
        self.forget_presets();
        true
    }

    /// Rename preset `from` (saved under the new name, the old file into the trash).
    pub fn rename_preset(&mut self, from: &(PathBuf, Preset), name: &str) -> bool {
        let dir = library::data_dir();
        let name = name.trim();
        if name.is_empty() || preset_path(&dir, name).exists() {
            return false;
        }
        let mut renamed = from.1.clone();
        renamed.name = name.to_string();
        match save_preset(&dir, &renamed) {
            Ok(_) => {
                if let Err(e) = crate::system::trash::delete(&from.0) {
                    self.message = crate::trf!("Vorgabe nicht entfernt: {e}", e = e);
                }
                if self.chosen.as_deref() == Some(from.1.name.as_str()) {
                    self.chosen = Some(name.to_string());
                }
            }
            Err(e) => self.message = crate::trf!("Vorgabe nicht gesichert: {e}", e = e),
        }
        self.forget_presets();
        true
    }

    /// Put preset file `path` into the trash (never deleted).
    pub fn trash_preset(&mut self, path: &Path, name: &str) {
        match crate::system::trash::delete(path) {
            Ok(()) => {
                if self.chosen.as_deref() == Some(name) {
                    self.chosen = None;
                }
                self.message.clear();
            }
            Err(e) => self.message = crate::trf!("Vorgabe nicht entfernt: {e}", e = e),
        }
        self.forget_presets();
    }

    /// The text for the closed row: the preset's name, else the text or the image, else "Aus".
    pub fn summary(&self) -> String {
        if !self.spec.on {
            return crate::tr("Aus").to_string();
        }
        if let Some(n) = &self.chosen {
            return n.clone();
        }
        match self.spec.kind {
            Kind::Text => self.spec.text.clone(),
            Kind::Image if self.spec.image.is_empty() => crate::tr("Bild").to_string(),
            Kind::Image => self.spec.image.clone(),
        }
    }

    /// Test aid `GRAINEO_EXPORT_WINDOW="watermark=on,text:…,image:<path>,anchor:<0-8>,size:<%>,opacity:<%>,inset:<%>,
    /// rot:<deg>,font:<id>,style:light|regular|bold|italic,color:white|black|#rrggbb,shadow|noshadow,tiled|single,preset:<name>"`.
    pub fn test_set(&mut self, what: &str) {
        let mut s = self.spec.clone();
        for part in what.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let (k, v) = part.split_once(':').unwrap_or((part, ""));
            match k {
                "on" => s.on = true,
                "off" => s.on = false,
                "text" => {
                    s.kind = Kind::Text;
                    s.text = v.to_string();
                }
                "image" => {
                    s.kind = Kind::Image;
                    match import_image(&library::data_dir(), Path::new(v)) {
                        Ok((name, logo)) => {
                            self.logo_hint = Some((name.clone(), logo));
                            s.image = name;
                        }
                        Err(e) => eprintln!("export-window test: watermark image: {e}"),
                    }
                }
                "anchor" => s.anchor = v.parse().unwrap_or(s.anchor),
                "size" => {
                    let size = v.parse().unwrap_or(3.0);
                    match s.kind {
                        Kind::Text => s.text_size = size,
                        Kind::Image => s.image_size = size,
                    }
                }
                "opacity" => s.opacity = v.parse().unwrap_or(s.opacity),
                "inset" => s.inset = v.parse().unwrap_or(s.inset),
                "rot" => s.rotation = v.parse().unwrap_or(0.0),
                "font" => s.font = v.to_string(),
                "style" => {
                    s.style = match v {
                        "light" => watermark::Style::Light,
                        "bold" => watermark::Style::Bold,
                        "italic" => watermark::Style::Italic,
                        _ => watermark::Style::Regular,
                    }
                }
                "color" => {
                    s.color = match v {
                        "black" => watermark::Color::Black,
                        "white" => watermark::Color::White,
                        hex => u32::from_str_radix(hex.trim_start_matches('#'), 16).map(|c| watermark::Color::Custom([(c >> 16) as u8, (c >> 8) as u8, c as u8])).unwrap_or(s.color),
                    }
                }
                "shadow" => s.shadow = true,
                "noshadow" => s.shadow = false,
                "tiled" => {
                    s.tiled = true;
                    if s.rotation == 0.0 {
                        s.rotation = -30.0;
                    }
                }
                "single" => s.tiled = false,
                "preset" => {
                    if let Some((_, p)) = self.presets().into_iter().find(|(_, p)| p.name == v) {
                        s = p.spec.clone();
                        self.chosen = Some(p.name.clone());
                    }
                }
                _ => {}
            }
        }
        self.set(s);
    }
}

/// Do the placeholders of `text` need the file header of a photo (capture time, camera)?
fn needs_header(text: &str) -> bool {
    ["{year}", "{date}", "{camera}"].iter().any(|c| text.contains(c))
}

/// Where the photos of an order are in the list of entries now, by path **and** virtual copy (an original and its
/// copies share the path: by the path alone the original went out twice and the copy not at all). `None`: one of them
/// is gone.
fn find_again<'a>(photos: &[(PathBuf, Option<String>)], entries: impl Iterator<Item = (&'a Path, Option<&'a str>)> + Clone) -> Option<Vec<usize>> {
    photos.iter().map(|(path, copy)| entries.clone().position(|(p, c)| p == path.as_path() && c == copy.as_deref())).collect()
}

impl App {
    /// A waker for the helper threads: a frame when they are done.
    pub(crate) fn export_wake(&self) -> impl Fn() + Send + 'static {
        let ctx = self.egui_ctx.clone();
        move || ctx.request_repaint()
    }

    /// A message of the export that does not start: "Export fehlgeschlagen" with `cause`.
    pub(crate) fn export_note(&mut self, cause: &str) {
        self.notes.fault(crate::activity::Fault::new(crate::tr("Export fehlgeschlagen"), cause));
    }

    /// What stops an export with the watermark now (`None`: it is off, not drawn into this export, or fine).
    pub(crate) fn export_watermark_problem(&mut self) -> Option<Problem> {
        if self.export_original || !self.export_format.is_finished_image() {
            return None;
        }
        let wake = self.export_wake();
        self.export_watermark.problem(wake)
    }

    /// Once per frame while the export window is open: the picture copy, the delayed write of the setting.
    pub(crate) fn export_watermark_poll(&mut self, ctx: &egui::Context) {
        self.export_watermark.poll_import();
        self.export_watermark.flush_due(ctx);
    }

    /// The file headers of a viewed folder are in (or the read ended): the export that waited for them goes on.
    pub(crate) fn export_headers_poll(&mut self) {
        let Some(job) = &self.export_watermark.headers else { return };
        let Some(found) = job.slot.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        let Some(job) = self.export_watermark.headers.take() else { return };
        for (path, header) in found {
            self.export_header_put(path, header);
        }
        // the entries may have changed while the headers were read: the photos are found again
        let Some(indices) = find_again(&job.photos, self.entries.iter().map(|e| (e.path.as_path(), e.copy.as_deref()))) else {
            self.export_note(crate::tr("Die Fotoliste hat sich geändert"));
            return;
        };
        self.export_go(indices, job.dir);
    }

    /// Before an order with a watermark whose text needs the capture time or the camera: read the file headers of the
    /// photos of a viewed folder (the library has none for them) on a helper thread, and go on in
    /// [`Self::export_headers_poll`]. `true`: the order waits for that.
    pub(crate) fn export_headers_first(&mut self, indices: &[usize], dir: &Path) -> bool {
        if self.export_watermark.headers.is_some() {
            // a second order while the headers of the first are read: said, not swallowed
            self.export_note(crate::tr("Wasserzeichen wird vorbereitet …"));
            return true;
        }
        let mark = !self.export_original && self.export_format.is_finished_image() && self.export_watermark.active() && self.export_watermark.spec.kind == Kind::Text && needs_header(&self.export_watermark.spec.text);
        if !mark {
            return false;
        }
        let mut todo: Vec<(PathBuf, String)> = Vec::new();
        for &i in indices {
            let Some(e) = self.entries.get(i) else { continue };
            if e.state != 0 || library::apple_photos::in_photos_library(&e.path) || self.export_header_cached(&e.path) || self.lib.row_of_image(e.image).is_some_and(|r| r.capture.is_some()) {
                continue;
            }
            let format = if e.format.is_empty() { e.path.extension().map(|x| x.to_string_lossy().to_uppercase()).unwrap_or_default() } else { e.format.clone() };
            todo.push((e.path.clone(), format));
        }
        if todo.is_empty() {
            return false;
        }
        let slot = Arc::new(Mutex::new(None));
        let (out, wake) = (slot.clone(), self.export_wake());
        sysdirs::thread::background("export-watermark-headers", move || {
            let found = todo.into_iter().map(|(path, format)| {
                // a panic in the reader counts as "header not readable": the export goes on with the stand-in values
                let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| library::exif::read(&path, &format).map(|x| (x.capture, x.camera))));
                (path, read.ok().flatten().unwrap_or_default())
            });
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(found.collect());
            wake();
        });
        let photos = indices.iter().filter_map(|&i| self.entries.get(i)).map(|e| (e.path.clone(), e.copy.clone())).collect();
        self.export_watermark.headers = Some(HeaderJob { photos, dir: dir.to_path_buf(), slot });
        true
    }

    /// The watermark of photo `i` for the export job (placeholders filled in; the author placeholders wait for the
    /// engine, which reads them from the library per photo). `None`: no watermark.
    pub(crate) fn export_watermark_for(&mut self, i: usize, assets: &Arc<Assets>, spec: &Arc<Spec>) -> Prepared {
        let text = if spec.kind == Kind::Text {
            let info = self.export_info(i, spec.text.contains("{title}"), needs_header(&spec.text));
            let camera = info.camera.as_deref();
            let f = watermark::text::Fields { name: &info.stem, title: info.title.as_deref(), capture: info.capture.as_deref(), camera, creator: None, copyright: None, keep_authors: true, current_year: crate::token_editor::pattern::current_year() };
            watermark::text::fill(&spec.text, &f)
        } else {
            String::new()
        };
        Prepared { spec: spec.clone(), assets: assets.clone(), text }
    }

    /// The preview picture of the first photo with the watermark drawn in (the same `watermark::apply` the export
    /// calls), or `None` while it is not there; it is made on a helper thread after every change.
    pub(crate) fn export_watermark_preview(&mut self, ctx: &egui::Context, first: usize) -> Option<egui::TextureHandle> {
        if !self.export_watermark.active() || self.export_original {
            return None;
        }
        let spec = Arc::new(self.export_watermark.spec.clone());
        let entry = &self.entries[first];
        let (file, path, format, image) = (entry.file, entry.path.clone(), entry.format.clone(), entry.image);
        let info = self.export_info(first, spec.text.contains("{title}"), needs_header(&spec.text));
        let (name, title, capture, camera) = (info.stem.clone(), info.title.clone(), info.capture.clone(), info.camera.clone());
        let key = crate::export_stamps::fingerprint(&format!("{file}|{}|{name}|{title:?}|{capture:?}|{camera:?}|{}", serde_json::to_string(&*spec).unwrap_or_default(), library::preview::small()));
        let wake = self.export_wake();
        let assets = self.export_watermark.assets(wake);
        // the picture is made again when the real font and picture arrive after the stand-in ones
        let key = key ^ u64::from(self.export_watermark.ready());
        let st = &mut self.export_watermark.preview;
        if let Some((k, img)) = st.result.lock().unwrap_or_else(|e| e.into_inner()).take() {
            st.running = None;
            st.shown = Some(k);
            st.texture = Some(ctx.load_texture("export-watermark-preview", img, egui::TextureOptions::LINEAR));
        }
        if st.shown != Some(key) && st.running.is_none() {
            st.running = Some(key);
            let (out, ctx2) = (st.result.clone(), ctx.clone());
            sysdirs::thread::background("export-watermark-preview", move || {
                if let Some(img) = render_preview(file, &path, &format, image, &spec, assets, (name, title, capture, camera)) {
                    *out.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, img));
                } else {
                    // nothing to show: the plain preview stays (and the thread is not started again for this key)
                    *out.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, egui::ColorImage::filled([1, 1], egui::Color32::TRANSPARENT)));
                }
                ctx2.request_repaint();
            });
        }
        // a texture of an older setting keeps showing until the new one is there (no flicker)
        st.texture.clone().filter(|t| t.size() != [1, 1])
    }
}

/// The preview picture: the photo's small preview reduced to [`PREVIEW_EDGE`], the watermark drawn in.
fn render_preview(file: i64, path: &Path, format: &str, image: i64, spec: &Arc<Spec>, assets: Arc<Assets>, fields: (String, Option<String>, Option<String>, Option<String>)) -> Option<egui::ColorImage> {
    let small = library::preview::small();
    let img = library::preview::read_stored_of_file(file, small).or_else(|| library::preview::read_developed_best(file, small).map(|(img, _)| img)).or_else(|| library::preview::load(path, format, PREVIEW_EDGE).ok().map(|(img, _)| img))?;
    let long = img.width().max(img.height()).max(1);
    let mut img = if long > PREVIEW_EDGE { image::imageops::thumbnail(&img, (PREVIEW_EDGE * img.width() / long).max(1), (PREVIEW_EDGE * img.height() / long).max(1)) } else { img };
    // the author placeholders as the export reads them
    let mut f = photo_meta::export_meta::ExportFields::default();
    let _ = rawdev::host::get().export_library_fields(image, path, &mut f);
    let (name, title, capture, camera) = fields;
    let text = if spec.kind == Kind::Text {
        let fl = watermark::text::Fields { name: &name, title: title.as_deref(), capture: capture.as_deref(), camera: camera.as_deref(), creator: f.creator.as_deref(), copyright: f.copyright.as_deref(), keep_authors: false, current_year: crate::token_editor::pattern::current_year() };
        watermark::text::fill(&spec.text, &fl)
    } else {
        String::new()
    };
    let prepared = Prepared { spec: spec.clone(), assets, text };
    let (w, h) = (img.width() as usize, img.height() as usize);
    let buf: &mut [u8] = &mut img;
    watermark::apply(buf, w, h, 3, &prepared);
    Some(egui::ColorImage::from_rgb([w, h], img.as_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_order_finds_the_original_and_its_virtual_copy_each_once() {
        let a = PathBuf::from("/p/a.jpg");
        let b = PathBuf::from("/p/b.jpg");
        // the list as it is now: reordered, with the copy of a next to its original
        let entries = [(b.as_path(), None), (a.as_path(), Some("copy 1")), (a.as_path(), None)];
        let order = vec![(a.clone(), None), (a.clone(), Some("copy 1".to_string())), (b.clone(), None)];
        assert_eq!(find_again(&order, entries.iter().copied()), Some(vec![2, 1, 0]), "the copy goes out, the original once");
        let gone = vec![(a.clone(), Some("copy 2".to_string()))];
        assert_eq!(find_again(&gone, entries.iter().copied()), None, "a copy that is gone stops the order");
    }

    fn tmp() -> PathBuf {
        let d = sysdirs::temp_dir().join(format!("graineo-watermark-{}-{}", sysdirs::process::id(), sysdirs::clock::now().duration_since(sysdirs::clock::UNIX_EPOCH).unwrap().as_nanos()));
        sysdirs::vfs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn presets_round_trip_and_broken_files_are_skipped() {
        let d = tmp();
        let spec = Spec { on: false, text: "© {year}".into(), anchor: 2, ..Spec::default() };
        let p = save_preset(&d, &Preset::new("Urheber unten rechts", &spec)).unwrap();
        assert!(p.ends_with("urheber-unten-rechts.json"));
        std::fs::write(folder(&d).join("kaputt.json"), "{ not json").unwrap();
        std::fs::write(folder(&d).join("fremd.json"), r#"{"format":"other","version":1,"name":"x","spec":{}}"#).unwrap();
        let all = load_presets(&d);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].1.name, "Urheber unten rechts");
        // a preset is always stored switched on: choosing it shows the watermark
        assert!(all[0].1.spec.on && all[0].1.spec.anchor == 2 && all[0].1.spec.text == "© {year}");
    }

    #[test]
    fn an_image_is_copied_into_the_data_folder_once() {
        let d = tmp();
        let src = d.join("signet.png");
        image::RgbaImage::from_pixel(8, 4, image::Rgba([255, 0, 0, 255])).save(&src).unwrap();
        let (a, logo) = import_image(&d, &src).unwrap();
        let (b, _) = import_image(&d, &src).unwrap();
        assert_eq!((logo.width, logo.height), (8, 4));
        assert_eq!(a, "signet.png");
        assert_eq!(a, b);
        // the original may go away
        std::fs::remove_file(&src).unwrap();
        assert!(load_logo(&d, &a).is_some());
        // another picture of the same name gets its own file
        image::RgbaImage::from_pixel(8, 4, image::Rgba([0, 255, 0, 255])).save(&src).unwrap();
        assert_eq!(import_image(&d, &src).unwrap().0, "signet-1.png");
        std::fs::write(&src, b"not an image").unwrap();
        assert!(import_image(&d, &src).is_err());
        assert!(load_logo(&d, "../x.png").is_none());
    }

    /// A preset from elsewhere must not point out of the images folder: one plain file name only (a drive prefix
    /// such as `C:x.png` would make `join` take it as the new base).
    #[test]
    fn a_picture_name_is_one_plain_file_name() {
        for ok in ["signet.png", "my logo-1.jpg", ".hidden.png"] {
            assert!(is_plain_name(ok), "{ok}");
        }
        for bad in ["", ".", "..", "../x.png", "a/b.png", "a\\b.png", "C:x.png", "C:\\x.png", "/etc/passwd", "x/"] {
            assert!(!is_plain_name(bad), "{bad}");
        }
    }

    /// The assets are made on a helper thread: a system font (a scan of all font folders) and a picture never block
    /// the caller. Until they are there the built-in font stands in, afterwards the real ones.
    #[test]
    fn assets_are_made_in_the_background_and_a_stand_in_serves_meanwhile() {
        let mut st = State::load();
        st.spec = Spec { on: true, font: "system:No Such Family 12345".into(), ..Spec::default() };
        let woke = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let w = woke.clone();
        let first = st.assets(move || {
            w.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        assert!(!st.ready(), "not made yet when the call returns");
        assert!(!first.font_missing, "the stand-in is the built-in font, not a missing one");
        assert_eq!(st.problem(|| {}), Some(Problem::Preparing));
        let t = Instant::now();
        while !st.ready() && t.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(20));
            st.assets(|| {});
        }
        assert!(st.ready(), "the helper thread finished");
        assert!(woke.load(std::sync::atomic::Ordering::SeqCst) >= 1, "it said so");
        let real = st.assets(|| {});
        assert!(real.font_missing, "the font is not on this computer: Plex stands in and says so");
        assert_eq!(st.problem(|| {}), None);
    }

    /// An image watermark without a picture, or with one that is not there, is a problem (the export does not go on
    /// without the watermark that is on).
    #[test]
    fn an_image_watermark_without_its_picture_is_a_problem() {
        let mut st = State::load();
        st.spec = Spec { on: true, kind: Kind::Image, image: String::new(), ..Spec::default() };
        let t = Instant::now();
        let wait = |st: &mut State| {
            while st.problem(|| {}) == Some(Problem::Preparing) && t.elapsed() < Duration::from_secs(60) {
                std::thread::sleep(Duration::from_millis(20));
            }
            st.problem(|| {})
        };
        assert_eq!(wait(&mut st), Some(Problem::NoImage));
        st.spec.image = "gibt-es-nicht-98765.png".into();
        assert_eq!(wait(&mut st), Some(Problem::ImageMissing));
        st.spec.on = false;
        assert_eq!(st.problem(|| {}), None);
    }
}
