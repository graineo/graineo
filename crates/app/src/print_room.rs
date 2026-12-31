//! The area Print (rail point after Darkroom); left the rail of
//! the area and the fach DRUCKEN (tabs Layout, Bild, Ausgabe, `print_panels.rs`, `print_host.rs`); in the middle the
//! page preview ("Seite 1 von N", from the library's previews, laid out exactly as printed, with the soft proof of
//! `print_proof.rs`); right, with two pages or more, the page overview (`print_pages.rs`); below, across the whole
//! width, the filmstrip of the library's current view ([`strip`]): the photos printed are the library's selection in
//! view order, and photos dragged onto a cell stay fixed there. Printing renders the pages in full quality in the
//! background ([`crate::print_job`]) and hands the PDF to the system's print dialog ([`crate::print_dialog`]) or
//! writes it to a file.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{mpsc, Arc};

use eframe::egui;
use egui::{Color32, Pos2, Rect, Vec2};
use print::layout::{caption_with, Align, Layout, Note, PhotoFields, PhotoSpec, RectMm, MM_PER_PT};
use print::template::{self as tpl, Background, InfoMode, Ink, Margins, Media, Orientation, Output, PageSpace, Paper, SharpenAmount, Template};

use crate::{lr, App};

#[path = "print_strip.rs"]
mod strip;
#[path = "print_panels.rs"]
mod panels;
#[path = "print_proof.rs"]
mod proof;
#[path = "print_size_ui.rs"]
mod size_ui;
#[path = "print_host.rs"]
mod host;
#[path = "print_pages.rs"]
mod pages;

/// The sheet in the preview: real paper, the same in every theme (content like the photos, not a surface of the app).
const PAPER_WHITE: Color32 = Color32::from_gray(0xf4);
const PAPER_BLACK: Color32 = Color32::from_gray(0x08);

/// Key of the last settings in `settings.json`.
const LAST_KEY: &str = "printLast";

/// A photo dragged onto a cell: from the filmstrip (`from` = `None`) or from another cell of the page.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CellDrag {
    image: i64,
    from: Option<usize>,
}

/// A photo of the print (one of the selected photos of the view).
#[derive(Clone)]
struct RoomPhoto {
    /// position in the view (= index of `App::entries`)
    pos: usize,
    image: i64,
    file: i64,
    name: String,
    fields: PhotoFields,
    /// heading of the chapter that begins with this photo
    chapter: Option<String>,
}

/// The layout last computed and what it was computed from: recomputed only when one of these changes, so neither a
/// large selection nor the settings panel costs anything per frame.
struct LayoutCache {
    photos_gen: u64,
    t: Template,
    unprintable: Option<Margins>,
    info: String,
    offsets_gen: u64,
    /// print photos laid out with a stand-in shape (no thumbnail yet): (index, file); a thumbnail arriving lays out again
    missing: Vec<(usize, i64)>,
    layout: Arc<Layout>,
}

#[derive(Default)]
pub(crate) struct PrintRoom {
    pub open: bool,
    pub t: Template,
    /// name of the template last chosen (built-in key or the user's name)
    chosen: Option<String>,
    user: Vec<(PathBuf, Template)>,
    /// the print list: the selected, printable photos of the view in view order (derived from `sel`)
    photos: Vec<RoomPhoto>,
    page: usize,
    /// unprintable edges and printer of the last page setup
    unprintable: Option<Margins>,
    printer: Option<String>,
    running: Option<crate::print_job::Running>,
    message: String,
    message_is_error: bool,
    /// the tab of the fach DRUCKEN
    tab: panels::PrintTab,
    /// the left fach is closed (F7, the rail's arrow)
    pub(crate) left_closed: bool,
    /// where the left fach was drawn last frame (its width grip)
    left_rect: Option<Rect>,
    /// the page overview on the right (print_pages.rs)
    pages: pages::PagesState,
    /// test hook `GRAINEO_PRINT_MENU=template`: open the template menu once
    test_menu: Option<String>,
    /// name typed for "Als Vorlage sichern"
    naming: Option<String>,
    /// an own template (its file) being renamed, and the name typed
    renaming: Option<(PathBuf, String)>,
    /// a template of this name (or file name) exists: waiting for "replace?"
    replacing: Option<String>,
    /// shift of the visible part per photo (fill), only while the room is open
    offsets: HashMap<i64, [f64; 2]>,
    offsets_gen: u64,
    /// darkroom: film of the contact print for all photos
    film: Option<develop::film::FilmSettings>,
    /// layout last computed
    cache: Option<LayoutCache>,
    /// the sheet orientation was switched by hand in this room: a template chosen later keeps it, no suggestion
    orientation_manual: bool,
    /// suggest the sheet orientation from the photos with the next layout (once: on opening, on choosing a template)
    suggest_orientation: bool,
    /// width / height of the first print photo at the last layout (orientation of a print size chosen)
    first_aspect: Option<f64>,
    /// running file output: chosen file
    pending_output: Option<Output>,
    /// image ids of the view in view order (the strip's positions), rebuilt when the view changes
    order: Vec<i64>,
    /// list state `order` was built from
    list_version: u64,
    /// the library's selection while the room is open ([`strip`]); every change is written back to the library
    sel: strip::Selection,
    /// counts changes of `sel`
    sel_gen: u64,
    /// (list state, `sel_gen`) the print list was built for
    photos_key: Option<(u64, u64, Vec<tpl::CellPhoto>, bool)>,
    photos_gen: u64,
    /// the strip shows all photos of the view (else only the selected ones)
    show_all: bool,
    /// where the strip scrolls to (next frame) and the offset it eases towards
    follow: Option<strip::Follow>,
    strip_goal: Option<f32>,
    /// the preview goes to the page of the main photo (after the next layout)
    jump: bool,
    strip_scroll: f32,
    strip_area: Option<egui::Id>,
    cells: Option<strip::Cells>,
    /// thumbnails the strip and the preview want this frame (asked for once, after drawing)
    wanted: Vec<i64>,
    /// titles of the print photos (read in the background, only when a caption shows them)
    titles: HashMap<i64, String>,
    titles_asked: HashSet<i64>,
    titles_rx: Option<mpsc::Receiver<Vec<(i64, String)>>>,
    /// printer profiles and the soft proof (print_proof.rs)
    proof: proof::SoftProof,
    /// the page at 1:1 (one print pixel per screen pixel) and how far it is shifted from the middle (points)
    zoom: bool,
    /// at 1:1: two screen pixels per print pixel (2:1)
    zoom2: bool,
    pan: Vec2,
    /// pinch gesture summed until it zooms one step
    pinch: f32,
}

impl PrintRoom {
    /// Width / height of the main print photo (the first one), once laid out.
    pub(crate) fn main_aspect(&self) -> Option<f64> {
        self.first_aspect
    }

    /// Is a job running?
    pub fn busy(&self) -> bool {
        self.running.is_some()
    }

    /// The layout last computed.
    pub fn shown(&self) -> Option<&Layout> {
        self.cache.as_ref().map(|c| c.layout.as_ref())
    }

    pub fn set_page(&mut self, page: usize) {
        self.page = page;
    }
}

/// Exposure as "1/250 s · f/5,6 · ISO 100".
fn exposure(r: &library::db::Row) -> String {
    let mut v = Vec::new();
    if let Some(t) = r.time.filter(|t| *t > 0.0) {
        v.push(if t < 0.5 { format!("1/{} s", (1.0 / t).round()) } else { format!("{} s", (t * 10.0).round() / 10.0) });
    }
    if let Some(a) = r.aperture.filter(|a| *a > 0.0) {
        v.push(format!("f/{}", (a * 10.0).round() / 10.0));
    }
    if let Some(i) = r.iso.filter(|i| *i > 0) {
        v.push(format!("ISO {i}"));
    }
    if let Some(f) = r.focal.filter(|f| *f > 0.0) {
        v.push(format!("{} mm", f.round()));
    }
    v.join(" · ")
}

fn ink_color(i: Ink) -> Color32 {
    match i {
        Ink::Black => Color32::BLACK,
        Ink::White => crate::lr::TEXT_STRONG(),
        Ink::Gray => crate::lr::gray(128),
    }
}

/// Short display of a length ("12,7 × 17,8 cm").
fn size_text(w: f64, h: f64) -> String {
    format!("{} × {} cm", fmt1(w / 10.0), fmt1(h / 10.0))
}

fn fmt1(v: f64) -> String {
    crate::menu::i18n::format::decimal(crate::menu::i18n::language(), v, 1)
}

/// Text field for a length in mm.
fn mm_field(ui: &mut egui::Ui, value: &mut f64, range: std::ops::RangeInclusive<f64>) -> bool {
    lr::text_field_sized(ui, [70.0, lr::CONTROL_H], lr::localized(egui::DragValue::new(value).range(range).clamp_existing_to_range(false).speed(0.5).min_decimals(1).max_decimals(1).suffix(" mm"))).changed()
}

/// Row: name on the left, control on the right (below the name when the fach is too narrow for both).
fn row<R: Default>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let mut out = R::default();
    lr::split_row_auto(
        ui,
        lr::CONTROL_H,
        |ui| {
            ui.add(egui::Label::new(egui::RichText::new(label).color(lr::SLIDER_NAME())).wrap());
        },
        |ui| out = add(ui),
    );
    out
}

fn switch_row(ui: &mut egui::Ui, label: &str, on: &mut bool, tip: &str) -> bool {
    let before = *on;
    let mut name = None;
    lr::split_row_auto(
        ui,
        lr::CONTROL_H,
        |ui| name = Some(ui.add(egui::Label::new(egui::RichText::new(label).color(lr::SLIDER_NAME())).wrap())),
        |ui| {
            lr::switch(ui, on);
        },
    );
    if let Some(name) = name {
        lr::hover_tip(ui, &name, tip);
    }
    before != *on
}

impl App {
    /// Enter the module Print. The photos to print are the library's selection (nothing selected: the active photo; in
    /// the single views the photo shown and the photos selected in the filmstrip); the strip shows all photos of the
    /// view with the selection about in the middle. Neither a selection nor an active photo: an empty print with a
    /// hint. `film`: darkroom film for all photos (contact print, its photos as the darkroom chose them), `template`:
    /// name of a built-in template to start with. Cheap at any size of the view: no photo is read here, the strip
    /// draws only its visible cells.
    pub(crate) fn open_print_room(&mut self, film: Option<develop::film::FilmSettings>, template: Option<&str>) {
        // the browser has no printer (and no print dialog): one refusal for every way in (module bar, ⌘P, contact sheet)
        if let Some(why) = crate::browser::refusal(crate::menu::Cmd::Print) {
            self.status = why;
            return;
        }
        // crop, picker, measuring field and the photo modes belong to Develop
        self.end_photo_modes();
        // the strip is the view the room was opened from: the grid's list (rebuilt only if it changed)
        self.sync_source(false);
        let indices = self.selection();
        let active = if self.in_grid() { self.lib.active_image() } else { self.loading.or(self.current.as_ref().map(|c| c.index)).or(self.not_developable).and_then(|i| self.entries.get(i)).map(|e| e.image) };
        let chosen: Vec<i64> = indices.into_iter().filter_map(|i| self.entries.get(i)).map(|e| e.image).collect();
        let room = &mut self.print_room;
        room.user = tpl::load_all(&library::data_dir()).0;
        let last = library::settings::value(LAST_KEY);
        let last = (!last.is_null()).then(|| serde_json::to_string(&last).ok().and_then(|s| Template::from_json(&s).ok())).flatten();
        match template.and_then(|n| tpl::builtin().into_iter().find(|t| t.name == n)) {
            Some(t) => {
                room.chosen = Some(t.name.clone());
                room.t = t;
            }
            None => {
                room.chosen = None;
                room.t = last.unwrap_or_default();
                // fixings to photos belong to one session of the room, not to the layout kept for the next time
                room.t.cells.retain(|c| c.image.is_none());
            }
        }
        // a tray that works on the one open photo (Look) cannot stay chosen when none is open (Print from the grid):
        // it would stand empty ("Kein Foto gewählt" / "Wird geladen …") beside a rail that marks it; the home fach
        // DRUCKEN opens instead
        let has_photo = self.current.is_some();
        self.placement.view_mut(crate::tool_placement::View::Print).drop_photo_only_tray(has_photo);
        let room = &mut self.print_room;
        room.orientation_manual = false;
        room.suggest_orientation = true;
        room.show_all = library::settings::value(strip::SHOW_ALL_KEY).as_bool().unwrap_or(true);
        room.order = self.entries.iter().map(|e| e.image).collect();
        room.list_version = self.source_version;
        room.sel = strip::Selection::of_library(&chosen, active);
        // a contact sheet: several selected → the selection, else the view from the active photo on (also from the
        // darkroom's "Kontaktbogen …")
        if room.t.is_contact_sheet() {
            room.show_all = strip::sheet_uses_view(room.sel.selected.len());
        }
        room.photos.clear();
        room.photos_key = None;
        room.cache = None;
        room.cells = None;
        room.page = 0;
        room.offsets.clear();
        room.strip_scroll = 0.0;
        room.strip_goal = None;
        room.titles.clear();
        room.titles_asked.clear();
        room.titles_rx = None;
        room.film = film;
        room.naming = None;
        room.replacing = None;
        if !room.busy() {
            room.message.clear();
        }
        room.open = true;
        self.print_mark_changed(Some(strip::Follow::Center { instant: true }));
    }

    /// Can the photo at entry `i` go into the print (present, a photo that can be developed)?
    fn printable_entry(&self, i: usize) -> bool {
        self.entries.get(i).is_some_and(|e| crate::developable_state(e.state) && engine::image_kind::of(&e.path).editable())
    }

    /// The print photo for entry `i` (caption fields from the library row, the title once it is read).
    fn room_photo(&self, i: usize) -> RoomPhoto {
        let e = &self.entries[i];
        let filename = e.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| e.name.clone());
        let mut fields = PhotoFields { filename, ..Default::default() };
        if let Some(r) = self.lib.row_of_image(e.image) {
            fields.date = r.capture.as_deref().map(|c| c.split('T').next().unwrap_or(c).to_string()).unwrap_or_default();
            fields.camera = r.camera.clone().unwrap_or_default();
            fields.exposure = exposure(r);
            fields.aperture = r.aperture.filter(|a| *a > 0.0).map(|a| format!("f/{}", fmt1(a))).unwrap_or_default();
            fields.shutter = r.time.filter(|t| *t > 0.0).map(|t| if t < 0.5 { format!("1/{} s", (1.0 / t).round()) } else { format!("{} s", fmt1(t)) }).unwrap_or_default();
            fields.iso = r.iso.filter(|i| *i > 0).map(|i| format!("ISO {i}")).unwrap_or_default();
            fields.lens = r.lens.clone().unwrap_or_default();
        }
        fields.title = self.print_room.titles.get(&e.image).cloned().unwrap_or_default();
        RoomPhoto { pos: i, image: e.image, file: e.file, name: e.name.clone(), fields, chapter: None }
    }

    /// Every frame: follow a changed view (the selection keeps the photos still in it) and rebuild the print list
    /// when the view or the selection changed.
    fn print_refresh(&mut self, ctx: &egui::Context) {
        self.sync_source(false);
        if self.print_room.list_version != self.source_version || self.print_room.order.len() != self.entries.len() {
            let room = &mut self.print_room;
            room.list_version = self.source_version;
            room.order = self.entries.iter().map(|e| e.image).collect();
            let before = room.sel.clone();
            room.sel.tidy(&room.order);
            if room.sel != before {
                self.print_selection_changed(None);
            }
        }
        self.print_titles(ctx);
        // a contact sheet on "Alle": the view from the active photo on (strip::sheet_uses_view)
        let from_view = self.print_room.t.is_contact_sheet() && self.print_room.show_all;
        let key = (self.print_room.list_version, self.print_room.sel_gen, self.print_room.t.cells.clone(), from_view);
        if self.print_room.photos_key.as_ref() != Some(&key) {
            // the selection in view order, and the photos fixed to a cell (also when not selected)
            let mut positions = if from_view {
                strip::view_from_active(&self.print_room.order, &self.print_room.sel, |p| self.printable_entry(p) && !self.entries.get(p).is_some_and(|e| self.lib.is_aside(e.image)))
            } else {
                strip::print_positions(&self.print_room.order, &self.print_room.sel, |p| self.printable_entry(p))
            };
            for c in &self.print_room.t.cells {
                if let Some(p) = c.image.and_then(|b| self.print_room.order.iter().position(|&o| o == b)).filter(|&p| self.printable_entry(p)) {
                    if let Err(at) = positions.binary_search(&p) {
                        positions.insert(at, p);
                    }
                }
            }
            let mut photos: Vec<RoomPhoto> = positions.into_iter().map(|i| self.room_photo(i)).collect();
            let starts = self.lib.group_starts(photos.iter().map(|p| p.image));
            for (p, key) in photos.iter_mut().zip(starts) {
                p.chapter = key.map(|k| k.text(false));
            }
            let room = &mut self.print_room;
            room.photos = photos;
            room.photos_key = Some(key);
            room.photos_gen += 1;
        }
    }

    /// Titles for the captions, only when the caption shows them: read from the library in a background thread (never
    /// in the drawing), the print list is rebuilt when they arrive.
    fn print_titles(&mut self, ctx: &egui::Context) {
        let room = &mut self.print_room;
        if let Some(rx) = &room.titles_rx {
            match rx.try_recv() {
                Ok(v) => {
                    room.titles.extend(v);
                    room.titles_rx = None;
                    room.photos_key = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => room.titles_rx = None,
                Err(mpsc::TryRecvError::Empty) => return,
            }
        }
        let info = &room.t.page.photo_info;
        let needed = info.mode == InfoMode::Title || (info.mode == InfoMode::Custom && info.text.contains("{title}"));
        if !needed {
            return;
        }
        let ask: Vec<i64> = room.photos.iter().map(|p| p.image).filter(|b| !room.titles_asked.contains(b)).collect();
        if ask.is_empty() {
            return;
        }
        room.titles_asked.extend(ask.iter().copied());
        let (tx, rx) = mpsc::channel();
        room.titles_rx = Some(rx);
        let ctx = ctx.clone();
        sysdirs::thread::spawn(move || {
            let titles = match library::db::Db::standard() {
                Ok(db) => ask.into_iter().filter_map(|b| db.title_of(b).map(|t| (b, t))).collect(),
                Err(_) => Vec::new(),
            };
            let _ = tx.send(titles);
            ctx.request_repaint();
        });
    }

    pub(crate) fn close_print_room(&mut self) {
        // the single views show the main photo of the print (the selection is the library's already)
        if !self.in_grid() {
            if let Some(i) = self.print_room.sel.main().and_then(|a| self.print_room.order.iter().position(|&o| o == a)) {
                if self.entries.get(i).is_some_and(|e| e.image == self.print_room.order[i]) {
                    self.select(i, false);
                    self.print_selection_changed(None);
                }
            }
        }
        let room = &mut self.print_room;
        room.open = false;
        room.cells = None;
        room.cache = None;
        room.photos.clear();
        room.titles_rx = None;
        if let Ok(v) = serde_json::to_value(&room.t) {
            library::settings::set(LAST_KEY, v);
        }
    }

    /// Photo sizes for the layout: the shape of the library preview (upright, with crop), else the shape from the
    /// library's dimensions. Also the photos laid out with a stand-in shape (no thumbnail yet).
    fn print_specs(&mut self) -> (Vec<PhotoSpec>, Vec<(usize, i64)>) {
        let mode = self.print_room.t.page.photo_info.mode;
        let pattern = self.print_room.t.page.photo_info.text.clone();
        let exif = if self.print_room.t.page.text_off { Default::default() } else { self.print_room.t.page.photo_info.exif };
        let photos = std::mem::take(&mut self.print_room.photos);
        let mut missing = Vec::new();
        let specs = photos
            .iter()
            .enumerate()
            .map(|(k, p)| {
                let thumb = self.lib.thumbnail(p.file).map(|t| t.size_vec2()).filter(|s| s.x > 0.0 && s.y > 0.0);
                if thumb.is_none() {
                    missing.push((k, p.file));
                }
                let aspect = thumb
                    .map(|s| s.x / s.y)
                    .or_else(|| self.entries.get(p.pos).filter(|e| e.image == p.image).map(|e| e.aspect).filter(|a| *a > 0.05 && *a < 20.0))
                    .unwrap_or(1.5);
                let (w, h) = if aspect >= 1.0 { (3000.0, 3000.0 / aspect) } else { (3000.0 * aspect, 3000.0) };
                PhotoSpec { width: w.round().max(1.0) as u32, height: h.round().max(1.0) as u32, caption: caption_with(mode, &pattern, &exif, &p.fields), offset: self.print_room.offsets.get(&p.image).copied().unwrap_or([0.0; 2]), chapter: p.chapter.clone() }
            })
            .collect();
        self.print_room.photos = photos;
        (specs, missing)
    }

    /// The layout of the print, from the cache unless the print list, the settings, the shift of a photo or the
    /// shape of a photo (its thumbnail arrived) changed.
    fn print_layout(&mut self) -> Arc<Layout> {
        let info = self.print_page_info();
        let room = &self.print_room;
        let fresh = room.cache.as_ref().is_some_and(|c| c.photos_gen == room.photos_gen && c.t == room.t && c.unprintable == room.unprintable && c.info == info && c.offsets_gen == room.offsets_gen);
        if fresh {
            let missing = self.print_room.cache.as_ref().map(|c| c.missing.clone()).unwrap_or_default();
            if !missing.iter().any(|&(_, f)| self.lib.thumbnail(f).is_some()) {
                return self.print_room.cache.as_ref().map(|c| c.layout.clone()).expect("cache");
            }
        }
        let (specs, missing) = self.print_specs();
        let room = &mut self.print_room;
        room.first_aspect = specs.first().map(|s| s.width as f64 / s.height.max(1) as f64);
        if room.suggest_orientation && !specs.is_empty() {
            // a first suggestion, never a decision: only a template with several photos per sheet, only until the
            // orientation is switched by hand
            room.suggest_orientation = false;
            suggest_sheet_orientation(&mut room.t, room.orientation_manual, specs.iter().map(|s| s.width as f64 / s.height.max(1) as f64));
        }
        let fixed = fixed_cells(&room.t, &room.photos);
        let layout = Arc::new(print::layout_fixed(&room.t, &specs, room.unprintable, &info, &fixed));
        room.cache = Some(LayoutCache { photos_gen: room.photos_gen, t: room.t.clone(), unprintable: room.unprintable, info, offsets_gen: room.offsets_gen, missing, layout: layout.clone() });
        layout
    }

    /// Text of the page information line.
    fn print_page_info(&self) -> String {
        let t = &self.print_room.t;
        let date = library::backup::today();
        let space = match t.job.color.space {
            PageSpace::AdobeRgb => "Adobe RGB",
            PageSpace::Srgb => "sRGB",
        };
        let sharpen = match t.job.sharpen.amount {
            SharpenAmount::Off => crate::tr("ohne Schärfung").to_string(),
            a => crate::trf!("Schärfen {a} · {m}", a = crate::tr(amount_name(a)), m = crate::tr(media_name(t.job.sharpen.media))),
        };
        let mut v = vec![date.split('T').next().unwrap_or("").to_string(), crate::tr(&t.name).to_string(), match (&t.job.color.mode, t.job.color.profile.as_deref()) {
            (tpl::ColorMode::Profile, Some(p)) => crate::trf!("{s} → {p}", s = space, p = std::path::Path::new(p).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()),
            _ => crate::trf!("{s}, vom Drucker verwaltet", s = space),
        }, format!("{} ppi", t.job.effective_ppi()), sharpen];
        if t.job.draft {
            v.push(crate::tr("ENTWURF").into());
        }
        v.retain(|s| !s.is_empty());
        v.join(" · ")
    }

    /// Every frame (also with the room closed): progress of a running job, result of the page setup.
    pub(crate) fn print_room_poll(&mut self, ctx: &egui::Context) {
        if let Some(setup) = crate::print_dialog::poll_page_setup() {
            let room = &mut self.print_room;
            let (w, h) = setup.paper_mm;
            let (a, b) = (w.min(h), w.max(h));
            let known = tpl::PAPERS.iter().find(|p| (p.width_mm - a).abs() < 1.0 && (p.height_mm - b).abs() < 1.0);
            let was = room.t.paper.orientation;
            room.t.paper = Paper {
                id: known.map(|p| p.id.to_string()).unwrap_or_else(|| tpl::CUSTOM_PAPER.into()),
                width_mm: known.map(|p| p.width_mm).unwrap_or(a),
                height_mm: known.map(|p| p.height_mm).unwrap_or(b),
                orientation: if setup.landscape { Orientation::Landscape } else { Orientation::Portrait },
            };
            if room.t.paper.orientation != was {
                room.t.swap_grid_axes();
                room.orientation_manual = true;
            }
            room.unprintable = Some(setup.unprintable);
            room.printer = Some(setup.printer.clone()).filter(|s| !s.is_empty());
            room.t.printer = room.printer.clone().map(|name| tpl::PrinterRef { name, paper_name: setup.paper_name.clone() });
            room.t.grid.cell_mm = [0.0, 0.0];
        }
        let Some(running) = self.print_room.running.as_mut() else { return };
        let Some(result) = running.poll() else { return };
        self.print_room.running = None;
        let room = &mut self.print_room;
        match result {
            Ok(outcome) => {
                room.message_is_error = false;
                if let Some(pdf) = outcome.printer_pdf {
                    room.message = self::hand_to_printer(&pdf, &room.t);
                } else {
                    let first = outcome.files.first().map(|p| p.display().to_string()).unwrap_or_default();
                    room.message = if outcome.files.len() > 1 { crate::trf!("{n} Seiten gespeichert: {a} …", n = outcome.files.len(), a = first) } else { crate::trf!("Gespeichert: {a}", a = first) };
                    if let Some(kept) = &outcome.kept_existing {
                        let name = kept.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        room.message = format!("{} ({})", room.message, crate::trf!("{a} gibt es schon und bleibt unverändert", a = name));
                    }
                    engine::log(&format!("print: {} page(s) to file in {:.1} s", outcome.pages, outcome.seconds));
                }
            }
            Err(e) => {
                room.message_is_error = true;
                room.message = crate::trf!("Nicht gedruckt: {e}", e = e);
            }
        }
        ctx.request_repaint();
    }

    /// The photos of the print as the job takes them: settings (darkroom film if given) and the shapes laid out.
    /// `Err`: the name of a photo no longer in the list.
    fn print_job_photos(&mut self) -> Result<Vec<crate::print_job::JobPhoto>, String> {
        let (specs, _) = self.print_specs();
        let photos = self.print_room.photos.clone();
        let film = self.print_room.film.clone();
        let mut job_photos = Vec::new();
        for (p, spec) in photos.iter().zip(specs) {
            let Some(i) = Some(p.pos).filter(|&i| self.entries.get(i).is_some_and(|e| e.image == p.image)) else {
                return Err(p.name.clone());
            };
            self.ensure_entry(i);
            let e = &self.entries[i];
            let mut settings = e.settings.clone();
            if let Some(f) = &film {
                settings.film = f.clone();
            }
            job_photos.push(crate::print_job::JobPhoto { path: e.path.clone(), settings, image: e.image, name: p.name.clone(), spec, preview_key: None });
        }
        Ok(job_photos)
    }

    /// The library previews for a draft (their keys set in `job_photos`).
    fn print_draft_previews(&mut self, job_photos: &mut [crate::print_job::JobPhoto]) -> Option<Arc<library::preview::Cache>> {
        if !self.print_room.t.job.draft {
            return None;
        }
        let files: Vec<i64> = self.print_room.photos.iter().map(|p| p.file).collect();
        self.lib.preview_source(&files).map(|(cache, keys)| {
            for (jp, k) in job_photos.iter_mut().zip(keys) {
                jp.preview_key = k;
            }
            cache
        })
    }

    /// Start the job: photos with their settings (darkroom film if given), layout as shown.
    fn print_start(&mut self, destination: crate::print_job::Destination, output: Output) {
        let page_info = self.print_page_info();
        let mut job_photos = match self.print_job_photos() {
            Ok(v) => v,
            Err(name) => {
                self.print_room.message = crate::trf!("{name}: nicht mehr in der Liste", name = name);
                self.print_room.message_is_error = true;
                return;
            }
        };
        let previews = self.print_draft_previews(&mut job_photos);
        self.save_current();
        let room = &mut self.print_room;
        if let Ok(v) = serde_json::to_value(&room.t) {
            library::settings::set(LAST_KEY, v);
        }
        // the button chose the output; the job reads it from the template
        let mut template = room.t.clone();
        template.job.output = output;
        room.message.clear();
        room.message_is_error = false;
        let fixed = fixed_cells(&room.t, &room.photos);
        let req = crate::print_job::Request { template, photos: job_photos, unprintable: room.unprintable, page_info, destination, previews, fixed };
        room.running = Some(crate::print_job::start(req, self.egui_ctx.clone()));
    }

    /// ⌘P inside the room: the main button, if it is active.
    pub(crate) fn print_room_main_key(&mut self, ctx: &egui::Context) {
        let ready = self.print_room.shown().is_some_and(|l| !l.pages.is_empty() && !l.notes.contains(&Note::NoRoom));
        if ready && !self.print_room.busy() {
            self.print_go(ctx, Output::Printer);
        }
    }

    /// Print (`Output::Printer`: PDF in the temp folder for the print dialog) or save as a file (save dialog first).
    fn print_go(&mut self, ctx: &egui::Context, output: Output) {
        match output {
            Output::Printer => {
                let dir = sysdirs::temp_dir().join(format!("graineo-print-{}", sysdirs::process::id()));
                let n = sysdirs::clock::now().duration_since(sysdirs::clock::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                self.print_start(crate::print_job::Destination::Printer(dir.join(format!("print-{n}.pdf"))), Output::Printer);
            }
            o => {
                let (ext, filter) = match o {
                    Output::Jpeg => ("jpg", crate::tr("JPEG")),
                    Output::Tiff => ("tif", crate::tr("TIFF")),
                    _ => ("pdf", crate::tr("PDF")),
                };
                let name = format!("{}.{ext}", tpl::slug(crate::tr(&self.print_room.t.name)));
                self.print_room.pending_output = Some(o);
                crate::file_dialog::save(ctx, "print-file", move |d| d.set_title(crate::tr("In Datei drucken")).set_file_name(name).add_filter(filter, &[ext]));
            }
        }
    }

    /// The whole window while the module Print is shown.
    pub(crate) fn print_room_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if let Some(path) = crate::file_dialog::fetch_one("print-file") {
            if let Some(o) = self.print_room.pending_output.take() {
                self.print_start(crate::print_job::Destination::File(path), o);
            }
        }
        let typing = ctx.egui_wants_keyboard_input();
        let modal = ctx.memory(|m| m.top_modal_layer().is_some());
        if !typing && !modal && !crate::print_dialog::page_setup_open() {
            // Esc ends the innermost layer – typing a template name, then the 1:1 / 2:1 view of the page; the module
            // stays (it is left through the rail or its keys). Nothing to end: the key is taken all the same and says so
            // in the trace (`GRAINEO_ESC_TRACE`)
            if !crate::escape_guard::widget_took(&ctx) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                let layer = if self.print_room.naming.is_some() || self.print_room.replacing.is_some() {
                    self.print_room.naming = None;
                    self.print_room.replacing = None;
                    "print: template name"
                } else if self.print_room.zoom {
                    (self.print_room.zoom, self.print_room.zoom2) = (false, false);
                    self.print_room.pan = Vec2::ZERO;
                    "print: 1:1 view"
                } else {
                    "print: no open layer, stays"
                };
                crate::escape_guard::trace(layer);
            }
            if !self.print_room.busy() {
                for (key, single) in [("grid", Some(false)), ("single_photo_d", Some(true)), ("darkroom", None)] {
                    if crate::shortcuts::pressed(&ctx, key) {
                        match single {
                            Some(single) => { self.show_photos(single); }
                            None => { self.switch_area(crate::area_nav::Area::Darkroom); }
                        }
                        return;
                    }
                }
            }
        }
        if !typing && !modal && !crate::print_dialog::page_setup_open() {
            self.print_panel_keys(&ctx);
        }
        if !typing && !modal && !crate::print_dialog::page_setup_open() && !self.print_room.busy() {
            self.print_strip_keys(&ctx);
            if crate::shortcuts::pressed(&ctx, "print_page_prev") {
                self.print_room.page = self.print_room.page.saturating_sub(1);
            }
            if crate::shortcuts::pressed(&ctx, "print_page_next") {
                self.print_room.page += 1;
            }
            // zoom as in Develop: Z or space whole page ↔ 1:1, ⇧Z 2:1 (about the middle of the view)
            let (before, before2) = (self.print_room.zoom, self.print_room.zoom2);
            if crate::shortcuts::pressed(&ctx, "print_zoom") || crate::shortcuts::pressed(&ctx, "print_zoom_space") {
                self.print_room.zoom = !self.print_room.zoom;
                self.print_room.zoom2 = false;
            }
            if crate::shortcuts::pressed(&ctx, "print_zoom_200") {
                let on = !(self.print_room.zoom && self.print_room.zoom2);
                self.print_room.zoom = on;
                self.print_room.zoom2 = on;
            }
            if (before, before2) != (self.print_room.zoom, self.print_room.zoom2) {
                self.print_room.pan *= if !before { 0.0 } else if !self.print_room.zoom { 0.0 } else if self.print_room.zoom2 { 2.0 } else { 0.5 };
            }
        }
        self.print_refresh(&ctx);
        self.print_profiles_poll(&ctx);
        // Test hook (own data folder, with GRAINEO_PRINT_TO): GRAINEO_PRINT_GO=<s> presses "Drucken …" once after s
        // seconds; the PDF goes to GRAINEO_PRINT_TO instead of the print dialog
        if let (Some(_), Some(_), Ok(at)) = (engine::env::var_os("GRAINEO_DATA_DIR"), engine::env::var_os("GRAINEO_PRINT_TO"), engine::env::var("GRAINEO_PRINT_GO")) {
            let at: f64 = at.parse().unwrap_or(5.0);
            let id = egui::Id::unique("print-go-test");
            if ctx.input(|i| i.time) >= at && !ctx.data(|d| d.get_temp::<bool>(id).unwrap_or(false)) && !self.print_room.busy() {
                ctx.data_mut(|d| d.insert_temp(id, true));
                self.print_go(&ctx, Output::Printer);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        if let Some(path) = crate::file_dialog::fetch_one("print-icc") {
            let t = &mut self.print_room.t;
            t.job.color.mode = tpl::ColorMode::Profile;
            t.job.color.printer = None;
            t.job.color.profile = Some(path.display().to_string());
        }
        // the layout is pure arithmetic on the photo shapes (no pixels), cached: every change of the selection or the
        // settings shows at once without a background job, and nothing is computed again while nothing changes
        let l = self.print_layout();
        let pages = l.pages.len().max(1);
        let room = &mut self.print_room;
        if std::mem::take(&mut room.jump) {
            // the page of the main photo, else of the first photo of the print
            let positions: Vec<usize> = room.photos.iter().map(|p| p.pos).collect();
            let k = room.sel.main().and_then(|a| room.order.iter().position(|&o| o == a)).and_then(|p| strip::print_index(&positions, p)).unwrap_or(0);
            if let Some(p) = strip::page_of(&l, k) {
                room.page = p;
            }
        }
        self.print_room.page = self.print_room.page.min(pages - 1);

        // the panels on the window ground
        lr::paint_window_ground(&ctx);
        // the same window edge as in Photos and the darkroom: a gap on every side (the left side must not jump when the
        // area changes)
        crate::edge_strip(ui, "edge-top", crate::Edge::Top, false);
        crate::edge_strip(ui, "dk-edge-left", crate::Edge::Left, false);
        crate::edge_strip(ui, "dk-edge-right", crate::Edge::Right, false);
        crate::section_dock::begin_frame(&ctx);
        // 1.7, panels made of zones (panel_zones.rs): the left fach is the home zone of the left side
        crate::panel_zones::begin_frame(Some(crate::panel_zones::View::Print));
        if !self.print_room.open {
            return;
        }
        // the filmstrip across the whole width below (fixed height, no handle)
        let mut action = None;
        self.print_room.wanted.clear();
        let outer = egui::Margin { left: lr::GAP_I, right: lr::GAP_I, bottom: lr::GAP_I, top: 0 };
        egui::Panel::bottom("print-strip").show_separator_line(false).resizable(false).exact_size(strip::STRIP_H + lr::GAP).frame(lr::surface(outer, egui::Margin::symmetric(8, 3))).show(ui, |ui| {
            action = self.print_strip(ui, &l);
        });
        // the rail of the area with its fach on the left, the page overview on the right (only with several pages),
        // never a Develop tray; the fächer are cards on the window's ground (area_tray.rs)
        let pages_open = self.print_pages_open(&ctx, pages);
        let t_pages = lr::slide(&ctx, "print-pages", pages_open);
        self.print_left_panels(ui, &l, pages::WIDTH * t_pages);
        if t_pages > 0.001 {
            let outer = egui::Margin { left: lr::GAP_I, bottom: lr::GAP_I as i8, ..Default::default() };
            egui::Panel::right("print-pages").show_separator_line(false).resizable(false).exact_size(pages::WIDTH * t_pages + lr::GAP).frame(egui::Frame::new().outer_margin(outer)).show(ui, |ui| {
                let full = ui.available_rect_before_wrap();
                ui.allocate_rect(full, egui::Sense::hover());
                if t_pages >= 0.999 {
                    let inner = Rect::from_min_max(egui::pos2(full.left() + lr::GAP, full.top()), full.max);
                    ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)), |ui| self.print_pages_panel(ui, &l));
                }
            });
        }
        crate::layout_probe::note("center", ui.available_rect_before_wrap());
        egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(lr::IMAGE_BG()).outer_margin(egui::Margin { left: lr::GAP_I, right: lr::GAP_I, bottom: lr::GAP_I, ..Default::default() })).show(ui, |ui| self.print_preview(ui, &l));
        // thumbnails of the visible cells and of the page shown, asked for once (they arrive in the background)
        let wanted = std::mem::take(&mut self.print_room.wanted);
        if !wanted.is_empty() {
            self.lib.request_thumbnails(&wanted);
        }
        // the zones' own scrolling, the lines between them and, while a section is dragged, the drop field
        crate::panel_zones::test_scroll_once(&ctx);
        crate::panel_zones::end_frame(&ctx);
        // changes of the selection after drawing: the next frame lays out and shows them
        if let Some(a) = action {
            if !self.print_room.busy() {
                self.print_apply(a);
            }
            ctx.request_repaint();
        }
    }

    fn print_preview(&mut self, ui: &mut egui::Ui, l: &Layout) {
        let full = ui.max_rect();
        let nav_h = 34.0;
        // the soft proof's switches above the page navigation
        let proof_h = 28.0;
        let area = Rect::from_min_max(full.min + Vec2::new(24.0, 20.0), Pos2::new(full.max.x - 24.0, full.max.y - nav_h - proof_h - 8.0));
        let (pw, ph) = (l.width_mm as f32, l.height_mm as f32);
        let ppp = ui.ctx().pixels_per_point();
        let print_ppi = self.print_room.t.job.effective_ppi() as f32;
        let fit = (area.width() / pw).min(area.height() / ph).max(0.01);
        let view = Rect::from_min_max(full.min, Pos2::new(full.max.x, full.max.y - nav_h - proof_h - 4.0));
        // zoom as in Develop: a click on the page switches whole page ↔ 1:1 at the clicked point, pinching zooms;
        // at 1:1 dragging, the wheel or the trackpad shifts the page (at the whole page dragging still moves photos
        // between cells)
        let zoom_at = |zoom: bool, zoom2: bool| if zoom { print_ppi / 25.4 / ppp * if zoom2 { 2.0 } else { 1.0 } } else { fit };
        let s_before = zoom_at(self.print_room.zoom, self.print_room.zoom2);
        let page_before = Rect::from_center_size(area.center() + self.print_room.pan, Vec2::new(pw * s_before, ph * s_before));
        let page_hit = ui.interact(page_before.intersect(view), ui.scope_id().with("print-page-zoom"), egui::Sense::click_and_drag());
        let mut toggle_at: Option<Pos2> = None;
        if ui.rect_contains_pointer(view) {
            // pinching: one step once it opened or closed by about a sixth
            let z = ui.input(|i| i.zoom_delta());
            if self.print_room.pinch <= 0.0 {
                self.print_room.pinch = 1.0;
            }
            self.print_room.pinch *= z;
            let pinch = self.print_room.pinch;
            if (pinch > 1.15 && !self.print_room.zoom) || (pinch < 0.87 && self.print_room.zoom) {
                toggle_at = ui.input(|i| i.pointer.hover_pos());
                self.print_room.pinch = 1.0;
            } else if !(0.87..=1.15).contains(&pinch) {
                self.print_room.pinch = 1.0;
            }
        }
        if page_hit.clicked() {
            toggle_at = page_hit.interact_pointer_pos();
        }
        if let Some(at) = toggle_at {
            let m = (at - page_before.min) / s_before;
            let on = !self.print_room.zoom;
            self.print_room.zoom = on;
            self.print_room.zoom2 = false;
            let s_new = zoom_at(on, false);
            // the clicked point of the page stays under the pointer
            self.print_room.pan = if on { at - m * s_new - area.center() + Vec2::new(pw * s_new, ph * s_new) / 2.0 } else { Vec2::ZERO };
        }
        let zoom = self.print_room.zoom;
        let s = zoom_at(zoom, self.print_room.zoom2);
        if zoom {
            if ui.rect_contains_pointer(view) {
                let d = ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta));
                self.print_room.pan += d;
            }
            let room = Vec2::new(((pw * s - area.width()) / 2.0).max(0.0), ((ph * s - area.height()) / 2.0).max(0.0));
            self.print_room.pan = self.print_room.pan.clamp(-room, room);
        } else {
            self.print_room.pan = Vec2::ZERO;
        }
        let page_rect = Rect::from_center_size(area.center() + self.print_room.pan, Vec2::new(pw * s, ph * s));
        let to = |x: f64, y: f64| Pos2::new(page_rect.left() + x as f32 * s, page_rect.top() + y as f32 * s);
        let rect = |r: &RectMm| Rect::from_min_max(to(r.x, r.y), to(r.right(), r.bottom()));
        // the page and its cells stay above the switches and the page navigation
        let outer_clip = ui.clip_rect();
        ui.set_clip_rect(view.intersect(outer_clip));
        let painter = ui.painter().with_clip_rect(view);
        painter.rect_filled(page_rect.translate(Vec2::new(3.0, 4.0)), 0.0, Color32::from_black_alpha(140));
        let room_page = self.print_room.page.min(l.pages.len().saturating_sub(1));
        // the sharp page: as the print computes it (with the soft proof through the printer profile), at the page's
        // resolution on screen, at 1:1 in tiles of the print's resolution (only those in view)
        let ctx = ui.ctx().clone();
        let fit_ppi = ((fit * pw * ppp / pw * 25.4 / 10.0).ceil() * 10.0).min(print_ppi) as f64;
        let px_per_pt = print_ppi / 25.4 / s;
        let zoom_view = zoom.then(|| {
            let v = view.intersect(page_rect);
            let px = |p: Pos2| ((p.x - page_rect.left()) * px_per_pt, (p.y - page_rect.top()) * px_per_pt);
            let (a, b) = (px(v.min), px(v.max));
            (print_ppi as f64, [a.0.floor() as i64, a.1.floor() as i64, (b.0.ceil() as i64).max(a.0 as i64 + 1), (b.1.ceil() as i64).max(a.1 as i64 + 1)])
        });
        let pv = if l.pages.is_empty() { proof::PageView { full: None, tiles: Vec::new(), covered: false } } else { self.print_page_view(&ctx, l, room_page, fit_ppi, zoom_view) };
        let paper = match l.background {
            Background::White => PAPER_WHITE,
            Background::Black => PAPER_BLACK,
        };
        painter.rect_filled(page_rect, 0.0, paper);
        let draft = !pv.covered;
        if let Some(page) = l.pages.get(room_page) {
            // the draft page from the library previews, until the sharp page covers it
            for p in &page.photos {
                let r = rect(&p.image);
                let (image, file) = self.print_room.photos.get(p.photo).map_or((0, 0), |q| (q.image, q.file));
                if !draft {
                    continue;
                }
                match self.lib.thumbnail(file).map(|t| t.id()) {
                    Some(tex) => {
                        let [u0, v0, u1, v1] = p.crop.map(|v| v as f32);
                        // corners of the shown photo → texture coordinates (turned clockwise: (u, v) ↦ (v, 1 − u))
                        let uv = |u: f32, v: f32| if p.turned { Pos2::new(v, 1.0 - u) } else { Pos2::new(u, v) };
                        let mut mesh = egui::Mesh::with_texture(tex);
                        let corners = [(r.left_top(), uv(u0, v0)), (r.right_top(), uv(u1, v0)), (r.right_bottom(), uv(u1, v1)), (r.left_bottom(), uv(u0, v1))];
                        for (pos, uv) in corners {
                            mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: Color32::WHITE });
                        }
                        mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
                        painter.add(egui::Shape::mesh(mesh));
                    }
                    None => {
                        if image != 0 {
                            self.print_room.wanted.push(image);
                        }
                        painter.rect_filled(r, 0.0, Color32::from_gray(0x80));
                    }
                }
            }
            for f in page.fills.iter().filter(|_| draft) {
                let mut r = rect(&f.rect);
                if r.width() < 1.0 {
                    r = r.expand2(Vec2::new((1.0 - r.width()) / 2.0, 0.0));
                }
                if r.height() < 1.0 {
                    r = r.expand2(Vec2::new(0.0, (1.0 - r.height()) / 2.0));
                }
                painter.rect_filled(r, 0.0, ink_color(f.ink));
            }
            for tx in page.texts.iter().filter(|_| draft) {
                let size = (tx.size_pt * MM_PER_PT) as f32 * s;
                if size < 3.0 {
                    continue;
                }
                let font = egui::FontId::monospace(size);
                let max = tx.max_w as f32 * s;
                let fits = |t: &str| painter.layout_no_wrap(t.to_string(), font.clone(), crate::lr::TEXT_STRONG()).size().x <= max;
                let mut text = tx.text.clone();
                if !fits(&text) {
                    // shortened with "…" as in the print (raster.rs)
                    let mut chars: Vec<char> = tx.text.chars().collect();
                    while chars.len() > 1 && !fits(&(chars.iter().collect::<String>() + "…")) {
                        chars.pop();
                    }
                    text = chars.iter().collect::<String>() + "…";
                }
                let anchor = match tx.align {
                    Align::Left => egui::Align2::LEFT_TOP,
                    Align::Center => egui::Align2::CENTER_TOP,
                    Align::Right => egui::Align2::RIGHT_TOP,
                };
                painter.text(to(tx.x, tx.y), anchor, text, font, ink_color(tx.ink));
            }
        }
        let full_uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        if let Some((tex, a)) = pv.full {
            painter.image(tex, page_rect, full_uv, Color32::WHITE.gamma_multiply(a));
        }
        let (page_w_px, page_h_px) = l.size_px(print_ppi as f64);
        for (tex, r, a) in &pv.tiles {
            // a tile at the page's edge is cut there (its texture holds only the part on the page)
            let (x1, y1) = (r[2].min(page_w_px as i64), r[3].min(page_h_px as i64));
            let pt = |x: i64, y: i64| Pos2::new(page_rect.left() + x as f32 / px_per_pt, page_rect.top() + y as f32 / px_per_pt);
            // snapped to screen pixels: one print pixel on one screen pixel
            let mut tr = Rect::from_min_max(pt(r[0], r[1]), pt(x1, y1));
            tr.min = (tr.min.to_vec2() * ppp).round().to_pos2() / ppp;
            tr.max = (tr.max.to_vec2() * ppp).round().to_pos2() / ppp;
            painter.image(*tex, tr, full_uv, Color32::WHITE.gamma_multiply(*a));
        }
        // at 1:1 dragging shifts the page (with the open hand over it, closed while dragging)
        if zoom {
            if page_hit.dragged() {
                self.print_room.pan += page_hit.drag_delta();
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if page_hit.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
        }
        let t = self.print_room.t.clone();
        let guides = t.page.guides;
        let guide = Color32::from_rgba_unmultiplied(0x3b, 0x7d, 0xd8, 150);
        // the printer's unprintable edges, tinted
        if let Some(u) = self.print_room.unprintable {
            let tint = Color32::from_rgba_unmultiplied(0xd0, 0x60, 0x40, 40);
            for r in [
                RectMm { x: 0.0, y: 0.0, w: l.width_mm, h: u.top },
                RectMm { x: 0.0, y: l.height_mm - u.bottom, w: l.width_mm, h: u.bottom },
                RectMm { x: 0.0, y: 0.0, w: u.left, h: l.height_mm },
                RectMm { x: l.width_mm - u.right, y: 0.0, w: u.right, h: l.height_mm },
            ] {
                painter.rect_filled(rect(&r), 0.0, tint);
            }
        }
        // only the photos of the page shown (the print list can be long)
        let on_page: Vec<(i64, i64)> = l.pages.get(room_page).map(|pg| pg.photos.iter().map(|p| self.print_room.photos.get(p.photo).map_or((0, 0), |q| (q.image, q.file))).collect()).unwrap_or_default();
        // the cells of the page: drop targets and their menus (rect, cell number, photo, response)
        let mut targets: Vec<(Rect, usize, Option<i64>, egui::Response)> = Vec::new();
        // a click on a cell switches the zoom as well (after drawing, for the next frame)
        let mut cell_toggle: Option<Pos2> = None;
        if let Some(page) = l.pages.get(room_page) {
            for (k, p) in page.photos.iter().enumerate() {
                let r = rect(&p.image);
                let image = on_page[k].0;
                // fill: dragging shifts the visible part; otherwise dragging moves the photo to another cell
                let resp = ui.interact(r, ui.scope_id().with(("print-cell", room_page, k)), egui::Sense::click_and_drag());
                let fx = (p.crop[2] - p.crop[0]).max(1e-6);
                let fy = (p.crop[3] - p.crop[1]).max(1e-6);
                let movable = t.image.fill && (fx < 0.999 || fy < 0.999);
                if resp.clicked() {
                    cell_toggle = resp.interact_pointer_pos();
                }
                if zoom {
                    // 1:1: dragging shifts the page, also over a photo
                    if resp.dragged() {
                        self.print_room.pan += resp.drag_delta();
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    } else if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                    }
                } else if movable && resp.hovered() {
                    ui.ctx().set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
                }
                if zoom {
                    // shifted above
                } else if resp.dragged() && movable {
                    let d = resp.drag_delta();
                    self.print_room.offsets_gen += 1;
                    let o = self.print_room.offsets.entry(image).or_insert([0.0; 2]);
                    // offset 1 = shifted by half the overhang
                    let over_x = p.image.w * (1.0 / fx - 1.0) / 2.0;
                    let over_y = p.image.h * (1.0 / fy - 1.0) / 2.0;
                    if over_x > 1e-6 {
                        o[0] = (o[0] - d.x as f64 / s as f64 / over_x).clamp(-1.0, 1.0);
                    }
                    if over_y > 1e-6 {
                        o[1] = (o[1] - d.y as f64 / s as f64 / over_y).clamp(-1.0, 1.0);
                    }
                } else if resp.drag_started() && !movable && image != 0 && !l.by_chapters {
                    egui::DragAndDrop::set_payload(ui.ctx(), CellDrag { image, from: Some(p.slot) });
                }
                targets.push((rect(&p.cell), p.slot, Some(image), resp));
            }
            for (c, &slot) in page.empty_cells.iter().zip(&page.empty_slots) {
                let rr = rect(c);
                let resp = ui.interact(rr, ui.scope_id().with(("print-empty", slot)), egui::Sense::click_and_drag());
                if resp.clicked() {
                    cell_toggle = resp.interact_pointer_pos();
                }
                if zoom && resp.dragged() {
                    self.print_room.pan += resp.drag_delta();
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                } else if zoom && resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                }
                targets.push((rr, slot, None, resp));
            }
            if guides {
                let stroke = egui::Stroke::new(1.0, guide);
                painter.rect_stroke(rect(&l.content), 0.0, stroke, egui::StrokeKind::Inside);
                let label = |r: &RectMm| {
                    let rr = rect(r);
                    painter.rect_stroke(rr, 0.0, egui::Stroke::new(1.0, guide.gamma_multiply(0.7)), egui::StrokeKind::Inside);
                    if rr.width() > 70.0 && rr.height() > 24.0 {
                        // in a box like the image info box: readable on any photo and in every theme
                        let g = painter.layout_no_wrap(size_text(r.w, r.h), egui::FontId::proportional(10.0), crate::lr::info_box_text().0);
                        let bx = egui::Rect::from_min_size(rr.left_top() + Vec2::new(3.0, 3.0), g.size() + Vec2::new(8.0, 4.0));
                        painter.rect_filled(bx, 0.0, crate::lr::info_box_fill());
                        painter.galley(bx.min + Vec2::new(4.0, 2.0), g, crate::lr::info_box_text().0);
                    }
                };
                for (i, p) in page.photos.iter().enumerate() {
                    let rr = rect(&p.cell);
                    painter.rect_stroke(rr, 0.0, egui::Stroke::new(1.0, guide.gamma_multiply(0.7)), egui::StrokeKind::Inside);
                    // the size once on a photo (top left cell), it would cover the others
                    if i == 0 {
                        label(&p.cell);
                    }
                }
                for c in &page.empty_cells {
                    label(c);
                }
            }
            // by chapters the cells follow the order of the collection: nothing is fixed to one
            if !l.by_chapters {
                self.print_cell_targets(ui, &targets);
            }
        } else if l.notes.contains(&Note::NoRoom) {
            painter.text(page_rect.center(), egui::Align2::CENTER_CENTER, crate::tr("Kein Platz für eine Zelle: Ränder oder Abstände verkleinern"), egui::FontId::proportional(13.0), crate::lr::gray(0x60));
        } else if self.print_room.photos.is_empty() {
            painter.text(page_rect.center(), egui::Align2::CENTER_CENTER, crate::tr("Keine Fotos"), egui::FontId::proportional(13.0), crate::lr::gray(0x60));
        }
        ui.set_clip_rect(outer_clip);
        if let Some(at) = cell_toggle {
            let m = (at - page_rect.min) / s;
            let on = !self.print_room.zoom;
            self.print_room.zoom = on;
            self.print_room.zoom2 = false;
            let s_new = zoom_at(on, false);
            self.print_room.pan = if on { at - m * s_new - area.center() + Vec2::new(pw * s_new, ph * s_new) / 2.0 } else { Vec2::ZERO };
            ui.ctx().request_repaint();
        }
        let bar = Rect::from_min_max(Pos2::new(full.min.x + 16.0, full.max.y - nav_h - proof_h), Pos2::new(full.max.x - 16.0, full.max.y - nav_h));
        let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(bar).layout(egui::Layout::left_to_right(egui::Align::Center)));
        bar_ui.set_clip_rect(bar.intersect(ui.clip_rect()));
        self.print_proof_bar(&mut bar_ui);
        // page navigation
        let nav = Rect::from_min_max(Pos2::new(full.min.x, full.max.y - nav_h), full.max);
        let mut nav_ui = ui.new_child(egui::UiBuilder::new().max_rect(nav).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let pages = l.pages.len().max(1);
        let label = crate::trf!("Seite {a} von {n}", a = room_page + 1, n = pages);
        // label and both arrows always fit the area under the page (a narrow window, a large UI size): the label
        // gives way, the arrows keep their place
        let arrows = 2.0 * 24.0 + 2.0 * nav_ui.spacing().item_spacing.x;
        let label_w = (nav.width() - arrows).clamp(40.0, 180.0);
        let w = label_w + arrows;
        nav_ui.add_space(((nav.width() - w) / 2.0).max(0.0));
        // symbol buttons of the app; without a page before / after they are locked and greyed out
        let prev_tip = lr::with_shortcut("Vorige Seite", "print_page_prev");
        let prev = nav_ui.add_enabled_ui(room_page > 0, |ui| lr::icon_button_sized(ui, lr::Icon::CaretLeft, false, &prev_tip, egui::vec2(24.0, 20.0), 12.0)).inner;
        if prev {
            self.print_room.page = room_page.saturating_sub(1);
        }
        nav_ui.add_sized([label_w, 20.0], egui::Label::new(egui::RichText::new(label).color(lr::TEXT())).truncate());
        let next_tip = lr::with_shortcut("Nächste Seite", "print_page_next");
        let next = nav_ui.add_enabled_ui(room_page + 1 < pages, |ui| lr::icon_button_sized(ui, lr::Icon::CaretRight, false, &next_tip, egui::vec2(24.0, 20.0), 12.0)).inner;
        if next {
            self.print_room.page = (room_page + 1).min(pages - 1);
        }
        let _ = (amount_name, media_name);
    }
}

/// The template's photos fixed to cells as indices into the print list (photos no longer in it are left out; a cell
/// kept empty stays empty).
fn fixed_cells(t: &Template, photos: &[RoomPhoto]) -> Vec<(usize, Option<usize>)> {
    t.cells
        .iter()
        .filter_map(|c| match c.image {
            None => Some((c.cell, None)),
            Some(b) => photos.iter().position(|p| p.image == b).map(|k| (c.cell, Some(k))),
        })
        .collect()
}

/// Release the cells fixed to photos that are not in `selected` (cells kept empty stay).
fn release_unselected(t: &mut Template, selected: &HashSet<i64>) {
    t.cells.retain(|c| c.image.is_none_or(|b| selected.contains(&b)));
}

/// Put `image` into cell `cell` (`None`: keep it empty). A photo fixed elsewhere moves; dropped onto a cell that held a
/// photo fixed there, that photo goes to the cell the dropped one came from (`from`), so two cells swap.
fn set_cell(t: &mut Template, cell: usize, image: Option<i64>, from: Option<usize>) {
    let before = t.cells.iter().find(|c| c.cell == cell).and_then(|c| c.image);
    t.cells.retain(|c| c.cell != cell && (image.is_none() || c.image != image));
    t.cells.push(tpl::CellPhoto { cell, image });
    if let (Some(f), Some(b)) = (from.filter(|&f| f != cell), before) {
        t.cells.retain(|c| c.cell != f);
        t.cells.push(tpl::CellPhoto { cell: f, image: Some(b) });
    }
    t.cells.sort_by_key(|c| c.cell);
}

impl App {
    /// Dropping a photo onto a cell fixes it there; the menu of a cell keeps it empty or releases it.
    fn print_cell_targets(&mut self, ui: &mut egui::Ui, targets: &[(Rect, usize, Option<i64>, egui::Response)]) {
        let ctx = ui.ctx().clone();
        let dragging = egui::DragAndDrop::payload::<CellDrag>(&ctx);
        let pointer = ctx.pointer_latest_pos();
        let over = pointer.and_then(|p| targets.iter().find(|t| t.0.contains(p)));
        if let Some(d) = dragging.as_deref() {
            if let Some((r, ..)) = over {
                ui.painter().rect_stroke(*r, 0.0, egui::Stroke::new(2.0, lr::TEXT_STRONG()), egui::StrokeKind::Inside);
            }
            // the photo under the pointer while it is dragged
            if let (Some(p), Some(file)) = (pointer, self.entries.iter().find(|e| e.image == d.image).map(|e| e.file)) {
                let layer = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("print-cell-drag")));
                let ghost = Rect::from_min_size(p + Vec2::new(10.0, 10.0), Vec2::new(64.0, 44.0));
                match self.lib.thumbnail(file) {
                    Some(t) => {
                        let sz = t.size_vec2();
                        let k = (ghost.width() / sz.x.max(1.0)).min(ghost.height() / sz.y.max(1.0));
                        layer.image(t.id(), Rect::from_min_size(ghost.min, sz * k), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::from_white_alpha(220));
                    }
                    None => {
                        layer.rect_filled(ghost, 0.0, lr::gray(0x60));
                    }
                }
            }
            if ctx.input(|i| i.pointer.any_released()) {
                if let (Some(d), Some((_, cell, ..))) = (egui::DragAndDrop::take_payload::<CellDrag>(&ctx), over) {
                    set_cell(&mut self.print_room.t, *cell, Some(d.image), d.from);
                }
            }
        }
        for (_, cell, image, resp) in targets {
            let fixed = self.print_room.t.cells.iter().any(|c| c.cell == *cell);
            let mut clear = false;
            let mut release = false;
            resp.context_menu(|ui| {
                if image.is_some() && ui.button(crate::tr("Zelle leeren")).clicked() {
                    clear = true;
                    ui.close();
                }
                if fixed && ui.button(crate::tr("Feste Zuordnung lösen")).clicked() {
                    release = true;
                    ui.close();
                }

            });
            if clear {
                set_cell(&mut self.print_room.t, *cell, None, None);
            }
            if release {
                self.print_room.t.cells.retain(|c| c.cell != *cell);
            }
        }
    }
}

/// Hand the finished PDF to the printer (or the test hook) and say what happened.
/// Preset the sheet orientation from the photos' aspect ratios: only a template with several photos per sheet, never
/// after the orientation was switched by hand. Returns whether the template changed.
fn suggest_sheet_orientation(t: &mut Template, manual: bool, aspects: impl IntoIterator<Item = f64>) -> bool {
    if manual || !t.is_multi_photo_sheet() {
        return false;
    }
    match tpl::suggest_orientation(aspects) {
        Some(o) if o != t.paper.orientation => {
            t.set_orientation(o);
            true
        }
        _ => false,
    }
}

fn hand_to_printer(pdf: &std::path::Path, t: &Template) -> String {
    let cleanup = || {
        let _ = sysdirs::vfs::remove_file(pdf);
    };
    // test hook (own data folder only): the PDF goes to this file instead of the print dialog
    if let Some(to) = engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var_os("GRAINEO_PRINT_TO")) {
        let r = sysdirs::vfs::copy(pdf, &to);
        cleanup();
        return match r {
            Ok(_) => crate::trf!("PDF für den Druck geschrieben: {a}", a = PathBuf::from(to).display()),
            Err(e) => crate::trf!("Nicht gedruckt: {e}", e = e),
        };
    }
    if !crate::print_dialog::dialogs_allowed() {
        cleanup();
        return crate::tr("Druckdialog im Testlauf übersprungen").into();
    }
    let title = crate::tr(&t.name).to_string();
    let r = crate::print_dialog::print_pdf(pdf, t, &title);
    if cfg!(target_os = "macos") {
        // macOS read the PDF into memory; other systems open the file in their viewer and keep it
        cleanup();
    }
    match r {
        Ok(()) => crate::tr("An den Druckdialog übergeben").into(),
        Err(e) => crate::trf!("Nicht gedruckt: {e}", e = e),
    }
}

fn amount_name(a: SharpenAmount) -> &'static str {
    match a {
        SharpenAmount::Off => "Aus",
        SharpenAmount::Low => "Niedrig",
        SharpenAmount::Standard => "Standard",
        SharpenAmount::High => "Hoch",
    }
}

fn media_name(m: Media) -> &'static str {
    match m {
        Media::Glossy => "Glanz",
        Media::Matte => "Matt",
    }
}

#[cfg(test)]
mod orientation_tests {
    use super::*;

    fn named(n: &str) -> Template {
        tpl::builtin().into_iter().find(|t| t.name == n).unwrap()
    }

    #[test]
    fn suggestion_follows_the_photos_and_leaves_manual_choice_alone() {
        let mut t = named("4 Fotos, A4");
        assert!(suggest_sheet_orientation(&mut t, false, [1.5, 1.5, 0.67]));
        assert_eq!(t.paper.orientation, Orientation::Landscape);
        assert_eq!(t.paper.size_mm(), (297.0, 210.0));
        // mostly portrait photos: back to portrait
        assert!(suggest_sheet_orientation(&mut t, false, [0.67, 0.67, 1.5]));
        assert_eq!(t.paper.orientation, Orientation::Portrait);
        // switched by hand: no suggestion
        assert!(!suggest_sheet_orientation(&mut t, true, [1.5, 1.5]));
        assert_eq!(t.paper.orientation, Orientation::Portrait);
        // single photo templates and contact sheets are left alone
        let mut one = named("1 Foto, A4, 10 mm Rand");
        assert!(!suggest_sheet_orientation(&mut one, false, [1.5]));
        let mut contact = named("Kontaktbogen A4 5 × 6");
        assert!(!suggest_sheet_orientation(&mut contact, false, [1.5, 1.5]));
    }

    #[test]
    fn cells_are_divided_for_the_sheet() {
        let mut t = named("2 Fotos, A4");
        assert_eq!((t.grid.rows, t.grid.columns), (2, 1));
        suggest_sheet_orientation(&mut t, false, [1.5, 1.5]);
        assert_eq!((t.grid.rows, t.grid.columns), (1, 2));
        let l = print::layout(&t, &[print::layout::PhotoSpec { width: 6000, height: 4000, caption: String::new(), offset: [0.0; 2], chapter: None }], None, "");
        assert!(l.cell_w < l.cell_h * 1.0 + 200.0 && l.cell_w > 100.0 && l.cell_h > 150.0);
    }

    #[test]
    fn a_change_of_the_selection_releases_fixings_of_unselected_photos() {
        let mut t = named("2 Fotos, A4");
        t.cells = vec![tpl::CellPhoto { cell: 1, image: Some(7) }, tpl::CellPhoto { cell: 2, image: Some(9) }, tpl::CellPhoto { cell: 3, image: None }];
        release_unselected(&mut t, &HashSet::from([9]));
        let kept: Vec<(usize, Option<i64>)> = t.cells.iter().map(|c| (c.cell, c.image)).collect();
        assert_eq!(kept, vec![(2, Some(9)), (3, None)]);
        release_unselected(&mut t, &HashSet::new());
        assert_eq!(t.cells.len(), 1);
    }
}
