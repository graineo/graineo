//! Film/paper simulation and color looks have separate selection areas.
//! Settings and computation stay the same as before this UI split.
use super::{App, Settings, app_file, film_profiles_ui, lr, mode_label, raw_app};
use eframe::egui::{self, Color32, TextureHandle};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[path = "film_look_dropdown.rs"]
pub(crate) mod dropdown;

/// Presentation is shared by all photos and stored in settings.json.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LookView { Large, Small, List }
const DEFAULT_LOOK_VIEW: LookView = LookView::List;
impl LookView {
    const ALL: [Self; 3] = [Self::Large, Self::Small, Self::List];
    fn key(self) -> &'static str { match self { Self::Large => "large", Self::Small => "small", Self::List => "list" } }
    fn from_value(value: &serde_json::Value) -> Self {
        // "roll" (the former schematic view, test.N of 1.9.4) is now the list with small cassette icons
        if value.as_str() == Some("roll") { return Self::List; }
        Self::ALL.into_iter().find(|v| value.as_str() == Some(v.key())).unwrap_or(DEFAULT_LOOK_VIEW)
    }
    pub(crate) fn previews(self) -> bool { matches!(self, Self::Large | Self::Small) }
    fn label(self) -> &'static str { match self { Self::Large => "Vorschau groß", Self::Small => "Vorschau klein", Self::List => "Liste" } }
}
/// Where a view choice lives: the look fach and the film list of the darkroom remember theirs separately
/// (same three views, same chooser).
#[derive(Clone, Copy)]
pub(crate) enum ViewSlot { Look, DarkroomFilm }
impl ViewSlot {
    fn setting(self) -> &'static str { match self { Self::Look => "lookView", Self::DarkroomFilm => "darkroomFilmView" } }
    fn env(self) -> &'static str { match self { Self::Look => "GRAINEO_LOOK_VIEW", Self::DarkroomFilm => "GRAINEO_DARKROOM_FILM_VIEW" } }
    fn default_view(self) -> LookView { match self { Self::Look => DEFAULT_LOOK_VIEW, Self::DarkroomFilm => LookView::List } }
    fn cell(self) -> &'static std::sync::Mutex<LookView> {
        static VIEWS: std::sync::OnceLock<[std::sync::Mutex<LookView>; 2]> = std::sync::OnceLock::new();
        let all = VIEWS.get_or_init(|| {
            let load = |slot: ViewSlot| {
                let value = library::settings::value(slot.setting());
                std::sync::Mutex::new(if value.is_null() { slot.default_view() } else { LookView::from_value(&value) })
            };
            [load(Self::Look), load(Self::DarkroomFilm)]
        });
        &all[self as usize]
    }
    pub(crate) fn get(self) -> LookView {
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() {
            if let Ok(value) = engine::env::var(self.env()) {
                return LookView::from_value(&serde_json::json!(value));
            }
        }
        *self.cell().lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(crate) fn set(self, view: LookView) {
        *self.cell().lock().unwrap_or_else(|e| e.into_inner()) = view;
        library::settings::set(self.setting(), serde_json::json!(view.key()));
    }
}
pub(crate) fn look_view() -> LookView { ViewSlot::Look.get() }
fn set_look_view(view: LookView) { ViewSlot::Look.set(view) }
impl LookView {
    /// Compact chooser for narrow columns (the darkroom film list): the three views as a menu.
    pub(crate) fn chooser(ui: &mut egui::Ui, slot: ViewSlot, salt: &str) {
        let current = slot.get();
        let mut picked = current;
        lr::combo(salt).width(ui.available_width() - 8.0).selected_text(crate::tr(current.label())).show_ui(ui, |ui| {
            for view in Self::ALL {
                ui.selectable_value(&mut picked, view, crate::tr(view.label()));
            }
        });
        if picked != current { slot.set(picked); }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Area {
    #[default]
    Film,
    Look,
}
#[derive(Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct State {
    version: u32,
    #[serde(rename = "area")]
    pub area: Area,
    #[serde(rename = "openLookPackages")]
    open_packages: HashSet<String>,
    /// groups that are open unless the user closed them (camera, film looks, presets …); `open_packages` holds the
    /// groups that are closed unless the user opened them (the packs of looks)
    #[serde(rename = "closedLookGroups", default)]
    closed_groups: HashSet<String>,
    #[serde(skip)]
    pub(crate) search: String,
    #[serde(skip)]
    save_allowed: bool,
}
impl Default for State {
    fn default() -> Self {
        Self {
            version: 1,
            area: Area::Film,
            open_packages: HashSet::new(),
            closed_groups: HashSet::new(),
            search: String::new(),
            save_allowed: true,
        }
    }
}
impl State {
    /// Is the group open? `default_open`: how it stands until the user touches it.
    pub(crate) fn group_open(&self, key: &str, default_open: bool) -> bool {
        if default_open { !self.closed_groups.contains(key) } else { self.open_packages.contains(key) }
    }
    /// The user clicked the head of the group.
    pub(crate) fn toggle_group(&mut self, key: &str, default_open: bool) {
        let set = if default_open { &mut self.closed_groups } else { &mut self.open_packages };
        if !set.remove(key) {
            set.insert(key.to_string());
        }
    }
    /// A head with a caret, title and count for any group of the Look fach (camera, film looks, packs, presets): the one
    /// building block of all of them. A click folds the group and keeps that; while searching every group stays open.
    /// Returns whether the group is open.
    pub(crate) fn group_head(&mut self, ui: &mut egui::Ui, key: &str, title: &str, count: usize, default_open: bool, available: bool, sticky: bool) -> bool {
        let searching = !self.search.trim().is_empty();
        let open = searching || self.group_open(key, default_open);
        if crate::film_groups::head(ui, key, &crate::film_groups::head_text(title, count), open, available, sticky) && !searching {
            self.toggle_group(key, default_open);
            self.save();
            return !open;
        }
        open
    }
    pub fn load() -> Self {
        app_file("profile-browser.json").map_or_else(Self::default, |p| Self::from_file(&p))
    }
    fn from_file(p: &Path) -> Self {
        match sysdirs::vfs::read(p) {
            Ok(b) => serde_json::from_slice::<Self>(&b)
                .ok()
                .filter(|s| s.version == 1)
                .unwrap_or(Self {
                    save_allowed: false,
                    ..Self::default()
                }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(_) => Self {
                save_allowed: false,
                ..Self::default()
            },
        }
    }
    fn save(&self) {
        if let Some(p) = app_file("profile-browser.json") {
            let _ = self.to_file(&p);
        }
    }
    fn to_file(&self, p: &Path) -> Result<(), String> {
        if !self.save_allowed {
            return Ok(());
        }
        write_atomic(p, &serde_json::to_vec(self).map_err(|e| e.to_string())?)
    }
}
fn write_atomic(p: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    if sysdirs::vfs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(crate::tr("Auswahlzustand ist eine Verknüpfung").into());
    }
    let parent = p.parent().ok_or(crate::tr("Ordner fehlt"))?;
    let stamp = sysdirs::clock::now()
        .duration_since(sysdirs::clock::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let tmp = parent.join(format!("browser-state-{}-{stamp}.tmp", sysdirs::process::id()));
    let result = (|| {
        let mut f = sysdirs::vfs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        f.write_all(bytes)
            .and_then(|_| f.sync_all())
            .map_err(|e| e.to_string())?;
        sysdirs::vfs::rename(&tmp, p).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = sysdirs::vfs::remove_file(tmp);
    }
    result
}
pub fn load_favorites() -> HashSet<String> {
    match (app_file("favorites.json"), app_file("favoriten.txt")) {
        (Some(p), Some(old)) => favorites_from(&p, &old),
        _ => HashSet::new(),
    }
}
fn favorites_from(p: &Path, old: &Path) -> HashSet<String> {
    if let Some(v) = sysdirs::vfs::read(p)
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<String>>(&b).ok())
    {
        return v.into_iter().collect();
    }
    sysdirs::vfs::read_to_string(old)
        .ok()
        .map(|s| {
            s.lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}
fn save_favorites(v: &HashSet<String>) -> Result<(), String> {
    let p = app_file("favorites.json").ok_or(crate::tr("Favoritenordner nicht verfügbar"))?;
    favorites_to_file(&p, v)
}
fn favorites_to_file(p: &Path, v: &HashSet<String>) -> Result<(), String> {
    if p.exists() {
        let b = sysdirs::vfs::read(p).map_err(|e| e.to_string())?;
        serde_json::from_slice::<Vec<String>>(&b)
            .map_err(|_| crate::tr("Defekte Favoriten bleiben unangetastet").to_string())?;
    }
    let mut v: Vec<_> = v.iter().collect();
    v.sort();
    write_atomic(p, &serde_json::to_vec(&v).map_err(|e| e.to_string())?)
}
#[derive(Clone)]
struct Entry {
    key: String,
    name: String,
    choice: Choice,
    available: bool,
}
/// A look or film from the browser, applied to the other settings of the photo.
#[derive(Clone)]
pub(crate) enum Choice {
    Film(String),
    Look(String),
    /// Sigma colour mode (empty: the camera's mode); switches black and white off
    Sigma(String),
    /// Sigma black and white (Foveon layers)
    SigmaMono,
    /// "Foveon 2003": the variant of the development of that name, in the camera's colour mode; `classic`: the photo is
    /// from an older Foveon camera (SD9 … DP2x), where it is a whole chain (Merrill and Quattro: the slim form, which has
    /// an intensity)
    Foveon2003 { classic: bool },
    /// film look (recipe): the whole film part, and the recipe it is (stored with the photo, see `look_origin`)
    Recipe(develop::film::FilmSettings, Option<develop::settings::LookOrigin>),
    /// camera profile (DCP) at this path, on the neutral development
    CameraProfile(String),
}
impl Choice {
    pub(crate) fn apply(&self, s: &Settings) -> Settings {
        let mut t = s.clone();
        match self {
            Self::Film(id) => {
                crate::darkroom::film_chosen(&mut t, id);
                t.film.active = true;
                t.film.stock = id.clone();
                t.film.paper = None;
            }
            Self::Look(n) => {
                t.film.active = false;
                t.raw.look = n.clone();
                t.raw.camera_profile = None;
                // linear scene rendering: start values without noise reduction and extra sharpening; every slider
                // stays free afterwards. A look never touches the white balance (it is a separate decision: a fixed
                // D65 rendered daylight scenes clearly too warm and switched the mode to "custom").
                if n == rawdev::learn::LINEAR_LOOK {
                    t.raw.nr_luma = 0.0;
                    t.raw.nr_color = 0.0;
                    t.sharpen = 0.0;
                }
            }
            Self::Sigma(m) => {
                t.film.active = false;
                // a colour mode takes the standard development back (the look "Foveon 2003" is a look of its own)
                t.variant = develop::RenderVariant::Standard;
                t.color_mode = if m.is_empty() { None } else { Some(m.clone()) };
                develop::process::set_monochrome(&mut t, false);
                // linear scene rendering: noise sliders off, Foveon sharpening at its minimum (unsharpened), no extra
                // sharpening; the white balance stays as it is (a look never changes it)
                if m == develop::settings::LINEAR_MODE {
                    t.nr_luma = develop::settings::NR_OFF;
                    t.nr_chroma = develop::settings::NR_OFF;
                    t.sigma_sharpness = -2.0;
                    t.sharpen = 0.0;
                }
            }
            Self::SigmaMono => {
                t.film.active = false;
                develop::process::set_monochrome(&mut t, true);
                t.variant = develop::RenderVariant::Standard;
            }
            Self::Foveon2003 { .. } => {
                t.film.active = false;
                develop::process::set_monochrome(&mut t, false);
                t.color_mode = None;
                t.variant = develop::RenderVariant::Foveon2003;
                // the intensity of an earlier film or look does not carry over
                t.profile_amount = Settings::default().profile_amount;
            }
            Self::Recipe(f, _) => {
                t.film = f.clone();
                t.mono_film_from_layers = true;
            }
            Self::CameraProfile(path) => {
                t.film.active = false;
                t.raw.look = String::new();
                t.raw.camera_profile = Some(path.clone());
            }
        }
        // the recipe a film came from: set by a recipe, gone with any other choice (one rule for the fach ABZUG, the
        // recipe list and the look fach)
        t.look_origin = match self {
            Self::Recipe(_, origin) => origin.clone(),
            _ => None,
        };
        t
    }
}

/// Name of the film or look the settings show (as in the "Selected look" card).
pub(crate) fn current_look_name(s: &Settings, doc: Option<&rawdev::RawFacts>, camera_mode: &str) -> String {
    if s.film.is_active() {
        film_card(s).1
    } else {
        look_card(s, doc, camera_mode).1
    }
}
struct Group {
    name: String,
    entries: Vec<Entry>,
    package: bool,
}
fn film_groups() -> Vec<Group> {
    use develop::film;
    let mut groups = Vec::new();
    if !film::film_available() {
        return groups;
    }
    // the same groups and titles as the darkroom's film list (film_groups.rs)
    for (cat, _, title) in crate::film_groups::GROUPS {
        let mut films: Vec<_> = film::films().iter().filter(|f| f.category == cat).collect();
        films.sort_by_key(|f| f.name.to_lowercase());
        let entries = films
            .into_iter()
            .map(|f| Entry {
                key: f.id.clone(),
                name: f.name.clone(),
                choice: Choice::Film(f.id.clone()),
                available: true,
            })
            .collect::<Vec<_>>();
        if !entries.is_empty() {
            groups.push(Group {
                name: title.to_string(),
                entries,
                package: true,
            });
        }
    }
    groups
}
/// Tile of the linear scene rendering (RAW look or Sigma colour mode)?
fn is_linear_key(key: &str) -> bool {
    key == format!("look:{}", rawdev::learn::LINEAR_LOOK) || key == format!("sigma:{}", develop::settings::LINEAR_MODE)
}
/// Tile key of Sigma's black and white (apart from `sigma:<mode>`, the colour modes).
use engine::film_tiles::SIGMA_MONO_KEY;
fn look_groups(
    s: &Settings,
    doc: Option<&rawdev::RawFacts>,
    camera_mode: &str,
    modes: &[String],
) -> Vec<Group> {
    look_groups_for(s, doc, camera_mode, modes, false)
}
/// Tile key of the look "Foveon 2003" (older Foveon cameras).
pub(crate) const FOVEON_2003_KEY: &str = engine::film_tiles::FOVEON_2003_KEY;
/// Tooltip of the rows and tiles that need saying what they change.
pub(crate) fn entry_tip(entry: &Entry) -> Option<&'static str> {
    match entry.choice {
        Choice::Foveon2003 { .. } => Some(crate::tr("Wärmerer Weißpunkt, mehr Farbtrennung")),
        _ => None,
    }
}
/// [`look_groups`]; `classic`: the photo is from an older Foveon camera (SD9 … DP2x), where "Foveon 2003" is a whole chain.
pub(crate) fn look_groups_for(
    s: &Settings,
    doc: Option<&rawdev::RawFacts>,
    camera_mode: &str,
    modes: &[String],
    classic: bool,
) -> Vec<Group> {
    let mut groups = Vec::new();
    if let Some(doc) = doc {
        let profile = raw::film_profile::installed();
        let availability: HashMap<_, _> = profile
            .iter()
            .map(|p| {
                (
                    p.uuid.as_str(),
                    p.available && !raw::film_profile::load_failed(&p.uuid),
                )
            })
            .collect();
        let entries = raw_app::profile_entries(doc)
            .into_iter()
            .map(|(key, name, look)| Entry {
                key,
                name,
                choice: Choice::Look(look),
                available: true,
            })
            .collect();
        groups.push(Group {
            name: crate::tr("Kamera").into(),
            entries,
            package: false,
        });
        // camera profiles (DCP) for this camera: graineo's own folder, Adobe's and RawTherapee's (raw::dcp)
        let dcp: Vec<Entry> = raw_app::camera_profile_entries(doc)
            .into_iter()
            .map(|(key, name, path)| Entry { key, name, choice: Choice::CameraProfile(path), available: true })
            .collect();
        if !dcp.is_empty() {
            groups.push(Group { name: crate::tr("Kameraprofile").into(), entries: dcp, package: false });
        }
        for (name, entries) in raw_app::film_profile_groups() {
            let entries = entries
                .into_iter()
                .map(|(key, name, look)| {
                    let available = look
                        .strip_prefix("film:")
                        .and_then(|id| availability.get(id))
                        .copied()
                        .unwrap_or(false);
                    Entry {
                        key,
                        name,
                        choice: Choice::Look(look),
                        available,
                    }
                })
                .collect();
            groups.push(Group {
                name,
                entries,
                package: true,
            });
        }
    } else {
        // Sigma: the camera's colour modes; a photo set to black and white shows that entry first (selected) and the
        // colour modes in colour (a click switches black and white off)
        let mono = s.monochrome.then(|| Entry {
            key: SIGMA_MONO_KEY.into(),
            name: crate::tr("Schwarzweiß").into(),
            choice: Choice::SigmaMono,
            available: true,
        });
        let entries = mono
            .into_iter()
            .chain(std::iter::once("").chain(modes.iter().map(String::as_str)).chain(std::iter::once(develop::settings::LINEAR_MODE)).map(|m| Entry {
                key: format!("sigma:{m}"),
                name: if m.is_empty() {
                    crate::trf!("{a} (Kamera)", a = mode_label(camera_mode))
                } else {
                    mode_label(m)
                },
                choice: Choice::Sigma(m.into()),
                available: true,
            }));
        // the look "Foveon 2003" after the camera's colour modes (every Foveon camera has it)
        let foveon_2003 = Entry { key: FOVEON_2003_KEY.into(), name: crate::tr("Foveon 2003").into(), choice: Choice::Foveon2003 { classic }, available: true };
        let entries = entries.chain(std::iter::once(foveon_2003)).collect();
        groups.push(Group {
            name: crate::tr("Kamera").into(),
            entries,
            package: false,
        });
    }
    groups
}
fn film_card(s: &Settings) -> (String, String, String) {
    if !s.film.is_active() {
        return (String::new(), crate::tr("Aus").into(), String::new());
    }
    let f = develop::film::stock(&s.film.stock);
    let paper = f
        .filter(|f| !f.positive && !s.film.negative)
        .and_then(|f| s.film.paper.clone().or(f.default_paper.clone()))
        .and_then(|id| develop::film::stock(&id).map(|p| p.name.clone()));
    let sub = match (f, paper) {
        (Some(f), Some(p)) => format!("{} · {p}", f.category.label()),
        (Some(f), None) => f.category.label().into(),
        _ => String::new(),
    };
    (
        s.film.stock.clone(),
        f.map_or(s.film.stock.clone(), |f| crate::darkroom::short_name(&f.name)),
        sub,
    )
}
fn look_card(
    s: &Settings,
    doc: Option<&rawdev::RawFacts>,
    camera_mode: &str,
) -> (String, String, String) {
    let mut base = s.clone();
    base.film.active = false;
    if let Some(doc) = doc {
        return raw_app::profile_card(doc, &base);
    }
    if s.monochrome {
        return (
            SIGMA_MONO_KEY.into(),
            crate::tr("Schwarzweiß").into(),
            crate::tr("Foveon · Sensorschichten").into(),
        );
    }
    if s.variant == develop::RenderVariant::Foveon2003 {
        return (FOVEON_2003_KEY.into(), crate::tr("Foveon 2003").into(), crate::tr("Foveon · Look").into());
    }
    let m = s.color_mode.clone().unwrap_or_default();
    (
        format!("sigma:{m}"),
        if m.is_empty() {
            crate::trf!("{a} (Kamera)", a = mode_label(camera_mode))
        } else {
            mode_label(&m)
        },
        if s.is_linear() { crate::tr("Ohne Kurve, Look, Schärfen, Entrauschen") } else { crate::tr("Farbmodus der Kamera") }.into(),
    )
}
/// Head of the "Look" tool: the name (up to two lines), the subline (up to two lines) and an optional dimmed note, pure
/// information without a frame. A small thumbnail stands left only when the look has a real preview (large and small
/// views); without one the text uses the whole width. The height follows the text actually shown (no empty reserved
/// rows); the tooltip carries the full text.
fn look_header(ui: &mut egui::Ui, presentation: &(String, String, String), note: Option<&str>, thumbs: &HashMap<String, TextureHandle>) {
    const THUMB: egui::Vec2 = egui::vec2(48., 32.);
    let (key, title, sub) = presentation;
    ui.add_space(4.);
    // The height follows the text that is really there (no reserved empty rows between the name and the strength row);
    // the thumbnail, when there is one, sets the minimum.
    let thumb = thumbs.get(key).filter(|_| !key.is_empty());
    let text_x = if thumb.is_some() { THUMB.x + 10. } else { 0. };
    let text_w = (ui.available_width() - text_x).max(40.);
    let line = |text: String, font: egui::FontId, color: Color32, rows: usize| {
        let mut job = egui::text::LayoutJob::simple(text, font, color, text_w);
        job.wrap.max_rows = rows;
        ui.painter().layout_job(job)
    };
    let sub = sub.replace("Kodak Professional ", "Kodak ");
    let name = line(title.clone(), lr::semibold(lr::UI_SIZE), crate::lr::TEXT_STRONG(), 2);
    let mut lines = vec![name];
    for (text, rows) in [(sub.clone(), 2), (note.unwrap_or_default().to_string(), 1)] {
        if !text.is_empty() {
            lines.push(line(text, egui::FontId::proportional(10.), lr::TEXT_DIM(), rows));
        }
    }
    let height = (lines.iter().map(|g| g.size().y).sum::<f32>() + 2. + lines.len().saturating_sub(2) as f32).max(if thumb.is_some() { THUMB.y } else { 0. });
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
    let p = ui.painter();
    let x = rect.left() + text_x;
    if let Some(t) = thumb {
        let img = egui::Rect::from_min_size(rect.min, THUMB);
        p.rect_filled(img, 3., lr::PANEL_DARK());
        let sz = t.size_vec2();
        let k = (img.width() / sz.x).min(img.height() / sz.y);
        p.image(t.id(), egui::Rect::from_center_size(img.center(), sz * k), egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)), egui::Color32::WHITE);
    }
    let mut y = rect.top();
    for (i, g) in lines.into_iter().enumerate() {
        let h = g.size().y;
        let color = if i == 0 { crate::lr::TEXT_STRONG() } else { lr::TEXT_DIM() };
        p.galley(egui::pos2(x, y), g, color);
        y += h + if i == 0 { 2. } else { 1. };
    }
    let full = if sub.is_empty() { title.clone() } else { format!("{title}\n{sub}") };
    lr::hover_tip(ui, &response, &full);
}
/// Head of a collapsible group of tiles: the same building block as the darkroom's film groups (film_groups.rs), with
/// the count after the title; it sticks to the top while the packs scroll.
fn package_header(ui: &mut egui::Ui, name: &str, count: usize, open: bool, available: bool) -> bool {
    crate::film_groups::head(ui, name, &crate::film_groups::head_text(name, count), open, available, true)
}
#[derive(Default)]
struct LookAction {
    chosen: Option<Settings>,
    /// clicked tile (key, name, choice) – for the look comparison
    picked: Option<(String, String, Choice)>,
    hover: Option<Settings>,
    star_toggle: Option<String>,
    hide: Option<String>,
    state_dirty: bool,
}
/// Number of compact tiles that fit without shrinking below 64 points.
pub(crate) fn compact_columns(width: f32) -> usize { (((width + 6.0) / 70.0).floor() as usize).clamp(1, 4) }

fn list_rows(ui: &mut egui::Ui, names: &[crate::look_roll::Entry], selected: Option<usize>) -> crate::look_roll::ListResult { crate::look_roll::list_ex(ui, names, selected) }
fn name_is_mono(name: &str) -> bool {
    let name = name.to_lowercase();
    ["mono", "schwarzweiß", "black and white", "tri-x", "t-max", "delta", "hp5", "fp4", "acros", "neopan", "apx", "scala", "fomapan", "kentmere", "pancro"].iter().any(|key| name.contains(key))
}
/// Display name of the film stock behind a choice (colour, code and ISO of the schematic cassette).
fn choice_stock_name(choice: &Choice) -> Option<&'static str> {
    match choice {
        Choice::Film(id) => develop::film::stock(id).map(|s| s.name.as_str()),
        Choice::Recipe(film, _) => develop::film::stock(&film.stock).map(|s| s.name.as_str()),
        _ => None,
    }
}
fn choice_is_mono(choice: &Choice) -> bool {
    match choice {
        Choice::SigmaMono => true,
        Choice::Film(id) => develop::film::stock(id).is_some_and(|s| s.monochrome),
        Choice::Recipe(film, _) => develop::film::stock(&film.stock).is_some_and(|s| s.monochrome),
        _ => false,
    }
}
fn tile_keys(ui: &mut egui::Ui, id: &str, result: &mut lr::ThumbGridResponse, count: usize) {
    for (i, _) in &result.cells {
        let focus = ui.scope_id().with((id, *i));
        if !ui.memory(|m| m.has_focus(focus)) { continue; }
        if ui.input(|inp| inp.key_pressed(egui::Key::Enter)) { result.clicked = Some(*i); }
        let target = if ui.input(|inp| inp.key_pressed(egui::Key::ArrowDown)) { Some((*i + 1).min(count.saturating_sub(1))) }
            else if ui.input(|inp| inp.key_pressed(egui::Key::ArrowUp)) { Some(i.saturating_sub(1)) } else { None };
        if let Some(target) = target {
            let target_id = ui.scope_id().with((id, target));
            ui.memory_mut(|m| m.request_focus(target_id));
        }
    }
}
/// Display names of a group of plain films, and the maker line each run of films stands under.
struct FilmLabels {
    names: Vec<crate::film_names::FilmName>,
    /// the maker where a run starts; all `None` when the group has one maker only
    starts: Vec<Option<&'static str>>,
}

/// The films of one maker side by side (in the order the makers first appear). `None`: not a group of films only.
fn film_labels(items: &mut Vec<&Entry>) -> Option<FilmLabels> {
    if items.is_empty() || !items.iter().all(|e| matches!(e.choice, Choice::Film(_))) {
        return None;
    }
    let names = crate::film_names::display_names(&items.iter().map(|e| e.name.as_str()).collect::<Vec<_>>());
    let mut makers: Vec<Option<&'static str>> = Vec::new();
    for n in &names {
        if !makers.contains(&n.maker) {
            makers.push(n.maker);
        }
    }
    let rank = |i: usize| makers.iter().position(|m| *m == names[i].maker).unwrap_or(0);
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| rank(a).cmp(&rank(b)).then_with(|| crate::film_names::natural_cmp(&names[a].short, &names[b].short)));
    let sorted_names: Vec<_> = order.iter().map(|&i| names[i].clone()).collect();
    *items = order.iter().map(|&i| items[i]).collect();
    let many = makers.len() > 1;
    let starts = (0..sorted_names.len())
        .map(|i| (many && (i == 0 || sorted_names[i - 1].maker != sorted_names[i].maker)).then(|| sorted_names[i].maker.unwrap_or("")))
        .collect();
    Some(FilmLabels { names: sorted_names, starts })
}

/// One group of the Look fach. The heads keep one rhythm (24 pt head + 5 pt spacing + 1 pt = 30 pt from head to head
/// while folded); an open group leaves a little air after its last row instead.
fn group_ui(
    ui: &mut egui::Ui,
    state: &mut State,
    view: LookView,
    g: &Group,
    current: &str,
    basis: &Settings,
    thumbs: &HashMap<String, TextureHandle>,
    favs: &HashSet<String>,
    requested: &mut Vec<String>,
    numbers: &dyn Fn(&str) -> Option<usize>,
) -> LookAction {
    let action = group_body(ui, state, view, g, current, basis, thumbs, favs, requested, numbers);
    let searching = !state.search.trim().is_empty();
    if searching || state.group_open(&g.name, !g.package) {
        ui.add_space(8.0);
    }
    action
}

fn group_body(
    ui: &mut egui::Ui,
    state: &mut State,
    view: LookView,
    g: &Group,
    current: &str,
    basis: &Settings,
    thumbs: &HashMap<String, TextureHandle>,
    favs: &HashSet<String>,
    requested: &mut Vec<String>,
    numbers: &dyn Fn(&str) -> Option<usize>,
) -> LookAction {
    let mut action = LookAction::default();
    let query = state.search.trim().to_lowercase();
    let items: Vec<_> = g
        .entries
        .iter()
        .filter(|e| {
            query.is_empty()
                || format!("{} {}", g.name, e.name)
                    .to_lowercase()
                    .contains(&query)
        })
        .collect();
    if items.is_empty() {
        return action;
    }
    ui.add_space(1.);
    // every group folds the same way; the packs start closed, the others open
    let was_open = state.group_open(&g.name, !g.package);
    let open = state.group_head(ui, &g.name, &g.name, items.len(), !g.package, items.iter().any(|e| e.available), true);
    action.state_dirty = query.is_empty() && open != was_open;
    if !open {
        return action;
    }
    // films: shortened names under a quiet line per maker (presentation only; the full name is the tooltip)
    let mut items = items;
    let labels = film_labels(&mut items);
    if !view.previews() {
        let names: Vec<_> = items
            .iter()
            .enumerate()
            .map(|(i, e)| match &labels {
                Some(l) => crate::look_roll::Entry {
                    name: &l.names[i].short,
                    film: choice_stock_name(&e.choice),
                    available: e.available,
                    mono: choice_is_mono(&e.choice),
                    format: None,
                    info: false,
                    tip: Some(&e.name),
                    mode: crate::look_roll::RowMode::Film,
                    heading: l.starts[i],
                },
                None => crate::look_roll::Entry { name: &e.name, film: choice_stock_name(&e.choice), available: e.available, mono: choice_is_mono(&e.choice) || name_is_mono(&e.name), format: None, info: false, tip: entry_tip(e), mode: crate::look_roll::RowMode::Cassette, heading: None },
            })
            .collect();
        let selected = items.iter().position(|e| e.key == current);
        let r = list_rows(ui, &names, selected);
        if let Some(i) = r.clicked {
            action.chosen = Some(items[i].choice.apply(basis));
            action.picked = Some((items[i].key.clone(), items[i].name.clone(), items[i].choice.clone()));
        }
        // the list shows no tiles, but the photo still previews the hovered look (like the tiles and the menu do)
        if let Some(i) = r.hovered.filter(|i| selected != Some(*i)) {
            action.hover = Some(items[i].choice.apply(basis));
        }
        return action;
    }
    let tile_names: Vec<String> = match &labels {
        Some(l) => l.names.iter().map(|n| n.with_maker()).collect(),
        None => items.iter().map(|e| e.name.clone()).collect(),
    };
    let list: Vec<_> = items
        .iter()
        .zip(&tile_names)
        .map(|(e, name)| (thumbs.get(&e.key).cloned(), name.as_str()))
        .collect();
    let stars: Vec<_> = items.iter().map(|e| favs.contains(&e.key)).collect();
    let availability: Vec<_> = items.iter().map(|e| e.available).collect();
    let selected = items.iter().position(|e| e.key == current);
    // the tiles of a group use the full width of the panel, flush with its head (film_groups.rs)
    let columns = if view == LookView::Small { compact_columns(ui.available_width()) } else if ui.available_width() < 280.0 { 2 } else { 3 };
    let mut grid = None;
    lr::fold_body(ui, 0.0, |ui| {
        let id = crate::trf!("profil-{a}", a = g.name);
        let mut result = lr::thumb_grid_fav_available(
            ui,
            &id,
            &list,
            selected,
            columns,
            &stars,
            items.iter().all(|e| e.key.starts_with("look:film:")),
            &availability,
        );
        tile_keys(ui, &id, &mut result, items.len());
        grid = Some(result);
    });
    let Some(r) = grid else { return action };
    requested.extend(
        r.visible
            .iter()
            .filter(|&&i| items[i].available)
            .map(|&i| items[i].key.clone()),
    );
    for (i, rect) in &r.rects {
        if let Some(n) = numbers(&items[*i].key) {
            crate::compare_view::pick_mark(ui.painter(), rect.min, n);
        }
    }
    // Tile tips hang on the whole tile (image and name), so they sit below the name instead of covering it.
    for (i, cell) in &r.cells {
        if is_linear_key(&items[*i].key) {
            let hover = ui.interact(*cell, ui.id().with(("linear-tip", &items[*i].key)), egui::Sense::hover());
            lr::hover_tip(ui, &hover, "Sensordaten ohne Kurve, Look, Schärfen, Entrauschen – flacher Ausgangspunkt");
        } else if let Some(tip) = entry_tip(items[*i]) {
            let hover = ui.interact(*cell, ui.id().with(("entry-tip", &items[*i].key)), egui::Sense::hover());
            lr::hover_tip(ui, &hover, tip);
        } else if view == LookView::Small {
            let hover = ui.interact(*cell, ui.id().with(("small-tip", &items[*i].key)), egui::Sense::hover());
            lr::hover_tip(ui, &hover, &items[*i].name);
        }
    }
    if let Some(i) = r.clicked {
        action.chosen = Some(items[i].choice.apply(basis));
        action.picked = Some((items[i].key.clone(), items[i].name.clone(), items[i].choice.clone()));
    }
    if let Some(i) = r.hovered {
        action.hover = Some(items[i].choice.apply(basis));
    }
    if let Some(i) = r.star {
        action.star_toggle = Some(items[i].key.clone());
    }
    if let Some(i) = r.hide {
        action.hide = items[i].key.strip_prefix("look:film:").map(str::to_string);
    }
    action
}
impl App {
    /// A row in "Edit": select a look without leaving the editing panel.
    pub(super) fn profile_row(&mut self, ui: &mut egui::Ui) {
        let Some(c) = &self.current else { return };
        let s = self.entries[c.index].settings.clone();
        // 1.7 (design): the name of the film or look alone, the row's label says what it is
        let name = if s.film.is_active() { film_card(&s).1 } else { look_card(&s, c.loaded.facts.as_ref(), &c.loaded.camera_mode).1 };
        // as high as the other controls of the tray; the whole row is the click area
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), lr::CONTROL_H), egui::Sense::click());
        let p = ui.painter();
        p.rect_filled(rect, lr::RADIUS_INNER, if resp.hovered() { lr::HOVER_FILL() } else { lr::WINDOW() });
        lr::paint_icon(p, egui::Rect::from_center_size(egui::pos2(rect.left() + 18.0, rect.center().y), egui::vec2(15.0, 15.0)), lr::Icon::Film, lr::TEXT_DIM());
        // mark "Kamera-Standard" when the photo's camera has own start values (camera_defaults.rs), tooltip with the values
        let default_entry = crate::camera_defaults::camera_of(&c.loaded).and_then(|k| crate::camera_defaults::find(&k));
        let mut name_right = rect.right() - 26.0;
        if let Some(e) = &default_entry {
            // compact mark: camera icon in a thin frame (the look name keeps its room)
            let mark = egui::Rect::from_center_size(egui::pos2(rect.right() - 40.0, rect.center().y), egui::vec2(20.0, 18.0));
            p.rect_stroke(mark, lr::RADIUS_INNER, egui::Stroke::new(1.0, lr::BTN2_FRAME()), egui::StrokeKind::Inside);
            lr::paint_icon(p, mark.shrink(3.0), lr::Icon::Camera, lr::TEXT_DIM());
            name_right = mark.left() - 6.0;
            let tip = ui.interact(mark, ui.scope_id().with("camera-default-mark"), egui::Sense::hover());
            lr::hover_tip(ui, &tip, &crate::camera_defaults::tooltip(e));
        }
        let p = ui.painter();
        // the name alone after the film symbol (no label "LOOK"); a long name ends in "…", one line
        let x = rect.left() + 33.0;
        let mut job = egui::text::LayoutJob::single_section(name.to_string(), egui::TextFormat { font_id: egui::TextStyle::Body.resolve(ui.style()), color: lr::TEXT_STRONG(), ..Default::default() });
        job.wrap = egui::text::TextWrapping { max_width: (name_right - x).max(0.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let g = p.layout_job(job);
        p.galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, lr::TEXT_STRONG());
        lr::hover_tip(ui, &resp, crate::tr("Look wählen"));
        lr::paint_icon(p, egui::Rect::from_center_size(egui::pos2(rect.right() - 14.0, rect.center().y), egui::vec2(11.0, 11.0)), lr::Icon::CaretDown, lr::TEXT_DIM());
        dropdown::show(self, ui, &resp);
        ui.add_space(8.0);
    }

    /// "Intensity" of the active film or look; greyed out (same place) when the rendering has none.
    pub(super) fn profile_amount_ui(&mut self, ui: &mut egui::Ui) {
        let Some(c) = &self.current else { return };
        let s = &mut self.entries[c.index].settings;
        let raw_look = c.loaded.facts.as_ref().is_some_and(|doc| doc.look_name(s).is_some());
        let foveon_look = c.loaded.facts.is_none() && crate::foveon_look::has_intensity(s);
        let adjustable = develop::profile::adjustable_names(s, &c.loaded.camera_mode) || raw_look || foveon_look;
        let mut v = if adjustable { s.profile_amount as f64 * 100. } else { 100. };
        let changed = lr::locked(ui, (!adjustable).then_some(crate::tr("Dieser Look hat keine Intensität")), |ui| lr::slider_hint(ui, "Intensität", &mut v, 0.0..=100.0, 100., 1., "Stärke der aktiven Wiedergabe"));
        if changed && adjustable {
            s.profile_amount = (v / 100.) as f32;
        }
    }
    /// Film looks (user and built-in, one grid) – a click puts the look's film on the photo,
    /// the other sliders stay. The search filters by look and film name.
    /// Returns: (clicked, hovered) – clicked as (key, name, choice), hovered as finished settings.
    fn film_looks_ui(&mut self, ui: &mut egui::Ui, s: &Settings) -> (Option<(String, String, Choice)>, Option<Settings>) {
        let view = look_view();
        if !develop::film::film_available() {
            return (None, None);
        }
        if view.previews() { self.update_recipe_previews(ui.ctx()); }
        let entries = if view.previews() { self.darkroom.recipes.images.entries.clone() } else { self.recipe_entries() };
        let query = self.profile_choice.search.trim().to_lowercase();
        let matches_filter = |e: &crate::recipe_grid::Entry| {
            query.is_empty() || format!("{} {}", e.name, e.film_name).to_lowercase().contains(&query)
        };
        let images = &self.darkroom.recipes.images;
        let shown: Vec<_> = entries.iter().filter(|e| matches_filter(e)).collect();
        if shown.is_empty() {
            return (None, None);
        }
        ui.add_space(1.);
        if !self.profile_choice.group_head(ui, "Filmlooks", "Filmlooks", shown.len(), true, true, true) {
            return (None, None);
        }
        // the recipe of each row as stored with a photo, and which row the photo's film came from while it differs from it
        let origin_of = |e: &crate::recipe_grid::Entry| crate::darkroom_recipes::origin_for(e.source, &self.presets, self.darkroom.recipes.bundled_loaded());
        let looks: Vec<_> = entries.iter().filter_map(|e| origin_of(e).map(|o| (o, e.film.clone()))).collect();
        let changed = crate::darkroom_layout::changed_of(&s.film, s.look_origin.as_ref(), &looks);
        let is_changed = |e: &crate::recipe_grid::Entry| changed.is_some() && origin_of(e) == changed;
        let selected = shown.iter().position(|e| s.film.is_active() && s.film == e.film).or_else(|| shown.iter().position(|e| is_changed(e)));
        let shown_names: Vec<String> = shown.iter().map(|e| if is_changed(e) { format!("{} · {}", e.name, crate::tr("geändert")) } else { e.name.clone() }).collect();
        if !view.previews() {
            let names: Vec<_> = shown.iter().zip(&shown_names).map(|(e, n)| { let stock = develop::film::stock(&e.film.stock); crate::look_roll::Entry { name: n, film: stock.map(|s| s.name.as_str()), available: true, mono: stock.is_some_and(|s| s.monochrome), format: None, info: false, tip: None, mode: crate::look_roll::RowMode::Cassette, heading: None } }).collect();
            let r = list_rows(ui, &names, selected);
            let clicked = r.clicked.map(|i| shown[i]).map(|e| (recipe_key(e.source), e.name.clone(), Choice::Recipe(e.film.clone(), origin_of(e))));
            let hover = r.hovered.filter(|i| selected != Some(*i)).map(|i| {
                let mut t = s.clone();
                t.film = shown[i].film.clone();
                t
            });
            ui.add_space(8.0);
            return (clicked, hover);
        }
        let subs: Vec<String> = shown.iter().map(|e| if is_changed(e) { crate::tr("geändert").to_string() } else { crate::recipe_grid::sub_line(e) }).collect();
        let tiles: Vec<_> = shown
            .iter()
            .zip(&subs)
            .map(|(e, sub)| lr::Tile { tex: images.texture(e), name: &e.name, sub, star: None, available: true })
            .collect();
        let columns = if view == LookView::Small { compact_columns(ui.available_width()) } else if ui.available_width() < 280.0 { 2 } else { 3 };
        let mut r = lr::tile_grid(ui, "film-looks", &tiles, selected, columns, false);
        tile_keys(ui, "film-looks", &mut r, shown.len());
        for (i, rect) in &r.rects {
            if let Some(n) = self.look_compare.number(&recipe_key(shown[*i].source)) {
                crate::compare_view::pick_mark(ui.painter(), rect.min, n);
            }
        }
        if view == LookView::Small {
            for (i, cell) in &r.cells {
                let hover = ui.interact(*cell, ui.id().with(("recipe-small-tip", i)), egui::Sense::hover());
                lr::hover_tip(ui, &hover, &shown[*i].name);
            }
        }
        let clicked = r.clicked.map(|i| shown[i]).map(|e| (recipe_key(e.source), e.name.clone(), Choice::Recipe(e.film.clone(), origin_of(e))));
        let hover = r.hovered.map(|i| {
            let mut t = s.clone();
            t.film = shown[i].film.clone();
            t
        });
        ui.add_space(8.0);
        (clicked, hover)
    }
    /// Actions specific to the look panel, independent of the development settings menu.
    pub(crate) fn look_head_buttons(&mut self, ui: &mut egui::Ui, enabled: bool) {
        let Some(index) = self.current.as_ref().map(|c| c.index) else { return };
        let more = lr::ghost_icon_button(ui, lr::Icon::DotsThreeVertical, lr::ICON_BUTTON, 15.0, false, enabled);
        lr::hover_tip(ui, &more, crate::tr("Weitere Aktionen"));
        let reset = lr::ghost_icon_button(ui, lr::Icon::RotCcw, lr::ICON_BUTTON, 15.0, false, enabled);
        lr::hover_tip(ui, &reset, crate::tr("Look zurücksetzen"));
        let lut = self.look_lut_available();
        let mut save_lut = false;
        let mut darkroom = false;
        egui::Popup::menu(&more).align(egui::RectAlign::BOTTOM_END).show(|ui| {
            ui.menu_button(crate::tr("Darstellung"), |ui| {
                for view in LookView::ALL {
                    let response = ui.selectable_label(look_view() == view, crate::tr(view.label()));
                    if view == LookView::List {
                        lr::hover_tip(ui, &response, crate::tr("Ohne Vorschau: spart Rechenzeit"));
                    }
                    if response.clicked() { set_look_view(view); ui.close(); }
                }
            });
            save_lut = lr::menu_item_icon_why(ui, lr::Icon::Export, crate::tr("Gewählten Look als 3D-LUT (.cube) speichern"), lut.is_ok(), lut.err().map(crate::tr).unwrap_or(""));
            if !crate::browser::desktop_only(crate::menu::Cmd::Darkroom) {
                darkroom = lr::menu_item_icon(ui, lr::Icon::Film, crate::tr("Im Filmlabor bearbeiten"), true);
            }
        });
        if enabled && reset.clicked() {
            let s = &mut self.entries[index].settings;
            s.film.active = false;
            s.raw.look.clear();
            s.raw.camera_profile = None;
            s.color_mode = None;
            s.variant = develop::RenderVariant::Standard;
            develop::process::set_monochrome(s, false);
            s.profile_amount = Settings::default().profile_amount;
            crate::history::hint(index, crate::history::Hint::film(crate::tr("Look zurücksetzen"), true));
        }
        if enabled && save_lut { self.film_look_lut_open(); }
        if enabled && darkroom { self.enter_darkroom(); }
    }
    pub(super) fn profile_browser_ui(&mut self, ui: &mut egui::Ui) {
        let Some(c) = &self.current else {
            self.profile_browser = false;
            return;
        };
        let index = c.index;
        let camera_mode = c.loaded.camera_mode.clone();
        let modes: Vec<String> = c.loaded.cal.modes.clone();
        let classic = c.loaded.cal.is_classic();
        let facts = c.loaded.facts.clone();
        let s = self.entries[index].settings.clone();
        ui.add_space(4.);
        let mut state_changed = false;
        let view = look_view();
        let thumbs = if view.previews() { self.profile_thumbs(ui, &[]) } else { HashMap::new() };
        let film_an = s.film.is_active();
        let presentation = if film_an {
            film_card(&s)
        } else {
            look_card(&s, facts.as_ref(), &camera_mode)
        };
        let mut look_settings = s.clone();
        look_settings.film.active = false;
        let look_ready = facts.is_none() || rawdev::film_profiles::missing(&look_settings).is_none();
        let note = (!film_an && !look_ready).then(|| crate::tr("Nicht verfügbar"));
        self.look_compare.panel_frame = ui.ctx().cumulative_frame_nr();
        // the section LOOK: the chosen look, its strength, the search and the groups of looks; below it the section
        // VORGABEN (`look_presets.rs`) and the calibration, all cards of the column of the fach
        crate::sections::Section::local("look-look", "Look").card().show(ui, |ui| {
            look_header(ui, &presentation, note, &thumbs);
            film_only_in_app_note(ui, &s);
            // fixed grid: head, 8, strength, 12, hairline, 8, search, 18, the first category; the "?" of
            // the tool sits in its head (tool_rail.rs, R4)
            let spacing = ui.spacing().item_spacing.y;
            ui.add_space((8. - spacing).max(0.));
            self.profile_amount_ui(ui);
            let w = ui.available_width();
            // the comparison button sits at the right end of the search row, so it never squeezes name or subline
            let (row_left, row_top) = (ui.cursor().left(), ui.cursor().top());
            lr::search_field_h(ui, &mut self.profile_choice.search, "film-look", crate::tr("Suchen"), w - lr::DRAWN_ICON_BUTTON.x - 4., lr::DRAWN_ICON_BUTTON.y);
            let compare_rect = egui::Rect::from_min_size(egui::pos2(row_left + w - lr::DRAWN_ICON_BUTTON.x, row_top), lr::DRAWN_ICON_BUTTON);
            let compare_clicked = lr::drawn_icon_button_at(ui, compare_rect, "film-look-compare", lr::DrawnIcon::TwoFields, self.look_compare.on, crate::tr("Vergleichen"));
            // the group head (film_groups::head) brings no air of its own above its band, and a negative space does not
            // pull it closer: the air is set exactly, 6 pt plus the one item spacing below the search row (measured:
            // about 18 pt from the field to the head text, 8 pt before)
            let keep = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
            ui.add_space(6.);
            ui.spacing_mut().item_spacing.y = keep;
            if compare_clicked {
                if self.look_compare.on {
                    engine::log("look comparison: switched off");
                    self.end_look_compare();
                } else {
                    self.start_look_compare();
                }
            }
            // ⌘-click on a tile: into the comparison even without the switch
            let cmd = ui.input(|i| i.modifiers.command);
            let picking = self.look_compare.on || cmd;
            let mut picked: Option<(String, String, Choice)> = None;

            let mut requested = Vec::new();
            if !presentation.0.is_empty() && (film_an || look_ready) {
                requested.push(presentation.0.clone());
            }
            crate::darkroom::film_data_missing_hint(ui);
            // Order: camera or Sigma, film looks (grid), plain films (collapsed), look packs
            let mut groups = look_groups_for(&s, facts.as_ref(), &camera_mode, &modes, classic);
            // camera group and camera profiles (DCP) come before the films
            let after_camera = groups.iter().take_while(|g| !g.package).count();
            for (n, g) in film_groups().into_iter().enumerate() {
                groups.insert(after_camera + n, g);
            }
            let mut apply = None;
            let first_film_group = after_camera;
            let favs = self.favorites.clone();
            let favorites: Vec<_> = groups
                .iter()
                .flat_map(|g| g.entries.iter())
                .filter(|e| favs.contains(&e.key))
                .cloned()
                .collect();
            let mut first_film_group = first_film_group;
            if !favorites.is_empty() {
                first_film_group += 1;
                groups.insert(
                    0,
                    Group {
                        name: "Favoriten".into(),
                        entries: favorites,
                        package: false,
                    },
                );
            }
            let current = presentation.0.clone();
            let (mut hovered, mut star) = (None, None);
            for (gi, g) in groups.iter().enumerate() {
                if gi == first_film_group {
                    let (look_clicked, look_hovered) = self.film_looks_ui(ui, &s);
                    if let Some((key, name, choice)) = look_clicked {
                        apply = Some(choice.apply(&s));
                        picked = Some((key, name, choice));
                    }
                    if look_hovered.is_some() {
                        hovered = look_hovered;
                    }
                }
                let picks = &self.look_compare;
                let numbers = |k: &str| picks.number(k);
                let action = group_ui(
                    ui,
                    &mut self.profile_choice,
                    view,
                    g,
                    &current,
                    &s,
                    &thumbs,
                    &favs,
                    &mut requested,
                    &numbers,
                );
                if let Some(t) = action.chosen {
                    apply = Some(t);
                }
                if action.picked.is_some() {
                    picked = action.picked;
                }
                if let Some(t) = action.hover {
                    hovered = Some(t);
                }
                if let Some(k) = action.star_toggle {
                    star = Some(k);
                }
                if let Some(id) = action.hide {
                    film_profiles_ui::hide(ui.ctx(), id);
                }
                state_changed |= action.state_dirty;
            }
            if groups.iter().all(|g| {
                !g.entries.iter().any(|e| {
                    self.profile_choice.search.trim().is_empty()
                        || format!("{} {}", g.name, e.name)
                            .to_lowercase()
                            .contains(&self.profile_choice.search.trim().to_lowercase())
                })
            }) {
                ui.label(crate::tr("Keine Treffer"));
            }
            // own looks (.cube, look profiles) only apply to RAW photos: a visible way in besides dropping them on the
            // window; the chosen files go through the same question and result as a drop (look_drop.rs)
            // the learned look of this camera and style (its own block), then the footer with the two ways out of the list
            if !film_an {
                crate::learn_look_ui::panel_section(ui, facts.as_ref());
            }
            let camera_looks = !film_an && crate::learn_look_ui::available(facts.as_ref());
            let (add_clicked, camera_clicked) = look_footer(ui, facts.is_some(), camera_looks);
            if add_clicked {
                film_profiles_ui::add_look_files(ui.ctx());
            }
            if camera_clicked {
                crate::camera_looks_ui::open(self.lib.learn_candidates(), facts.as_ref().and_then(|d| d.learn_key.clone()));
            }
            if view.previews() { self.profile_thumbs(ui, &requested); }
            if state_changed {
                self.profile_choice.save();
            }
            match (picking, picked) {
                (true, Some((key, name, choice))) => {
                    engine::log(&format!("look comparison: tile {key} picked/removed"));
                    self.toggle_compare_pick(crate::compare_view::Pick { key, name, choice });
                }
                (_, picked) => {
                    if let Some(mut t) = apply {
                        if let Some((_, name, choice)) = &picked {
                            crate::history::hint(index, crate::history::Hint::film(name, !matches!(choice, Choice::Film(_) | Choice::Recipe(..))));
                            self.note_recent_look(name, choice);
                        }
                        rawdev::film_profiles::remember_reference(&mut t);
                        self.entries[index].settings = t;
                    }
                }
            }
            if !self.look_compare.test_done {
                self.look_compare.test_done = true;
                if let Some(keys) = engine::env::var("GRAINEO_LOOK_COMPARE").ok().filter(|_| view.previews() && engine::env::var_os("GRAINEO_DATA_DIR").is_some()) {
                    // test hook: keys of the tiles (as in GRAINEO_HOVER_TEST), comma separated
                    for k in keys.split(',').map(str::trim) {
                        if let Some(e) = groups.iter().flat_map(|g| g.entries.iter()).find(|e| e.key == k) {
                            self.toggle_compare_pick(crate::compare_view::Pick { key: e.key.clone(), name: e.name.clone(), choice: e.choice.clone() });
                        } else if let Some(e) = self.darkroom.recipes.images.entries.iter().find(|e| recipe_key(e.source) == k || e.name == k) {
                            let pick = crate::compare_view::Pick { key: recipe_key(e.source), name: e.name.clone(), choice: Choice::Recipe(e.film.clone(), crate::darkroom_recipes::origin_for(e.source, &self.presets, self.darkroom.recipes.bundled_loaded())) };
                            self.toggle_compare_pick(pick);
                        }
                    }
                }
                // test hook: GRAINEO_LOOK_APPLY=<tile key or film look name> puts this look on the photo
                if let Some(k) = engine::env::var("GRAINEO_LOOK_APPLY").ok().filter(|_| engine::env::var_os("GRAINEO_DATA_DIR").is_some()) {
                    // `sigma-mono` also on a photo in colour (where the tile is not offered): sets it to black and white
                    let mono = (k == SIGMA_MONO_KEY && facts.is_none()).then_some(Choice::SigmaMono);
                    let choice = mono.or_else(|| groups.iter().flat_map(|g| g.entries.iter()).find(|e| e.key == k).map(|e| e.choice.clone())).or_else(|| {
                        self.darkroom.recipes.images.entries.iter().find(|e| recipe_key(e.source) == k || e.name == k).map(|e| Choice::Recipe(e.film.clone(), crate::darkroom_recipes::origin_for(e.source, &self.presets, self.darkroom.recipes.bundled_loaded())))
                    });
                    if let Some(c) = choice {
                        self.entries[index].settings = c.apply(&s);
                    }
                }
            }
            // test hook: GRAINEO_LOOK_LUT=1 opens the dialog "Look als LUT speichern" (after GRAINEO_LOOK_APPLY)
            if !self.darkroom.lut.hook_done && engine::env::var_os("GRAINEO_LOOK_LUT").is_some() && engine::env::var_os("GRAINEO_DATA_DIR").is_some() && self.look_compare.test_done {
                self.darkroom.lut.hook_done = true;
                self.film_look_lut_open();
            }
            // during the look comparison hovering shows nothing in the image (the fields are the preview)
            if self.look_compare.on {
                hovered = None;
            }
            if let Some(k) = star {
                if !self.favorites.remove(&k) {
                    self.favorites.insert(k);
                }
                if let Err(e) = save_favorites(&self.favorites) {
                    self.status = e;
                }
            }
            if let Some(h) = hover_test(&groups, &s) {
                hovered = h;
            }
            // never a hover preview from a fast preview too rough to be shown
            let hovered = hovered.filter(|h| !self.derived_waits(h));
            match hovered {
                Some(h) => {
                    self.film_hover_left = None;
                    // the pointer must rest on a row for a moment before it is rendered: a fast sweep renders nothing
                    let id = egui::Id::new("film-look-hover-pending");
                    let now = ui.input(|i| i.time);
                    let pending: Option<(Settings, f64)> = ui.ctx().data(|d| d.get_temp(id));
                    let since = match pending { Some((p, t)) if p == h => t, _ => now };
                    ui.ctx().data_mut(|d| d.insert_temp(id, (h.clone(), since)));
                    if now - since < HOVER_DWELL {
                        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(HOVER_DWELL - (now - since) + 0.01));
                    } else {
                        self.show_hover(h);
                        self.film_hover = true;
                    }
                }
                None => {
                    ui.ctx().data_mut(|d| d.remove::<(Settings, f64)>(egui::Id::new("film-look-hover-pending")));
                    // Back to the current state only after a short pause: moving quickly from tile to tile (through the gap
                    // between them) keeps the last preview until the next one is rendered, without a flash of the current state.
                    if self.film_hover && !dropdown::is_open(ui.ctx()) {
                        let now = ui.input(|i| i.time);
                        let left = *self.film_hover_left.get_or_insert(now);
                        if now - left >= HOVER_LINGER {
                            self.end_hover();
                            self.film_hover_left = None;
                        } else {
                            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(HOVER_LINGER - (now - left) + 0.01));
                        }
                    }
                }
            }
        });
        self.look_presets_section(ui);
        // 1.7: the calibration of other cameras (primaries of the profile), collapsed; 1.8: with the colour chart
        // correction, for every photo
        if crate::raw_app::calibration(ui, &mut self.entries[index].settings, facts.is_some()) {
            self.open_chart_dialog(ui.ctx());
        }
    }
}

/// The footer of the look list: the two buttons that lead out of it, in one calm row below the groups. Side by side at the
/// same width when both captions fit, else one below the other at the full width; 14 pt of air above, 4 below.
/// Returns (add looks clicked, camera looks clicked).
fn look_footer(ui: &mut egui::Ui, add_looks: bool, camera_looks: bool) -> (bool, bool) {
    if !add_looks && !camera_looks {
        return (false, false);
    }
    let mut labels: Vec<&str> = Vec::new();
    if add_looks {
        labels.push("Looks hinzufügen …");
    }
    if camera_looks {
        labels.push("Kamera-Looks …");
    }
    ui.add_space(14.0);
    let responses = lr::secondary_button_row(ui, &labels);
    let mut it = responses.into_iter();
    let mut clicked = (false, false);
    if add_looks {
        if let Some(r) = it.next() {
            lr::hover_tip(ui, &r, crate::tr("3D-LUTs (.cube) oder Look-Profile (.xmp) wählen; ziehen aufs Fenster geht auch"));
            clicked.0 = r.clicked();
        }
    }
    if camera_looks {
        if let Some(r) = it.next() {
            lr::hover_tip(ui, &r, crate::tr("Looks der Kameras der Bibliothek: Übersicht, Vergleich mit dem Kamera-JPEG, Lernen aus RAW und Kamera-JPEG der eigenen Fotos, Fassungen und Teilen"));
            clicked.1 = r.clicked();
        }
    }
    ui.add_space(4.0);
    clicked
}

/// One line under the look header when the photo carries a film look that this build cannot show (the browser):
/// the photo is shown without film, the stored look stays in its data ([`develop::film::film_available`]).
fn film_only_in_app_note(ui: &mut egui::Ui, s: &Settings) {
    if s.film.stored_but_unavailable() {
        ui.add_space(4.);
        ui.label(egui::RichText::new(crate::tr("Film nur in der App")).small().color(lr::TEXT_DIM()));
    }
}

/// Seconds the hover preview stays after the pointer left the tiles.
const HOVER_LINGER: f64 = 0.22;

/// Seconds the pointer must rest on a look before its preview is rendered.
const HOVER_DWELL: f64 = 0.15;

/// Key of a film look tile (for the comparison marks).
fn recipe_key(q: crate::darkroom_recipes::Source) -> String {
    format!("recipe:{q:?}")
}

/// Test hook `GRAINEO_HOVER_TEST="kodak_portra_400@6,-@6.1,ilford_hp5_plus@6.15,-@7"` (only with `GRAINEO_DATA_DIR`):
/// pretends that the tile with this key is hovered from the given second on (`-`: pointer between or outside the
/// tiles), for measuring fast hover sequences without mouse control. `None`: the hook does not decide.
fn hover_test(groups: &[Group], s: &Settings) -> Option<Option<Settings>> {
    static START: std::sync::OnceLock<sysdirs::clock::Instant> = std::sync::OnceLock::new();
    engine::env::var_os("GRAINEO_DATA_DIR")?;
    let spec = engine::env::var("GRAINEO_HOVER_TEST").ok()?;
    let t = START.get_or_init(sysdirs::clock::Instant::now).elapsed().as_secs_f64();
    let key = spec
        .split(',')
        .filter_map(|p| p.split_once('@'))
        .filter_map(|(k, at)| Some((k.trim(), at.trim().parse::<f64>().ok()?)))
        .filter(|(_, at)| *at <= t)
        .last()?
        .0;
    Some(groups.iter().flat_map(|g| g.entries.iter()).find(|e| e.key == key).map(|e| e.choice.apply(s)))
}

#[cfg(test)]
#[path = "film_look_tests.rs"]
mod tests;
