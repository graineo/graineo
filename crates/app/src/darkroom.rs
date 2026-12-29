//! Darkroom: a room of its own for the real
//! films of the film simulation with paper, development and print. The photo is shown large in the centre, the
//! library is hidden. On the left "Negative" (film shelf, development, grain, taking filter),
//! on the right "Paper" (paper shelf with characteristic curves, grade, tone), at the bottom "Print" (brightness), at the top a
//! narrow bar. Each film and paper has an info card via "?" with a character text,
//! characteristic curves and spectral sensitivity from the profile data ([`develop::film::map`]).
//!
//! The darkroom changes the same settings (`settings.film`) as "Develop"; there is
//! no separate render path.

use crate::area_tray::{PartOptions, Parts};
use crate::menu::i18n::DeComma as _;
use std::collections::HashMap;

use develop::film::{self, FilmSettings, InfoCard, Series};
use eframe::egui;
use egui::{Color32, Pos2, Rect, Stroke, Vec2};

use crate::{dialog, lr, App, Tab};

/// State of the darkroom.
/// A part of the darkroom that F6/F7/F8 and the edge strips show and hide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Strip,
    Left,
    Right,
}

#[derive(Default)]
pub struct State {
    /// Darkroom shown instead of "Develop"?
    pub active: bool,
    /// The film list of the home fach is open although a film is chosen (a click on its row)
    pub film_open: bool,
    /// The histogram of the print is hidden (menu ⋮ of the right fach); None: read from the settings
    pub hist_hidden: Option<bool>,
    /// Test hook `GRAINEO_DARKROOM_OPEN`: part keys opened on the first draw
    pub test_open: Option<Vec<String>>,
    /// Thumbnail strip at the bottom (default: off)
    /// Open and closed groups of the film list (`film_groups`)
    pub film_groups: crate::film_groups::Stored,
    /// Chosen tab of the right fach (darkroom_panel.rs)
    pub tool: crate::darkroom_panel::RightTab,
    /// Test hook (GRAINEO_TAB=darkroom-border): the print tray scrolled to the border once
    pub test_scroll_border: bool,
    /// The two columns (overlays cover them too)
    pub column_rects: [Option<Rect>; 2],
    /// Grain loupe on request (off: zoom and pan are drawn from the whole image, nothing is rendered again)
    pub grain_check: bool,
    /// Image only: all side panels gone, only the top bar stays
    pub image_only: bool,
    pub right_closed: bool,
    /// Info card open: profile ID of the film or paper
    pub(crate) map: Option<String>,
    /// Cache of the info cards (the computation is not quite cheap)
    cards: HashMap<String, Option<InfoCard>>,
    /// Subtitles of the shelf rows (type and speed)
    subtitle: HashMap<String, String>,
    /// language generation of the two caches above (they hold translated text)
    lang_gen: u64,
    /// Test hook (GRAINEO_DARKROOM_FILM): film selected on the first draw
    pub(crate) test_film: Option<String>,
    /// Compare (darkroom_compare.rs)
    pub compare: crate::darkroom_compare::Compare,
    /// Test strip (darkroom_strip.rs)
    pub probe: crate::darkroom_strip::Strip,
    /// Zone system display and metering point (darkroom_zones.rs)
    pub zones: crate::darkroom_zones::Zones,
    /// Live markers in the info card (darkroom_marker.rs)
    pub marker: crate::darkroom_marker::Marker,
    /// Contact sheet as a grid (darkroom_contact.rs)
    pub contact: crate::darkroom_contact::Contact,
    /// Recipe book (darkroom_recipes.rs)
    pub recipes: crate::darkroom_recipes::Recipes,
    /// "On paper" viewing mode: display only
    pub on_paper: bool,
    pub lut: crate::darkroom_lut::Lut,
    pub scan: crate::darkroom_scan::Scan,
    pub curves: crate::darkroom_curve::Curve,
    pub probe_light: crate::darkroom_probe::Probe,
    /// Dodge and burn (darkroom_dodge.rs)
    pub dodge: crate::darkroom_dodge::Dodge,
    /// Test hook (GRAINEO_DARKROOM_DODGE): type and strength of a mask created on the first draw
    pub(crate) test_dodge: Option<(usize, f32)>,
    /// Free space in the toolbar between the left group (views, comparison actions) and the right one (negative = overlap)
    pub top_gap: f32,
    /// Test hook (GRAINEO_DARKROOM_BORDER): paper border, bottom border, film border set on the first draw
    pub(crate) test_border_ui: Option<(f32, f32, f32)>,
}

impl State {
    /// The caches hold translated text: drop them after a language switch.
    fn refresh_language(&mut self) {
        let g = crate::menu::i18n::generation();
        if g != self.lang_gen {
            self.lang_gen = g;
            self.cards.clear();
            self.subtitle.clear();
        }
    }

    /// Info card (cached).
    pub(crate) fn fetch_card(&mut self, id: &str) -> Option<InfoCard> {
        self.refresh_language();
        self.cards.entry(id.to_string()).or_insert_with(|| film::card(id).map(card_translated)).clone()
    }

    /// ID of the open info card.
    pub fn card_open(&self) -> Option<String> {
        self.map.clone()
    }

    /// Test hook: select the film on the first draw.
    pub fn test_film(&mut self, id: &str) {
        self.test_film = Some(id.to_string());
    }

    /// Test hook: create the dodge mask on the first draw.
    pub fn test_dodge(&mut self, kind: usize, ev: f32) {
        self.test_dodge = Some((kind, ev));
    }

    /// Test hook: set the border on the first draw.
    pub fn test_border(&mut self, paper: f32, bottom: f32, film: f32) {
        self.test_border_ui = Some((paper, bottom, film));
    }

    /// Test hook (GRAINEO_TAB=darkroom-card): info card open from the start.
    pub fn test_card(&mut self, id: &str) {
        self.map = Some(id.to_string());
    }

    /// Subtitle of a film or paper row: speed and a short characterisation (without one: type and speed) (cached).
    pub(crate) fn subtitle(&mut self, f: &film::StockInfo) -> String {
        self.refresh_language();
        if let Some(t) = self.subtitle.get(&f.id) {
            return t.clone();
        }
        let kind = f.category.label();
        let iso = self.fetch_card(&f.id).and_then(|k| k.iso);
        let t = match (iso, crate::darkroom_shelf::character(&f.id)) {
            (Some(iso), Some(c)) => format!("ISO {iso:.0} · {}", crate::tr(c)),
            (None, Some(c)) => crate::tr(c).to_string(),
            (Some(iso), None) => format!("{} · ISO {iso:.0}", crate::tr(kind)),
            (None, None) => crate::tr(kind).to_string(),
        };
        self.subtitle.insert(f.id.clone(), t.clone());
        t
    }
}

/// The cards come with German texts from the profile data; translate them here once into the UI language
/// (texts without a dictionary entry stay German).
fn card_translated(mut k: InfoCard) -> InfoCard {
    let t = |s: &String| crate::tr(s).to_string();
    k.name = t(&k.name);
    k.type_name = t(&k.type_name);
    k.additional = t(&k.additional);
    k.text = t(&k.text);
    k.source = t(&k.source);
    k.process = t(&k.process);
    k.period = t(&k.period);
    k.suitable = k.suitable.iter().map(t).collect();
    k.less_suitable = k.less_suitable.iter().map(t).collect();
    k.tips = k.tips.iter().map(t).collect();
    // the filter of the film's own look comes from the profile, not from a typed text
    if let Some((filter, percent)) = k.look_filter {
        k.tips.insert(0, crate::trf!("Aufnahmefilter {f}: Der Look „Abgestimmt“ legt ihn mit {n} % davor; „Keiner“ oder „Datenblatt“ zeigt die rohe Wiedergabe.", f = crate::tr(filter.name), n = percent));
    }
    k.facts = k.facts.iter().map(|(a, b)| (t(a), t(b))).collect();
    // composite hint: translate fixed building blocks, numbers stay
    for split in ["Orthochromatisch: nicht rot-empfindlich", "Panchromatisch, bis ins nahe Infrarot empfindlich", "Panchromatisch", "(Empfindlichkeit reicht bis etwa", "; Rot gegenüber Grün", "Blenden)"] {
        k.spectral_note = k.spectral_note.replace(split, crate::tr(split));
    }
    for r in k.characteristic_curves.iter_mut() {
        if let Some(rest) = r.name.strip_prefix("Grad ") {
            r.name = format!("{} {rest}", crate::tr("Grad"));
        }
    }
    k
}

/// Wavelength range of the spectra, rounded to 50 nm.
fn spectrum_range(r: &[Series]) -> (f32, f32) {
    let (mut from, mut to) = (f32::MAX, f32::MIN);
    for p in r.iter().flat_map(|r| r.points.iter()) {
        from = from.min(p.0);
        to = to.max(p.0);
    }
    if from > to {
        return (380.0, 700.0);
    }
    (((from - 10.0) / 50.0).floor() * 50.0, ((to + 10.0) / 50.0).ceil() * 50.0)
}

/// Shorter display name for the shelf rows: without additions like "Black and White Negative Film" and without
/// the developer after the comma.
pub(crate) fn paper_short_name(name: &str) -> String {
    name.split(['(', ',']).next().unwrap_or(name).trim().to_string()
}

pub(crate) fn short_name(name: &str) -> String {
    // one shortening for all places (look list, Develop, Film Lab): maker and film name, see film_names.rs
    crate::film_names::display_names(&[name])[0].with_maker()
}

/// Color of the i-th of n curves; the active one bright, the others muted.
fn curve_color(i: usize, n: usize, active: bool, spectrum: bool) -> Color32 {
    if spectrum {
        return match i {
            0 => Color32::from_rgb(0xd8, 0x6a, 0x5c),
            1 => Color32::from_rgb(0x72, 0xb8, 0x6a),
            _ => Color32::from_rgb(0x6a, 0x96, 0xd8),
        };
    }
    if active {
        return Color32::from_rgb(0xf0, 0xd4, 0x8a);
    }
    let t = if n > 1 { i as f32 / (n - 1) as f32 } else { 0.5 };
    let g = (0x62 as f32 + t * 0x30 as f32) as u8;
    Color32::from_rgb(g, g, (g as f32 * 1.05).min(255.0) as u8)
}

pub(crate) fn decimal_comma(x: f32, digits: usize) -> String {
    format!("{x:.digits$}").de_comma()
}

/// Draw characteristic curves or spectra into a rectangle. `x`/`y` are the displayed ranges,
/// `axes` switches on grid and labels (large display), `active` highlights one curve.
fn draw(p: &egui::Painter, r: Rect, series: &[Series], x: (f32, f32), y: (f32, f32), axes: bool, active: Option<usize>, spectrum: bool) {
    p.rect_filled(r, 0.0, lr::PANEL_DARK());
    p.rect_stroke(r, 0.0, Stroke::new(1.0, crate::lr::gray(0x2a)), egui::StrokeKind::Inside);
    let (margin_left, margin_bottom) = if axes { (30.0, 16.0) } else { (3.0, 3.0) };
    let field = Rect::from_min_max(r.min + Vec2::new(margin_left, 4.0), r.max - Vec2::new(5.0, margin_bottom));
    let map_px = |px: f32, py: f32| Pos2::new(field.left() + (px - x.0) / (x.1 - x.0) * field.width(), field.bottom() - (py - y.0) / (y.1 - y.0) * field.height());
    if axes {
        let font = egui::FontId::proportional(10.0);
        let step_x = if x.1 - x.0 > 100.0 { 50.0 } else { 1.0 };
        let mut gx = (x.0 / step_x).ceil() * step_x;
        while gx <= x.1 {
            let a = map_px(gx, y.0);
            p.line_segment([Pos2::new(a.x, field.top()), a], Stroke::new(1.0, crate::lr::gray(0x1e)));
            p.text(Pos2::new(a.x, field.bottom() + 8.0), egui::Align2::CENTER_CENTER, format!("{gx:.0}"), font.clone(), lr::TEXT_DIM());
            gx += step_x;
        }
        let step_y = if y.1 - y.0 > 2.5 { 1.0 } else { 0.5 };
        let mut gy = (y.0 / step_y).ceil() * step_y;
        while gy <= y.1 + 1e-4 {
            let a = map_px(x.0, gy);
            p.line_segment([a, Pos2::new(field.right(), a.y)], Stroke::new(1.0, crate::lr::gray(0x1e)));
            p.text(Pos2::new(field.left() - 4.0, a.y), egui::Align2::RIGHT_CENTER, decimal_comma(gy, if step_y < 1.0 { 1 } else { 0 }), font.clone(), lr::TEXT_DIM());
            gy += step_y;
        }
    }
    let n = series.len();
    // active curve last so it is on top
    let mut order: Vec<usize> = (0..n).filter(|i| Some(*i) != active).collect();
    order.extend(active);
    for i in order {
        let is_active = Some(i) == active || (n == 1 && !spectrum);
        let color = curve_color(i, n, is_active, spectrum);
        let width = if is_active || spectrum { 1.6 } else { 1.0 };
        let pts: Vec<Pos2> = series[i].points.iter().filter(|(px, py)| *px >= x.0 - 1.0 && *px <= x.1 + 1.0 && *py >= y.0 - 5.0).map(|&(px, py)| {
            let a = map_px(px, py.clamp(y.0, y.1));
            Pos2::new(a.x.clamp(field.left(), field.right()), a.y.clamp(field.top(), field.bottom()))
        }).collect();
        if pts.len() > 1 {
            p.add(egui::Shape::line(pts, Stroke::new(width, color)));
        }
    }
}

/// "?" button: circle with question mark (as in the help cards). Returns: clicked?
fn question_mark(ui: &mut egui::Ui, center: Pos2, id: egui::Id) -> bool {
    let r = Rect::from_center_size(center, Vec2::splat(18.0));
    let resp = ui.interact(r, id, egui::Sense::click());
    let color = if resp.hovered() { crate::lr::TEXT_STRONG() } else { lr::TEXT_DIM() };
    lr::paint_icon(ui.painter(), Rect::from_center_size(center, Vec2::splat(13.0)), lr::Icon::Info, color);
    resp.clicked()
}

/// Room on the right of list rows for the scroll bar.
const LIST_SCROLL_GAP: f32 = 0.0;

/// Calm list row: no box; selected a little lighter with a fine mark, hover barely lighter, a thin line below.
fn list_row_background(p: &egui::Painter, r: Rect, active: bool, hovered: bool) {
    if active {
        p.rect_filled(r, 0.0, crate::lr::gray(0x26));
        p.rect_filled(Rect::from_min_size(r.min, Vec2::new(2.0, r.height())), 0.0, crate::lr::gray(0xc8));
    } else if hovered {
        p.rect_filled(r, 0.0, crate::lr::gray(0x1f));
    }
    p.line_segment([Pos2::new(r.left(), r.bottom() - 0.5), Pos2::new(r.right(), r.bottom() - 0.5)], Stroke::new(1.0, crate::lr::gray(0x2a)));
}

/// Why a film has no paper to choose: named for what really applies.
pub(crate) fn no_paper_text(f: &FilmSettings) -> String {
    if !f.is_active() {
        return crate::tr("Kein Film gewählt.").to_string();
    }
    if f.negative {
        return crate::tr("Die Negativansicht zeigt den Film ohne Papier.").to_string();
    }
    match film::stock(&f.stock) {
        Some(s) if s.positive => crate::tr("Umkehrfilm: kein Papier.").to_string(),
        _ => crate::tr("Für diesen Film gibt es keine Papierwahl.").to_string(),
    }
}

/// Shown instead of an empty film list when the spektrafilm data were not found (paths are in the log).
pub(crate) fn film_data_missing_hint(ui: &mut egui::Ui) {
    // the browser: the film data come from the computing core when first needed (browser.rs)
    if let Some(note) = crate::browser::film_data_note() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.add(egui::Label::new(egui::RichText::new(note).color(lr::TEXT_DIM())).wrap());
        });
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        ui.add_space(6.0);
        return;
    }
    if crate::browser::ACTIVE {
        film_fetch_note(ui);
        return;
    }
    if film::data_dir().is_none() {
        ui.add(egui::Label::new(egui::RichText::new(crate::tr("Filmdaten nicht gefunden – der Ordner „spektrafilm“ muss neben dem Programm liegen.")).color(lr::TEXT_DIM())).wrap());
        ui.add_space(6.0);
    }
}

/// The browser: a film's data are being fetched (first use of the film) or the fetch failed ([`crate::browser::film_fetch`]).
fn film_fetch_note(ui: &mut egui::Ui) {
    use crate::browser::film_fetch::{self, Note};
    let note = film_fetch::note();
    if note.is_some() {
        // clear of the field above (the Look panel pulls its first group up under the search field)
        ui.add_space(8.0);
    }
    match note {
        Some(Note::Loading { bytes }) => {
            ui.horizontal(|ui| {
                ui.spinner();
                let mb = format!("{:.1}", bytes as f64 / 1e6);
                ui.add(egui::Label::new(egui::RichText::new(crate::trf!("Film wird geladen … ({mb} MB)", mb = mb)).color(lr::TEXT_DIM())).wrap());
            });
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
            ui.add_space(6.0);
        }
        Some(Note::Failed) => {
            ui.add(egui::Label::new(egui::RichText::new(crate::tr("Film konnte nicht geladen werden – keine Verbindung zum Server?")).color(lr::TEXT_DIM())).wrap());
            if lr::secondary_button(ui, None, &crate::tr("Erneut versuchen")).clicked() {
                film_fetch::retry();
            }
            ui.add_space(6.0);
        }
        None => {}
    }
}

#[allow(non_snake_case)]
fn CARD_LINE() -> Color32 {
    crate::lr::gray(0x33)
}
/// Running text in the info modal stays at a comfortable line length.
const CARD_MEASURE: f32 = 520.0;

/// Info modal: section heading with a fine line below.
fn card_heading(ui: &mut egui::Ui, title: &str) {
    let g = lr::caps_spaced(ui.painter(), crate::tr(title), egui::FontId::proportional(10.5), crate::lr::gray(0xbc), 1.0);
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), egui::Sense::hover());
    ui.painter().galley(Pos2::new(r.left(), r.top() + 2.0), g, crate::lr::TEXT_STRONG());
    ui.painter().line_segment([Pos2::new(r.left(), r.bottom() - 0.5), Pos2::new(r.right(), r.bottom() - 0.5)], Stroke::new(1.0, CARD_LINE()));
    ui.add_space(5.0);
}

/// Info modal: list item with a hanging indent.
fn card_item(ui: &mut egui::Ui, text: &str) {
    ui.horizontal_top(|ui| {
        // the dot in its own narrow cell, the usual gap to the text (14 pt to the text as before)
        ui.spacing_mut().item_spacing.x = lr::ITEM_GAP;
        let (r, _) = ui.allocate_exact_size(Vec2::new(14.0 - lr::ITEM_GAP, 16.0), egui::Sense::hover());
        ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, "·", egui::FontId::proportional(12.0), lr::TEXT_DIM());
        ui.vertical(|ui| {
            ui.set_max_width(ui.available_width().min(CARD_MEASURE));
            card_text(ui, text, crate::lr::gray(0xd0), 12.0);
        });
    });
    ui.add_space(5.0);
}

/// Title of the info modal: the name without the film type it repeats from the subtitle.
fn card_title(k: &InfoCard) -> String {
    let mut name = k.name.split(',').next().unwrap_or(&k.name).trim().to_string();
    for suffix in ["Black and White Negative Film", "Black and White Reversal Film", "Color Negative Film", "Colour Negative Film", "Negative Film", "Reversal Film", "Professional"] {
        if let Some(stripped) = name.strip_suffix(suffix) {
            name = stripped.trim().to_string();
        }
    }
    if name.is_empty() { k.name.clone() } else { name }
}

/// Info modal: text in the app's font, always left aligned.
fn card_text(ui: &mut egui::Ui, text: &str, color: Color32, size: f32) {
    ui.add(egui::Label::new(egui::RichText::new(text).font(egui::FontId::proportional(size)).color(color)).wrap());
}

/// Info modal: list under a heading.
fn card_list(ui: &mut egui::Ui, title: &str, entries: &[String]) {
    if entries.is_empty() {
        return;
    }
    card_heading(ui, title);
    for e in entries {
        card_item(ui, e);
    }
}

/// Info modal: aligned key/value rows.
fn card_rows(ui: &mut egui::Ui, rows: &[(String, String)]) {
    // key column and the usual gap to the value (134 pt to the value as before)
    const KEY_W: f32 = 134.0 - lr::ITEM_GAP;
    let w = ui.available_width();
    for (n, (key, value)) in rows.iter().enumerate() {
        let top = ui.cursor().top();
        ui.add_space(5.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = lr::ITEM_GAP;
            let (r, _) = ui.allocate_exact_size(Vec2::new(KEY_W, 16.0), egui::Sense::hover());
            ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, key, egui::FontId::proportional(11.0), lr::TEXT_DIM());
            ui.vertical(|ui| {
                ui.set_max_width(ui.available_width());
                card_text(ui, value, crate::lr::gray(0xd8), 11.5);
            });
        });
        ui.add_space(5.0);
        let y = ui.cursor().top() - 0.5;
        if n + 1 < rows.len() {
            ui.painter().line_segment([Pos2::new(ui.min_rect().left(), y), Pos2::new(ui.min_rect().left() + w, y)], Stroke::new(1.0, CARD_LINE()));
        }
        let _ = top;
    }
}

/// What follows from choosing a film (every way of choosing one calls this before the stock changes):
/// - the treatment: a black-and-white film sets black & white, leaving a black-and-white film for a colour film sets
///   colour again; a colour film chosen while the photo is treated as black & white without such a film keeps that;
///   (the film is still exposed from the layers of a Merrill photo, see `develop::analog`);
/// - the format: a film switched on from "off" starts at the default format (35 mm) unless another one was chosen
///   before; 60 mm was the stored default up to 1.10, so only that value is taken as "not chosen".
pub(crate) fn film_chosen(s: &mut develop::Settings, new_stock: &str) {
    let is_bw = |id: &str| film::stock(id).is_some_and(|f| f.monochrome);
    let was_bw_film = s.film.is_active() && is_bw(&s.film.stock);
    if is_bw(new_stock) {
        develop::process::set_monochrome(s, true);
        s.mono_film_from_layers = true;
    } else if was_bw_film {
        develop::process::set_monochrome(s, false);
    }
    if !s.film.is_active() && s.film.format_mm == film::OLD_DEFAULT_FORMAT_MM {
        s.film.format_mm = FilmSettings::default().format_mm;
    }
}

/// Select a film (like a click in the shelf): paper, development, grade and push to the film's defaults.
pub(crate) fn set_film(s: &mut develop::Settings, id: Option<String>) {
    match id {
        Some(id) => {
            film_chosen(s, &id);
            s.film.active = true;
            s.film.stock = id;
            s.film.paper = None;
            s.film.film_dev = 0.0;
            s.film.paper_grade = -1.0;
            s.film.push = 0.0;
        }
        None => s.film.active = false,
    }
}

/// Row in the film shelf: the whole photo small with this film, name, characterisation, sign of the kind of film
/// (opens the info card). Returns: (clicked, sign clicked, visible, hovered).
/// `waiting`: the tile of this film is still being computed (a placeholder instead of an empty, black field).
pub(crate) fn shelf_row(ui: &mut egui::Ui, stock: Option<&film::StockInfo>, id: &str, tex: Option<&egui::TextureHandle>, waiting: bool, name: &str, sub: &str, active: bool) -> (bool, bool, bool, bool) {
    use crate::darkroom_shelf::{FIELD, ROW_H, SIGN_W};
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width() - LIST_SCROLL_GAP, ROW_H), egui::Sense::click());
    let visible = ui.is_rect_visible(r);
    if visible {
        let p = ui.painter();
        list_row_background(p, r, active, resp.hovered());
        let ppp = ui.ctx().pixels_per_point();
        let snap = |v: f32| (v * ppp).round() / ppp;
        let thumb_rect = Rect::from_min_size(Pos2::new(snap(r.left() + 4.0), snap(r.top() + (ROW_H - FIELD.y) / 2.0)), FIELD);
        p.rect_filled(thumb_rect, 0.0, lr::PANEL_DARK());
        if let Some(t) = tex {
            crate::darkroom_shelf::paint_tile(p, thumb_rect, t, ppp);
        } else if waiting {
            crate::darkroom_shelf::paint_waiting(p, thumb_rect, ui.input(|i| i.time));
        }
        let text_x = thumb_rect.right() + 10.0;
        let width = r.right() - text_x - SIGN_W;
        // a long name takes a second line (narrow column) instead of losing its end (the ISO number); the
        // characterisation then has one line, else two
        let mut job = egui::text::LayoutJob::simple(name.to_string(), egui::TextStyle::Body.resolve(ui.style()), if active { crate::lr::TEXT_STRONG() } else { lr::TEXT() }, width);
        job.wrap = egui::text::TextWrapping { max_width: width, max_rows: 2, break_anywhere: false, overflow_character: Some('…') };
        let g = p.layout_job(job);
        let name_rows = g.rows.len().max(1);
        let name_h = g.size().y;
        p.galley(Pos2::new(text_x, r.top() + if name_rows > 1 { 3.0 } else { 5.0 }), g, crate::lr::TEXT_STRONG());
        let mut job = egui::text::LayoutJob::simple(sub.to_string(), egui::FontId::proportional(10.0), lr::TEXT_DIM(), width);
        job.wrap = egui::text::TextWrapping { max_width: width, max_rows: if name_rows > 1 { 1 } else { 2 }, break_anywhere: false, overflow_character: Some('…') };
        let g = p.layout_job(job);
        let sub_y = if name_rows > 1 { r.top() + 3.0 + name_h + 1.0 } else { r.top() + 21.0 };
        p.galley(Pos2::new(text_x, sub_y), g, lr::TEXT_DIM());
    }
    let q = match stock {
        Some(s) => crate::darkroom_shelf::sign_button(ui, r, ui.scope_id().with(("dk-info", id)), crate::darkroom_shelf::format_of(s), crate::darkroom_shelf::color_of(s)),
        None => question_mark(ui, Pos2::new(r.right() - 8.0 - 9.0, r.center().y), ui.scope_id().with(("dk-info", id))),
    };
    (resp.clicked() && !q, q, visible, resp.hovered() && !q)
}

/// Row in the paper list: the paper's characteristic curves small, name, characterisation and the sign of its kind
/// (opens the info card). Returns: (clicked, sign clicked).
pub(crate) fn paper_row(ui: &mut egui::Ui, p: &film::StockInfo, card: Option<&InfoCard>, sub: &str, active: bool) -> (bool, bool) {
    let narrow = ui.available_width() < 200.0;
    let row_width = (ui.available_width() - LIST_SCROLL_GAP).max(0.0);
    let name_width = if narrow { row_width - 10.0 - crate::darkroom_shelf::SIGN_W } else { row_width - 86.0 - crate::darkroom_shelf::SIGN_W };
    let pa = ui.painter();
    let mut job = egui::text::LayoutJob::simple(paper_short_name(&p.name), egui::TextStyle::Body.resolve(ui.style()), if active { crate::lr::TEXT_STRONG() } else { lr::TEXT() }, name_width.max(0.0));
    job.wrap.max_rows = 2;
    let name = pa.layout_job(job);
    let name_h = name.size().y;
    let row_height = if narrow { 5.0 + name_h + 5.0 + 54.0 + 5.0 } else { 64.0 };
    let (r, resp) = ui.allocate_exact_size(Vec2::new(row_width, row_height), egui::Sense::click());
    let pa = ui.painter();
    list_row_background(pa, r, active, resp.hovered());
    let curve_y = if narrow { r.top() + 5.0 + name_h + 5.0 } else { r.top() + 5.0 };
    let curve = Rect::from_min_size(Pos2::new(r.left() + 5.0, curve_y), Vec2::new(72.0, 54.0));
    if let Some(k) = card {
        let center = k.characteristic_curves.len() / 2;
        draw(pa, curve, &k.characteristic_curves, (-1.5, 1.5), (0.0, 2.4), false, Some(center), false);
    }
    let tx = r.left() + 86.0;
    pa.galley(Pos2::new(if narrow { r.left() + 5.0 } else { tx }, r.top() + 5.0), name, crate::lr::TEXT_STRONG());
    // Below the name on wide rows; beside the curve when the name uses the full width.
    let width = (r.right() - tx - crate::darkroom_shelf::SIGN_W).max(0.0);
    let mut job = egui::text::LayoutJob::simple(sub.to_string(), egui::FontId::proportional(10.0), lr::TEXT_DIM(), width);
    job.wrap = egui::text::TextWrapping { max_width: width, max_rows: 2, break_anywhere: false, overflow_character: Some('…') };
    let g = pa.layout_job(job);
    pa.galley(Pos2::new(tx, if narrow { curve_y } else { r.top() + 6.0 + name_h }), g, lr::TEXT_DIM());
    let q = crate::darkroom_shelf::sign_button(ui, r, ui.scope_id().with(("dk-papier-info", &p.id)), crate::darkroom_shelf::format_of(p), crate::darkroom_shelf::color_of(p));
    (resp.clicked() && !q, q)
}

/// Section "Foveon" (Sigma-Analog): black-and-white film exposed directly from the three sensor layers, grain instead
/// of sensor noise. Always shown with an active film (fixed place, no layout jump); greyed out with the reason as tooltip
/// where it does not apply (other cameras, colour film).
fn foveon_section(ui: &mut egui::Ui, parts: &Parts, s: &mut develop::Settings, cal: Option<&develop::CalFacts>) {
    let reason = develop::analog::unavailable_reason(cal, s);
    let grain_reason = develop::analog::grain_balance_reason(cal, s);
    let d = FilmSettings::default();
    let changed = s.film.layer_exposure != d.layer_exposure || s.film.grain_balance != d.grain_balance;
    let weights = cal.and_then(|c| develop::analog::weights(c, s));
    // the section carries the name and the "?" card (help::for_section), no subheading of its own
    if parts.part(ui, "sigma_analog", "Sigma-Analog", PartOptions { modified: changed, ..Default::default() }, |ui| {
        let row = |ui: &mut egui::Ui, on: &mut bool, label: &str, tip: &str, reason: Option<&str>| {
            let r = ui.add_enabled_ui(reason.is_none(), |ui| lr::switch_label(ui, on, label)).inner;
            let hover = ui.interact(r.rect, ui.id().with(("foveon-tip", label)), egui::Sense::hover());
            lr::hover_tip(ui, &hover, reason.unwrap_or(tip));
        };
        // black & white edits stored before 1.12.3 have the switch on without its effect: shown off, a click turns it on
        let mut layers = s.film.layer_exposure && (!s.monochrome || s.mono_film_from_layers);
        let before = layers;
        row(ui, &mut layers, "Aus den Sensorschichten belichten", "Der Film sieht direkt die drei Foveon-Schichten: filmgetreue Grautöne", reason);
        if layers != before {
            s.film.layer_exposure = layers;
            s.mono_film_from_layers = layers;
        }
        row(ui, &mut s.film.grain_balance, "Korn gleicht Sensorrauschen aus", "Weniger Filmkorn, wo das Foto schon rauscht; bei Farbfilm auch weniger Farbrauschen", grain_reason);
        // the weights of the layers, so that the effect stays visible (always one line: no layout jump)
        let text = match weights {
            Some(w) => crate::trf!("oben {o} · Mitte {m} · unten {u}", o = decimal_comma(w.w[2], 2), m = decimal_comma(w.w[1], 2), u = decimal_comma(w.w[0], 2)),
            None => " ".to_string(),
        };
        let r = ui.add(egui::Label::new(egui::RichText::new(text).font(egui::FontId::monospace(10.5)).color(lr::ACCENT())).truncate());
        lr::hover_tip(ui, &r, "Anteil der drei Sensorschichten an der Belichtung des Films");
    }) {
        s.film.layer_exposure = d.layer_exposure;
        s.mono_film_from_layers = d.layer_exposure;
        s.film.grain_balance = d.grain_balance;
    }
}

/// Slider (value as f32, default `def`).
pub(crate) fn slider(ui: &mut egui::Ui, label: &str, x: &mut f32, r: std::ops::RangeInclusive<f64>, def: f32, step: f64) {
    let mut t = *x as f64;
    if lr::slider(ui, label, &mut t, r, def as f64, step) {
        *x = t as f32;
    }
}

/// Narrow section heading (capitals, letter-spaced).
pub(crate) fn header(ui: &mut egui::Ui, text: &str) {
    let g = lr::caps(ui.painter(), text, lr::semibold(lr::UI_SIZE), crate::lr::gray(0xe2));
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), egui::Sense::hover());
    ui.painter().galley(Pos2::new(r.left(), r.center().y - g.size().y / 2.0), g, crate::lr::gray(0xe2));
}

impl App {
    /// Is the darkroom active (only in the single image view)? Independent of the photo being loaded: while the next
    /// photo loads (or a photo cannot be developed) the darkroom keeps its layout and shows its own empty state, so
    /// the window never flickers to Develop and back (`current_area` asks this).
    pub(crate) fn darkroom_active(&self) -> bool {
        self.darkroom.active && self.tab == Tab::Develop
    }

    /// Open the darkroom (from Develop or the library).
    pub(crate) fn enter_darkroom(&mut self) {
        if !self.has_photo() || crate::browser::desktop_only(crate::menu::Cmd::Darkroom) {
            return;
        }
        if self.active_unreachable() {
            self.status = crate::tr("Original nicht erreichbar").into();
            return;
        }
        self.remember_photos();
        if self.in_grid() {
            self.to_single_image();
        }
        // crop, picker, measuring field and the photo modes belong to Develop
        self.end_photo_modes();
        self.tab = Tab::Develop;
        self.profile_browser = false;
        self.darkroom.active = true;
        self.darkroom.image_only = false;
    }

    /// One part of the darkroom on/off (F6/F7/F8, edge strips). Out of "image only" (⇧Tab) the part toggled comes back
    /// alone, the others stay hidden, as after ⇧Tab and F7 in Develop.
    pub(crate) fn darkroom_toggle_part(&mut self, part: Part) {
        if self.darkroom.image_only {
            self.darkroom.image_only = false;
            self.darkroom_left_open = false;
            self.darkroom.right_closed = true;
            self.show_filmstrip = false;
        }
        match part {
            Part::Strip => self.show_filmstrip = !self.show_filmstrip,
            Part::Left => {
                if self.darkroom_left_open || self.request_panel_space(crate::panel_width::Panel::Left) {
                    self.darkroom_left_open = !self.darkroom_left_open;
                }
            }
            Part::Right => {
                if !self.darkroom.right_closed || self.request_panel_space(crate::panel_width::Panel::Right) {
                    self.darkroom.right_closed = !self.darkroom.right_closed;
                    if self.darkroom.right_closed {
                        // the brush belongs to the tab Dodge: closing the fach ends it
                        crate::masks_ui::finish(&self.egui_ctx);
                    }
                }
            }
        }
    }

    /// Back to "Develop".
    pub(crate) fn leave_darkroom(&mut self) {
        self.darkroom.compare.adopt();
        self.darkroom.active = false;
        self.darkroom.image_only = false;
        self.contact_view(false);
        self.darkroom.map = None;
        // the shared drawing tool (dodge) must not keep changing masks in the Develop image
        crate::masks_ui::finish(&self.egui_ctx);
    }

    /// Darkroom keys, before all other shortcuts: ⇧D on/off, F6 thumbnail strip, Tab "Image only",
    /// Esc closes inner layers only (the key is consumed so that Esc does not also jump to the grid).
    pub(crate) fn darkroom_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() || self.lib.import_open() || crate::key_scope::window_above(ctx) || self.slideshow.takes_window() || self.tab == Tab::Library {
            return;
        }
        if crate::shortcuts::pressed(ctx, "darkroom") {
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::D));
            let to = if self.darkroom.active { crate::area_nav::Area::Photos } else { crate::area_nav::Area::Darkroom };
            self.switch_area(to);
            return;
        }
        if !self.darkroom_active() {
            return;
        }
        let none_mods = egui::Modifiers::NONE;
        // F6 / F7 / F8 as in Develop: filmstrip, film list, tray (also out of "image only")
        for (key, part) in [(egui::Key::F6, Part::Strip), (egui::Key::F7, Part::Left), (egui::Key::F8, Part::Right)] {
            if ctx.input_mut(|i| i.consume_key(none_mods, key)) && !self.reveal_from_preview(ctx, crate::full_preview::Reveal::All) {
                self.darkroom_toggle_part(part);
            }
        }
        if crate::shortcuts::pressed(ctx, "dk_contact") {
            self.contact_view_toggle();
        }
        // Tab is already intercepted by the app's input hook (Tab belongs to the panels)
        if let Some(shift) = self.tab_pressed.take() {
            if !self.reveal_from_preview(ctx, crate::full_preview::Reveal::All) {
                self.toggle_panels(shift);
            }
        }
        // while a section is dragged Escape belongs to the drag (it cancels it, `section_dock`): leaving the darkroom
        // then took the tray away under the held section and the drag never ended (monkey test, section_fuzz.rs)
        let drag = crate::sections::interact::consumes_escape();
        // Esc that a text field, popup or card took (escape_guard.rs) ends nothing else
        let widget = crate::escape_guard::widget_took(ctx);
        if self.crop_mode.is_none() && !self.measure && !self.wb_picker && !drag && !widget && ctx.input_mut(|i| i.consume_key(none_mods, egui::Key::Escape)) {
            // one layer per Esc: contact sheet, A | B / without film, the dodge brush; never the darkroom itself
            let layer = if self.darkroom.contact.an {
                self.contact_view(false);
                "darkroom paper comparison"
            } else if self.darkroom.compare.mode != crate::darkroom_compare::Mode::Off {
                self.darkroom_choose_view(0);
                "darkroom comparison (A | B / without film)"
            } else if crate::masks_ui::finish(ctx) {
                "darkroom dodge brush"
            } else if self.full_preview_on() {
                self.leave_full_preview(ctx, "Esc");
                "full preview"
            } else if self.escape_full_screen(ctx) {
                // as in the single view: the full screen is the outermost layer
                "app fullscreen"
            } else {
                // Esc never leaves the darkroom (no "where to?"); the way out is the library
                // button of the rail (or the module tabs and the shortcut of the area)
                "darkroom: no open layer, stays"
            };
            crate::escape_guard::trace(layer);
        }
    }

    /// Select the darkroom view (0 Single, 1 Compare, 2 Paper comparison); only one at a time.
    pub(crate) fn darkroom_choose_view(&mut self, target: usize) {
        let Some(index) = self.current.as_ref().map(|c| c.index) else { return };
        let sheet = self.darkroom.contact.an;
        let war = (self.darkroom.compare.mode != crate::darkroom_compare::Mode::Off, sheet);
        // switch everything off, then switch on the requested view
        match self.darkroom.compare.mode {
            crate::darkroom_compare::Mode::Off => {}
            crate::darkroom_compare::Mode::NoFilm => self.darkroom.compare.adopt(),
            crate::darkroom_compare::Mode::AB => {
                let mut s = self.entries[index].settings.clone();
                self.darkroom.compare.switch_off(&mut s);
                self.entries[index].settings = s;
            }
        }
        self.contact_view(false);
        self.darkroom.recipes.message.clear();
        match target {
            1 if !war.0 => self.darkroom.compare.without_film(),
            2 if !war.1 => self.contact_view(true),
            _ => {}
        }
    }

    /// Film sliders: development, push/pull, contrast, grain, halation, taking filter.
    /// The film's sections of the darkroom tray "Negativ" (with an active film), handed to the tray's dispatch
    /// (`sections::dispatch`): Sigma-Analog, development, grain & halation, tint, taking filter.
    pub(crate) fn darkroom_film_parts(&mut self, ui: &mut egui::Ui, parts: &Parts, index: usize) {
        if !self.entries[index].settings.film.is_active() {
            return;
        }
        let d = FilmSettings::default();
        if self.entries[index].path.extension().is_some_and(|e| e.eq_ignore_ascii_case("x3f")) {
            let cal = self.current.as_ref().map(|c| c.loaded.cal.clone());
            foveon_section(ui, parts, &mut self.entries[index].settings, cal.as_deref());
        }
        // Development
        let info = film::stock(&self.entries[index].settings.film.stock).cloned();
        let ei_text = film::development_info(&self.entries[index].settings.film).map(|i| match (i.ei, i.minutes) {
            (Some(ei), Some(min)) => format!("EI {ei:.0} · {} min", decimal_comma(min as f32, 1).trim_end_matches(",0")),
            (Some(ei), None) => format!("EI {ei:.0}"),
            (None, Some(min)) => format!("{} min", decimal_comma(min as f32, 1).trim_end_matches(",0")),
            _ => String::new(),
        });
        let f = &mut self.entries[index].settings.film;
        let develop_changed = f.film_dev != d.film_dev || f.push != d.push || f.film_gamma != d.film_gamma || f.exposure != d.exposure;
        if parts.part(ui, "entwicklung", "Entwicklung", PartOptions { modified: develop_changed, open_at_start: true, ..Default::default() }, |ui| {
            if let Some(si) = info.as_ref().filter(|i| i.family.len() > 1) {
                let l: Vec<(f32, String)> = std::iter::once((0.0, "Std".to_string())).chain(si.family.iter().map(|&t| (t, format!("{t}")))).collect();
                let o: Vec<(f32, &str)> = l.iter().map(|(t, n)| (*t, n.as_str())).collect();
                lr::labeled_segmented(ui, "Zeit (min)", &mut f.film_dev, &o, lr::SegRow { pad: 6.0, ..lr::SegRow::DEFAULT });
                ui.add_space(lr::SLIDER_AIR);
            }
            slider(ui, "Push / Pull", &mut f.push, -2.0..=3.0, 0.0, 0.25);
            if let Some(t) = ei_text.as_deref().filter(|t| !t.is_empty()) {
                ui.label(egui::RichText::new(t).font(egui::FontId::monospace(10.5)).color(lr::ACCENT()));
                ui.add_space(lr::SLIDER_AIR + 2.0);
            }
            slider(ui, "Filmkontrast", &mut f.film_gamma, 0.5..=1.5, 1.0, 0.01);
            slider(ui, "Filmbelichtung", &mut f.exposure, -3.0..=3.0, 0.0, 0.05);
        }) {
            f.film_dev = d.film_dev;
            f.push = d.push;
            f.film_gamma = d.film_gamma;
            f.exposure = d.exposure;
        }
        // Grain & halation
        let f = &mut self.entries[index].settings.film;
        let grain_changed = f.grain != d.grain || f.grain_size != d.grain_size || f.grain_model != d.grain_model || f.halation != d.halation || f.format_mm != d.format_mm;
        if parts.part(ui, "korn_lichthof", "Korn", PartOptions { modified: grain_changed, open_at_start: true, ..Default::default() }, |ui| {
            lr::labeled_segmented(ui, "Format", &mut f.format_mm, &[(35.0, "35 mm"), (60.0, "6×6"), (120.0, "4×5")], lr::SegRow::DEFAULT);
            ui.add_space(lr::SLIDER_AIR + 2.0);
            slider(ui, "Korn", &mut f.grain, 0.0..=2.0, 1.0, 0.01);
            slider(ui, "Korngröße", &mut f.grain_size, 0.5..=3.0, 1.0, 0.01);
            slider(ui, "Lichthof", &mut f.halation, 0.0..=3.0, 1.0, 0.01);
            // grain model: always visible (no layout jump), greyed out without grain
            lr::locked(ui, crate::lock_reason::needs(f.grain, "Korn").as_deref(), |ui| {
                let mut model = film::grain_model(f);
                let tips = ["Korngröße überall gleich, wie im Filmmodell spektrafilm", "Korn wie bei echtem Film: gröber in den Schatten, feiner in den Lichtern (an Filmscans gemessen)"];
                // R1: a choice of segments gets its label in the same row (the full name as tooltip)
                ui.add_space(lr::SLIDER_AIR);
                let row = ui.scope(|ui| {
                    let opts = [(film::GRAIN_EVEN, "Gleichmäßig"), (film::GRAIN_FILM, "Wie Film")];
                    lr::labeled_segmented(ui, "Kornverlauf", &mut model, &opts, lr::SegRow { tips: &tips, pad: 6.0, ..lr::SegRow::DEFAULT })
                });
                if row.inner {
                    f.grain_model = model.to_string();
                }
                let label = ui.interact(egui::Rect::from_min_size(row.response.rect.min, Vec2::new(96.0, 16.0)), ui.id().with("grain-model-label"), egui::Sense::hover());
                lr::hover_tip(ui, &label, "Korngröße je Helligkeit");
                ui.add_space(lr::SLIDER_AIR + 2.0);
            });
        }) {
            f.grain = d.grain;
            f.grain_size = d.grain_size;
            f.grain_model = d.grain_model.clone();
            f.halation = d.halation;
            f.format_mm = d.format_mm;
        }
        // Tint
        let f = &mut self.entries[index].settings.film;
        let tint_changed = f.green_tune != d.green_tune || f.blue_tune != d.blue_tune;
        if parts.part(ui, "farbton", "Farbton", PartOptions { modified: tint_changed, ..Default::default() }, |ui| {
            slider(ui, "Grün", &mut f.green_tune, -1.0..=1.0, 0.0, 0.05);
            slider(ui, "Blau", &mut f.blue_tune, -1.0..=1.0, 0.0, 0.05);
        }) {
            f.green_tune = d.green_tune;
            f.blue_tune = d.blue_tune;
        }
        // Taking filter
        let f = &mut self.entries[index].settings.film;
        if parts.part(ui, "aufnahmefilter", "Aufnahmefilter", PartOptions { modified: !f.taking_filter.is_empty(), ..Default::default() }, |ui| {
            // a menu instead of a list of all filters
            let shown = if f.taking_filter.is_empty() { crate::tr("Standard").to_string() } else if f.taking_filter == "none" { crate::tr("Keiner").to_string() } else { film::filter_list().iter().find(|fi| fi.id == f.taking_filter).map(|fi| crate::tr(fi.name).to_string()).unwrap_or_default() };
            lr::combo("dk-taking-filter").width(ui.available_width() - 8.0).selected_text(shown).show_ui(ui, |ui| {
                if ui.selectable_label(f.taking_filter.is_empty(), crate::tr("Standard")).clicked() {
                    f.taking_filter.clear();
                }
                if ui.selectable_label(f.taking_filter == "none", crate::tr("Keiner")).clicked() {
                    f.taking_filter = "none".to_string();
                }
                for fi in film::filter_list() {
                    if ui.selectable_label(f.taking_filter == fi.id, crate::tr(fi.name)).clicked() {
                        f.taking_filter = fi.id.to_string();
                    }
                }
            });
            if !f.taking_filter.is_empty() && f.taking_filter != "none" {
                slider(ui, "Filterstärke", &mut f.taking_filter_amount, 0.0..=1.0, 1.0, 0.01);
            }
        }) {
            f.taking_filter.clear();
            f.taking_filter_amount = d.taking_filter_amount;
        }
        self.darkroom_extended_parts(ui, parts, index);
    }

    /// Paper sliders: grade, contrast, tone, matte.
    pub(crate) fn darkroom_paper_sliders(&mut self, ui: &mut egui::Ui, parts: &Parts, index: usize, fi: &film::StockInfo) {
        let d = FilmSettings::default();
        let f = &mut self.entries[index].settings.film;
        let paper_id = f.paper.clone().or_else(|| fi.default_paper.clone());
        let paper = paper_id.as_deref().and_then(film::stock).cloned();
        let color_paper = fi.monochrome && paper.as_ref().is_some_and(|p| !p.monochrome);
        let changed = f.paper_grade != d.paper_grade || f.paper_gamma != d.paper_gamma || f.paper_tone != d.paper_tone || f.paper_matte != d.paper_matte || (color_paper && (f.print_warmth != d.print_warmth || f.print_tint != d.print_tint));
        if parts.part(ui, "grad_und_papierton", "Gradation", PartOptions { modified: changed, open_at_start: true, ..Default::default() }, |ui| {
            if let Some(pi) = paper.as_ref().filter(|p| p.family.len() > 1) {
                {
                    let multigrade = pi.id.starts_with("ilford_multigrade");
                    let l: Vec<(f32, String)> = std::iter::once((-1.0, "Std".to_string()))
                        .chain(pi.family.iter().map(|&t| (t, if multigrade && t == 0.0 { "00".to_string() } else if multigrade && t == 0.5 { "0".to_string() } else { format!("{t}") })))
                        .collect();
                    // segments narrow themselves so that long grade lists fit the column
                    let opts: Vec<(f32, &str)> = l.iter().map(|(v, n)| (*v, n.as_str())).collect();
                    lr::labeled_segmented(ui, "Grad", &mut f.paper_grade, &opts, lr::SegRow { pad: 5.0, ..lr::SegRow::DEFAULT });
                }
            }
            slider(ui, "Papierkontrast", &mut f.paper_gamma, 0.5..=1.5, 1.0, 0.01);
            if fi.monochrome {
                lr::locked(ui, color_paper.then_some(crate::tr("Nur auf Schwarzweißpapier")), |ui| {
                    slider(ui, "Papierton", &mut f.paper_tone, -1.0..=1.0, 0.0, 0.01);
                });
                // Black & white film on color paper: tone via the enlarger's yellow/magenta filters
                // the subheading sits in its own child ui: give it the gap here
                ui.add_space((lr::SUBHEAD_GAP - ui.spacing().item_spacing.y).max(0.0));
                lr::locked(ui, (!color_paper).then_some(crate::tr("Nur auf Farbpapier")), |ui| {
                    lr::subheading_with(ui, "Abzugsfarbe", 24.0, |ui| {
                        crate::help::info(ui, "film-abzugsfarbe", "Abzugsfarbe", &crate::help::FILM_PRINT_COLOR);
                    });
                    slider(ui, "Warm ↔ Kühl", &mut f.print_warmth, -2.0..=2.0, 0.0, 0.01);
                    slider(ui, "Grün ↔ Magenta", &mut f.print_tint, -2.0..=2.0, 0.0, 0.01);
                });
            }
            slider(ui, "Papier matt", &mut f.paper_matte, 0.0..=6.0, 0.0, 0.05);
        }) {
            f.paper_grade = d.paper_grade;
            f.paper_gamma = d.paper_gamma;
            f.paper_tone = d.paper_tone;
            f.paper_matte = d.paper_matte;
            if color_paper {
                f.print_warmth = d.print_warmth;
                f.print_tint = d.print_tint;
            }
        }
    }

    /// Info card of a film or paper (dialog): character text, key data, characteristic curves, spectrum.
    pub(crate) fn darkroom_card(&mut self, ctx: &egui::Context) {
        let Some(id) = self.darkroom.map.clone() else { return };
        let Some(k) = self.darkroom.fetch_card(&id) else {
            self.darkroom.map = None;
            return;
        };
        // Which curve currently applies to this photo (development time or paper grade)?
        let active = self.current.as_ref().and_then(|c| self.entries.get(c.index)).map(|e| &e.settings.film).and_then(|f| {
            let fam = film::stock(&id).map(|i| i.family.clone()).unwrap_or_default();
            if fam.is_empty() {
                return None;
            }
            let target = if k.is_paper {
                if f.paper_grade >= 0.0 { f.paper_grade } else if id.starts_with("ilford_multigrade") { 3.0 } else { fam[(fam.len() - 1) / 2] }
            } else if f.stock == id && f.film_dev > 0.0 {
                f.film_dev
            } else {
                fam[(fam.len() - 1) / 2]
            };
            fam.iter().enumerate().min_by(|a, b| (a.1 - target).abs().total_cmp(&(b.1 - target).abs())).map(|(i, _)| i)
        });
        let marker = &self.darkroom.marker;
        let shift = self.darkroom_marker_shift();
        const COLUMN_GAP: f32 = 40.0;
        const SECTION_GAP: f32 = 14.0;
        let modal_w = (ctx.content_rect().width() - 80.0).clamp(640.0, 1040.0);
        let max_h = (ctx.content_rect().height() - 180.0).max(240.0);
        let title = card_title(&k);
        let a = dialog::show(ctx, "dk-karte", &title, modal_w, |ui| {
            // the columns share the width the body really has (the dialog never gets wider than the window, and a
            // scroll bar takes its part), so the right column never runs past the card's edge
            let scroll = ui.spacing().scroll;
            let body_w = ui.available_width() - (scroll.bar_width + scroll.bar_inner_margin + scroll.bar_outer_margin);
            let left_w = ((body_w - COLUMN_GAP) * 0.54).floor();
            let right_w = body_w - COLUMN_GAP - left_w - 16.0;
            egui::ScrollArea::vertical().id_salt("dk-karte-inhalt").max_height(max_h).auto_shrink([false, true]).show(ui, |ui| ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.allocate_ui_with_layout(Vec2::new(left_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(left_w);
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.spacing_mut().item_spacing.y = 2.0;
                let mut sub = Vec::new();
                for t in [&k.maker, &k.type_name] {
                    if !t.is_empty() {
                        sub.push(t.clone());
                    }
                }
                if let Some(iso) = k.iso {
                    sub.push(format!("ISO {iso:.0}"));
                }
                if !sub.is_empty() {
                    card_text(ui, &sub.join(" · "), lr::TEXT_DIM(), 11.5);
                }
                if !k.text.is_empty() {
                    ui.add_space(6.0);
                    ui.scope(|ui| {
                        ui.set_max_width(ui.available_width().min(CARD_MEASURE));
                        card_text(ui, &k.text, crate::lr::gray(0xe0), 12.5);
                    });
                }
                ui.add_space(SECTION_GAP);

                // Data block
                card_heading(ui, "Daten");
                let mut rows: Vec<(String, String)> = Vec::new();
                if k.name != card_title(&k) {
                    rows.push((crate::tr("Name").to_string(), k.name.clone()));
                }
                let process = [k.process.as_str(), k.period.as_str()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
                if !process.is_empty() {
                    rows.push((crate::tr("Prozess").to_string(), process));
                }
                if let Some(rms) = k.rms {
                    rows.push((crate::tr("Körnigkeit (RMS)").to_string(), crate::trf!("{rms} (Datenblatt, Dichte 1,0, Blende 48 µm)", rms = format!("{:.0}", rms))));
                } else if !k.is_paper {
                    rows.push((crate::tr("Körnigkeit (RMS)").to_string(), crate::tr("im Datenblatt nicht angegeben").to_string()));
                }
                rows.push((crate::tr("Höchste Dichte").to_string(), decimal_comma(k.dmax, 1)));
                if !k.spectral_note.is_empty() {
                    rows.push((crate::tr("Spektral").to_string(), k.spectral_note.clone()));
                }
                if !k.additional.is_empty() {
                    rows.push((crate::tr("Angaben").to_string(), k.additional.clone()));
                }
                rows.push((crate::tr("Profil").to_string(), if k.custom { crate::tr("eigen (aus Datenblättern)").to_string() } else { crate::tr("spektrafilm").to_string() }));
                if !k.source.is_empty() {
                    rows.push((crate::tr("Quelle").to_string(), crate::trf!("{a} (Herstellerdatenblatt)", a = k.source)));
                }
                card_rows(ui, &rows);

                if !k.suitable.is_empty() || !k.less_suitable.is_empty() {
                    ui.add_space(SECTION_GAP);
                    let half = ((left_w - 20.0) / 2.0).floor();
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 20.0;
                        let top = ui.cursor().top();
                        let mid = ui.cursor().left() + half + 10.0;
                        ui.painter().line_segment([Pos2::new(mid, top + 4.0), Pos2::new(mid, top + 4.0 + 18.0 * (k.suitable.len().max(k.less_suitable.len()) as f32 + 1.4))], Stroke::new(1.0, CARD_LINE()));
                        for (title, list) in [("Gut für", &k.suitable), ("Weniger geeignet", &k.less_suitable)] {
                            ui.allocate_ui_with_layout(Vec2::new(half, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                                ui.set_width(half);
                                ui.spacing_mut().item_spacing.y = 2.0;
                                card_list(ui, title, list);
                            });
                        }
                    });
                }
                if !k.tips.is_empty() {
                    ui.add_space(SECTION_GAP);
                    card_list(ui, "Tipps für graineo", &k.tips);
                }
                if !k.facts.is_empty() {
                    ui.add_space(SECTION_GAP);
                    let facts: Vec<String> = k.facts.iter().map(|(t, _)| t.clone()).collect();
                    card_list(ui, "Wissenswertes", &facts);
                }
                let mut sources: Vec<&str> = Vec::new();
                for (_, q) in &k.facts {
                    if !q.is_empty() && !sources.contains(&q.as_str()) {
                        sources.push(q);
                    }
                }
                if !sources.is_empty() {
                    ui.add_space(SECTION_GAP);
                    card_heading(ui, "Quellen");
                    for q in sources {
                        card_text(ui, q, lr::TEXT_DIM(), 10.0);
                    }
                }
            });
            ui.add_space(COLUMN_GAP);
            ui.allocate_ui_with_layout(Vec2::new(right_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(right_w);
                ui.spacing_mut().item_spacing.x = 6.0;
            card_heading(ui, if k.is_paper { "Kennlinie je Papiergrad" } else { "Kennlinie je Entwicklungszeit" });
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 170.0), egui::Sense::hover());
            draw(ui.painter(), r, &k.characteristic_curves, (-3.0, 3.0), (0.0, (k.dmax * 1.05).max(1.0).min(4.0).ceil().max(2.0)), true, active, false);
            if !k.is_paper {
                // Live markers: distribution of the photo on the characteristic curve
                marker.draw(ui.painter(), r.shrink2(Vec2::new(0.0, 0.0)), (-3.0, 3.0), shift);
            }
            ui.horizontal_wrapped(|ui| {
                for (i, rh) in k.characteristic_curves.iter().enumerate() {
                    let c = curve_color(i, k.characteristic_curves.len(), Some(i) == active, false);
                    // the gap before an entry, not after the last one: a trailing gap at the end of a full line made
                    // the column wider than its card (the heading below ran past it)
                    if i > 0 {
                        ui.add_space(6.0);
                    }
                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(), 3.5, c);
                    ui.label(egui::RichText::new(&rh.name).small().color(if Some(i) == active { crate::lr::TEXT_STRONG() } else { lr::TEXT_DIM() }));
                }
            });
            ui.label(egui::RichText::new(crate::tr("Belichtung (log, 0 = Mittelgrau) → Dichte")).small().color(lr::TEXT_DIM()));
            if !k.is_paper && marker.filled() > 0 {
                ui.label(egui::RichText::new(crate::tr("Balken: wie viel vom Foto bei dieser Belichtung auf den Film fällt")).small().color(lr::ACCENT()));
            }
            ui.add_space(8.0);
            if !k.spectrum.is_empty() {
                card_heading(ui, "Spektralempfindlichkeit");
                let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 130.0), egui::Sense::hover());
                let (from, to) = spectrum_range(&k.spectrum);
                let lowest = k.spectrum.iter().flat_map(|r| r.points.iter().map(|p| p.1)).fold(0.0f32, f32::min);
                draw(ui.painter(), r, &k.spectrum, (from, to), ((lowest - 0.5).floor().max(-4.0), 0.0), true, None, true);
                if k.spectrum.len() > 1 {
                    ui.horizontal(|ui| {
                        for (i, rh) in k.spectrum.iter().enumerate() {
                            let (dot, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                            ui.painter().circle_filled(dot.center(), 3.5, curve_color(i, k.spectrum.len(), false, true));
                            ui.label(egui::RichText::new(&rh.name).small().color(lr::TEXT_DIM()));
                            ui.add_space(6.0);
                        }
                    });
                }
                ui.label(egui::RichText::new(crate::tr("Wellenlänge (nm) → relative Empfindlichkeit (log)")).small().color(lr::TEXT_DIM()));
            }
            });
            }));
        }, dialog::Buttons::close());
        if a != dialog::Answer::Open {
            self.darkroom.map = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Choosing a film sets the treatment and, from "off", the 35 mm format; a chosen format and a black & white
    /// treatment without a black-and-white film stay.
    #[test]
    fn choosing_a_film_sets_treatment_and_format() {
        if film::stock("kodak_trix_400").is_none() || film::stock("kodak_portra_400").is_none() {
            return; // no film data
        }
        // stored photo of 1.10 without film: 6×6 stored as the old default
        let mut s = develop::Settings::default();
        s.film.format_mm = film::OLD_DEFAULT_FORMAT_MM;
        set_film(&mut s, Some("kodak_trix_400".into()));
        assert!(s.monochrome);
        // … and it is exposed from the layers of the sensor, as in colour
        assert!(s.mono_film_wants_layers());
        assert_eq!(s.film.format_mm, 35.0);
        // B&W film → colour film: colour again; the format stays as it is
        s.film.format_mm = 60.0;
        set_film(&mut s, Some("kodak_portra_400".into()));
        assert!(!s.monochrome);
        assert_eq!(s.film.format_mm, 60.0);
        // black & white chosen by hand, then a colour film: stays black & white
        let mut s = develop::Settings { monochrome: true, ..develop::Settings::default() };
        crate::darkroom::film_chosen(&mut s, "kodak_portra_400");
        assert!(s.monochrome);
        // another format chosen while the film was off stays
        let mut s = develop::Settings::default();
        s.film.format_mm = 120.0;
        set_film(&mut s, Some("kodak_trix_400".into()));
        assert_eq!(s.film.format_mm, 120.0);
    }

    #[test]
    fn short_names() {
        assert_eq!(short_name("Ilford HP5 Plus Black and White Negative Film, ILFOTEC HC"), "Ilford HP5 Plus");
        assert_eq!(short_name("Kodak T-MAX 400 Professional Negative Film (TMY), T-MAX developer"), "Kodak T-MAX 400");
        assert_eq!(paper_short_name("Ilford Multigrade FB Classic (Barytpapier, glänzend), Kontrastgrade 00–5"), "Ilford Multigrade FB Classic");
        assert_eq!(paper_short_name("Kodak Print Film 2302"), "Kodak Print Film 2302");
    }

    #[test]
    fn spectrum_range_rounds_to_50() {
        let r = vec![Series { name: "x".into(), points: vec![(385.0, -1.0), (655.0, -2.0)] }];
        assert_eq!(spectrum_range(&r), (350.0, 700.0));
        assert_eq!(spectrum_range(&[]), (380.0, 700.0));
    }

    #[test]
    fn curve_colors_distinguish_active() {
        assert_ne!(curve_color(1, 4, true, false), curve_color(1, 4, false, false));
        assert_ne!(curve_color(0, 3, false, true), curve_color(2, 3, false, true));
    }

    #[test]
    fn card_cache_returns_same_card() {
        let mut z = State::default();
        let a = z.fetch_card("fujifilm_acros_100_ii");
        let b = z.fetch_card("fujifilm_acros_100_ii");
        assert_eq!(a.is_some(), b.is_some());
        if let Some(k) = a {
            assert_eq!(k.iso, Some(100.0));
            // no missing values (zeros) in the spectrum
            assert!(k.spectrum[0].points.iter().all(|p| p.1 < 0.0 || p.1 == 0.0));
            let (from, to) = spectrum_range(&k.spectrum);
            assert!(from >= 350.0 && to <= 750.0, "{from}–{to}");
        }
        assert!(z.fetch_card("gibt-es-nicht").is_none());
    }

    #[test]
    fn plot_and_row_draw_without_panic() {
        let ctx = egui::Context::default();
        let series = vec![
            Series { name: "a".into(), points: (0..40).map(|i| (-3.0 + i as f32 * 0.15, (i as f32 * 0.07).min(2.0))).collect() },
            Series { name: "b".into(), points: (0..40).map(|i| (-3.0 + i as f32 * 0.15, (i as f32 * 0.05).min(1.8))).collect() },
        ];
        let mut click = (false, false, false, false);
        let output = crate::ui_test::run(&ctx, Default::default(), |ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::new(300.0, 120.0), egui::Sense::hover());
            draw(ui.painter(), r, &series, (-3.0, 3.0), (0.0, 2.0), true, Some(1), false);
            let (r2, _) = ui.allocate_exact_size(Vec2::new(80.0, 50.0), egui::Sense::hover());
            draw(ui.painter(), r2, &series, (-1.5, 1.5), (0.0, 2.4), false, None, false);
            click = shelf_row(ui, None, "test", None, false, "Testfilm mit sehr langem Namen, der abgeschnitten werden muss", "Schwarzweiß · ISO 100", true);
        });
        assert!(!output.shapes.is_empty());
        // without a mouse click neither row nor "?" is triggered
        assert!(!click.0 && !click.1);
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;
    use eframe::App as _;

    fn press(key: egui::Key) -> egui::Event {
        egui::Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers: egui::Modifiers::NONE }
    }

    fn key_event(key: egui::Key, mods: egui::Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers: mods }
    }

    /// Whole window: enter the darkroom, toggles, select a film, leave.
    #[test]
    fn darkroom_in_full_window() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let folder = sysdirs::temp_dir().join(format!("graineo-dunkelkammer-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&folder).unwrap();
        image::RgbImage::from_pixel(1800, 1200, image::Rgb([110, 80, 60])).save(folder.join("sample.png")).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let _app_lock = crate::ui_test::app_lock();
        let mut a = App::new(&cc);
        a.open_folder_inner(folder);
        a.to_single_image();
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while a.current.as_ref().is_none_or(|c| c.texture.is_none()) || a.loading.is_some() {
            a.handle_results(&ctx);
            a.schedule(0.0);
            assert!(sysdirs::clock::Instant::now() < deadline);
            sysdirs::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut clock = 10.0;
        let mut frame = |a: &mut App, events: Vec<egui::Event>| {
            clock += 0.5;
            let mut input = egui::RawInput {
                time: Some(clock),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 1000.0))),
                events,
                ..Default::default()
            };
            a.raw_input_hook(&ctx, &mut input);
            let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        };
        frame(&mut a, vec![]);
        frame(&mut a, vec![]);
        assert!(!a.darkroom_active(), "without a call it stays in Develop");

        // enter: film list on the left, rail and tray on the right, image narrower
        a.enter_darkroom();
        frame(&mut a, vec![]);
        frame(&mut a, vec![]);
        assert!(a.darkroom_active() && a.tab == Tab::Develop);
        let wide = a.image_rect.expect("image in the darkroom").width();
        assert!(wide <= 1400.0 - 2.0 * crate::panel_width::LEFT.std + 1.0, "image width {wide}");
        assert!(wide > 100.0, "image must still be visible: {wide}");

        // the filmstrip is always there (F6 hides it as in Develop); Tab: image only
        assert!(a.show_filmstrip);
        frame(&mut a, vec![key_event(egui::Key::Tab, egui::Modifiers::NONE)]);
        frame(&mut a, vec![press(egui::Key::Tab)]);
        assert!(a.darkroom.image_only, "Tab: image only");
        let wide_only = a.image_rect.expect("image").width();
        assert!(wide_only > wide + 200.0, "without side panels the image is wider: {wide_only} vs {wide}");
        frame(&mut a, vec![key_event(egui::Key::Tab, egui::Modifiers::NONE)]);
        frame(&mut a, vec![press(egui::Key::Tab)]);
        assert!(!a.darkroom.image_only);

        // ⇧Tab: image only and back; the info bar then names the file (no filmstrip header)
        frame(&mut a, vec![key_event(egui::Key::Tab, egui::Modifiers::SHIFT)]);
        frame(&mut a, vec![]);
        assert!(a.darkroom.image_only && !a.strip_visibility().header());
        frame(&mut a, vec![key_event(egui::Key::Tab, egui::Modifiers::SHIFT)]);
        frame(&mut a, vec![]);
        assert!(!a.darkroom.image_only && a.strip_visibility().header());
        // F7 / F8 / F6 as in Develop
        frame(&mut a, vec![key_event(egui::Key::F7, egui::Modifiers::NONE)]);
        assert!(!a.darkroom_left_open);
        frame(&mut a, vec![key_event(egui::Key::F7, egui::Modifiers::NONE)]);
        assert!(a.darkroom_left_open);
        frame(&mut a, vec![key_event(egui::Key::F8, egui::Modifiers::NONE)]);
        assert!(a.darkroom.right_closed);
        frame(&mut a, vec![key_event(egui::Key::F8, egui::Modifiers::NONE)]);
        assert!(!a.darkroom.right_closed);
        // out of image only F7 brings the film list back alone
        frame(&mut a, vec![key_event(egui::Key::Tab, egui::Modifiers::SHIFT)]);
        frame(&mut a, vec![key_event(egui::Key::F7, egui::Modifiers::NONE)]);
        assert!(!a.darkroom.image_only && a.darkroom_left_open && a.darkroom.right_closed && !a.show_filmstrip);
        // the edge strips go the same way
        a.darkroom.image_only = true;
        a.darkroom_toggle_part(Part::Right);
        assert!(!a.darkroom.image_only && !a.darkroom.right_closed && !a.darkroom_left_open);
        (a.darkroom_left_open, a.show_filmstrip) = (true, true);

        // select a film: the same settings as in "Develop"
        if !develop::film::films().is_empty() {
            a.darkroom.test_film("kodak_trix_400");
            frame(&mut a, vec![]);
            frame(&mut a, vec![]);
            let i = a.current.as_ref().unwrap().index;
            let f = &a.entries[i].settings.film;
            assert!(f.is_active() && f.stock == "kodak_trix_400");
        }

        // ⇧D leaves, ⇧D enters again, Esc never leaves the darkroom (nor jumps to the grid)
        frame(&mut a, vec![key_event(egui::Key::D, egui::Modifiers::SHIFT)]);
        assert!(!a.darkroom.active, "⇧D leaves the darkroom");
        frame(&mut a, vec![press(egui::Key::D)]);
        frame(&mut a, vec![key_event(egui::Key::D, egui::Modifiers::SHIFT)]);
        assert!(a.darkroom_active(), "⇧D opens the darkroom");
        frame(&mut a, vec![press(egui::Key::D)]);
        frame(&mut a, vec![key_event(egui::Key::Escape, egui::Modifiers::NONE)]);
        assert!(a.darkroom_active() && !a.in_grid(), "Esc without an open layer stays in the darkroom");
        // F: photo only; Esc ends it (and only it), the darkroom stays
        frame(&mut a, vec![key_event(egui::Key::F, egui::Modifiers::NONE)]);
        frame(&mut a, vec![press(egui::Key::F)]);
        assert!(a.full_preview_on() && a.darkroom.image_only, "F shows only the photo");
        frame(&mut a, vec![key_event(egui::Key::Escape, egui::Modifiers::NONE)]);
        assert!(!a.full_preview_on() && !a.darkroom.image_only && a.darkroom_active(), "Esc ends photo only");
        // to the grid: the darkroom has ended
        a.enter_darkroom();
        a.to_grid();
        assert!(!a.darkroom.active);
    }

    /// Compare in the whole window: without film, A | B with remember, swap, keep and restore.
    #[test]
    fn compare_in_full_window() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        if develop::film::films().is_empty() {
            return;
        }
        let folder = sysdirs::temp_dir().join(format!("graineo-dk-vergleich-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&folder).unwrap();
        image::RgbImage::from_fn(1800, 1200, |x, y| image::Rgb([(x / 8) as u8, (y / 6) as u8, 90])).save(folder.join("sample.png")).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let _app_lock = crate::ui_test::app_lock();
        let mut a = App::new(&cc);
        a.open_folder_inner(folder);
        a.to_single_image();
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while a.current.as_ref().is_none_or(|c| c.texture.is_none()) || a.loading.is_some() {
            a.handle_results(&ctx);
            a.schedule(0.0);
            assert!(sysdirs::clock::Instant::now() < deadline);
            sysdirs::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut clock = 10.0;
        let mut frame = |a: &mut App| {
            clock += 0.5;
            let mut input = egui::RawInput { time: Some(clock), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 1000.0))), ..Default::default() };
            a.raw_input_hook(&ctx, &mut input);
            let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        };
        let wait_until = |a: &mut App, frame: &mut dyn FnMut(&mut App), to: &dyn Fn(&App) -> bool| {
            let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
            while !to(a) {
                frame(a);
                a.handle_results(&ctx);
                a.schedule(0.0);
                assert!(sysdirs::clock::Instant::now() < deadline, "timeout waiting for the comparison");
                sysdirs::thread::sleep(std::time::Duration::from_millis(15));
            }
        };
        a.enter_darkroom();
        a.darkroom.test_film("kodak_trix_400");
        frame(&mut a);
        frame(&mut a);
        let i = a.current.as_ref().unwrap().index;
        assert!(a.entries[i].settings.film.is_active());

        // without film: the left side is rendered, the split line is in the middle
        a.darkroom.compare.without_film();
        wait_until(&mut a, &mut frame, &|a| {
            let s = &a.entries[i].settings;
            a.darkroom.compare.left_settings(s).is_some_and(|l| a.darkroom.compare.ready(&l))
        });
        assert_eq!(a.darkroom.compare.split, 0.5);

        // A | B: remember A, select another film, the left side follows A
        let before = a.entries[i].settings.clone();
        let s = before.clone();
        a.darkroom.compare.remember(&s);
        a.entries[i].settings.film.stock = "ilford_hp5_plus".into();
        wait_until(&mut a, &mut frame, &|a| {
            let s = &a.entries[i].settings;
            a.darkroom.compare.left_settings(s).is_some_and(|l| l.film.stock == "kodak_trix_400" && a.darkroom.compare.ready(&l))
        });
        // swap: B becomes Trix, A becomes HP5
        let mut s = a.entries[i].settings.clone();
        a.darkroom.compare.swap(&mut s);
        a.entries[i].settings = s;
        assert_eq!(a.entries[i].settings.film.stock, "kodak_trix_400");
        assert_eq!(a.darkroom.compare.a.as_ref().unwrap().stock, "ilford_hp5_plus");
        // Compare off: state from the start of the comparison
        a.entries[i].settings.film.stock = "agfa_apx_100".into();
        let mut s = a.entries[i].settings.clone();
        a.darkroom.compare.switch_off(&mut s);
        a.entries[i].settings = s;
        assert_eq!(a.entries[i].settings.film.stock, "kodak_trix_400");
        assert!(!a.darkroom.compare.active());
        frame(&mut a);
    }

    /// Test strip in the whole window: fields are rendered, the clicked value lands in the settings.
    #[test]
    fn test_strip_in_full_window() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        if develop::film::films().is_empty() {
            return;
        }
        let folder = sysdirs::temp_dir().join(format!("graineo-dk-streifen-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&folder).unwrap();
        image::RgbImage::from_fn(1800, 1200, |x, y| image::Rgb([(x / 8) as u8, (y / 6) as u8, 90])).save(folder.join("sample.png")).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let _app_lock = crate::ui_test::app_lock();
        let mut a = App::new(&cc);
        a.open_folder_inner(folder);
        a.to_single_image();
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while a.current.as_ref().is_none_or(|c| c.texture.is_none()) || a.loading.is_some() {
            a.handle_results(&ctx);
            a.schedule(0.0);
            assert!(sysdirs::clock::Instant::now() < deadline);
            sysdirs::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut clock = 10.0;
        let mut frame = |a: &mut App| {
            clock += 0.5;
            let mut input = egui::RawInput { time: Some(clock), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 1000.0))), ..Default::default() };
            a.raw_input_hook(&ctx, &mut input);
            let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        };
        a.enter_darkroom();
        // the test strip belongs to the tool "Abzug" of the rail
        a.darkroom.tool = crate::darkroom_panel::RightTab::Paper;
        a.darkroom.test_film("kodak_trix_400");
        frame(&mut a);
        frame(&mut a);
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while a.darkroom.probe.fields() < 7 {
            frame(&mut a);
            a.handle_results(&ctx);
            a.schedule(0.0);
            assert!(sysdirs::clock::Instant::now() < deadline, "test strip did not finish");
            sysdirs::thread::sleep(std::time::Duration::from_millis(15));
        }
        assert_eq!(a.darkroom.probe.fields(), 7);
        // Grade row: the default paper (Multigrade) has seven grades
        a.darkroom.probe.kind = crate::darkroom_strip::Kind::Grad;
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        loop {
            frame(&mut a);
            a.handle_results(&ctx);
            a.schedule(0.0);
            if a.darkroom.probe.fields() == 7 && a.darkroom.probe.kind == crate::darkroom_strip::Kind::Grad {
                break;
            }
            assert!(sysdirs::clock::Instant::now() < deadline, "grade strip did not finish");
            sysdirs::thread::sleep(std::time::Duration::from_millis(15));
        }
        // Paper row: the photo on every black & white paper
        let n_papers = develop::film::papers().iter().filter(|p| p.monochrome).count();
        a.darkroom.probe.kind = crate::darkroom_strip::Kind::Paper;
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        loop {
            frame(&mut a);
            a.handle_results(&ctx);
            a.schedule(0.0);
            if a.darkroom.probe.fields() == n_papers && a.darkroom.probe.kind == crate::darkroom_strip::Kind::Paper {
                break;
            }
            assert!(sysdirs::clock::Instant::now() < deadline, "paper strip did not finish");
            sysdirs::thread::sleep(std::time::Duration::from_millis(15));
        }
    }

    /// Zone display in the whole window: after switching it on, the distribution of the finished image is available.
    #[test]
    fn zones_in_full_window() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let folder = sysdirs::temp_dir().join(format!("graineo-dk-zonen-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&folder).unwrap();
        image::RgbImage::from_fn(1800, 1200, |x, y| image::Rgb([(x / 8) as u8, (y / 6) as u8, 90])).save(folder.join("sample.png")).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let _app_lock = crate::ui_test::app_lock();
        let mut a = App::new(&cc);
        a.open_folder_inner(folder);
        a.to_single_image();
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while a.current.as_ref().is_none_or(|c| c.texture.is_none()) || a.loading.is_some() {
            a.handle_results(&ctx);
            a.schedule(0.0);
            assert!(sysdirs::clock::Instant::now() < deadline);
            sysdirs::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut clock = 10.0;
        let mut frame = |a: &mut App| {
            clock += 0.5;
            let mut input = egui::RawInput { time: Some(clock), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 1000.0))), ..Default::default() };
            a.raw_input_hook(&ctx, &mut input);
            let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        };
        a.enter_darkroom();
        frame(&mut a);
        assert!(!a.darkroom.zones.an);
        a.darkroom.zones.an = true;
        a.rendered_for = None;
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while a.darkroom.zones.distribution().iter().sum::<f32>() < 99.0 {
            frame(&mut a);
            a.handle_results(&ctx);
            a.schedule(0.0);
            assert!(sysdirs::clock::Instant::now() < deadline, "no zone distribution");
            sysdirs::thread::sleep(std::time::Duration::from_millis(15));
        }
        frame(&mut a);
    }

    /// Live markers: with a film's info card open, the distribution of the photo is computed.
    #[test]
    fn live_marker_in_full_window() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        if develop::film::films().is_empty() {
            return;
        }
        let folder = sysdirs::temp_dir().join(format!("graineo-dk-marker-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&folder).unwrap();
        image::RgbImage::from_fn(1800, 1200, |x, y| image::Rgb([(x / 8) as u8, (y / 6) as u8, 90])).save(folder.join("sample.png")).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let _app_lock = crate::ui_test::app_lock();
        let mut a = App::new(&cc);
        a.open_folder_inner(folder);
        a.to_single_image();
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while a.current.as_ref().is_none_or(|c| c.texture.is_none()) || a.loading.is_some() {
            a.handle_results(&ctx);
            a.schedule(0.0);
            assert!(sysdirs::clock::Instant::now() < deadline);
            sysdirs::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut clock = 10.0;
        let mut frame = |a: &mut App| {
            clock += 0.5;
            let mut input = egui::RawInput { time: Some(clock), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 1000.0))), ..Default::default() };
            a.raw_input_hook(&ctx, &mut input);
            let _ = crate::ui_test::run(&ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
        };
        a.enter_darkroom();
        frame(&mut a);
        a.darkroom.test_card("kodak_trix_400");
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while a.darkroom.marker.filled() == 0 {
            frame(&mut a);
            a.handle_results(&ctx);
            a.schedule(0.0);
            assert!(sysdirs::clock::Instant::now() < deadline, "no scene distribution");
            sysdirs::thread::sleep(std::time::Duration::from_millis(15));
        }
        frame(&mut a);
    }
}
