//! The look list (view "List"): one row per look with a small schematic film cassette as its symbol.
//! It draws no previews, so scrolling stays smooth and no preview jobs are queued.
//! Colours only hint at a film's colour world: no logos, no brand lettering, no trademarks.
use crate::lr;
use crate::darkroom_shelf::Format;
use egui::{self, Color32};

/// One entry of the list/roll views: shown name, optional film stock name (decides colour, code and ISO).
pub(crate) struct Entry<'a> {
    pub name: &'a str,
    pub film: Option<&'a str>,
    pub available: bool,
    pub mono: bool,
    /// Film format (darkroom list): shapes the symbol (cartridge, spool, sheet, reel); `None` = cartridge.
    pub format: Option<Format>,
    /// Shows an info button at the right end of the row (opens the film's info card).
    pub info: bool,
    /// Tooltip of the row instead of its name (a look that needs saying what it changes)
    pub tip: Option<&'a str>,
    /// How the row looks (symbol and detail column)
    pub mode: RowMode,
    /// A quiet line above this row (the maker of the films that follow)
    pub heading: Option<&'a str>,
}

/// The look of a row of the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RowMode {
    /// Cassette symbol and "kind · ISO" at the right end.
    #[default]
    Cassette,
    /// Films under a maker line: one line, no detail column (the name has the speed).
    Film,
    /// Names only, at the full width (presets).
    Plain,
}

impl Entry<'_> {
    fn style(&self) -> Style {
        match self.film {
            Some(film) if FILMS.iter().any(|(k, ..)| film.to_lowercase().contains(k)) => style(film, self.mono),
            Some(film) => Style { initials: style(self.name, self.mono).initials, ..style(film, self.mono) },
            None => style(self.name, self.mono),
        }
    }
}

pub(crate) struct Style {
    pub base: Color32,
    pub band: Color32,
    pub initials: String,
    pub iso: Option<u32>,
    pub mono: bool,
}

/// (name fragment, short code, body colour, band colour). The first matching fragment wins, so more specific
/// fragments come first ("portra 800" is still Portra; "kodachrome" before "chrome").
const FILMS: &[(&str, &str, [u8; 3], [u8; 3])] = &[
    // Kodak colour negative: warm yellow body, orange/red bands
    ("portra", "P", [232, 190, 92], [214, 112, 50]),
    ("ektar", "E", [224, 92, 52], [236, 170, 60]),
    ("ektachrome", "EC", [42, 52, 70], [222, 120, 52]),
    ("kodachrome", "KC", [226, 186, 54], [196, 50, 44]),
    ("gold", "G", [240, 196, 52], [200, 64, 40]),
    ("ultramax", "UM", [234, 180, 48], [36, 64, 140]),
    ("colorplus", "CP", [238, 200, 90], [210, 90, 44]),
    ("pro image", "PI", [216, 176, 88], [150, 48, 44]),
    ("vision3", "V3", [36, 48, 78], [226, 128, 56]),
    ("vision", "V", [36, 48, 78], [226, 128, 56]),
    ("aerocolor", "AC", [62, 96, 140], [230, 180, 70]),
    // Fujifilm: greens, slide films cooler
    ("velvia", "V", [44, 118, 72], [168, 206, 92]),
    ("provia", "PV", [52, 102, 128], [150, 196, 210]),
    ("astia", "AS", [150, 190, 172], [70, 120, 104]),
    ("superia", "S", [72, 150, 82], [214, 64, 66]),
    ("x-tra", "XT", [72, 150, 82], [214, 64, 66]),
    ("c200", "C", [96, 168, 104], [236, 236, 230]),
    ("reala", "R", [64, 138, 110], [222, 222, 214]),
    ("natura", "N", [70, 120, 96], [216, 190, 120]),
    ("eterna", "ET", [58, 82, 80], [190, 200, 170]),
    ("pro 400h", "4H", [86, 150, 132], [228, 228, 222]),
    // others
    ("cinestill", "CS", [176, 36, 40], [236, 236, 230]),
    ("lomo", "L", [196, 120, 160], [64, 52, 96]),
    ("agfacolor", "AG", [196, 52, 52], [236, 196, 70]),
    ("vista", "VI", [204, 72, 56], [232, 196, 96]),
    ("harmony", "H", [64, 112, 168], [226, 196, 96]),
    // black and white: black/dark grey bodies, light bands
    ("tri-x", "TX", [40, 40, 38], [232, 200, 72]),
    ("trix", "TX", [40, 40, 38], [232, 200, 72]),
    ("t-max", "TM", [52, 52, 50], [222, 206, 128]),
    ("tmax", "TM", [52, 52, 50], [222, 206, 128]),
    ("double-x", "XX", [44, 44, 42], [214, 214, 206]),
    ("delta", "D", [34, 34, 34], [214, 214, 208]),
    ("hp5", "HP", [30, 30, 30], [232, 232, 226]),
    ("fp4", "FP", [58, 58, 56], [226, 226, 216]),
    ("pan f", "PF", [72, 72, 68], [216, 216, 206]),
    ("sfx", "SX", [64, 30, 34], [214, 214, 208]),
    ("ortho", "O", [60, 60, 58], [204, 166, 120]),
    ("acros", "A", [26, 26, 26], [198, 202, 206]),
    ("neopan", "NP", [48, 48, 46], [206, 210, 214]),
    ("apx", "APX", [52, 52, 52], [196, 196, 190]),
    ("scala", "SC", [44, 44, 44], [190, 190, 186]),
    ("fomapan", "F", [70, 70, 66], [214, 214, 202]),
    ("kentmere", "K", [46, 46, 44], [210, 210, 200]),
    ("rollei", "R", [58, 58, 58], [210, 210, 204]),
    ("pancro", "PC", [54, 54, 52], [216, 216, 208]),
    ("xx", "XX", [44, 44, 42], [214, 214, 206]),
    ("monochrom", "M", [56, 56, 54], [212, 212, 204]),
];

/// Camera looks: muted, mutually distinct colours so "Standard", "Neutral", "Vivid" … are told apart at a glance.
const CAMERA: &[(&str, [u8; 3], [u8; 3])] = &[
    ("standard", [112, 118, 128], [200, 204, 210]),
    ("neutral", [176, 172, 164], [110, 108, 104]),
    ("lebendig", [178, 64, 58], [236, 186, 70]),
    ("vivid", [178, 64, 58], [236, 186, 70]),
    ("porträt", [214, 160, 132], [150, 92, 76]),
    ("portrait", [214, 160, 132], [150, 92, 76]),
    ("landschaft", [64, 120, 84], [120, 168, 206]),
    ("landscape", [64, 120, 84], [120, 168, 206]),
    ("natürlich", [150, 140, 104], [96, 120, 80]),
    ("natural", [150, 140, 104], [96, 120, 80]),
    ("treu", [96, 110, 120], [190, 196, 190]),
    ("faithful", [96, 110, 120], [190, 196, 190]),
    ("flach", [150, 150, 146], [196, 196, 190]),
    ("flat", [150, 150, 146], [196, 196, 190]),
    ("klassisch", [120, 92, 70], [214, 196, 150]),
    ("classic", [120, 92, 70], [214, 196, 150]),
];

/// Fallbacks for unknown names: picked by a stable hash so neighbours differ.
const FALLBACK: &[([u8; 3], [u8; 3])] = &[
    ([92, 104, 124], [206, 196, 160]),
    ([136, 112, 90], [210, 210, 200]),
    ([84, 118, 110], [222, 190, 120]),
    ([130, 96, 108], [210, 204, 190]),
    ([110, 116, 84], [200, 210, 214]),
    ([168, 150, 116], [100, 92, 80]),
];

pub(crate) fn style(name: &str, mono: bool) -> Style {
    let lower = name.to_lowercase();
    let color = |c: [u8; 3]| Color32::from_rgb(c[0], c[1], c[2]);
    // a year in a look's name ("Foveon 2003") is no film speed
    let iso = name.split(|c: char| !c.is_ascii_digit()).filter_map(|s| s.parse::<u32>().ok()).find(|n| (25..=6400).contains(n) && !(1900..=2100).contains(n));
    let own_initials = || {
        let plain = name.split('(').next().unwrap_or(name);
        let initials: String = plain.split_whitespace().filter_map(|s| s.chars().find(|c| c.is_alphabetic())).take(2).flat_map(char::to_uppercase).collect();
        if initials.is_empty() { "?".into() } else { initials }
    };
    if let Some((_, code, base, band)) = FILMS.iter().find(|(key, ..)| lower.contains(key)) {
        return Style { base: color(*base), band: color(*band), initials: (*code).into(), iso, mono };
    }
    if mono {
        return Style { base: color([50, 50, 48]), band: color([212, 212, 204]), initials: own_initials(), iso, mono };
    }
    let (base, band) = CAMERA.iter().find(|(key, ..)| lower.contains(key)).map(|(_, a, b)| (*a, *b)).unwrap_or_else(|| {
        let hash = lower.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
        FALLBACK[hash as usize % FALLBACK.len()]
    });
    Style { base: color(base), band: color(band), initials: own_initials(), iso, mono }
}

/// Pick black or white by relative luminance, maximizing contrast.
pub(crate) fn ink(base: Color32) -> Color32 {
    if luminance(base) > 0.179 { Color32::BLACK } else { Color32::WHITE }
}

fn luminance(c: Color32) -> f32 {
    let f = |v: u8| { let s = v as f32 / 255.0; if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) } };
    0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
}

fn shade(c: Color32, k: f32) -> Color32 {
    let m = |v: u8| (v as f32 * k).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(m(c.r()), m(c.g()), m(c.b()))
}

/// Arrow keys move the keyboard focus through the entries (same as the preview tiles).
fn arrow_focus(ui: &egui::Ui, response: &egui::Response) {
    if response.has_focus() {
        if ui.input(|i| i.key_pressed(egui::Key::ArrowDown) || i.key_pressed(egui::Key::ArrowRight)) { ui.memory_mut(|m| m.move_focus(egui::FocusDirection::Next)); }
        if ui.input(|i| i.key_pressed(egui::Key::ArrowUp) || i.key_pressed(egui::Key::ArrowLeft)) { ui.memory_mut(|m| m.move_focus(egui::FocusDirection::Previous)); }
    }
}

fn activated(ui: &egui::Ui, response: &egui::Response) -> bool {
    response.clicked() || (response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
}

const NAME_SIZE: f32 = 10.0;

/// Draws one cassette into `rect`: rounded body, dark cap with the spool, coloured band, code and ISO.
fn paint_cassette(p: &egui::Painter, rect: egui::Rect, s: &Style, available: bool, format: Option<Format>) {
    let dim = |c: Color32| if available { c } else { shade(c, 0.45) };
    match format {
        Some(Format::Roll) => return paint_spool(p, rect, s, dim),
        Some(Format::Sheet | Format::Paper) => return paint_sheet(p, rect, s, dim),
        Some(Format::Cine) => return paint_reel(p, rect, s, dim),
        _ => {}
    }
    let h = rect.height();
    let r = (h * 0.12).clamp(2.0, 5.0);
    let knob_h = (h * 0.1).clamp(2.0, 5.0);
    let cap_h = (h * 0.16).round().max(3.0);
    let band_h = (h * 0.2).round().max(3.0);
    // spool knob above the cap, centred
    let knob = egui::Rect::from_min_size(egui::pos2(rect.center().x - rect.width() * 0.13, rect.top()), egui::vec2(rect.width() * 0.26, knob_h));
    p.rect_filled(knob, 1.0, dim(shade(s.base, 0.42)));
    let body = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.top() + knob_h * 0.7), rect.max);
    p.rect_filled(body, r, dim(s.base));
    let cap = egui::Rect::from_min_size(body.min, egui::vec2(body.width(), cap_h));
    let ru = r as u8;
    p.rect_filled(cap, egui::CornerRadius { nw: ru, ne: ru, sw: 0, se: 0 }, dim(shade(s.base, 0.55)));
    let band = egui::Rect::from_min_max(egui::pos2(body.left(), body.bottom() - band_h), body.max);
    p.rect_filled(band, egui::CornerRadius { nw: 0, ne: 0, sw: ru, se: ru }, dim(s.band));
    let ink = dim(ink(s.base));
    let label_mid = (cap.bottom() + band.top()) * 0.5;
    let code_size = ((band.top() - cap.bottom()) * 0.95).min(body.width() * 0.34 - (s.initials.chars().count().saturating_sub(2) as f32) * 2.0).clamp(6.5, 22.0);
    p.text(egui::pos2(body.center().x, label_mid), egui::Align2::CENTER_CENTER, &s.initials, lr::semibold(code_size), ink);
}

/// Roll film: a body between two flanges (120 spool).
fn paint_spool(p: &egui::Painter, rect: egui::Rect, s: &Style, dim: impl Fn(Color32) -> Color32) {
    let h = rect.height();
    let flange = (h * 0.13).round().max(2.0);
    let top = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), flange));
    let bottom = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - flange), rect.max);
    let body = egui::Rect::from_min_max(egui::pos2(rect.left() + rect.width() * 0.1, top.bottom()), egui::pos2(rect.right() - rect.width() * 0.1, bottom.top()));
    p.rect_filled(body, 0.0, dim(s.base));
    let band = egui::Rect::from_min_max(egui::pos2(body.left(), body.bottom() - (h * 0.2).round().max(3.0)), body.max);
    p.rect_filled(band, 0.0, dim(s.band));
    for f in [top, bottom] { p.rect_filled(f, 1.0, dim(shade(s.base, 0.42))); }
    let mid = (body.top() + band.top()) * 0.5;
    p.text(egui::pos2(body.center().x, mid), egui::Align2::CENTER_CENTER, &s.initials, lr::semibold(((band.top() - body.top()) * 0.95).clamp(6.5, 12.0)), dim(ink(s.base)));
}

/// Sheet film: a flat sheet with a cut corner (notch code side) and a band at the bottom.
fn paint_sheet(p: &egui::Painter, rect: egui::Rect, s: &Style, dim: impl Fn(Color32) -> Color32) {
    let cut = (rect.height() * 0.22).round().max(3.0);
    let r = rect.shrink2(egui::vec2(rect.width() * 0.12, 0.0));
    let pts = vec![r.left_top(), egui::pos2(r.right() - cut, r.top()), egui::pos2(r.right(), r.top() + cut), r.right_bottom(), r.left_bottom()];
    p.add(egui::Shape::convex_polygon(pts, dim(s.base), egui::Stroke::NONE));
    let band = egui::Rect::from_min_max(egui::pos2(r.left(), r.bottom() - (r.height() * 0.2).round().max(3.0)), r.right_bottom());
    p.rect_filled(band, 0.0, dim(s.band));
    let mid = (r.top() + cut + band.top()) * 0.5;
    p.text(egui::pos2(r.center().x - cut * 0.2, mid), egui::Align2::CENTER_CENTER, &s.initials, lr::semibold(((band.top() - r.top() - cut) * 1.0).clamp(6.5, 11.0)), dim(ink(s.base)));
}

/// Cine film: a round reel with a coloured rim and a hub.
fn paint_reel(p: &egui::Painter, rect: egui::Rect, s: &Style, dim: impl Fn(Color32) -> Color32) {
    let radius = rect.height() * 0.5;
    p.circle_filled(rect.center(), radius, dim(s.base));
    p.circle_stroke(rect.center(), radius - 1.5, egui::Stroke::new(2.0, dim(s.band)));
    p.circle_filled(rect.center(), radius * 0.3, dim(shade(s.base, 0.45)));
}

/// Detail for the right column of the list: "Farbe · 400", "S/W · 100", or just the kind. Narrow panels
/// (`short`) show only the ISO when known – the cassette symbol already tells colour from black and white.
fn detail(s: &Style, short: bool) -> String {
    let kind = crate::tr(if s.mono { "S/W" } else { "Farbe" });
    match s.iso {
        Some(iso) if short => iso.to_string(), Some(iso) => format!("{kind} · {iso}"), None => kind.to_string() }
}

const LIST_ROW_H: f32 = 32.0;
/// Height of the maker line above a run of films (the first one sits right below the group head).
const HEADING_H: f32 = 22.0;
const HEADING_GAP: f32 = 6.0;
const ICON: egui::Vec2 = egui::vec2(26.0, 20.0);

/// View "List": a calm row per look with a small cassette symbol (initials and colour scheme), the name
/// left-aligned in up to two rows (… and the tooltip beyond), kind · ISO right-aligned, never cut.
pub(crate) fn list(ui: &mut egui::Ui, names: &[Entry], selected: Option<usize>) -> Option<usize> { list_ex(ui, names, selected).clicked }

/// The quiet line above a run of films: the maker in small spaced capitals, level with the symbols.
fn heading_line(ui: &mut egui::Ui, text: &str, first: bool) {
    let gap = if first { 2.0 } else { HEADING_GAP };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), HEADING_H + gap), egui::Sense::hover());
    let p = ui.painter();
    let g = lr::caps_spaced(p, text, egui::FontId::proportional(9.5), lr::SUBHEAD_LABEL(), 1.2);
    p.galley(egui::pos2(rect.left() + 4.0, rect.bottom() - 3.0 - g.size().y), g, lr::SUBHEAD_LABEL());
}

/// A row that says there is nothing: dimmed, same indent and height as the entries.
pub(crate) fn empty_row(ui: &mut egui::Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), LIST_ROW_H), egui::Sense::hover());
    ui.painter().text(egui::pos2(rect.left() + 4.0, rect.center().y), egui::Align2::LEFT_CENTER, crate::tr(text), egui::FontId::proportional(lr::UI_SIZE), lr::TEXT_DIM());
}

/// What a list row did this frame: clicked (select), hovered (quick preview), info button clicked.
#[derive(Default)]
pub(crate) struct ListResult { pub clicked: Option<usize>, pub hovered: Option<usize>, pub info: Option<usize> }

pub(crate) fn list_ex(ui: &mut egui::Ui, names: &[Entry], selected: Option<usize>) -> ListResult { list_menu(ui, names, selected, None) }

/// [`list_ex`] with an optional right-click menu: `menu` fills the context menu of the row with the given index
/// (it may add nothing for rows that have no actions).
pub(crate) fn list_menu(ui: &mut egui::Ui, names: &[Entry], selected: Option<usize>, mut menu: Option<&mut dyn FnMut(&mut egui::Ui, usize)>) -> ListResult {
    let width = ui.available_width();
    // one salt per call: the panel shows several lists (CAMERA, FILM LOOKS …) in one `Ui`, and their rows must not share ids
    let salt = ui.next_auto_id();
    let mut result = ListResult::default();
    let font = egui::FontId::proportional(lr::UI_SIZE);
    let small = egui::FontId::proportional(NAME_SIZE);
    for (i, e) in names.iter().enumerate() {
        let (name, available) = (e.name, &e.available);
        if let Some(h) = e.heading {
            heading_line(ui, h, i == 0);
        }
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, LIST_ROW_H), egui::Sense::hover());
        // the info button owns the right end of the row: the row's click area stops before it
        let click_area = if e.info { egui::Rect::from_min_max(rect.min, egui::pos2(rect.right() - 26.0, rect.bottom())) } else { rect };
        let response = ui.interact(click_area, ui.id().with(("look-list", salt, i)), egui::Sense::click());
        let on = selected == Some(i);
        let hot = response.hovered();
        let p = ui.painter();
        if on {
            p.rect_filled(rect, 3.0, lr::gray(0x3a));
        } else if hot {
            p.rect_filled(rect, 3.0, lr::gray(0x2a));
        }
        if response.has_focus() {
            p.rect_stroke(rect, 3.0, egui::Stroke::new(1.0, lr::gray(0x80)), egui::StrokeKind::Inside);
        }
        let s = e.style();
        let icon = egui::Rect::from_min_size(egui::pos2(rect.left() + 4.0, rect.center().y - ICON.y * 0.5), ICON);
        // a cassette in every row (also where the family repeats): the names keep one left edge and no row has a gap
        let show_icon = e.mode != RowMode::Plain;
        if show_icon {
            paint_cassette(p, icon, &s, *available, e.format);
        }
        let color = if !available { lr::gray(0x7a) } else if on { lr::TEXT_STRONG() } else { lr::TEXT() };
        let dim = if *available { lr::TEXT_DIM() } else { lr::gray(0x5a) };
        let info_w = if e.info { 20.0 } else { 0.0 };
        let right = rect.right() - 6.0 - info_w;
        let detail_w = if e.mode == RowMode::Cassette {
            // the look fach (no format): the cassette already tells colour from black and white, so only the speed
            // stands at the right; the darkroom lists keep "kind · ISO"
            let text = if e.format.is_none() { s.iso.map(|iso| iso.to_string()) } else { Some(detail(&s, width < 240.0)) };
            match text {
                Some(t) => {
                    let d = p.layout_no_wrap(t, small.clone(), dim);
                    p.galley(egui::pos2(right - d.size().x, rect.center().y - d.size().y * 0.5), d.clone(), dim);
                    d.size().x + 10.0
                }
                None => 0.0,
            }
        } else {
            0.0
        };
        let name_left = if e.mode == RowMode::Plain { rect.left() + 4.0 } else { icon.right() + 8.0 };
        let name_w = (right - detail_w - name_left).max(20.0);
        let mut job = egui::text::LayoutJob::simple(name.to_string(), font.clone(), color, name_w);
        job.wrap.max_rows = if e.mode == RowMode::Cassette { 2 } else { 1 };
        let g = p.layout_job(job);
        p.galley(egui::pos2(name_left, rect.center().y - g.size().y * 0.5), g, color);
        lr::hover_tip(ui, &response, e.tip.unwrap_or(name));
        arrow_focus(ui, &response);
        if let Some(menu) = menu.as_mut() {
            response.context_menu(|ui| menu(ui, i));
        }
        let mut info_hit = false;
        if e.info {
            let c = egui::pos2(rect.right() - 6.0 - 9.0, rect.center().y);
            let ir = ui.interact(egui::Rect::from_center_size(c, egui::Vec2::splat(18.0)), ui.id().with(("look-list-info", salt, i)), egui::Sense::click());
            let tint = if ir.hovered() { lr::TEXT_STRONG() } else { lr::TEXT_DIM() };
            lr::paint_icon(ui.painter(), egui::Rect::from_center_size(c, egui::Vec2::splat(13.0)), lr::Icon::Info, tint);
            lr::hover_tip(ui, &ir, crate::tr("Filminfo"));
            info_hit = ir.clicked();
            if info_hit { result.info = Some(i); }
        }
        if response.hovered() && !info_hit { result.hovered = Some(i); }
        if *available && !info_hit && activated(ui, &response) { result.clicked = Some(i); }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two lists in one panel (groups CAMERA and FILM LOOKS) must not share row ids: a click on any row of the
    /// first list selects exactly that row, whichever row of the second list is selected.
    #[test]
    fn rows_of_two_lists_in_one_ui_stay_clickable() {
        let names: Vec<String> = (0..6).map(|i| format!("Look {i}")).collect();
        let entries = |n: usize| -> Vec<Entry> { names.iter().take(n).map(|s| Entry { name: s, film: None, available: true, mono: false, format: None, info: false, tip: None, mode: RowMode::Cassette, heading: None }).collect() };
        let frame = |ctx: &egui::Context, events: Vec<egui::Event>| -> (Option<usize>, Option<usize>) {
            let input = egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 600.0))), ..Default::default() };
            let mut out = (None, None);
            let _ = crate::ui_test::run(ctx, input, |ui| {
                out.0 = list_ex(ui, &entries(3), None).clicked;
                out.1 = list_ex(ui, &entries(6), Some(5)).clicked;
            });
            out
        };
        for row in 0..3usize {
            let ctx = egui::Context::default();
            frame(&ctx, vec![]);
            let pos = egui::pos2(100.0, 8.0 + LIST_ROW_H * (row as f32 + 0.5));
            frame(&ctx, vec![egui::Event::PointerMoved(pos)]);
            frame(&ctx, vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }]);
            let r = frame(&ctx, vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }]);
            assert_eq!(r, (Some(row), None), "row {row} of the first list");
        }
    }
    fn contrast(a: Color32, b: Color32) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
    #[test]
    fn fallback_is_stable_and_ink_has_sufficient_contrast() {
        let a = style("Unknown Example 400", false);
        let b = style("Unknown Example 400", false);
        assert_eq!((a.base, a.band, &a.initials, a.iso), (b.base, b.band, &b.initials, b.iso));
        assert_eq!(a.iso, Some(400));
        for name in ["Portra 400", "Velvia 50", "Delta 100", "HP5 400", "Unknown", "Vision3 500T", "Standard", "Lebendig"] {
            for mono in [false, true] {
                let s = style(name, mono);
                assert!(contrast(s.base, ink(s.base)) >= 4.5, "{name}");
            }
        }
        for (_, _, base, _) in FILMS {
            let c = Color32::from_rgb(base[0], base[1], base[2]);
            assert!(contrast(c, ink(c)) >= 4.5, "{base:?}");
        }
        for (_, base, _) in CAMERA {
            let c = Color32::from_rgb(base[0], base[1], base[2]);
            assert!(contrast(c, ink(c)) >= 4.5, "{base:?}");
        }
        for (base, _) in FALLBACK {
            let c = Color32::from_rgb(base[0], base[1], base[2]);
            assert!(contrast(c, ink(c)) >= 4.5, "{base:?}");
        }
    }
    #[test]
    fn camera_looks_are_distinct() {
        let bases: Vec<_> = ["Standard", "Neutral", "Lebendig", "Porträt", "Landschaft"].iter().map(|n| style(n, false).base).collect();
        for (i, a) in bases.iter().enumerate() {
            assert!(bases[i + 1..].iter().all(|b| b != a), "{i}");
        }
    }
    #[test]
    fn detail_is_short() {
        assert!(detail(&style("Vision3 500T", false), false).ends_with("· 500"));
        assert!(detail(&style("Delta 100", true), false).ends_with("· 100"));
        let e = Entry { name: "Portra · hell & warm", film: Some("Kodak Portra 400"), available: true, mono: false, format: None, info: false, tip: None, mode: RowMode::Cassette, heading: None };
        assert_eq!((e.style().initials.as_str(), e.style().iso), ("P", Some(400)));
        assert_eq!(style("Standard (Kamera)", false).initials, "S");
    }

    /// The year in "Foveon 2003" is no film speed: the row reads "Farbe" like the other camera looks.
    #[test]
    fn a_year_in_a_look_name_is_no_iso() {
        assert_eq!(style("Foveon 2003", false).iso, None);
        assert_eq!(detail(&style("Foveon 2003", false), false), crate::tr("Farbe"));
        assert_eq!(style("Gold 200", false).iso, Some(200));
        assert_eq!(style("Delta 3200", true).iso, Some(3200));
    }
}
