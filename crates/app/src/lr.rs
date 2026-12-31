//! Controls in the style of common photo apps, designed like
//! a measuring instrument (near-black, IBM Plex Mono, small caps, tick scales): sliders with name/track/value, histogram with
//! clipping triangles, section headers, shortcut overview.

use crate::hist_block::AutoUi as _;
use eframe::egui;
use egui::{Color32, Stroke};

/// Colors (near-black dark theme).
static HIGH_CONTRAST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SANS_FONT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// High contrast (Settings → Interface): brighter texts, clearer borders. Default off.
pub fn high_contrast() -> bool {
    #[cfg(test)]
    if let Some((_, hc)) = TEST_THEME.with(|t| t.get()) {
        return hc;
    }
    HIGH_CONTRAST.load(std::sync::atomic::Ordering::Relaxed)
}

/// Interface font: false = IBM Plex Mono (default), true = IBM Plex Sans.
pub fn sans_font() -> bool {
    SANS_FONT.load(std::sync::atomic::Ordering::Relaxed)
}

/// Set the readability options and re-apply fonts and theme.
pub fn set_readability(ctx: &egui::Context, sans: bool, contrast: bool) {
    SANS_FONT.store(sans, std::sync::atomic::Ordering::Relaxed);
    HIGH_CONTRAST.store(contrast, std::sync::atomic::Ordering::Relaxed);
    apply_theme(ctx);
    ctx.request_repaint();
}

/// Interface theme (Settings → Interface → Appearance). Only panels, menus and dialogs follow it;
/// the area around the photo ([`IMAGE_BG()`], loupe, compare, light table) uses the panel ground of the theme.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Theme {
    Dark,
    Medium,
    Light,
}

static THEME: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

thread_local! {
    /// > 0 while the image zone is drawn: theme colors fall back to the dark values there.
    static IMAGE_ZONE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// Tests only: (theme, high contrast) of this thread instead of the global choice. Tests that walk through the
    /// themes use it, because every other test that builds an `App` stores the loaded theme globally at the same time
    /// (the palette test was red now and then in parallel runs).
    static TEST_THEME: std::cell::Cell<Option<(u8, bool)>> = const { std::cell::Cell::new(None) };
}

/// Tests only: palette of this thread in theme `t` (0 dark, 1 medium, 2 light) and high contrast `hc`; `None` = global.
#[cfg(test)]
pub(crate) fn set_test_theme(v: Option<(u8, bool)>) {
    TEST_THEME.with(|t| t.set(v));
}

fn theme_index() -> u8 {
    #[cfg(test)]
    if let Some((t, _)) = TEST_THEME.with(|t| t.get()) {
        return t;
    }
    THEME.load(std::sync::atomic::Ordering::Relaxed)
}

/// Effective theme of the interface (the dark theme inside [`image_zone`]).
pub fn theme() -> Theme {
    if IMAGE_ZONE.with(|z| z.get()) > 0 {
        return Theme::Dark;
    }
    match theme_index() {
        1 => Theme::Medium,
        2 => Theme::Light,
        _ => Theme::Dark,
    }
}

/// Theme chosen for the interface, ignoring the image zone.
pub fn ui_theme() -> Theme {
    match theme_index() {
        1 => Theme::Medium,
        2 => Theme::Light,
        _ => Theme::Dark,
    }
}

/// Set the theme and re-apply the egui visuals.
pub fn set_theme(ctx: &egui::Context, t: Theme) {
    let v = match t {
        Theme::Dark => 0,
        Theme::Medium => 1,
        Theme::Light => 2,
    };
    if THEME.swap(v, std::sync::atomic::Ordering::Relaxed) != v {
        apply_theme(ctx);
        ctx.request_repaint();
    }
}

/// Draw `f` as part of the image zone (photo, light table, compare, loupe): all theme colors
/// keep their dark values there, so the surroundings of the photo never turn light.
pub fn image_zone<R>(f: impl FnOnce() -> R) -> R {
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            IMAGE_ZONE.with(|z| z.set(z.get().saturating_sub(1)));
        }
    }
    IMAGE_ZONE.with(|z| z.set(z.get() + 1));
    let _g = Guard;
    f()
}

/// Lightness levels of the palette (CIE L*, perceptually even). Each row maps a grey of the dark theme
/// (the reference) to the L* it gets in the medium and the light theme; greys in between are interpolated in L*.
/// Grounds (v < 0x60) form one ladder with fixed steps: field/deep panel < panel < window < group < button
/// < active (medium: ΔL* 3–4 per level, light: ΔL* 4, active = two steps on light, one on medium because
/// light text on it must keep 4.5:1). Texts (v ≥ 0x60) are fixed contrast targets: primary ≥ 4.5:1 on every
/// ground including the active row, secondary (dim) ≥ 3:1 (contrast_tests).
/// Rows: (dark grey, medium L*, light L*).
const LEVELS_GROUND: [(u8, f32, f32); 8] = [
    (0x00, 22.0, 95.0),
    (0x0f, 27.0, 90.0), // FIELD_FILL, PANEL_DARK
    (0x17, 31.0, 84.0), // PANEL
    (0x1e, 34.0, 80.0), // window
    (0x23, 37.0, 76.0), // GROUP_FILL
    (0x2b, 40.0, 72.0), // BUTTON_FILL
    (0x3d, 44.0, 64.0), // ACTIVE_FILL
    (0x5f, 52.0, 54.0),
];
const LEVELS_TEXT: [(u8, f32, f32); 6] = [
    (0x60, 62.0, 50.0),
    (0xa6, 79.0, 31.0), // TEXT_DIM (secondary)
    (0xbc, 87.5, 27.0), // CATEGORY_LABEL
    (0xc4, 89.0, 24.0), // SLIDER_LABEL
    (0xd0, 93.0, 19.0), // TEXT (primary)
    (0xff, 100.0, 9.0), // TEXT_STRONG
];

/// 8-bit sRGB grey of CIE lightness `l`.
fn gray_of_lstar(l: f32) -> u8 {
    let l = l.clamp(0.0, 100.0);
    let y = if l > 8.0 { ((l + 16.0) / 116.0).powi(3) } else { l / 903.3 };
    let s = if y <= 0.003_130_8 { 12.92 * y } else { 1.055 * y.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

/// CIE lightness of an 8-bit sRGB grey.
fn lstar_of_gray(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    let y = if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    if y > 0.008_856 { 116.0 * y.cbrt() - 16.0 } else { 903.3 * y }
}

fn level_lut(light: bool) -> [u8; 256] {
    let mut lut = [0u8; 256];
    for v in 0..=255u8 {
        let rows: &[(u8, f32, f32)] = if v < 0x60 { &LEVELS_GROUND } else { &LEVELS_TEXT };
        let pick = |r: &(u8, f32, f32)| if light { r.2 } else { r.1 };
        let x = lstar_of_gray(v);
        let i = rows.iter().rposition(|r| r.0 <= v).unwrap_or(0).min(rows.len() - 2);
        let (a, b) = (&rows[i], &rows[i + 1]);
        let (xa, xb) = (lstar_of_gray(a.0), lstar_of_gray(b.0));
        let f = if xb > xa { ((x - xa) / (xb - xa)).clamp(0.0, 1.0) } else { 0.0 };
        lut[v as usize] = gray_of_lstar(pick(a) + (pick(b) - pick(a)) * f);
    }
    lut
}

/// Map a grey level of the dark theme to the current theme. The dark theme is the reference
/// (identity), so every interface grey is written as its dark value and follows the theme
/// along the lightness levels of [`LEVELS_GROUND`] / [`LEVELS_TEXT`].
pub fn map_gray(v: u8) -> u8 {
    static LUTS: std::sync::OnceLock<[[u8; 256]; 2]> = std::sync::OnceLock::new();
    match theme() {
        Theme::Dark => v,
        Theme::Medium => LUTS.get_or_init(|| [level_lut(false), level_lut(true)])[0][v as usize],
        Theme::Light => LUTS.get_or_init(|| [level_lut(false), level_lut(true)])[1][v as usize],
    }
}

/// Interface grey given by its value in the dark theme.
#[inline]
pub fn gray(v: u8) -> Color32 {
    let m = map_gray(v);
    // grounds carry the same slight cool tint in every theme (dark: PANEL 17/18/1a), so pure greys next to
    // them do not read warm; texts (v >= 0x60) stay neutral
    if v < 0x60 {
        match theme() {
            Theme::Medium => return Color32::from_rgb(m.saturating_sub(2), m, m.saturating_add(3)),
            Theme::Light => return Color32::from_rgb(m.saturating_sub(1), m, m.saturating_add(2)),
            Theme::Dark => {}
        }
    }
    Color32::from_gray(m)
}

/// Interface color given in the dark theme (near-neutral tones: panels, frames, tinted text):
/// the brightness follows the theme, the tint is kept.
pub fn ui_rgb(r: u8, g: u8, b: u8) -> Color32 {
    if theme() == Theme::Dark {
        return Color32::from_rgb(r, g, b);
    }
    let l = ((r as i32 + g as i32 + b as i32) / 3) as i32;
    let m = map_gray(l.clamp(0, 255) as u8) as i32;
    let c = |x: u8| (m + (x as i32 - l)).clamp(0, 255) as u8;
    Color32::from_rgb(c(r), c(g), c(b))
}

/// Interface grey with transparency, given by its dark-theme value.
pub fn gray_alpha(v: u8, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(map_gray(v), map_gray(v), map_gray(v), a)
}

/// Light overlay on interface surfaces (hover, highlights): white on dark themes, black on the light one.
pub fn overlay(a: u8) -> Color32 {
    if theme() == Theme::Light { Color32::from_black_alpha(a) } else { Color32::from_white_alpha(a) }
}


// ---------------------------------------------------------------------------------------------------------------
// Design tokens of the 1.7 interface ("floating surfaces"): every bar is a rounded surface in [`PANEL`] on the
// window ground [`IMAGE_BG`], [`GAP`] apart. Dark and Medium take the values of the design table exactly; Light is
// derived from the dark value along the lightness ladder of the light theme (the former light values), unless a
// light value is given. Corrections where a table value missed the contrast rules are noted at the token.
// ---------------------------------------------------------------------------------------------------------------

/// Corner radius of a surface (bars, panels, cards, floating fields).
pub const RADIUS_SURFACE: f32 = 6.0;
/// Corner radius inside a surface (buttons, hover fills, fields, menus, photos in cards).
pub const RADIUS_INNER: f32 = 3.0;
/// Rounding of every layer of a grid tile (series ground, hover, selection, active frame, stack plates), so they
/// close exactly on each other.
pub const RADIUS_TILE: f32 = 6.0;
/// Gap between two surfaces and between a surface and the window edge.
pub const GAP: f32 = 6.0;
/// Height of the toolbar below the photo and of the bottom bar of the library.
pub const TOOLBAR_H: f32 = 36.0;
/// Heights of the two rows of the library's filter block.
pub const FILTER_ROW1_H: f32 = 40.0;
pub const FILTER_ROW2_H: f32 = 36.0;
/// Button of the tool rail (1.8: 7 pt of air to the hairline on its left and to the outer edge, [`RAIL_W`]).
pub const RAIL_BUTTON: egui::Vec2 = egui::vec2(34.0, 34.0);
/// Icon button in the bars.
pub const ICON_BUTTON: f32 = 28.0;
/// Height of a slider row and of a section header.
pub const SLIDER_ROW_H: f32 = 36.0;
pub const SECTION_HEAD_H: f32 = 32.0;
/// Vertical grid of the Edit tray and the tool trays (denser; click areas stay):
/// height of a one-line control row (selection field, segment choice, the look row).
pub const CONTROL_H: f32 = 26.0;
/// Space between two controls of a section (the panels' `item_spacing.y`).
pub const ROW_GAP: f32 = 5.0;
/// Extra space from a section header to its first control (on top of [`ROW_GAP`]).
pub const SECTION_BODY_TOP: f32 = 0.0;
/// Space after the last control of a section, before the next section's header.
pub const SECTION_BODY_BOTTOM: f32 = 8.0;
/// Width of a floating field (detached section).
pub const FLOAT_W: f32 = 280.0;
/// Widths of the left panel, the tool rail, the Edit panel and the Info panel.
pub const LEFT_W: f32 = 264.0;
pub const RAIL_W: f32 = 48.0;
/// Glyph size of the panel chevrons (collapse/expand the left and right panel and the filmstrip): one size for all.
pub const CHEVRON_GLYPH: f32 = 14.0;
/// Opacity of a floating surface in the design table: the panel colour at 68 % (see [`panel_float_alpha`]).
pub const PANEL_FLOAT_ALPHA: f32 = 0.68;
/// Backdrop blur of floating surfaces in the design (px). egui cannot blur what lies below a shape, so the app
/// keeps the value only as the reference for [`PANEL_FLOAT`] (its opacity alone carries the legibility, see
/// contrast_tests).
pub const FLOAT_BLUR: f32 = 14.0;

/// Frame of a surface (bar or panel of the 1.7 layout): [`PANEL`], rounded by [`RADIUS_SURFACE`]; `outer` holds the
/// gaps this surface owns towards its neighbours ([`GAP`]), `inner` the padding of its content.
pub fn surface(outer: egui::Margin, inner: egui::Margin) -> egui::Frame {
    egui::Frame::new().fill(PANEL()).corner_radius(RADIUS_SURFACE as u8).outer_margin(outer).inner_margin(inner)
}

/// Round the corners of a picture drawn into `rect` by `radius`: the four corners outside the quarter circles are
/// painted over in `ground` (egui clips only to rectangles). The zoomed photo (1.7, design) gets [`RADIUS_SURFACE`].
pub fn paint_corner_masks(painter: &egui::Painter, rect: egui::Rect, radius: f32, ground: Color32) {
    paint_corner_masks_each(painter, rect, radius, [ground; 4]);
}

/// [`paint_corner_masks`] with a colour per corner (top left, top right, bottom right, bottom left): the photo of a
/// collapsed stack has the front plate behind its top right corner.
pub fn paint_corner_masks_each(painter: &egui::Painter, rect: egui::Rect, radius: f32, grounds: [Color32; 4]) {
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    if r < 0.5 {
        return;
    }
    let n = 8;
    for (corner, center, a0, ground) in [
        (rect.left_top(), rect.left_top() + egui::vec2(r, r), std::f32::consts::PI),
        (rect.right_top(), rect.right_top() + egui::vec2(-r, r), 1.5 * std::f32::consts::PI),
        (rect.right_bottom(), rect.right_bottom() + egui::vec2(-r, -r), 0.0),
        (rect.left_bottom(), rect.left_bottom() + egui::vec2(r, -r), 0.5 * std::f32::consts::PI),
    ]
    .into_iter()
    .zip(grounds)
    .map(|((a, b, c), g)| (a, b, c, g))
    {
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(corner, ground);
        for k in 0..=n {
            let a = a0 + std::f32::consts::FRAC_PI_2 * k as f32 / n as f32;
            mesh.colored_vertex(center + egui::vec2(a.cos(), a.sin()) * r, ground);
        }
        for k in 1..=n as u32 {
            mesh.add_triangle(0, k, k + 1);
        }
        painter.add(egui::Shape::mesh(mesh));
    }
}

/// Frame of a dialog window (1.7): [`WINDOW`] ground, a hairline, the radius of a surface.
pub fn window_frame(inner: impl Into<egui::Margin>) -> egui::Frame {
    egui::Frame::new().fill(WINDOW()).stroke(Stroke::new(1.0, RULE())).corner_radius(RADIUS_SURFACE as u8).inner_margin(inner)
}

/// [`GAP`] as an egui margin value.
pub const GAP_I: i8 = GAP as i8;

/// Paint the window ground ([`IMAGE_BG`]) behind everything: the gaps between the surfaces and the top bar show it.
pub fn paint_window_ground(ctx: &egui::Context) {
    ctx.layer_painter(egui::LayerId::background()).rect_filled(ctx.content_rect(), 0.0, IMAGE_BG());
}

// Building blocks of the import and export windows.
mod path_preview;
mod token_mark;
pub use path_preview::{path_preview, PathPart};
mod fold_card;
mod head_menu;
mod more_toggle;
mod rename_field;
pub use rename_field::{select_all, RenameField, RenameStep};
mod tab_row;
mod tick_row;
pub use tick_row::{elided, tick_row, TickMark, TICK_NAME_X, TICK_ROW_H};
pub use tab_row::tab_row;
pub use fold_card::{fold_card, fold_cards, set_fold_open};
pub use head_menu::{head_menu_button, head_menu_button_ex, HEAD_MENU_H};
pub use more_toggle::{more_toggle, set_more};
pub use token_mark::{token, token_colors, token_font, token_size, TokenGroup};
// Building blocks of the card windows (design "Gestaltung Export- und Import-Fenster").
mod card_palette;
mod card_rows;
mod history_row;
mod line_icons;
mod notice_bar;
mod path_field;
pub use card_palette::{CARD_FILL, CARD_FRAME, NOTICE_FILL, NOTICE_FRAME, SIDE_FILL, TILE_FILL, TILE_ON_FILL, TILE_ON_FRAME};
pub use card_rows::{card_row, side_value};
pub use history_row::{history_open, history_row, short_when, source_row, state_line, HistoryRow, Mark, StatePart};
pub use line_icons::{line_icon, LineIcon};
pub use notice_bar::{notice_line, NoticeKind, NOTICE_H};
pub use path_field::{crumbs, folder_field, Crumbs, FolderField, FOLDER_FIELD_H};

/// Color of a design token: `0xRRGGBB` for Dark and Medium (design table), Light given or derived from the dark value
/// ([`ui_rgb`], the ladder of the light theme).
fn design_token(dark: u32, medium: u32, light: Option<u32>) -> Color32 {
    let c = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    match theme() {
        Theme::Dark => c(dark),
        Theme::Medium => c(medium),
        Theme::Light => light.map(c).unwrap_or_else(|| {
            let d = c(dark);
            ui_rgb(d.r(), d.g(), d.b())
        }),
    }
}

/// Ground of the window around all surfaces, and around the photo (`--image-bg`). Light: one step darker than the
/// panels (a neutral mid grey around the photo; the panels lie on it like in the dark themes). Dark 1.8: #070708
/// (was #0c0c0d) and the panel a step lighter, so the section cards stand clearly off the ground between them
/// (1.21:1 instead of 1.12:1, contrast_tests).
#[allow(non_snake_case)]
pub fn IMAGE_BG() -> Color32 {
    design_token(0x070708, 0x3a3b3d, Some(0xacadaf))
}
/// Surface of every bar and panel and of the section cards (`--panel`). Dark 1.8: #1d1e21 (was #1a1b1e); Light keeps
/// the value derived from the former dark one (its ground went a step darker instead, #acadaf instead of #b5b6b8).
#[allow(non_snake_case)]
pub fn PANEL() -> Color32 {
    match theme() {
        Theme::Light => ui_rgb(0x1a, 0x1b, 0x1e),
        _ => design_token(0x1d1e21, 0x4a4b4e, None),
    }
}
/// The empty fill below the last card of a right-hand tray (`crate::sections::card::column_filled`): like a card, quieter –
/// half way from the panel to the window's ground.
#[allow(non_snake_case)]
pub fn CARD_REST() -> Color32 {
    PANEL().lerp_to_gamma(IMAGE_BG(), 0.5)
}
/// Ground of windows, menus and dialogs (`--window`).
#[allow(non_snake_case)]
pub fn WINDOW() -> Color32 {
    design_token(0x26272a, 0x55565a, None)
}
/// Fill of a control under the pointer (`--hover-fill`). Light: one step lighter than the ladder value (#a9aaac), so
/// category labels (4.5:1) and dimmed text (3:1) stay legible on a hovered row.
#[allow(non_snake_case)]
pub fn HOVER_FILL() -> Color32 {
    design_token(0x303134, 0x5e5f63, Some(0xadaeb0))
}
/// Soft shadow under a lifted element (a section header being dragged); black, a little stronger on dark grounds.
#[allow(non_snake_case)]
pub fn SHADOW() -> Color32 {
    if theme() == Theme::Light { Color32::from_black_alpha(55) } else { Color32::from_black_alpha(110) }
}
/// Fill of a switched-on icon button (active rail tool, active overlay) (`--icon-btn-on`).
#[allow(non_snake_case)]
pub fn ICON_BTN_ON() -> Color32 {
    design_token(0x3a3b3f, 0x66686b, None)
}
/// Fill of the chosen part of a segmented control (`--seg-active`). Medium: #6c6e71 of the table gave primary text
/// on it 4.29:1, one step darker (#686a6d) gives 4.55:1. Light: the fill of a switched-on button.
#[allow(non_snake_case)]
pub fn SEG_ACTIVE() -> Color32 {
    match theme() {
        Theme::Light => ICON_BTN_ON(),
        _ => design_token(0x55565a, 0x686a6d, None),
    }
}
/// Hairlines (category and subheading rules, separators) (`--rule`). A quiet separator, not needed to identify a
/// control, so not held to 3:1 (contrast_tests checks that it stays visible).
#[allow(non_snake_case)]
#[inline]
pub fn RULE() -> Color32 {
    design_token(0x2c2d30, 0x5e6063, None)
}
/// Grouped controls: a surface set off from the panel, no frame (`--group-fill`).
#[allow(non_snake_case)]
#[inline]
pub fn GROUP_FILL() -> Color32 {
    design_token(0x222326, 0x424346, None)
}
/// Frame of a secondary button (`--btn2-frame`), the same tone as the frame of fields ([`FIELD_STROKE`]).
#[allow(non_snake_case)]
pub fn BTN2_FRAME() -> Color32 {
    FIELD_STROKE()
}
/// Track of the sliders of the panels (`--slider-rail`). Dark: #666666 of the table gave 2.997:1 on the panel, #676767
/// reached 3:1, on the panel of 1.8 #6a6a6a (the frame of fields uses the same tone).
#[allow(non_snake_case)]
pub fn SLIDER_RAIL() -> Color32 {
    match (theme(), high_contrast()) {
        (Theme::Light, _) | (_, true) => SLIDER_TRACK(),
        _ => design_token(0x6a6a6a, 0x9a9c9f, None),
    }
}
/// Fill of a slider from its default to its value (`--slider-fill`).
#[allow(non_snake_case)]
pub fn SLIDER_FILL() -> Color32 {
    design_token(0xb0b0b0, 0xd0d0d0, None)
}
/// Knob of a slider (`--slider-knob`).
#[allow(non_snake_case)]
pub fn SLIDER_KNOB() -> Color32 {
    design_token(0xe0e0e0, 0xf4f4f4, None)
}
/// Shade over everything but the photo while the lights are dimmed (L, first step) (`--lights-dim`), and when they
/// are off (`--lights-off`): black in every theme.
#[allow(non_snake_case)]
pub fn LIGHTS_DIM() -> Color32 {
    Color32::from_black_alpha(184)
}
#[allow(non_snake_case)]
pub fn LIGHTS_OFF() -> Color32 {
    Color32::BLACK
}
/// Opacity of [`PANEL_FLOAT`]: the 68 % of the design where that keeps primary text ([`TEXT`]) on the field at
/// 4.5:1 over a white and a black photo, otherwise the least opacity that does. The design's blur cannot help over a
/// plain bright photo: at 68 % TEXT reached only 4.2:1 (Dark) and 3.0:1 (Medium) over white, so the field is made
/// just dense enough (about 73 % Dark, 83 % Medium; contrast_tests).
pub fn panel_float_alpha() -> f32 {
    let p = PANEL();
    let text = TEXT();
    let over = |a: f32, photo: f32| {
        let m = |c: u8| (c as f32 * a + photo * (1.0 - a)).round() as u8;
        Color32::from_rgb(m(p.r()), m(p.g()), m(p.b()))
    };
    (0..=32)
        .map(|k| PANEL_FLOAT_ALPHA + (1.0 - PANEL_FLOAT_ALPHA) * k as f32 / 32.0)
        .find(|&a| wcag_ratio(text, over(a, 255.0)) >= 4.55 && wcag_ratio(text, over(a, 0.0)) >= 4.55)
        .unwrap_or(1.0)
}

/// Least opacity of a floating surface (1.9): over a calm photo the field may thin out to this, never further (the
/// field must stay a field, and the blur alone does not separate text from fine structure).
pub const PANEL_FLOAT_MIN_ALPHA: f32 = 0.40;

/// Text colours a floating surface must keep legible, with their WCAG minimum: primary text 4.5:1, secondary text
/// ([`TEXT_DIM`]) 3:1.
fn float_texts() -> [(Color32, f64); 4] {
    [(TEXT(), 4.55), (TEXT_STRONG(), 4.55), (SLIDER_NAME_CHANGED(), 4.55), (TEXT_DIM(), 3.05)]
}

/// Opacity of a floating surface over a backdrop whose darkest and brightest colours (after the blur) are `dark` and
/// `light` (1.9): the least opacity, in steps of 1/64 from [`PANEL_FLOAT_MIN_ALPHA`], at which every text of
/// [`float_texts`] keeps its contrast over both; at worst opaque. Over black and white this is at least
/// [`panel_float_alpha`]'s rule for primary text; over a calm mid-tone photo it is much thinner.
pub fn panel_float_alpha_over(dark: Color32, light: Color32) -> f32 {
    let p = PANEL();
    let texts = float_texts();
    let over = |a: f32, b: Color32| {
        let m = |c: u8, d: u8| (c as f32 * a + d as f32 * (1.0 - a)).round() as u8;
        Color32::from_rgb(m(p.r(), b.r()), m(p.g(), b.g()), m(p.b(), b.b()))
    };
    let ok = |a: f32| [dark, light].iter().all(|&b| {
        let g = over(a, b);
        texts.iter().all(|&(t, min)| wcag_ratio(t, g) >= min)
    });
    (0..=64)
        .map(|k| PANEL_FLOAT_MIN_ALPHA + (1.0 - PANEL_FLOAT_MIN_ALPHA) * k as f32 / 64.0)
        .find(|&a| ok(a))
        .unwrap_or(1.0)
}

/// WCAG 2.2 contrast ratio of two opaque colours.
pub fn wcag_ratio(a: Color32, b: Color32) -> f64 {
    let lum = |c: Color32| {
        let ch = |v: u8| {
            let c = v as f64 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
    };
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Floating surface (detached section, info bar on the photo, badges): the panel at [`panel_float_alpha`]
/// (`--panel-float`).
#[allow(non_snake_case)]
pub fn PANEL_FLOAT() -> Color32 {
    let p = PANEL();
    Color32::from_rgba_unmultiplied(p.r(), p.g(), p.b(), (panel_float_alpha() * 255.0).round() as u8)
}

/// Color label `l` (1 red, 2 yellow, 3 green, 4 blue, 5 purple; 0 = none) as the interface draws it (`--label-*`):
/// a graphical object, ≥ 3:1 on the panel of every theme (contrast_tests). Medium: red, blue and purple of the table
/// stayed below 3:1 on the panel, they are lightened just enough (#e06060 → #e57878, #6a94dc → #7098dd,
/// #a678d4 → #af86d8). Light: darker tones of the same hues.
#[allow(non_snake_case)]
pub fn LABEL(l: u8) -> Color32 {
    match l {
        1 => design_token(0xc84a4a, 0xe57878, Some(0xa83232)),
        2 => design_token(0xc9a83a, 0xdcbc4c, Some(0x7f6410)),
        3 => design_token(0x4c9a58, 0x5cb068, Some(0x2e7438)),
        4 => design_token(0x4a78c2, 0x7098dd, Some(0x2e5aa8)),
        5 => design_token(0x8c5cba, 0xaf86d8, Some(0x74449e)),
        _ => design_token(0x606060, 0x9a9c9f, None),
    }
}

/// Dot of a colour label of another program that graineo has no label for (orange, pink, cyan, brown, gray;
/// `foreign_ui_mapping.rs`): a graphical object like [`LABEL`], ≥ 3:1 on the panel of every theme (contrast_tests).
#[allow(non_snake_case)]
pub fn FOREIGN_DOT(colour: &str) -> Color32 {
    match colour {
        "orange" => design_token(0xd0802c, 0xe0964c, Some(0x8a4a0c)),
        "pink" => design_token(0xc85a9c, 0xdc84b8, Some(0xa23a7a)),
        "cyan" => design_token(0x3aa0b0, 0x5cc0cc, Some(0x1a6470)),
        "brown" => design_token(0x9a6a44, 0xc09070, Some(0x74482a)),
        _ => design_token(0x8a8a8a, 0xb4b4b4, Some(0x5a5a5a)),
    }
}

/// Ground tones of expanded series and stacks in the grid (neighbouring groups alternate; `--series-1/2`), behind the
/// cards. Dark: the values of the app before 1.7; Medium: the design table; Light: the same hues a step darker than
/// the window ground, so the group stays visible around its cards.
#[allow(non_snake_case)]
pub fn SERIES_TONES() -> [Color32; 2] {
    [design_token(0x1c2a3c, 0x3e4656, Some(0x97a3b6)), design_token(0x2a2a40, 0x463f56, Some(0xa49cb8))]
}

/// Fill of the active (clicked) grid tile: a little below [`ICON_BTN_ON`] towards the selection fill
/// ([`HOVER_FILL`]), quieter, still apart from it (contrast_tests).
#[allow(non_snake_case)]
pub fn TILE_ACTIVE() -> Color32 {
    mix(ICON_BTN_ON(), HOVER_FILL(), 0.35)
}
/// Number in the header of a grid tile at rest: between [`TEXT_DIM`] and [`DIMMED`], ≥ 3:1 on the grid ground
/// and the series tones (contrast_tests); the name at rest uses [`TEXT_DIM`].
#[allow(non_snake_case)]
pub fn TILE_HEAD() -> Color32 {
    mix(TEXT_DIM(), DIMMED(), 0.3)
}
/// Frame of the active grid tile: a little below [`DIMMED`], ≥ 3:1 on [`TILE_ACTIVE`] (contrast_tests).
#[allow(non_snake_case)]
pub fn TILE_ACTIVE_RING() -> Color32 {
    // Medium and Light: DIMMED stayed below 3:1 on the active fill and the series tones there, TEXT_DIM reaches it
    if theme() == Theme::Dark { mix(DIMMED(), TILE_ACTIVE(), 0.12) } else { TEXT_DIM() }
}
fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

fn relative_luminance(c: Color32) -> f64 {
    let ch = |v: u8| {
        let c = v as f64 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
}

/// WCAG contrast ratio of two opaque colors.
fn contrast_ratio(a: Color32, b: Color32) -> f64 {
    let (x, y) = (relative_luminance(a), relative_luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Label line colour `l` on the filmstrip cell ground `ground` (a selected or hovered cell has a lighter or darker
/// ground than the panel): [`LABEL`] itself when it stands out ≥ 3:1, otherwise mixed with white or black, whichever
/// needs less, until it does (contrast_tests).
pub fn label_on(l: u8, ground: Color32) -> Color32 {
    let ground = if ground.a() == 0 { PANEL() } else { ground };
    let base = LABEL(l);
    if contrast_ratio(base, ground) >= 3.0 {
        return base;
    }
    let reach = |end: Color32| (1..=20).map(|i| i as f32 / 20.0).map(|t| (t, mix(base, end, t))).find(|(_, c)| contrast_ratio(*c, ground) >= 3.0);
    match (reach(Color32::WHITE), reach(Color32::BLACK)) {
        (Some((a, ca)), Some((b, cb))) => if a <= b { ca } else { cb },
        (Some((_, c)), None) | (None, Some((_, c))) => c,
        (None, None) => base,
    }
}

/// Plates behind a collapsed stack or series in the grid and the strips (two filled surfaces offset to the top right,
/// a pile of prints): the front plate is a graphical object, ≥ 3:1 on the card ground (PANEL) in every theme and
/// still visible on a hovered or selected card (contrast_tests).
#[allow(non_snake_case)]
pub fn STACK_PLATE() -> Color32 {
    if high_contrast() { gray(0x8a) } else { gray(0x6c) }
}
/// The rear plate: [`STACK_PLATE`] half mixed with the ground it lies on.
pub fn stack_plate_back(ground: Color32) -> Color32 {
    let f = STACK_PLATE();
    let m = |a: u8, b: u8| ((a as u16 + b as u16) / 2) as u8;
    Color32::from_rgb(m(f.r(), ground.r()), m(f.g(), ground.g()), m(f.b(), ground.b()))
}

/// Offset of the front stack plate (the rear one lies twice as far) for a photo in `area`: 3 pt at a 150 pt photo,
/// scaled and kept between 2 and 4 pt, whole points.
pub fn stack_plate_offset(area: egui::Rect) -> f32 {
    (area.width().max(area.height()) / 50.0).clamp(2.0, 4.0).round()
}

/// Paint the two stack plates behind the photo `photo` (already drawn, room made by the caller): copies of the photo's
/// shape (same size and rounding [`RADIUS_INNER`]) offset to the top right, only their parts outside the photo
/// painted. `ground` is the colour under the tile, `d` the offset ([`stack_plate_offset`] of the image area).
pub fn stack_plates(p: &egui::Painter, photo: egui::Rect, ground: Color32, d: f32) {
    let clip = p.clip_rect();
    let above = egui::Rect::from_min_max(egui::pos2(photo.left(), photo.top() - 2.0 * d), egui::pos2(photo.right() + 2.0 * d, photo.top()));
    let right = egui::Rect::from_min_max(egui::pos2(photo.right(), photo.top()), egui::pos2(photo.right() + 2.0 * d, photo.bottom()));
    for area in [above, right] {
        let q = p.with_clip_rect(area.intersect(clip));
        q.rect_filled(photo.translate(egui::vec2(2.0 * d, -2.0 * d)), RADIUS_INNER, stack_plate_back(ground));
        q.rect_filled(photo.translate(egui::vec2(d, -d)), RADIUS_INNER, STACK_PLATE());
    }
}

/// State marks of a grid card: the file is missing (`STATE_MISSING`) or its volume is not connected
/// (`STATE_OFFLINE`); graphical objects, ≥ 3:1 on the card in every theme (contrast_tests).
#[allow(non_snake_case)]
pub fn STATE_MISSING() -> Color32 {
    design_token(0xdc6e5a, 0xf08a78, Some(0xa83a28))
}
#[allow(non_snake_case)]
pub fn STATE_OFFLINE() -> Color32 {
    design_token(0xc8a05a, 0xe0bc78, Some(0x7f5e18))
}

/// States in interface text (1.7, tokens instead of fixed colours): fine / attention / error, e.g. the verdict of a
/// dialog, a pair or duplicate "safe"/"probable", "not reachable", "too little space". Text ≥ 4.5:1 on the panel and on
/// the window ground in every theme (contrast_tests).
#[allow(non_snake_case)]
pub fn STATE_OK() -> Color32 {
    design_token(0x4cc26a, 0x9be8ab, Some(0x0f4a1f))
}
#[allow(non_snake_case)]
pub fn STATE_WARN() -> Color32 {
    design_token(0xe0b040, 0xf2d27a, Some(0x553c00))
}
#[allow(non_snake_case)]
pub fn STATE_ERROR() -> Color32 {
    design_token(0xe8705f, 0xffbcb0, Some(0x7d1f14))
}
/// Calm warning tone of a lasting state that is not an error but worth knowing (the top bar mark "Ohne Grafikkarte"):
/// a muted amber, clearly more orange than [`GOLD`] (hue 26° against 42°) so it never reads as a main button or a
/// selection mark. Symbol ≥ 3:1 on the top bar's ground and on a hovered button in every theme (contrast_tests).
#[allow(non_snake_case)]
pub fn CAUTION() -> Color32 {
    design_token(0xd8874a, 0xf4b984, Some(0x6e3a18))
}
/// Curve and points of "smoothing" (noise reduction) in the detail graph (`detail_graph.rs`), a muted blue-grey that
/// stands apart from the sharpening curve in [`TEXT`].
#[allow(non_snake_case)]
pub fn SMOOTH_CURVE() -> Color32 {
    design_token(0x7d9fae, 0x9cc0cf, Some(0x3b6879))
}
/// Ground of a dangerous button in a dialog ("Endgültig löschen"), framed in [`STATE_ERROR`], text [`TEXT_STRONG`].
#[allow(non_snake_case)]
pub fn DANGER_FILL() -> Color32 {
    design_token(0x5a2220, 0x6e3330, Some(0xf0c8c2))
}

/// Text color on an interface surface instead of plain white/black (`--text-strong`).
#[allow(non_snake_case)]
#[inline]
pub fn TEXT_STRONG() -> Color32 {
    gray(0xff)
}

/// Accent color for colored interface text (warnings, states) that must stay legible on light ground:
/// on the light theme the tone is darkened, on Medium lightened, hue kept (text ≥ 4.5:1, contrast_tests).
pub fn ui_accent(c: Color32) -> Color32 {
    match theme() {
        Theme::Dark => c,
        // 1.7: on the mid-grey surfaces of Medium the tone is lightened (60 % toward white), hue kept
        Theme::Medium => {
            let k = |x: u8| (x as f32 + (255.0 - x as f32) * 0.6).round() as u8;
            Color32::from_rgba_unmultiplied(k(c.r()), k(c.g()), k(c.b()), c.a())
        }
        Theme::Light => {
            let k = |x: u8| (x as f32 * 0.36) as u8;
            Color32::from_rgba_unmultiplied(k(c.r()), k(c.g()), k(c.b()), c.a())
        }
    }
}

/// Gold of a pressed / hovered main button.
#[allow(non_snake_case)]
pub fn GOLD_PRESSED() -> Color32 {
    if theme() == Theme::Light { Color32::from_rgb(0xa8, 0x7a, 0x1e) } else { Color32::from_rgb(0xa8, 0x8e, 0x50) }
}
#[allow(non_snake_case)]
pub fn GOLD_HOVER() -> Color32 {
    if theme() == Theme::Light { Color32::from_rgb(0xd2, 0xa2, 0x3e) } else { Color32::from_rgb(0xdc, 0xbf, 0x76) }
}

/// Gold surface of a main button (and the gold pair badge). Light theme: a light gold with dark
/// text like in the dark themes instead of the darker ochre of [`GOLD`], which read as "disabled"; the surface only
/// needs to stand apart, its meaning is carried by the text (contrast_tests: ON_GOLD / GOLD_FILL ≥ 4.5:1).
#[allow(non_snake_case)]
#[inline]
pub fn GOLD_FILL() -> Color32 {
    if theme() == Theme::Light { Color32::from_rgb(0xc4, 0x92, 0x2a) } else { GOLD() }
}

/// Text on a gold surface ([`GOLD_FILL`]): dark in every theme.
#[allow(non_snake_case)]
#[inline]
pub fn ON_GOLD() -> Color32 {
    Color32::from_rgb(0x16, 0x14, 0x10)
}

#[allow(non_snake_case)]
#[inline]
pub fn PANEL_DARK() -> Color32 {
    ui_rgb(0x0f, 0x10, 0x11)
}
/// Ground of the measuring displays (histogram, parade/waveform, vectorscope): one step darker than the panel of the
/// theme, so the displays sit in the panel instead of standing out as black boxes. Dark: as before.
#[allow(non_snake_case)]
#[inline]
pub fn SCOPE_BG() -> Color32 {
    match theme() {
        Theme::Dark => PANEL_DARK(),
        Theme::Medium => Color32::from_gray(0x30),
        Theme::Light => Color32::from_gray(0xc8),
    }
}

/// Lines and labels of the measuring displays, given by their dark-theme grey. The light theme maps them relative
/// to [`SCOPE_BG`] (the plain mirror would put faint rings exactly on the ground).
pub fn scope_gray(v: u8) -> Color32 {
    match theme() {
        Theme::Light => Color32::from_gray((0xc8 as f32 - (v as f32 - 0x0f as f32).max(0.0) * 1.1).round().max(0x10 as f32) as u8),
        _ => gray(v),
    }
}

/// Channel curves of the histograms (R, G, B), ≥ 3:1 against [`SCOPE_BG`] (see contrast_tests): dark theme as
/// before, medium a little brighter, light dark saturated tones.
#[allow(non_snake_case)]
pub fn HIST_CHANNELS() -> [Color32; 3] {
    match theme() {
        Theme::Dark => [
            Color32::from_rgba_unmultiplied(220, 70, 70, 120).to_opaque().gamma_multiply(0.9),
            Color32::from_rgba_unmultiplied(70, 200, 90, 120).to_opaque().gamma_multiply(0.9),
            Color32::from_rgba_unmultiplied(80, 120, 235, 120).to_opaque().gamma_multiply(0.9),
        ],
        Theme::Medium => [Color32::from_rgb(0xf4, 0x6c, 0x6c), Color32::from_rgb(0x5c, 0xd8, 0x6c), Color32::from_rgb(0x84, 0xa4, 0xff)],
        Theme::Light => [Color32::from_rgb(0xb0, 0x18, 0x18), Color32::from_rgb(0x14, 0x70, 0x24), Color32::from_rgb(0x20, 0x3c, 0xc0)],
    }
}

/// "Glowing areas" overlay on the photo (where the HDR rendition lies above SDR white): from +0.5, +1 and +2 stops.
/// Drawn on the photo, so the same in every theme; warm tones, apart from the red/blue of the clipping warning.
#[allow(non_snake_case)]
pub fn GLOW_LEVELS() -> [Color32; 3] {
    [Color32::from_rgb(0xff, 0xe4, 0x70), Color32::from_rgb(0xff, 0xa0, 0x28), Color32::from_rgb(0xff, 0x4c, 0xc8)]
}

/// Dark halo under the clipping rings of the pointer dots (scope_pointer.rs): keeps them visible on any trace.
pub fn SCOPE_CLIP_HALO() -> Color32 {
    Color32::from_black_alpha(190)
}

/// Ring of a pointer dot whose channel is blown out in the display (the RAW may still hold detail); on
/// [`SCOPE_CLIP_HALO`], ≥ 3:1 (contrast_tests).
pub fn SCOPE_CLIP_DISPLAY() -> Color32 {
    Color32::WHITE
}

/// Ring of a pointer dot whose channel is clipped in the RAW (the sensor overflowed); on [`SCOPE_CLIP_HALO`], ≥ 3:1.
pub fn SCOPE_CLIP_RAW() -> Color32 {
    Color32::from_rgb(0xff, 0x4c, 0x3c)
}

/// The mark "RAW" in the readout box of the display: text over the info box, ≥ 4.5:1 (contrast_tests).
pub fn SCOPE_CLIP_RAW_TEXT() -> Color32 {
    match theme() {
        Theme::Dark => Color32::from_rgb(0xff, 0x6a, 0x5c),
        Theme::Medium => Color32::from_rgb(0xff, 0xb4, 0xaa),
        Theme::Light => Color32::from_rgb(0xa8, 0x10, 0x0c),
    }
}

/// Fine vertical line at SDR white in the histogram of a photo with HDR on (muted, ≥ 3:1 against [`SCOPE_BG`]).
#[allow(non_snake_case)]
pub fn HIST_SDR_WHITE() -> Color32 {
    scope_gray(0x70)
}

/// Opacity of the black info box of the dark theme (was 150: only 3.9:1 for its text over a white photo).
const INFO_BOX_DARK_ALPHA: u8 = 190;

/// Opacity of the image info box on the photo (medium and light theme; dark keeps its black box).
pub const INFO_BOX_ALPHA: f32 = 0.88;

/// Ground of the image info box on the photo: panel color of the theme, slightly transparent, so the box belongs
/// to the interface; dark theme: a black box, dense enough that its text keeps 4.5:1 over a white photo.
pub fn info_box_fill() -> Color32 {
    if theme() == Theme::Dark {
        return Color32::from_black_alpha(INFO_BOX_DARK_ALPHA);
    }
    let p = PANEL();
    Color32::from_rgba_unmultiplied(p.r(), p.g(), p.b(), (INFO_BOX_ALPHA * 255.0).round() as u8)
}

/// Text colors of the image info box: (main rows, file name, notices in yellow). Dark: light grays on the black box;
/// the other themes use TEXT_STRONG and TEXT and a yellow of their own. In every theme all are ≥ 4.5:1 over a black
/// and a white photo through the box (contrast_tests).
pub fn info_box_text() -> (Color32, Color32, Color32) {
    match theme() {
        Theme::Dark => (gray(0xd8), gray(0xb0), Color32::from_rgb(0xd2, 0xae, 0x52)),
        Theme::Medium => (TEXT_STRONG(), TEXT(), Color32::from_rgb(0xf4, 0xd8, 0x8c)),
        Theme::Light => (TEXT_STRONG(), TEXT(), Color32::from_rgb(0x3e, 0x2c, 0x00)),
    }
}

/// Ground of a small label chip on the photo (pane names of the comparison, angle while straightening, state
/// labels): the ground of the image info box, a little denser when `hot` (hovered, open menu). Same look as the info
/// box in every theme; its text is [`photo_chip_text`].
pub fn photo_chip_fill(hot: bool) -> Color32 {
    let f = info_box_fill();
    if !hot {
        return f;
    }
    let a = (f.a() as u16 + 35).min(250) as u8;
    let u = f.to_srgba_unmultiplied();
    if theme() == Theme::Dark { Color32::from_black_alpha(a) } else { Color32::from_rgba_unmultiplied(u[0], u[1], u[2], a) }
}

/// Badge of a RAW+JPEG pair on a grid photo (`library_pair_view.rs`): (fill, text). `gold`: the shown version stands
/// out (gold surface, dark text as on the main button); `behind`: the half behind of an opened pair (dim text on the
/// floating surface); else the floating surface with bright text like the "HDR" badge. Contrast: contrast_tests
/// (over a black and a white photo).
pub fn pair_badge_colors(gold: bool, behind: bool) -> (Color32, Color32) {
    if gold {
        (GOLD_FILL(), ON_GOLD())
    } else if behind {
        (PANEL_FLOAT(), TEXT_DIM())
    } else {
        (PANEL_FLOAT(), TEXT_STRONG())
    }
}

/// Text of a label chip on the photo ([`photo_chip_fill`]): the main text colour of the image info box
/// (≥ 4.5:1 over a black and a white photo through the chip, contrast_tests).
pub fn photo_chip_text() -> Color32 {
    info_box_text().0
}

/// Bars of the mini tone equalizer on the photo (tone_eq_ui.rs), on [`info_box_fill`]: (zones, the zone under the
/// pointer). Both ≥ 3:1 over a black and a white photo through the box, and apart from each other (contrast_tests).
pub fn teq_bars() -> (Color32, Color32) {
    match theme() {
        Theme::Dark => (gray(0x90), gray(0xf0)),
        _ => {
            let (strong, text, _) = info_box_text();
            (text.lerp_to_gamma(PANEL(), if theme() == Theme::Light { 0.12 } else { 0.25 }), strong)
        }
    }
}

/// Clipping triangle of the histogram: lit (clipped) and unlit.
pub fn clip_triangle(lit: bool) -> Color32 {
    if lit { scope_gray(0xee) } else { scope_gray(0x55) }
}

/// Pixel of a computed display image (parade/waveform/vectorscope) for theme `t`: `light` is the color the dark
/// theme draws additively on black (0…1 per channel). Dark: opaque as before. Medium: the same light added to the
/// ground (premultiplied, opacity = strongest channel). Light: dark ink on the light ground, opacity = density,
/// hue kept (`ink` = the cell's tone darkened), so more pixels = stronger mark as on the dark ground.
pub fn scope_pixel(t: Theme, light: [f32; 3]) -> Color32 {
    let q = |x: f32| (x.clamp(0.0, 1.0) * 255.0) as u8;
    match t {
        // empty cells transparent: the ground of the display (SCOPE_BG) shows through instead of a black image
        Theme::Dark | Theme::Medium => {
            let a = light[0].max(light[1]).max(light[2]).min(1.0);
            Color32::from_rgba_premultiplied(q(light[0].min(a)), q(light[1].min(a)), q(light[2].min(a)), q(a))
        }
        Theme::Light => {
            let a = light[0].max(light[1]).max(light[2]).min(1.0);
            if a <= 0.0 {
                return Color32::TRANSPARENT;
            }
            // tone of the cell at full strength, darkened to an ink (max channel 0.42, others relative)
            let ink = |x: f32| (x / a).min(1.0) * 0.42 * a;
            Color32::from_rgba_premultiplied(q(ink(light[0])), q(ink(light[1])), q(ink(light[2])), q((a * 1.15).min(1.0)))
        }
    }
}

#[allow(non_snake_case)]
#[inline]
pub fn TEXT() -> Color32 {
    if high_contrast() { gray(0xf2) } else { design_token(0xcfcfcf, 0xebebeb, None) }
}
#[allow(non_snake_case)]
#[inline]
pub fn TEXT_DIM() -> Color32 {
    if high_contrast() { gray(0xd6) } else { design_token(0xa6a6a6, 0xd8d8d8, None) }
}
/// Stars (rating in cards, filmstrip, info bar, compare; "Sterne ab" in the filter bar and the filmstrip filter
/// field): one source for every place that draws them (1.9.0). Empty star outline: ≥ 3:1 on every ground a star lies on
/// (panel, buttons, hovered and selected cards, popups, series tones; contrast_tests), clearly darker than a set star.
#[allow(non_snake_case)]
#[inline]
pub fn STAR_OFF() -> Color32 {
    if high_contrast() { gray(0xc0) } else { design_token(0x969696, 0xc8c8c8, Some(0x4c4c4c)) }
}
/// A set star (neutral, filled where drawn as a shape) and an active "Sterne ab" cell.
#[allow(non_snake_case)]
#[inline]
pub fn STAR_ON() -> Color32 {
    TEXT_STRONG()
}
/// A star under the pointer (not yet set): brighter than an empty one, still apart from a set one.
#[allow(non_snake_case)]
#[inline]
pub fn STAR_HOVER() -> Color32 {
    TEXT()
}
/// Set rating stars in the photo toolbar and the compare footer (gold): darkened on the light theme, lightened on
/// Medium, so they keep ≥ 3:1 on the bar (contrast_tests).
#[allow(non_snake_case)]
#[inline]
pub fn STAR_GOLD() -> Color32 {
    if high_contrast() { design_token(0xf0d070, 0xf8e090, Some(0x5e4600)) } else { design_token(0xe8c55a, 0xf0d070, Some(0x735600)) }
}
/// Slider names: brighter than TEXT_DIM() so the panels read less grey in grey.
#[allow(non_snake_case)]
#[inline]
pub fn CATEGORY_LABEL() -> Color32 {
    gray(if high_contrast() { 0xe4 } else { 0xbc })
}
#[allow(non_snake_case)]
#[inline]
pub fn SLIDER_LABEL() -> Color32 {
    gray(if high_contrast() { 0xe8 } else { 0xc4 })
}
/// Names and values of sliders and field rows at rest (1.7 "Leiste Schrift und Regler"): dimmed like secondary text,
/// yet ≥ 4.5:1 on every ground, as the name is the only label of its control (contrast_tests).
#[allow(non_snake_case)]
#[inline]
pub fn SLIDER_NAME() -> Color32 {
    gray(if high_contrast() { 0xe4 } else { 0xbc })
}
/// Names and values of an adjusted slider: a little brighter than at rest, below [`TEXT_STRONG`] (hover, drag).
#[allow(non_snake_case)]
#[inline]
pub fn SLIDER_NAME_CHANGED() -> Color32 {
    TEXT()
}

thread_local! {
    /// Set while the body of a floating field is drawn: its translucent ground over the photo leaves no room for the
    /// dimmed rest colour (contrast_tests), so names and values there rest in [`SLIDER_NAME_CHANGED`].
    pub(crate) static ON_PHOTO: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Colour of a slider name or value: dimmed at rest, a little brighter when adjusted, bright on hover and drag.
pub fn slider_text_color(enabled: bool, hot: bool, changed: bool) -> Color32 {
    if !enabled {
        DIMMED()
    } else if hot {
        TEXT_STRONG()
    } else if changed || ON_PHOTO.with(|f| f.get()) {
        SLIDER_NAME_CHANGED()
    } else {
        SLIDER_NAME()
    }
}
/// Subheadings inside sections: dimmer than TEXT_DIM (≥ 3:1 on every ground, contrast_tests), so they
/// separate from the slider names below them.
#[allow(non_snake_case)]
#[inline]
pub fn SUBHEAD_LABEL() -> Color32 {
    gray(if high_contrast() { 0xd0 } else { 0xb0 })
}
/// Dimmed text: rows and notes that are present but not in use (folders only on disk, offline volumes,
/// the hint of "Ordner ansehen"). Dimmer than TEXT_DIM, still ≥ 3:1 on every ground (contrast_tests).
#[allow(non_snake_case)]
#[inline]
pub fn DIMMED() -> Color32 {
    if high_contrast() { gray(0xc0) } else { design_token(0x8c8c8c, 0xb3b3b3, None) }
}
/// Grip mark of the panel widths and the filmstrip height when hovered (`panel_width.rs`): clearly below [`TEXT`],
/// at least 3:1 on the gap (IMAGE_BG) in every theme (contrast_tests).
#[allow(non_snake_case)]
pub fn GRIP_MARK() -> Color32 {
    DIMMED()
}
/// Ground of a filmstrip cell under the pointer that is not selected: fainter than [`HOVER_FILL`] (the selection), so
/// hovering never reads as selecting.
#[allow(non_snake_case)]
pub fn STRIP_HOVER() -> Color32 {
    gray(0x25)
}
/// Thin ring of a selected (not active) filmstrip cell, on [`HOVER_FILL`].
#[allow(non_snake_case)]
pub fn STRIP_PICKED_RING() -> Color32 {
    gray(0xa0)
}
/// [`GRIP_MARK`] while dragging: a little brighter.
#[allow(non_snake_case)]
pub fn GRIP_MARK_ACTIVE() -> Color32 {
    TEXT_DIM()
}
/// Veil over a panel area that is out of use (library sections while a folder is viewed): PANEL with the
/// strongest opacity that keeps [`DIMMED`] text below it at ≥ 3:1, so every text under the veil stays
/// readable in every theme and the dimming is still visible (contrast_tests).
#[allow(non_snake_case)]
pub fn DIM_VEIL() -> Color32 {
    let bg = PANEL();
    let text = DIMMED();
    let lum = |c: Color32| {
        let ch = |v: u8| {
            let c = v as f64 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
    };
    let ratio = |a: Color32| {
        let (x, y) = (lum(a), lum(bg));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    };
    let over = |a: u8| {
        let m = |t: u8, b: u8| ((t as u32 * (255 - a as u32) + b as u32 * a as u32 + 127) / 255) as u8;
        Color32::from_rgb(m(text.r(), bg.r()), m(text.g(), bg.g()), m(text.b(), bg.b()))
    };
    // 3.1 leaves a little room for rounding in the blend; at most the former fixed veil (160)
    let a = (0..=160u8).rev().find(|&a| ratio(over(a)) >= 3.1).unwrap_or(0);
    Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), a)
}
/// Opacity for disabled or switched-off controls (`ui.multiply_opacity`): the same strength as [`DIM_VEIL`],
/// so primary text stays clearly dimmer and [`DIMMED`] text still keeps ≥ 3:1 (contrast_tests).
#[allow(non_snake_case)]
pub fn DIM_OPACITY() -> f32 {
    1.0 - DIM_VEIL().a() as f32 / 255.0
}
/// A color dimmed by [`DIM_OPACITY`] (disabled text and symbols drawn directly with the painter).
pub fn dimmed(c: Color32) -> Color32 {
    c.gamma_multiply(DIM_OPACITY())
}
/// Extra vertical space per slider row.
pub const SLIDER_AIR: f32 = 4.0;
/// Right text edge of every slider value (number, step name, range): this far inside the row's right edge, which is
/// where the track ends (its knob pad), so all values of a panel share one right edge whatever their width.
pub const VALUE_RIGHT_INSET: f32 = 7.0;

thread_local! {
    /// Test hook (cfg(test)): right text edges of the slider values laid out on this thread.
    #[cfg(test)]
    pub static VALUE_EDGES: std::cell::RefCell<Vec<f32>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Record the right text edge of a slider value (tests only).
fn value_edge(_x: f32) {
    #[cfg(test)]
    VALUE_EDGES.with(|v| v.borrow_mut().push(_x));
}
/// Active choice: lighter surface with a fine light line at the bottom.
#[allow(non_snake_case)]
#[inline]
pub fn ACTIVE_FILL() -> Color32 {
    ICON_BTN_ON()
}
#[allow(non_snake_case)]
#[inline]
pub fn ACTIVE_MARK() -> Color32 {
    gray(0xa8)
}
/// Secondary button surface (no frame) and input fields (darker than the surroundings).
#[allow(non_snake_case)]
#[inline]
pub fn BUTTON_FILL() -> Color32 {
    gray(0x2b)
}
/// Ground of every input and path field (1.7 polish): an inset well, darker than panel and window in the dark
/// themes and lighter in the light one, so a field never looks like a button (buttons are a raised [`BUTTON_FILL`]).
/// Text, placeholder and frame on it are checked in `contrast_tests`.
#[allow(non_snake_case)]
pub fn FIELD_FILL() -> Color32 {
    design_token(0x111214, 0x3c3d40, None)
}
/// Frame of an input field (1.7): the field lies on [`WINDOW`] and keeps a visible frame also while empty and
/// unfocused, ≥ 3:1 against the panel and against a dialog's window ground (the field must read as a field
/// there too, where its own ground is invisible). A step lighter than [`FIELD_STROKE`], which only reaches 3:1 on
/// the panel.
#[allow(non_snake_case)]
pub fn FIELD_FRAME() -> Color32 {
    match (theme(), high_contrast()) {
        (Theme::Dark, hc) => Color32::from_gray(if hc { 0x84 } else { 0x72 }),
        (Theme::Medium, hc) => if hc { Color32::from_gray(0xc4) } else { Color32::from_rgb(0xa8, 0xaa, 0xad) },
        (Theme::Light, hc) => Color32::from_gray(if hc { 0x4c } else { 0x60 }),
    }
}
/// Frame of an input field while it has the focus: clearly lighter (dark themes) or darker (light) than
/// [`FIELD_FRAME`].
#[allow(non_snake_case)]
pub fn FIELD_FOCUS() -> Color32 {
    TEXT_DIM()
}
#[allow(non_snake_case)]
#[inline]
pub fn FIELD_STROKE() -> Color32 {
    // frames of controls: at least 3:1 against the panel on Medium and Light (WCAG 1.4.11)
    match (theme(), high_contrast()) {
        // `--field-stroke`: dark #666666 of the table gave 2.997:1 on the panel, #676767 reached 3:1; the panel of 1.8
        // (#1d1e21) needs #6a6a6a
        (Theme::Dark, hc) => if hc { Color32::from_gray(0x78) } else { Color32::from_gray(0x6a) },
        (Theme::Medium, hc) => if hc { Color32::from_gray(0xba) } else { Color32::from_rgb(0x9a, 0x9c, 0x9f) },
        (Theme::Light, hc) => Color32::from_gray(if hc { 0x50 } else { 0x70 }),
    }
}
/// Track of the plain egui sliders (thumbnail size, zoom, quality …): a graphical object, ≥ 3:1 against every
/// ground it sits on in every theme (the frame colour of controls; egui would draw it in the button fill, which on
/// Medium is almost the panel colour).
#[allow(non_snake_case)]
#[inline]
pub fn SLIDER_TRACK() -> Color32 {
    match (theme(), high_contrast()) {
        (Theme::Dark, hc) => Color32::from_gray(if hc { 0x8c } else { 0x7c }),
        (Theme::Medium, hc) => Color32::from_gray(if hc { 0xcc } else { 0xbc }),
        (Theme::Light, hc) => Color32::from_gray(if hc { 0x48 } else { 0x58 }),
    }
}

/// Add a plain egui slider with the visible track [`SLIDER_TRACK`] (egui paints the rail in the inactive fill).
pub fn slider_add(ui: &mut egui::Ui, slider: impl egui::Widget) -> egui::Response {
    ui.scope(|ui| {
        ui.visuals_mut().widgets.inactive.bg_fill = SLIDER_TRACK();
        ui.add(slider)
    })
    .inner
}

/// [`slider_add`] with a fixed size.
pub fn slider_add_sized(ui: &mut egui::Ui, size: impl Into<egui::Vec2>, slider: impl egui::Widget) -> egui::Response {
    let size = size.into();
    ui.scope(|ui| {
        ui.visuals_mut().widgets.inactive.bg_fill = SLIDER_TRACK();
        ui.add_sized(size, slider)
    })
    .inner
}
#[allow(non_snake_case)]
#[inline]
pub fn ACCENT() -> Color32 {
    gray(0xb8)
}
/// The app's blue for "on" and "chosen" (switch on, progress bar, chosen mode, links) – never gold.
#[allow(non_snake_case)]
#[inline]
pub fn BLUE() -> Color32 {
    // ≥ 3:1 against the panels of every theme (switches, chosen segments)
    match theme() {
        Theme::Dark => Color32::from_rgb(0x35, 0x74, 0xcc),
        Theme::Medium => Color32::from_rgb(0x5a, 0x9a, 0xf0),
        Theme::Light => Color32::from_rgb(0x2a, 0x64, 0xb8),
    }
}
/// Text on a [`BLUE`] surface.
#[allow(non_snake_case)]
#[inline]
pub fn ON_BLUE() -> Color32 {
    if theme() == Theme::Medium { Color32::from_gray(0x10) } else { Color32::WHITE }
}
/// Text variant of [`BLUE`] (clickable lines): lighter on dark ground, darker on the light theme.
#[allow(non_snake_case)]
#[inline]
pub fn BLUE_TEXT() -> Color32 {
    match theme() {
        Theme::Light => Color32::from_rgb(0x1a, 0x4c, 0x94),
        Theme::Medium => Color32::from_rgb(0xb4, 0xd2, 0xff),
        Theme::Dark => Color32::from_rgb(0x7f, 0xaa, 0xe6),
    }
}
/// Gold tone for "active" and "selected" (underline of the active area, active toggles, selection frame);
/// darker on the light theme for legibility.
#[allow(non_snake_case)]
#[inline]
pub fn GOLD() -> Color32 {
    if theme() == Theme::Light { Color32::from_rgb(0x8a, 0x64, 0x18) } else { Color32::from_rgb(0xc8, 0xaa, 0x62) }
}

/// Colored tracks as in common photo apps (muted so they don't shout).
pub const GRADIENT_TEMP: [Color32; 2] = [Color32::from_rgb(0x4d, 0x7c, 0xc7), Color32::from_rgb(0xd9, 0xc0, 0x4a)];
pub const GRADIENT_TINT: [Color32; 2] = [Color32::from_rgb(0x5f, 0xb0, 0x5a), Color32::from_rgb(0xc4, 0x5a, 0xb8)];
pub const GRADIENT_SAT: [Color32; 2] = [Color32::from_gray(0x80), Color32::from_rgb(0xd8, 0x6a, 0x3c)];
pub const GRADIENT_RED: [Color32; 2] = [Color32::from_gray(0x50), Color32::from_rgb(0xd0, 0x55, 0x4c)];
pub const GRADIENT_GREEN: [Color32; 2] = [Color32::from_gray(0x50), Color32::from_rgb(0x62, 0xb8, 0x5c)];
pub const GRADIENT_BLUE: [Color32; 2] = [Color32::from_gray(0x50), Color32::from_rgb(0x5a, 0x86, 0xd8)];
pub const GRADIENT_EXPOSURE: [Color32; 2] = [Color32::from_gray(0x2a), Color32::from_gray(0xd0)];

/// Fonts: IBM Plex Mono (embedded, SIL OFL) for the whole interface – labels,
/// values, section headers –, SF Pro (system font) for longer texts such as the help cards.
fn load_fonts(ctx: &egui::Context) {
    use egui::epaint::text::{FontData, FontDefinitions, FontFamily, VariationCoords};
    let mut defs = FontDefinitions::default();
    let defaults = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let plex = [
        ("plex", &include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf")[..]),
        ("plex-medium", &include_bytes!("../assets/fonts/IBMPlexMono-Medium.ttf")[..]),
        // optional proportional interface font (Settings → Interface → Font)
        ("plex-sans", &include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf")[..]),
        ("plex-sans-medium", &include_bytes!("../assets/fonts/IBMPlexSans-Medium.ttf")[..]),
        ("phosphor", &include_bytes!("../assets/fonts/Phosphor-Light.ttf")[..]),
        // font of the brand (SIL OFL): only for the name "graineo" (top left, see brand.rs)
        ("syne", &include_bytes!("../assets/fonts/Syne-Medium.ttf")[..]),
        // symbols Plex and egui's fonts lack (★ ⌘ ⌥ ⇧ ⋯ ▸ …), a small subset of DejaVu Sans (scripts/make-symbol-font.sh)
        ("symbols", &include_bytes!("../assets/fonts/DejaVuSans-Symbols.ttf")[..]),
    ];
    for (name, bytes) in plex {
        defs.font_data.insert(name.to_string(), std::sync::Arc::new(FontData::from_static(bytes)));
    }
    // Japanese glyphs (Plex Mono has none): IBM Plex Sans JP Regular (SIL OFL), last in every chain. The browser build
    // has it once Japanese was chosen (web_assets; web_runner::asset loads the fonts again when it arrives).
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    let japanese: Option<&'static [u8]> = Some(include_bytes!("../assets/fonts/IBMPlexSansJP-Regular.ttf"));
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    let japanese = crate::web_assets::loaded(crate::web_assets::JAPANESE_FONT);
    if let Some(bytes) = japanese {
        defs.font_data.insert("plex-jp".to_string(), std::sync::Arc::new(FontData::from_static(bytes)));
    }
    let jp = japanese.map(|_| "plex-jp".to_string());
    let mut sf = Vec::new();
    if let Ok(bytes) = sysdirs::vfs::read("/System/Library/Fonts/SFNS.ttf") {
        let mut data = FontData::from_owned(bytes);
        data.tweak.coords = VariationCoords::new([("wght", 440.0)]);
        defs.font_data.insert("sf".to_string(), std::sync::Arc::new(data));
        sf.push("sf".to_string());
    }
    // Windows: Segoe UI as system font, Segoe UI Symbol for stars, flags, arrows (otherwise empty boxes)
    if cfg!(windows) {
        let fonts = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into()).join("Fonts");
        for (name, file) in [("segoe", "segoeui.ttf"), ("segoe-symbol", "seguisym.ttf")] {
            if let Ok(bytes) = sysdirs::vfs::read(fonts.join(file)) {
                defs.font_data.insert(name.to_string(), std::sync::Arc::new(FontData::from_owned(bytes)));
                sf.push(name.to_string());
            }
        }
    }
    // Plex first, then SF and the egui default for glyphs Plex lacks (arrows, symbols); the symbol subset only after the
    // system fonts, so macOS and Windows draw them as before and the browser and Linux get them instead of empty boxes
    sf.push("symbols".to_string());
    let chain = |first: &str| -> Vec<String> { std::iter::once(first.to_string()).chain(sf.iter().cloned()).chain(defaults.iter().cloned()).chain(jp.clone()).collect() };
    let (regular, medium) = if sans_font() { ("plex-sans", "plex-sans-medium") } else { ("plex", "plex-medium") };
    defs.families.insert(FontFamily::Proportional, chain(regular));
    defs.families.insert(FontFamily::Monospace, chain("plex"));
    defs.families.insert(FontFamily::Name("semibold".into()), chain(medium));
    defs.families.insert(FontFamily::Name("icons".into()), vec!["phosphor".to_string()]);
    defs.families.insert(FontFamily::Name("brand".into()), chain("syne"));
    defs.families.insert(FontFamily::Name("sans".into()), sf.iter().cloned().chain(defaults.iter().cloned()).chain(jp.clone()).collect());
    ctx.set_fonts(defs);
}

/// Emphasised font (IBM Plex Mono Medium) for headings and values.
pub fn semibold(size: f32) -> egui::FontId {
    let family = egui::FontFamily::Name("semibold".into());
    egui::FontId::new(size, family)
}

/// Font of the brand (Syne Medium), only for the name of the app.
pub fn brand(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name("brand".into()))
}

/// System font (SF Pro) for body text, e.g. in the help cards.
pub fn sans(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name("sans".into()))
}

/// Base size of the interface (IBM Plex Mono, 11.5 pt).
pub const UI_SIZE: f32 = 11.5;
/// Small text of the design (1.7): labels, chips of the filter block.
pub const SMALL_SIZE: f32 = 10.5;

/// Capitals with letter spacing (section headers, groups), as on a measuring instrument.
/// Shown title of a section: one German word with two meanings gets the meaning of the section in other languages
/// ("Verlauf" is the edit history here, the gradient in the masks).
pub fn section_title(title: &str) -> &str {
    match title {
        "Verlauf" => crate::menu::i18n::german_or("Verlauf", crate::tr("Verlauf (Bearbeitungsschritte)")),
        _ => title,
    }
}

pub fn caps(painter: &egui::Painter, text: &str, font: egui::FontId, color: Color32) -> std::sync::Arc<egui::Galley> {
    caps_spaced(painter, text, font, color, 1.1)
}

pub fn caps_spaced(painter: &egui::Painter, text: &str, font: egui::FontId, color: Color32, spacing: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    job.append(&crate::tr(text).to_uppercase(), 0.0, egui::TextFormat { font_id: font, color, extra_letter_spacing: spacing, ..Default::default() });
    painter.layout_job(job)
}

/// Galley of a control name (slider, field row, switch of a panel) in normal writing (1.7: section titles and
/// subheadings stay in capitals, the names of the controls below them do not).
fn name_galley(painter: &egui::Painter, text: &str, color: Color32) -> std::sync::Arc<egui::Galley> {
    painter.layout_no_wrap(crate::tr(text).to_string(), egui::FontId::proportional(UI_SIZE), color)
}

/// Control name, left-aligned and vertically centred at `at`; returns: text rect.
fn label_name(painter: &egui::Painter, at: egui::Pos2, text: &str, color: Color32) -> egui::Rect {
    let g = name_galley(painter, text, color);
    let r = egui::Align2::LEFT_CENTER.anchor_size(at, g.size());
    painter.galley(r.min, g, color);
    r
}

/// Width of a slider name as [`slider`] paints it.
pub fn slider_name_width(painter: &egui::Painter, label: &str) -> f32 {
    name_galley(painter, label, TEXT()).size().x
}

/// Cell of a switch in the name line of a slider that starts at `row_top` (left edge `left`): right after the name
/// and the place of its "?" (kept free also while the "?" is hidden, so nothing moves on hover), clear of the value
/// field at the right end; as high as the name line (17 pt below [`SLIDER_AIR`] / 2).
pub fn slider_switch_cell(painter: &egui::Painter, left: f32, row_top: f32, label: &str, help: bool) -> egui::Rect {
    let x = left + slider_name_width(painter, label) + if help { 10.0 + 7.0 + ITEM_GAP } else { ITEM_GAP };
    // as high as the name line (17 pt), so the cell never reaches into the track below
    egui::Rect::from_min_size(egui::pos2(x, row_top), egui::vec2(SWITCH_CELL.x, 17.0))
}

pub fn apply_theme(ctx: &egui::Context) {
    load_fonts(ctx);
    let light = ui_theme() == Theme::Light;
    ctx.options_mut(|o| o.theme_preference = if light { egui::ThemePreference::Light } else { egui::ThemePreference::Dark });
    let mut v = if light { egui::Visuals::light() } else { egui::Visuals::dark() };
    if light {
        v.window_shadow.color = Color32::from_black_alpha(40);
        v.popup_shadow.color = Color32::from_black_alpha(30);
        v.hyperlink_color = BLUE_TEXT();
    }
    v.panel_fill = PANEL();
    v.window_fill = WINDOW();
    v.extreme_bg_color = PANEL_DARK();
    v.faint_bg_color = ui_rgb(0x1c, 0x1d, 0x1f);
    v.override_text_color = Some(TEXT());
    v.selection.bg_fill = gray(0x68);
    v.selection.stroke = Stroke::new(1.0, gray(0xe0));
    v.widgets.noninteractive.bg_fill = PANEL();
    let hc = high_contrast();
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, gray(if hc { 0x6a } else { 0x34 }));
    v.widgets.inactive.bg_fill = BUTTON_FILL();
    v.widgets.inactive.weak_bg_fill = BUTTON_FILL();
    // Basic rule: anything with a fill or a frame is clickable; plain text is a label. Secondary buttons: surface, no frame.
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    v.widgets.hovered.bg_stroke = Stroke::NONE;
    v.widgets.active.bg_stroke = Stroke::NONE;
    if hc {
        // high contrast: buttons get a visible frame, disabled controls stay legible
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, gray(0x5a));
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, gray(0x8a));
    }
    // disabled widgets fade by the same strength as switched-off sections: their text (DIMMED) stays ≥ 3:1
    v.disabled_alpha = DIM_OPACITY();
    // input fields on the window ground with a fine frame (1.7, see `text_field`)
    v.text_edit_bg_color = Some(FIELD_FILL());
    // Mac convention: arrow cursor on controls (hand only on the web); brightening shows clickability
    v.interact_cursor = None;
    v.widgets.hovered.bg_fill = HOVER_FILL();
    v.widgets.hovered.weak_bg_fill = HOVER_FILL();
    v.widgets.active.bg_fill = ACTIVE_FILL();
    v.widgets.active.weak_bg_fill = ACTIVE_FILL();
    v.slider_trailing_fill = false;
    // 1.7: controls, fields and menus with the inner radius, windows and dialogs with the radius of a surface
    // (switches stay square, they are painted by `switch`)
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = egui::CornerRadius::same(RADIUS_INNER as u8);
    }
    v.window_corner_radius = egui::CornerRadius::same(RADIUS_SURFACE as u8);
    v.menu_corner_radius = egui::CornerRadius::same(RADIUS_INNER as u8);
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.slider_rail_height = 2.0;
        // the scroll bar gets its own space: content never runs under it
        s.spacing.scroll = egui::style::ScrollStyle::solid();
        s.spacing.scroll.bar_inner_margin = 2.0;
        s.spacing.scroll.bar_outer_margin = 2.0;
        s.spacing.item_spacing = egui::vec2(ITEM_GAP, ROW_GAP);
        s.spacing.interact_size.y = 18.0;
        // narrow, calm scroll bar that doesn't light up on hover
        // floating: takes no space (otherwise panels whose content depends on the
        // available height – e.g. the filmstrip – grow a little with every frame)
        let mut scroll = egui::style::ScrollStyle::floating();
        scroll.bar_width = 6.0;
        scroll.floating_width = 2.0;
        // Content never touches the bar – a band of [`SCROLL_BAND`] stays free on the right (below for
        // horizontal bars) while the bar is shown: thin bar 1 pt from the edge, 6 pt free before it (2 when it widens
        // under the pointer). Row highlights and right-aligned numbers end before the band.
        scroll.bar_outer_margin = 3.0; // clear of the width grip beside the panel
        scroll.floating_allocated_width = SCROLL_BAND;
        scroll.dormant_background_opacity = 0.0;
        scroll.active_background_opacity = 0.0;
        scroll.interact_background_opacity = 0.0;
        scroll.dormant_handle_opacity = 0.0; // invisible at rest, shows on hover and drag
        scroll.active_handle_opacity = 0.4;
        scroll.interact_handle_opacity = 0.55;
        hard_edges(&mut scroll);
        s.spacing.scroll = scroll;
        // No hints on mere hover – explanations come via a click on "?"
        s.interaction.tooltip_delay = 1.0e9;
        for (style, size) in [
            (egui::TextStyle::Body, UI_SIZE),
            (egui::TextStyle::Button, UI_SIZE),
            (egui::TextStyle::Small, 10.5),
            (egui::TextStyle::Heading, 13.0),
            (egui::TextStyle::Monospace, UI_SIZE),
        ] {
            if let Some(f) = s.text_styles.get_mut(&style) {
                f.size = size;
            }
        }
    });
}

/// Slider of a settings or dialog row (1.7 polish): the row's title stays on the left (the caller's row), this draws
/// in the right part a track and knob in the panels' style (rail [`SLIDER_RAIL`], fill [`SLIDER_FILL`] from the
/// default to the value, square knob [`SLIDER_KNOB`]) and the value right-aligned in a value column. At most
/// [`SETTINGS_SLIDER_W`] wide (half the room when that is less), right-aligned. Click jumps, drag moves (⇧ finer, [`crate::drag_keys`]),
/// double-click resets to `default`. `unit` follows the value (e.g. " %"). Returns: changed.
pub fn settings_slider(ui: &mut egui::Ui, id_salt: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>, default: f64, step: f64, decimals: usize, unit: &str) -> bool {
    let w = SETTINGS_SLIDER_W.min((ui.available_width() * 0.5).max(120.0));
    settings_slider_w(ui, id_salt, value, range, default, step, decimals, unit, w)
}

/// [`settings_slider`] `width` wide (a card row gives the slider the room left of a note).
#[allow(clippy::too_many_arguments)]
pub fn settings_slider_w(ui: &mut egui::Ui, id_salt: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>, default: f64, step: f64, decimals: usize, unit: &str, width: f32) -> bool {
    let (lo, hi) = (*range.start(), *range.end());
    let before = *value;
    let w = width.max(80.0);
    let (outer, _) = ui.allocate_exact_size(egui::vec2(w, CONTROL_H), egui::Sense::hover());
    let value_w = 44.0;
    let track_rect = egui::Rect::from_min_max(egui::pos2(outer.left() + 6.0, outer.top()), egui::pos2(outer.right() - value_w - ITEM_GAP, outer.bottom()));
    let value_rect = egui::Rect::from_min_max(egui::pos2(outer.right() - value_w, outer.top()), outer.max);
    let id = ui.make_persistent_id(("settings-slider", id_salt));
    let track = ui.interact(track_rect.expand2(egui::vec2(6.0, 0.0)), id, egui::Sense::click_and_drag());
    let enabled = ui.is_enabled();
    let x_of = |v: f64| track_rect.left() + track_rect.width() * ((v - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
    let v_of = |x: f32| lo + (hi - lo) * ((x - track_rect.left()) / track_rect.width()).clamp(0.0, 1.0) as f64;
    let quantize = |v: f64, q: f64| ((v / q).round() * q).clamp(lo, hi);
    let fine = crate::drag_keys::fine(ui);
    if enabled {
        if track.double_clicked() {
            *value = default;
        } else if track.drag_started() || track.clicked() {
            if let Some(p) = track.interact_pointer_pos() {
                if (p.x - x_of(*value)).abs() > 9.0 {
                    *value = quantize(v_of(p.x), step);
                }
            }
            ui.data_mut(|d| d.insert_temp(id, crate::drag_keys::Steps::new(*value, fine)));
        } else if track.dragged() {
            *value = drag_steps(ui, &track, id, *value, track_rect.width(), fine, step, lo..=hi, false);
        }
    }
    let painter = ui.painter();
    let dim = if enabled { 1.0 } else { 0.5 };
    let y = track_rect.center().y;
    painter.rect_filled(egui::Rect::from_min_max(egui::pos2(track_rect.left(), y - 0.5), egui::pos2(track_rect.right(), y + 0.5)), 0.0, SLIDER_RAIL().gamma_multiply(dim));
    let (x0, x) = (x_of(default), x_of(*value));
    let hot = enabled && (track.hovered() || track.dragged());
    let fill = if enabled { if hot { TEXT_STRONG() } else { SLIDER_FILL() } } else { gray(0x5c) };
    painter.rect_filled(egui::Rect::from_min_max(egui::pos2(x0.min(x), y - 0.5), egui::pos2(x0.max(x), y + 0.5)), 0.0, fill);
    let (kw, kh) = if track.dragged() { (3.0, 15.0) } else if hot { (3.0, 14.0) } else { (2.0, 12.0) };
    let center = egui::pos2(x, y);
    painter.rect_filled(egui::Rect::from_center_size(center, egui::vec2(kw + 2.0, kh + 2.0)), 0.0, Color32::from_black_alpha(140));
    let knob = if !enabled { gray(0x66) } else if hot { TEXT_STRONG() } else { SLIDER_KNOB() };
    painter.rect_filled(egui::Rect::from_center_size(center, egui::vec2(kw, kh)), 0.0, knob);
    use crate::menu::i18n::DeComma;
    let text = format!("{:.*}{unit}", decimals, *value).de_comma();
    let color = if enabled { TEXT() } else { DIMMED() };
    let g = painter.layout_no_wrap(text, egui::FontId::proportional(UI_SIZE), color);
    painter.galley(egui::pos2(value_rect.right() - g.size().x, value_rect.center().y - g.size().y / 2.0), g, color);
    *value != before
}

/// Largest width of a [`settings_slider`] (track and value column).
pub const SETTINGS_SLIDER_W: f32 = 240.0;

/// Slider: name, track, value.
/// - Double-click on name or track: default value
/// - Click on the track jumps there, dragging the knob adjusts relatively; with ⇧ ten times finer
/// - Click the value to type it, or drag horizontally
/// - Mouse over the row + ↑/↓ steps the value (⇧ coarse, ⌥ fine)
/// The fill runs from the default value to the current value, so deviations are visible at once.
pub fn slider(ui: &mut egui::Ui, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>, default: f64, step: f64) -> bool {
    slider_hint(ui, label, value, range, default, step, "")
}

pub fn slider_hint(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    default: f64,
    step: f64,
    hint: &str,
) -> bool {
    slider_full(ui, label, value, range, default, step, hint, None, 0.0)
}

thread_local! {
    /// Set by [`slider_hint_switch`] for the next slider: right end of its name's click area (the switch cell after it).
    static NAME_END: std::cell::Cell<Option<f32>> = const { std::cell::Cell::new(None) };
    /// Set by [`slider_plain_log_f32`] for the next slider: its track runs logarithmically.
    static SLIDER_LOG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Set by [`slider_detents`] for the next slider: it takes its steps only (ticks on the track, no fine steps).
    static SLIDER_DETENTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Set by [`with_slider_controls`] around a slider: the controls line of its help card instead of [`SLIDER_CONTROLS`].
    static CONTROLS: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
    /// Set by [`slider_gradient_multi`] for the next slider: colour stops of its track (evenly spaced).
    static SLIDER_STOPS: std::cell::RefCell<Vec<Color32>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// [`slider_hint`] whose name line holds a switch cell ([`slider_switch_cell`]) right after the name: the name's click
/// area (double-click resets) ends before the cell, so the two never share a point.
pub fn slider_hint_switch(ui: &mut egui::Ui, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>, default: f64, step: f64, hint: &str, cell: egui::Rect) -> bool {
    NAME_END.with(|c| c.set(Some(cell.left())));
    let r = slider_full(ui, label, value, range, default, step, hint, None, 0.0);
    NAME_END.with(|c| c.set(None));
    r
}

/// Draws the sliders of `add` with `controls` as the last line of their help card (a translation key, e.g. what ⌥
/// shows while dragging, [`crate::slider_reveal`]); `None`: the usual line.
pub fn with_slider_controls<R>(controls: Option<&'static str>, add: impl FnOnce() -> R) -> R {
    let before = CONTROLS.with(|c| c.replace(controls));
    let r = add();
    CONTROLS.with(|c| c.set(before));
    r
}

/// Marker for [`slider_plain`]: no help card, no tooltip on the name.
const PLAIN: &str = "\u{0}plain";

/// Left text edge of a tool tray (Masks, Retouch): category headings ([`category`]), slider names of
/// [`slider_plain`], notes ([`note`]) and status lines start this far right of the content edge; areas (lists,
/// buttons, row highlights, tracks) start at the content edge itself. Inside a collapsible group (`sections::Section::local`)
/// the content is indented by the group step, so its names line up with the group title.
pub const TEXT_INSET: f32 = 4.0;

/// [`slider`] for tools whose sliders share a name with a slider of the Edit panel but act differently (local masks,
/// removal size …): same operation (double-click resets to `default`), but without the help card of the global slider.
/// The name starts at the text edge of the tray ([`TEXT_INSET`]).
pub fn slider_plain(ui: &mut egui::Ui, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>, default: f64, step: f64) -> bool {
    slider_full(ui, label, value, range, default, step, PLAIN, None, TEXT_INSET)
}

/// Dimmed note line of a tool tray (hint, state, count): small, wrapped, at the text edge ([`TEXT_INSET`]).
pub fn note(ui: &mut egui::Ui, text: &str) -> egui::Response {
    egui::Frame::NONE
        .inner_margin(egui::Margin { left: TEXT_INSET as i8, ..Default::default() })
        .show(ui, |ui| ui.add(egui::Label::new(egui::RichText::new(text).small().color(TEXT_DIM())).wrap()))
        .inner
}

/// Width of `ui` that is visible (inside indented sections a wide row before can widen the layout beyond the panel).
pub fn visible_width(ui: &egui::Ui) -> f32 {
    ui.available_width().min(ui.clip_rect().right() - ui.cursor().left() - 4.0).max(40.0)
}

/// [`slider_plain`] for `f32` values (the mask and retouch data).
pub fn slider_plain_f32(ui: &mut egui::Ui, label: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, default: f32, step: f64) -> bool {
    let mut v = *value as f64;
    // never wider than the visible panel (inside indented sections a wide row before can widen the layout, and the
    // value at the right edge would be clipped)
    let w = visible_width(ui).max(60.0);
    let changed = ui.allocate_ui(egui::vec2(w, 0.0), |ui| {
        ui.set_max_width(w);
        slider_plain(ui, label, &mut v, *range.start() as f64..=*range.end() as f64, default as f64, step)
    }).inner;
    if changed {
        *value = v as f32;
    }
    changed
}

/// [`slider_plain_f32`] with a logarithmic track (sizes from a few to some hundred points: every step of the track
/// is the same factor). `range` must start above 0.
pub fn slider_plain_log_f32(ui: &mut egui::Ui, label: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, default: f32, step: f64) -> bool {
    SLIDER_LOG.with(|c| c.set(*range.start() > 0.0));
    let changed = slider_plain_f32(ui, label, value, range, default, step);
    SLIDER_LOG.with(|c| c.set(false));
    changed
}

/// [`slider`] that takes nothing but its steps (a setting that exists only at these values, e.g. Sigma's five noise
/// steps): a tick on the track at every step, ⇧ and ⌥ do not refine, typed values snap to the nearest step.
/// [`slider_detents`] with a tooltip ([`slider_hint`]).
pub fn slider_detents_hint(ui: &mut egui::Ui, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>, default: f64, step: f64, hint: &str) -> bool {
    SLIDER_DETENTS.with(|c| c.set(true));
    let changed = slider_hint(ui, label, value, range, default, step, hint);
    SLIDER_DETENTS.with(|c| c.set(false));
    changed
}

pub fn slider_detents(ui: &mut egui::Ui, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>, default: f64, step: f64) -> bool {
    SLIDER_DETENTS.with(|c| c.set(true));
    let changed = slider(ui, label, value, range, default, step);
    SLIDER_DETENTS.with(|c| c.set(false));
    changed
}

/// Position 0 … 1 of `v` on a track from `lo` to `hi`, linear or logarithmic (`log`, `lo` > 0).
fn track_t(v: f64, lo: f64, hi: f64, log: bool) -> f64 {
    if log {
        (v.max(lo).ln() - lo.ln()) / (hi.ln() - lo.ln())
    } else {
        (v - lo) / (hi - lo)
    }
}

/// Value at position `t` (0 … 1) of the track, the inverse of [`track_t`].
fn track_v(t: f64, lo: f64, hi: f64, log: bool) -> f64 {
    if log {
        (lo.ln() + t * (hi.ln() - lo.ln())).exp()
    } else {
        lo + (hi - lo) * t
    }
}

/// The value `shown` after this frame's movement of a dragged `track` (`width` points wide, `range`, `log`); the drag is
/// kept under `id`.
#[allow(clippy::too_many_arguments)]
pub fn drag_steps(ui: &egui::Ui, track: &egui::Response, id: egui::Id, shown: f64, width: f32, fine: bool, step: f64, range: std::ops::RangeInclusive<f64>, log: bool) -> f64 {
    let (lo, hi) = (*range.start(), *range.end());
    let mut drag = ui.data(|d| d.get_temp(id)).unwrap_or(crate::drag_keys::Steps::new(shown, fine));
    let value = drag.moved(shown, f64::from(track.drag_delta().x / width), fine, step, |t| track_v(t, lo, hi, log), |v| track_t(v, lo, hi, log));
    ui.data_mut(|d| d.insert_temp(id, drag));
    value
}

/// Slider with a colored track (e.g. temperature blue → yellow).
pub fn slider_gradient(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    default: f64,
    step: f64,
    hint: &str,
    grad: [Color32; 2],
) -> bool {
    slider_full(ui, label, value, range, default, step, hint, Some(grad), 0.0)
}

/// Slider with a track of several evenly spaced colour stops (hue: the colours of the circle; saturation: grey → colour).
/// Only for colour values, never for tonal ones.
#[allow(clippy::too_many_arguments)]
pub fn slider_gradient_multi(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    default: f64,
    step: f64,
    hint: &str,
    stops: &[Color32],
) -> bool {
    let (Some(&a), Some(&b)) = (stops.first(), stops.last()) else {
        return slider_hint(ui, label, value, range, default, step, hint);
    };
    SLIDER_STOPS.with(|s| *s.borrow_mut() = stops.to_vec());
    let changed = slider_full(ui, label, value, range, default, step, hint, Some([a, b]), 0.0);
    SLIDER_STOPS.with(|s| s.borrow_mut().clear());
    changed
}

/// Range slider for a hue range:
/// track with gradient `color_at(0 … 100)`, two knobs for from/to (values 0 … 100,
/// distance at least `min_span`). The area outside is darkened. Dragging moves the
/// nearer knob, double-click on name or track resets to `default`.
#[allow(clippy::too_many_arguments)]
pub fn hue_range(ui: &mut egui::Ui, label: &str, value: &mut [f32; 2], default: [f32; 2], min_span: f32, color_at: impl Fn(f32) -> Color32, hint: &str) -> bool {
    let before = *value;
    let enabled = ui.is_enabled();
    // a little air between the sliders (the row is taller, the slider itself sits at the top)
    // the same row height as every slider (name line 17 pt, track below)
    let (outer, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), SLIDER_ROW_H), egui::Sense::hover());
    let row = egui::Rect::from_min_size(outer.min + egui::vec2(0.0, (SLIDER_ROW_H - 31.0) / 2.0), egui::vec2(outer.width(), 31.0));
    let pad = 7.0;
    let label_rect = egui::Rect::from_min_size(row.min, egui::vec2(row.width() - 64.0, 17.0));
    let value_rect = egui::Rect::from_min_max(egui::pos2(row.right() - 60.0, row.top()), egui::pos2(row.right(), row.top() + 17.0));
    let track_rect = egui::Rect::from_min_max(egui::pos2(row.left() + pad, row.top() + 18.0), egui::pos2(row.right() - pad, row.bottom()));
    let id = ui.scope_id().with(("lr-hue-range", label));
    let name = ui.interact(label_rect, id.with("name"), egui::Sense::click());
    let track = ui.interact(track_rect.expand2(egui::vec2(pad, 0.0)), id.with("track"), egui::Sense::click_and_drag());
    let x_of = |v: f32| track_rect.left() + track_rect.width() * (v / 100.0).clamp(0.0, 1.0);
    let fine = crate::drag_keys::fine(ui);
    let v_of = |x: f32| (100.0 * (x - track_rect.left()) / track_rect.width()).clamp(0.0, 100.0).round();
    let set = |value: &mut [f32; 2], which: usize, v: f32| {
        if which == 0 {
            value[0] = v.min(value[1] - min_span).max(0.0);
        } else {
            value[1] = v.max(value[0] + min_span).min(100.0);
        }
    };
    if enabled {
        if name.double_clicked() || track.double_clicked() {
            crate::history::reset_gesture();
            *value = default;
        } else if track.drag_started() || track.clicked() {
            if let Some(p) = track.interact_pointer_pos() {
                let v = v_of(p.x);
                let which = usize::from((v - value[0]).abs() > (v - value[1]).abs() || (v > value[1]));
                set(value, which, v);
                ui.data_mut(|d| {
                    d.insert_temp(id, which);
                    d.insert_temp(id, crate::drag_keys::Steps::new(f64::from(value[which]), fine));
                });
            }
        } else if track.dragged() {
            let which: usize = ui.data(|d| d.get_temp(id)).unwrap_or(0);
            let v = drag_steps(ui, &track, id, f64::from(value[which]), track_rect.width(), fine, 1.0, 0.0..=100.0, false);
            set(value, which, v as f32);
        }
    }
    let hot = enabled && (ui.rect_contains_pointer(row) || track.dragged());
    let painter = ui.painter();
    let changed = *value != default;
    let color = slider_text_color(enabled, hot, changed);
    let name_text = label_name(painter, label_rect.left_center(), label, color);
    let text = format!("{:.0} / {:.0}", value[0], value[1]);
    value_edge(value_rect.right() - VALUE_RIGHT_INSET);
    painter.text(value_rect.right_center() - egui::vec2(VALUE_RIGHT_INSET, 0.0), egui::Align2::RIGHT_CENTER, text, egui::TextStyle::Body.resolve(ui.style()), color);

    // Track with gradient, darkened outside the range
    let y = track_rect.center().y;
    let rail = egui::Rect::from_min_max(egui::pos2(track_rect.left(), y - 2.0), egui::pos2(track_rect.right(), y + 2.0));
    let alpha = if enabled { 1.0 } else { 0.35 };
    let mut mesh = egui::Mesh::default();
    const STEPS: usize = 24;
    for i in 0..=STEPS {
        let t = i as f32 / STEPS as f32;
        let c = color_at(t * 100.0).gamma_multiply(alpha);
        let x = rail.left() + rail.width() * t;
        mesh.colored_vertex(egui::pos2(x, rail.top()), c);
        mesh.colored_vertex(egui::pos2(x, rail.bottom()), c);
        if i > 0 {
            let k = (2 * i) as u32;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k, k + 1);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
    let (xa, xb) = (x_of(value[0]), x_of(value[1]));
    let shade = Color32::from_black_alpha(150);
    painter.rect_filled(egui::Rect::from_min_max(rail.left_top(), egui::pos2(xa, rail.bottom())), 0.0, shade);
    painter.rect_filled(egui::Rect::from_min_max(egui::pos2(xb, rail.top()), rail.right_bottom()), 0.0, shade);
    let which: Option<usize> = track.dragged().then(|| ui.data(|d| d.get_temp(id)).unwrap_or(0));
    for (i, x) in [xa, xb].into_iter().enumerate() {
        let active = which == Some(i);
        let r = if active { 7.0 } else if enabled && track.hovered() { 6.5 } else { 5.5 };
        let center = egui::pos2(x, y);
        if active {
            painter.circle_filled(center, 12.0, overlay(28));
        }
        painter.circle_filled(center + egui::vec2(0.0, 1.0), r + 1.0, Color32::from_black_alpha(110));
        painter.circle_filled(center, r, if !enabled { gray(0x66) } else if hot { TEXT_STRONG() } else { gray(0xcf) });
    }
    if enabled && (track.hovered() || track.dragged()) {
        ui.ctx().set_cursor_icon(if track.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
    }
    name_hover(ui, name, name_text, id, hot, label, hint, "Knöpfe ziehen: Bereich von/bis · Doppelklick: zurücksetzen");
    *value != before
}

/// Slider in the style of common photo apps: name (left) and value (right) on top,
/// below it the track across the full width with a round knob.
#[allow(clippy::too_many_arguments)]
fn slider_full(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    default: f64,
    step: f64,
    hint: &str,
    grad: Option<[Color32; 2]>,
    inset: f32,
) -> bool {
    let before = *value;
    crate::sections::head::changed_note(label, (*value - default).abs() > step.abs() * 0.5 + 1e-9);
    let (lo, hi) = (*range.start(), *range.end());
    let enabled = ui.is_enabled();
    // 1.7 (design): a row of 36 pt – name and value in the first 17 pt, the track 18 … 34 pt below its top
    let (outer, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), SLIDER_ROW_H), egui::Sense::hover());
    let row = egui::Rect::from_min_size(outer.min, egui::vec2(outer.width(), 34.0));
    let pad = 1.0;
    // the name may start right of the row (`inset`, text edge of a tool tray); track and value keep their place
    let mut label_rect = egui::Rect::from_min_size(row.min + egui::vec2(inset, 0.0), egui::vec2(row.width() - 64.0 - inset, 17.0));
    if let Some(end) = NAME_END.with(|c| c.take()) {
        label_rect.max.x = label_rect.max.x.min(end).max(label_rect.min.x);
    }
    let value_rect = egui::Rect::from_min_max(egui::pos2(row.right() - 60.0, row.top()), egui::pos2(row.right(), row.top() + 17.0));
    let track_rect = egui::Rect::from_min_max(egui::pos2(row.left() + pad, row.top() + 17.0), egui::pos2(row.right() - pad, row.bottom()));
    let id = ui.scope_id().with(("lr-slider", label));
    // a slider of the register (crate::slider_registry): right-click on the name adds it to the favourites; in the
    // section "Favoriten" the name is also the handle to reorder (crate::favorites)
    let name = ui.interact(label_rect, id.with("name"), crate::favorites::name_sense());
    let track = ui.interact(track_rect.expand2(egui::vec2(pad, 0.0)), id.with("track"), egui::Sense::click_and_drag());
    let log = SLIDER_LOG.with(|c| c.take()) && lo > 0.0;
    let x_of = |v: f64| track_rect.left() + track_rect.width() * track_t(v, lo, hi, log).clamp(0.0, 1.0) as f32;
    let v_of = |x: f32| track_v(((x - track_rect.left()) / track_rect.width()).clamp(0.0, 1.0) as f64, lo, hi, log);
    let quantize = |v: f64, q: f64| ((v / q).round() * q).clamp(lo, hi);
    let detents = SLIDER_DETENTS.with(|c| c.take()) && step > 0.0;
    // ⇧ refines a drag, except on a slider that has its steps only
    let fine = crate::drag_keys::fine(ui) && !detents;
    // Only real operation counts as a change (double-click, click, drag, typing, arrow keys). A value outside
    // `range` (e.g. an as-shot temperature of 50000 K on a 2000…12000 K slider) is shown at the end of the track
    // and kept as it is: drawing never changes it.
    let mut operated = false;

    if enabled {
        if name.double_clicked() || track.double_clicked() {
            crate::history::reset_gesture();
            *value = default;
            operated = true;
        } else if track.drag_started() || track.clicked() {
            operated = true;
            // Click beside the knob: jump there; on the knob: drag relatively
            if let Some(p) = track.interact_pointer_pos() {
                if (p.x - x_of(*value)).abs() > 9.0 {
                    *value = quantize(v_of(p.x), step);
                }
            }
            ui.data_mut(|d| d.insert_temp(id, crate::drag_keys::Steps::new(*value, fine)));
        } else if track.dragged() {
            operated = true;
            *value = drag_steps(ui, &track, id, *value, track_rect.width(), fine, step, lo..=hi, log);
        }
    }

    // layer-aware: if a dropdown lies above it, the slider doesn't count as hovered
    let hot = enabled && (ui.rect_contains_pointer(row) || track.dragged());
    // the twin of a favourite (original place ↔ section "Favoriten") lights up with it; arrow keys stay with `hot`
    let lit = hot || (enabled && crate::favorites::twin_hovered(ui.ctx(), hot));
    let active = enabled && track.dragged();
    let knob_hot = enabled && (track.hovered() || active);
    let painter = ui.painter();
    let changed = (*value - default).abs() > step * 0.05;

    // Name and value: dimmed at rest, changed sliders slightly brighter, bright on hover and drag; double-click on
    // the name resets
    let text_color = slider_text_color(enabled, lit, changed);
    let name_text = label_name(painter, label_rect.left_center(), &crate::favorites::display_name(label), text_color);

    // Track (design): a hairline in [`SLIDER_RAIL`] (2 pt as a gradient), the centre mark on two-sided sliders, the
    // fill in [`SLIDER_FILL`] from the default value to the value
    let y = track_rect.top() + 7.5;
    let rail = egui::Rect::from_min_max(egui::pos2(track_rect.left(), y - 0.5), egui::pos2(track_rect.right(), y + 0.5));
    let dim = if enabled { 1.0 } else { 0.55 };
    match grad {
        Some([a, b]) => {
            let rail = rail.expand2(egui::vec2(0.0, 0.5));
            let stops = SLIDER_STOPS.with(|s| s.borrow().clone());
            let stops = if stops.len() >= 2 { stops } else { vec![a, b] };
            let mut mesh = egui::Mesh::default();
            let n = stops.len() - 1;
            for (i, c) in stops.iter().enumerate() {
                let x = rail.left() + rail.width() * i as f32 / n as f32;
                let c = c.gamma_multiply(dim);
                mesh.colored_vertex(egui::pos2(x, rail.top()), c);
                mesh.colored_vertex(egui::pos2(x, rail.bottom()), c);
            }
            for i in 0..n as u32 {
                let k = i * 2;
                mesh.add_triangle(k, k + 2, k + 3);
                mesh.add_triangle(k, k + 3, k + 1);
            }
            painter.add(egui::Shape::mesh(mesh));
        }
        None => {
            painter.rect_filled(rail, 0.0, SLIDER_RAIL().gamma_multiply(dim));
        }
    }
    let x0 = x_of(default);
    let x = x_of(*value);
    // Centre mark on two-sided sliders (1 × 8 pt)
    if lo < default && default < hi && grad.is_none() {
        painter.line_segment([egui::pos2(x0, y - 4.0), egui::pos2(x0, y + 4.0)], Stroke::new(1.0, SLIDER_RAIL().gamma_multiply(dim)));
    }
    if detents {
        // the steps the knob snaps to: small ticks below the rail
        let n = ((hi - lo) / step).round() as i32;
        for i in 0..=n {
            let tx = x_of(lo + step * i as f64);
            painter.line_segment([egui::pos2(tx, y + 2.0), egui::pos2(tx, y + 5.0)], Stroke::new(1.0, SLIDER_RAIL().gamma_multiply(dim)));
        }
    }
    if changed && grad.is_none() {
        let fill = if enabled { if lit { TEXT_STRONG() } else { SLIDER_FILL() } } else { gray(0x5c) };
        painter.rect_filled(egui::Rect::from_min_max(egui::pos2(x0.min(x), y - 0.5), egui::pos2(x0.max(x), y + 0.5)), 0.0, fill);
    }
    // Knob: 2 × 12 pt with a dark rim (design), wider on hover, with a halo while dragging
    let (kw, kh) = if active { (3.0, 15.0) } else if knob_hot { (3.0, 14.0) } else { (2.0, 12.0) };
    let center = egui::pos2(x, y);
    if active {
        painter.rect_filled(egui::Rect::from_center_size(center, egui::vec2(11.0, 19.0)), 0.0, overlay(22));
    }
    painter.rect_filled(egui::Rect::from_center_size(center, egui::vec2(kw + 2.0, kh + 2.0)), 0.0, Color32::from_black_alpha(140));
    let knob = if !enabled {
        gray(0x66)
    } else if knob_hot {
        TEXT_STRONG()
    } else {
        SLIDER_KNOB()
    };
    painter.rect_filled(egui::Rect::from_center_size(center, egui::vec2(kw, kh)), 0.0, knob);
    if knob_hot {
        ui.ctx().set_cursor_icon(if active { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
    }

    // Value: frameless, shown as a field on hover; sign on two-sided sliders
    let dec = decimals(step);
    let signed = lo < 0.0;
    // exposure always with two decimals (design), every other slider without them on whole values
    let exposure = label == "Belichtung";
    // the field is as wide as its text and ends so that the text ends at VALUE_RIGHT_INSET (a field as wide as
    // value_rect centres its text: "2,0" stood further left than "0,00"); its hover fill is just as wide
    const FIELD_PAD: f32 = 4.0;
    let field_rect = egui::Rect::from_min_max(value_rect.min, egui::pos2(value_rect.right() - VALUE_RIGHT_INSET + FIELD_PAD, value_rect.bottom()));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(field_rect).layout(egui::Layout::right_to_left(egui::Align::Center)));
    {
        let v = child.visuals_mut();
        v.override_text_color = Some(text_color);
        v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        v.widgets.inactive.bg_fill = Color32::TRANSPARENT;
        v.widgets.inactive.bg_stroke = Stroke::NONE;
    }
    // exactly the 17 pt of the name line: egui's minimum interact height and button padding let the field (19 pt)
    // reach into the track, so a click at the top of the track hit the value field
    child.spacing_mut().interact_size.y = value_rect.height();
    child.spacing_mut().button_padding = egui::vec2(FIELD_PAD, 0.0);
    // while typing, the text field keeps egui's usual width
    let editing = child.memory(|m| m.has_focus(child.next_auto_id()));
    if !editing {
        child.spacing_mut().interact_size.x = 0.0;
    }
    let field = child.add(
        egui::DragValue::new(value)
            .range(range.clone())
            // keep values outside the range as they are while drawing (egui clamps them by default and reports a
            // change); typed or dragged values are still clamped
            .clamp_existing_to_range(false)
            // with ⇧ alone egui itself makes the drag ten times finer
            .speed(if ui.input(|i| i.modifiers.shift && !i.modifiers.shift_only()) { crate::drag_keys::speed(ui, 0.1) as f64 * step } else { step })
            // decimal separator of the language (comma in German, French, Spanish); typed values accept both
            .custom_formatter(move |v, _| {
                use crate::menu::i18n::DeComma;
                slider_value_text(v, dec, signed, exposure).de_comma()
            })
            .custom_parser(|t| t.trim().replace('−', "-").replace(',', ".").parse::<f64>().ok()),
    );
    operated |= field.changed();
    if detents && field.changed() {
        *value = quantize(*value, step);
    }
    value_edge(field.rect.right() - FIELD_PAD);
    // the field's background as egui paints it on hover (widget rect grown by the hover expansion)
    crate::ui_overlap::fill(ui.layer_id(), field.rect.expand(child.visuals().widgets.hovered.expansion).intersect(child.clip_rect()), field.id);
    crate::favorites::on_name(&name);
    name_hover(ui, name, name_text, id, hot, label, hint, CONTROLS.with(|c| c.get()).unwrap_or(SLIDER_CONTROLS));

    if enabled && hot {
        let (up, down, shift, alt) = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown), i.modifiers.shift, i.modifiers.alt));
        let k = if shift { 10.0 } else if alt && !detents { 0.1 } else { 1.0 };
        if up {
            *value = (*value + step * k).clamp(lo, hi);
            operated = true;
        }
        if down {
            *value = (*value - step * k).clamp(lo, hi);
            operated = true;
        }
    }
    operated && *value != before
}

/// Operation of a slider (shown in the "?" card of the slider).
const SLIDER_CONTROLS: &str = "Klicken zum Eintippen · waagerecht ziehen zum Verstellen · Doppelklick: zurücksetzen · ⇧ beim Ziehen: fein · ↑/↓ über dem Regler";

/// Operation of the header of an edit section (shown in its "?" card): switch, reset, group headings, context menu.
pub(crate) const SECTION_CONTROLS: &str = "Klick auf den Kopf: auf- oder zuklappen, ⌘-Klick: alle Abschnitte der Leiste · Kopf ziehen: Abschnitt an eine andere Stelle, in einen Bereich oder aufs Foto als Feld · Schalter im Kopf: Abschnitt vorübergehend abschalten (Werte bleiben), wieder einschalten · ⋯ im Kopf oder Rechtsklick: ganz nach oben, an den Standardplatz, alle zu- oder aufklappen, herauslösen, kopieren, einfügen, zurücksetzen · Doppelklick auf den Kopf setzt den Abschnitt zurück · Gruppenüberschrift: Doppelklick oder ⌥-Klick setzt die Gruppe zurück";

/// Help for the slider name: if there is a help card ([`crate::help`]), it appears when
/// hovering over the name, or immediately over the "?", which only shows up right behind the name
/// while the row is hovered; otherwise the previous short hint as a tooltip.
#[allow(clippy::too_many_arguments)]
fn name_hover(ui: &egui::Ui, name: egui::Response, name_text: egui::Rect, id: egui::Id, hot: bool, label: &str, hint: &str, controls: &str) {
    if hint == PLAIN {
        return;
    }
    match crate::help::for_slider(label, hint) {
        Some(card) => {
            let q = egui::pos2(name_text.right() + 10.0, name_text.center().y);
            crate::help::question_mark(ui, q, id.with("hilfe"), hot, label, hint, card, controls);
            let _ = name;
        }
        None => {
            // without a help card: the hint as a tooltip on the name, only when it is short (one line)
            if hint.chars().count() <= 70 {
                hover_tip(ui, &name, hint);
            }
        }
    }
}

/// Font size of subheadings: one step below the UI size and the category header.
pub const SUBHEAD_SIZE: f32 = 10.0;
/// Letter spacing of subheadings (wider than slider names, so they read as headings).
pub(crate) const SUBHEAD_SPACING: f32 = 1.5;
/// Space above a subheading that follows other content (the first one under a section header gets none).
pub const SUBHEAD_GAP: f32 = 10.0;
/// Row height of a subheading.
pub const SUBHEAD_HEIGHT: f32 = 16.0;

/// Paint a subheading into `rect`: small spaced capitals and a hairline filling the rest of the row.
pub fn subheading_paint(painter: &egui::Painter, rect: egui::Rect, text: &str, color: Color32) {
    subheading_paint_ex(painter, rect, text, color, true);
}

/// As [`subheading_paint`]; `rule = false` leaves out the hairline (heads of boxed groups, where the frame
/// already bundles the content).
pub fn subheading_paint_ex(painter: &egui::Painter, rect: egui::Rect, text: &str, color: Color32, rule: bool) {
    let g = caps_spaced(painter, text, egui::FontId::proportional(SUBHEAD_SIZE), color, SUBHEAD_SPACING);
    let w = g.size().x;
    painter.galley(egui::pos2(rect.left(), rect.center().y - g.size().y / 2.0), g, color);
    let x = rect.left() + w + 8.0;
    if rule && x + 4.0 < rect.right() {
        let y = rect.center().y.round() + 0.5;
        painter.line_segment([egui::pos2(x, y), egui::pos2(rect.right(), y)], egui::Stroke::new(1.0, RULE()));
    }
}

/// Space above a subheading: [`SUBHEAD_GAP`] after other content, nothing extra as the first item of a block.
fn subheading_gap(ui: &mut egui::Ui) {
    let first = ui.min_rect().height() < 1.0;
    if !first {
        ui.add_space((SUBHEAD_GAP - ui.spacing().item_spacing.y).max(0.0));
    }
}

/// Subheading inside a section (e.g. "Tone"), full width with a hairline. With ⌥ held down
/// it becomes "Reset Tone"; double-click resets as well. Returns: reset requested?
pub fn subheading(ui: &mut egui::Ui, text: &str) -> bool {
    subheading_with(ui, text, 0.0, |_| ()).0
}

/// [`subheading`] with controls at its right end (e.g. "Auto" or "?"), `right` points wide; the hairline ends before them.
pub fn subheading_with<R>(ui: &mut egui::Ui, text: &str, right: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> (bool, R) {
    let (reset, out, _) = subheading_core(ui, text, right, add);
    (reset, out)
}

/// A group of a section with an on/off switch of its own (the groups of "Effekte"): a subheading
/// (`text`; ⌥-click or double click resets the group as with [`subheading`]) with [`switch`] on its right, shown only
/// while the group is adjusted (`changed`) or switched off (`off`) – its place stays reserved, nothing moves when it
/// appears (as the switch of a section header). Switched off, the controls of `add` stay usable but are dimmed and the
/// caller's settings leave out the group's effect. Returns: reset requested (the switch goes back on), and what `add`
/// returned.
pub fn subheading_switch<R>(ui: &mut egui::Ui, text: &str, changed: bool, off: &mut bool, add: impl FnOnce(&mut egui::Ui) -> R) -> (bool, R) {
    let shown = changed || *off;
    let (reset, _) = subheading_with(ui, text, SWITCH_CELL.x, |ui| {
        if shown {
            let (rect, r) = ui.allocate_exact_size(egui::vec2(SWITCH_SIZE.x, SWITCH_CELL.y), egui::Sense::click());
            if r.clicked() {
                *off = !*off;
            }
            switch_paint(ui.painter(), egui::Rect::from_center_size(rect.center(), SWITCH_SIZE), if *off { 0.0 } else { 1.0 }, r.hovered(), ui.is_enabled());
            hover_tip(ui, &r, if *off { crate::tr("Gruppe einschalten") } else { crate::tr("Gruppe vorübergehend ausschalten") });
        }
    });
    let dimmed = *off;
    let out = ui
        .scope(|ui| {
            if dimmed {
                ui.multiply_opacity(DIM_OPACITY());
            }
            add(ui)
        })
        .inner;
    if reset {
        *off = false;
    }
    (reset, out)
}

/// [`subheading`] over a block of controls (`add`) that has a help card ([`crate::help::for_slider`] with `text` and
/// `hint`): while the pointer is over the heading or the block, a "?" appears right behind the heading text, as
/// behind the names of sliders. Returns: (reset requested, result of `add`).
pub fn subheading_help<R>(ui: &mut egui::Ui, text: &str, hint: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> (bool, R) {
    let (reset, _, text_rect) = subheading_core(ui, text, 0.0, |_| ());
    let out = add(ui);
    if let Some(card) = crate::help::for_slider(text, hint) {
        let block = egui::Rect::from_min_max(egui::pos2(ui.max_rect().left(), text_rect.top()), egui::pos2(ui.max_rect().right(), ui.cursor().top().max(text_rect.bottom())));
        let hot = ui.is_enabled() && ui.rect_contains_pointer(block);
        let q = egui::pos2(text_rect.right() + 10.0, text_rect.center().y);
        crate::help::question_mark(ui, q, ui.scope_id().with(("subheading-help", text)), hot, text, hint, card, "");
    }
    (reset, out)
}

/// Body of a folded subgroup ([`subheading_fold`], [`fold_summary`], the lens "Feineinstellung"): indented so its
/// controls stand flush with the first letter of the title (the caret alone stands out at the left); the right edge
/// stays the common one, the controls get narrower by the indent.
pub fn fold_body(ui: &mut egui::Ui, indent: f32, add: impl FnOnce(&mut egui::Ui)) {
    let top = ui.cursor().top();
    let max = ui.max_rect();
    let rect = egui::Rect::from_min_max(egui::pos2(max.left() + indent, top), egui::pos2(max.right(), max.bottom().max(top)));
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)), add);
}

/// Indent of a folded subgroup's body (the controls inside). The title of the fold row stands after its caret
/// ([`fold_title_x`]), whose ink begins at the row's left edge.
pub const FOLD_INDENT: f32 = SUBHEAD_HEIGHT + 2.0;

/// Collapsible subheading over a block of fine controls (closed at first, the state is kept per heading while the app
/// runs): a caret before the heading text; a click on the text or the caret opens/closes, ⌥-click or double-click
/// resets the group as with [`subheading`]. `add` draws the block only while open. Returns: reset requested?
pub fn subheading_fold(ui: &mut egui::Ui, text: &str, add: impl FnOnce(&mut egui::Ui)) -> bool {
    remember_section(text);
    subheading_gap(ui);
    let id = ui.scope_id().with(("subheading-fold", text));
    // test hook (own data folder only): `GRAINEO_OPEN_SECTIONS="Feineinstellung,…"` opens it at first sight
    let first = engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var("GRAINEO_OPEN_SECTIONS").is_ok_and(|v| v.split(',').any(|t| t.trim() == text));
    let mut open: bool = ui.ctx().data(|d| d.get_temp(id)).unwrap_or(first);
    let alt = ui.input(|i| i.modifiers.alt);
    let shown = if alt { crate::trf!("{text} zurücksetzen", text = crate::tr(text)) } else { text.to_string() };
    let color = if alt { ACCENT() } else { SUBHEAD_LABEL() };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), SUBHEAD_HEIGHT), egui::Sense::hover());
    let line = rect.with_min_x(fold_title_x(ui.painter(), rect.left(), FOLD_CARET_SIZE));
    subheading_paint(ui.painter(), line, &shown, color);
    let tw = caps_spaced(ui.painter(), &shown, egui::FontId::proportional(SUBHEAD_SIZE), color, SUBHEAD_SPACING).size().x;
    let hit = rect.with_max_x((line.left() + tw).min(rect.right()));
    let r = ui.interact(hit, id.with("hit"), egui::Sense::click());
    paint_fold_caret(ui.painter(), rect.left(), rect.center().y, FOLD_CARET_SIZE, open, if r.hovered() { TEXT_STRONG() } else { color });
    let reset = r.double_clicked() || (alt && r.clicked());
    if r.clicked() && !alt {
        open = !open;
        ui.ctx().data_mut(|d| d.insert_temp(id, open));
    }
    hover_tip(ui, &r, if open { "Zuklappen" } else { "Aufklappen" });
    if open {
        ui.add_space(2.0);
        fold_body(ui, FOLD_INDENT, add);
    }
    reset
}

/// [`subheading_with`], also returning the rect of the heading text.
fn subheading_core<R>(ui: &mut egui::Ui, text: &str, right: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> (bool, R, egui::Rect) {
    remember_section(text);
    subheading_gap(ui);
    let alt = ui.input(|i| i.modifiers.alt);
    let shown = if alt { crate::trf!("{text} zurücksetzen", text = crate::tr(text)) } else { text.to_string() };
    let color = if alt { ACCENT() } else { SUBHEAD_LABEL() };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), SUBHEAD_HEIGHT), egui::Sense::hover());
    let line = rect.with_max_x((rect.right() - if right > 0.0 { right + 6.0 } else { 0.0 }).max(rect.left()));
    subheading_paint(ui.painter(), line, &shown, color);
    // only the text reacts to clicks (reset), not the empty line
    let tw = caps_spaced(ui.painter(), &shown, egui::FontId::proportional(SUBHEAD_SIZE), color, SUBHEAD_SPACING).size().x;
    let text_rect = rect.with_max_x((rect.left() + tw).min(rect.right()));
    let r = ui.interact(text_rect, ui.scope_id().with(("subheading", text)), egui::Sense::click());
    // in lists without sections (film shelf of the darkroom) the subheading sticks to the top
    let owned = text.to_string();
    crate::sticky::register(crate::sticky::RANK_CATEGORY, ui.id().with(("gruppe", text)), rect.expand2(egui::vec2(0.0, 4.0)), move |p, bar, _| {
        subheading_paint(p, egui::Rect::from_center_size(bar.center(), egui::vec2(bar.width(), SUBHEAD_HEIGHT)), &owned, SUBHEAD_LABEL());
    });
    let out = if right > 0.0 {
        let area = egui::Rect::from_min_max(egui::pos2((rect.right() - right).max(rect.left()), rect.top() - 2.0), egui::pos2(rect.right(), rect.bottom() + 2.0));
        let mut child = ui.new_child(egui::UiBuilder::new().id_salt(("subheading_with", text)).max_rect(area).layout(egui::Layout::right_to_left(egui::Align::Center)));
        add(&mut child)
    } else {
        add(ui)
    };
    (r.double_clicked() || (alt && r.clicked()), out, text_rect)
}

/// Shown value of a slider (point as decimal separator): `dec` decimals as the step needs them, a whole value without
/// them ("0", "+25", "5244" as in the design; "0,35" stays), except for exposure (`fixed`), which always has them;
/// a sign on two-sided sliders. Typing and dragging are unchanged, only the display.
pub fn slider_value_text(v: f64, dec: usize, signed: bool, fixed: bool) -> String {
    let scale = 10f64.powi(dec as i32);
    let whole = !fixed && ((v * scale).round() / scale).fract() == 0.0;
    let dec = if whole { 0 } else { dec };
    if signed && v.abs() >= 0.5 * 10f64.powi(-(dec as i32)) {
        format!("{v:+.dec$}")
    } else {
        format!("{:.dec$}", v.abs())
    }
}

/// A [`egui::DragValue`] with the decimal separator of the language (comma in German, French, Spanish); typed
/// values accept comma and point.
pub fn localized(dv: egui::DragValue<'_>) -> egui::DragValue<'_> {
    dv.custom_formatter(|v, decimals| {
        use crate::menu::i18n::DeComma;
        egui::emath::format_with_decimals_in_range(v, decimals).de_comma()
    })
    .custom_parser(|t| t.trim().replace('\u{2212}', "-").replace(',', ".").parse::<f64>().ok())
}

/// Decimals a slider shows: as many as its step needs to be exact (0.25 → 2: "0.25", never "0.2"; 0.05 → 2; 5 → 0),
/// at least two below 0.1, at most three.
fn decimals(step: f64) -> usize {
    if step <= 0.0 {
        return 2;
    }
    let exact = (0..3).find(|&d| {
        let x = step * 10f64.powi(d as i32);
        (x - x.round()).abs() < 1e-6
    });
    let exact = exact.unwrap_or(3);
    if step < 0.1 { exact.max(2) } else { exact }
}

/// Toggle made of adjoining segments (e.g. Color | Black & White): shared frame,
/// the active segment has a light fill. Returns: was it toggled?
pub fn segmented<T: PartialEq + Clone>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    segmented_pad(ui, value, options, 10.0)
}

/// Like [`segmented`] with a selectable inner padding per segment (narrow for rows with many values,
/// so the sidebar doesn't grow wider than its space).
pub fn segmented_pad<T: PartialEq + Clone>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)], pad: f32) -> bool {
    segmented_tips(ui, value, options, &[], pad)
}

/// Like [`segmented_pad`] with a tooltip per segment (`tips[i]`, German text, empty = none).
pub fn segmented_tips<T: PartialEq + Clone>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)], tips: &[&str], pad: f32) -> bool {
    segmented_fill(ui, value, options, tips, &[], pad, SEG_ACTIVE(), false)
}

/// Like [`segmented`] with segments that cannot be chosen: `locked[i]` non-empty = segment i is struck through, not
/// clickable, and its tooltip gives the reason (German text, e.g. "Von einer Karte wird immer kopiert"). The value is
/// never switched silently: the caller decides what happens when the chosen segment becomes locked.
pub fn segmented_locked<T: PartialEq + Clone>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)], locked: &[&str]) -> bool {
    segmented_fill(ui, value, options, &[], locked, 10.0, SEG_ACTIVE(), false)
}

/// Like [`segmented_locked`], but a locked segment is only grey: for a choice that is locked by what stands beside it and
/// comes back with the next click there. The tooltip gives the reason (translated text).
pub fn segmented_dimmed<T: PartialEq + Clone>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)], locked: &[&str]) -> bool {
    segmented_fill_strike(ui, value, options, &[], locked, 10.0, SEG_ACTIVE(), false, false).0
}

/// [`segmented_tips`] across the full row width (the spare width shared by the segments): a choice of a card that
/// stands among full-width menus and fields.
pub fn segmented_tips_full<T: PartialEq + Clone>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)], tips: &[&str], pad: f32) -> bool {
    segmented_fill(ui, value, options, tips, &[], pad, SEG_ACTIVE(), true)
}

/// A locked-capable choice with tooltips across the full row width (flush with the menus and lists around it).
pub fn segmented_locked_full_tips<T: PartialEq + Clone>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)], tips: &[&str], locked: &[&str]) -> bool {
    segmented_fill(ui, value, options, tips, locked, 8.0, SEG_ACTIVE(), true)
}

fn segmented_fill<T: PartialEq + Clone>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)], tips: &[&str], locked: &[&str], pad: f32, active_fill: Color32, stretch: bool) -> bool {
    segmented_fill_rect(ui, value, options, tips, locked, pad, active_fill, stretch).0
}

/// [`segmented_fill`] that also returns the rect of the whole choice.
fn segmented_fill_rect<T: PartialEq + Clone>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)], tips: &[&str], locked: &[&str], pad: f32, active_fill: Color32, stretch: bool) -> (bool, egui::Rect) {
    segmented_fill_strike(ui, value, options, tips, locked, pad, active_fill, stretch, true)
}

/// `strike`: locked segments are struck through, otherwise only grey.
#[allow(clippy::too_many_arguments)]
fn segmented_fill_strike<T: PartialEq + Clone>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)], tips: &[&str], locked: &[&str], pad: f32, active_fill: Color32, stretch: bool, strike: bool) -> (bool, egui::Rect) {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let h = CONTROL_H;
    let text_w: Vec<f32> = options.iter().map(|(_, l)| ui.painter().layout_no_wrap(crate::tr(l).to_string(), font.clone(), TEXT()).size().x).collect();
    // never wider than the visible panel (a wider row widened the layout of the whole section and pushed the values
    // of the sliders below out of sight): first less padding, then narrower segments with "…" (full name as tooltip)
    let mut widths = segment_widths(&text_w, pad, visible_width(ui));
    if stretch {
        // across the whole row, the spare width shared by the segments
        let (sum, room) = (widths.iter().sum::<f32>(), visible_width(ui));
        if sum < room {
            let extra = (room - sum) / widths.len().max(1) as f32;
            widths.iter_mut().for_each(|w| *w += extra);
        }
    }
    let (rect, _) = ui.allocate_exact_size(egui::vec2(widths.iter().sum(), h), egui::Sense::hover());
    let painter = ui.painter().clone();
    seg_frame(&painter, rect);
    let base = ui.scope_id().with(options.first().map(|o| o.1).unwrap_or_default());
    let mut x = rect.left();
    let mut changed = false;
    for (i, ((v, label), w)) in options.iter().zip(&widths).enumerate() {
        let seg = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(*w, h));
        x += w;
        let lock = locked.get(i).copied().filter(|t| !t.is_empty());
        let resp = ui.interact(seg, base.with(i), if lock.is_some() { egui::Sense::hover() } else { egui::Sense::click() });
        if resp.clicked() && *value != *v {
            *value = v.clone();
            changed = true;
        }
        let active = *value == *v;
        let fill = if ui.is_enabled() && lock.is_none() { active_fill } else { active_fill.gamma_multiply(0.5) };
        seg_ground(&painter, seg, active, resp.hovered() && lock.is_none(), fill);
        let short = text_w[i] > w - 4.0;
        if let Some(why) = lock {
            hover_tip(ui, &resp, why);
        } else if let Some(tip) = tips.get(i).filter(|t| !t.is_empty()) {
            hover_tip(ui, &resp, crate::tr(tip));
        } else if short {
            hover_tip(ui, &resp, crate::tr(label));
        }
        let color = if lock.is_some() { DIMMED() } else if active { if active_fill == BLUE() { ON_BLUE() } else { TEXT_STRONG() } } else if resp.hovered() { TEXT() } else { TEXT_DIM() };
        let galley = if short {
            let mut job = egui::text::LayoutJob::simple_singleline(crate::tr(label).to_string(), font.clone(), color);
            job.wrap = egui::text::TextWrapping { max_width: (w - 4.0).max(6.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
            painter.layout_job(job)
        } else {
            painter.layout_no_wrap(crate::tr(label).to_string(), font.clone(), color)
        };
        let gsize = galley.size();
        painter.with_clip_rect(seg.shrink(1.0)).galley(seg.center() - gsize / 2.0, galley, color);
        if lock.is_some() && strike {
            // struck through: colour never carries the meaning alone
            let y = seg.center().y;
            painter.hline((seg.center().x - gsize.x / 2.0 - 1.0)..=(seg.center().x + gsize.x / 2.0 + 1.0), y, Stroke::new(1.0, color));
        }
    }
    (changed, rect)
}

/// Frame of every segmented choice of the app (as Color | Black & White): dark ground, one fine continuous frame.
/// Segments inside never get a divider; the chosen one shows by its fill ([`seg_ground`]).
pub fn seg_frame(painter: &egui::Painter, rect: egui::Rect) {
    painter.rect_filled(rect, 0.0, PANEL_DARK());
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0, gray(0x4a)), egui::StrokeKind::Inside);
}

/// Ground of one segment inside a [`seg_frame`]: the chosen one filled with `active_fill` (normally [`SEG_ACTIVE`]),
/// a hovered one with [`HOVER_FILL`], 2 pt inside the frame.
pub fn seg_ground(painter: &egui::Painter, seg: egui::Rect, active: bool, hovered: bool, active_fill: Color32) {
    if active {
        painter.rect_filled(seg.shrink(2.0), 0.0, active_fill);
    } else if hovered {
        painter.rect_filled(seg.shrink(2.0), 0.0, HOVER_FILL());
    }
}

/// Size of thumbnails (bottom bar of the library, import, contact sheet): a thin track with a narrow knob, laid out
/// right to left. A click or drag sets the value; the wheel does nothing.
pub fn size_slider(ui: &mut egui::Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>, width: f32, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 24.0), egui::Sense::click_and_drag());
    let (lo, hi) = (*range.start(), *range.end());
    if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked() || resp.drag_started()) {
        let t = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        *value = lo + t * (hi - lo);
    }
    let painter = ui.painter();
    let y = rect.center().y;
    painter.hline(rect.x_range(), y, egui::Stroke::new(1.0, SLIDER_RAIL()));
    let x = rect.left() + ((*value - lo) / (hi - lo)).clamp(0.0, 1.0) * rect.width();
    let hot = resp.hovered() || resp.dragged();
    let (kw, kh) = if hot { (3.0, 14.0) } else { (2.0, 12.0) };
    painter.rect_filled(egui::Rect::from_center_size(egui::pos2(x, y), egui::vec2(kw + 2.0, kh + 2.0)), 0.0, Color32::from_black_alpha(140));
    painter.rect_filled(egui::Rect::from_center_size(egui::pos2(x, y), egui::vec2(kw, kh)), 0.0, if hot { TEXT_STRONG() } else { SLIDER_KNOB() });
    hover_tip(ui, &resp, tip);
    resp
}

/// Soft edges of a scrolled list or panel (1.7): `ground` fading out over 8 pt at the top edge of `rect` while
/// content is hidden above (`top`), at the bottom edge while content is hidden below (`bottom`), so a half row does
/// not end hard at an edge.
pub fn scroll_fades(painter: &egui::Painter, rect: egui::Rect, ground: Color32, top: bool, bottom: bool) {
    const H: usize = 8;
    for i in 0..H {
        let c = ground.gamma_multiply(1.0 - (i as f32 + 0.5) / H as f32);
        if top {
            painter.rect_filled(egui::Rect::from_min_size(egui::pos2(rect.left(), rect.top() + i as f32), egui::vec2(rect.width(), 1.0)), 0.0, c);
        }
        if bottom {
            painter.rect_filled(egui::Rect::from_min_size(egui::pos2(rect.left(), rect.bottom() - 1.0 - i as f32), egui::vec2(rect.width(), 1.0)), 0.0, c);
        }
    }
}

/// [`panel_scroll_fades`] for a tray of cards (`sections::card`): the cards fade into the window's ground.
pub fn card_scroll_fades<R>(ui: &egui::Ui, out: &egui::scroll_area::ScrollAreaOutput<R>) {
    let y = out.state.offset().y;
    let view = out.inner_rect.height();
    let content = out.content_size.y;
    scroll_fades(&ui.painter_at(out.inner_rect), out.inner_rect, IMAGE_BG(), y > 0.5, y + view < content - 0.5);
}

/// [`scroll_fades`] for a side panel's scroll area (1.7, every panel the same): the panel ground fades in at the top
/// while content is hidden above and at the bottom while content is hidden below, so no half-cut row ends at the edge.
pub fn panel_scroll_fades<R>(ui: &egui::Ui, out: &egui::scroll_area::ScrollAreaOutput<R>) {
    let y = out.state.offset().y;
    let view = out.inner_rect.height();
    let content = out.content_size.y;
    scroll_fades(&ui.painter_at(out.inner_rect), out.inner_rect, PANEL(), y > 0.5, y + view < content - 0.5);
}

/// Widths of the segments of a [`segmented`] row (pure, tested): text plus `pad` on both sides; if that is wider than
/// `room`, the padding shrinks to 4, then the segments shrink in proportion (their labels end in "…").
fn segment_widths(text_w: &[f32], pad: f32, room: f32) -> Vec<f32> {
    let n = text_w.len().max(1) as f32;
    let text: f32 = text_w.iter().sum();
    let full = text + 2.0 * pad * n;
    if full <= room {
        return text_w.iter().map(|t| t + 2.0 * pad).collect();
    }
    let p = ((room - text) / (2.0 * n)).clamp(4.0, pad);
    let widths: Vec<f32> = text_w.iter().map(|t| t + 2.0 * p).collect();
    let sum: f32 = widths.iter().sum();
    if sum <= room {
        return widths;
    }
    widths.iter().map(|w| (w * room / sum).floor()).collect()
}

/// Content of a tool tray without its own section header (the header of the right panel already names it).
/// Returns as for the sections: reset clicked (never here).
pub fn panel(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) -> bool {
    add(ui);
    false
}

/// Primary button: the single most likely action of a window or area (Done, Import,
/// Capture …) – filled gold with dark text. Only one per window; destructive actions stay red,
/// secondary actions stay grey. `active = false`: greyed out, not clickable.
pub fn main_button(ui: &mut egui::Ui, text: &str, active: bool) -> egui::Response {
    main_button_min(ui, text, active, 0.0)
}

/// Like [`main_button`] with a minimum width (equally wide buttons in dialogs).
pub fn main_button_min(ui: &mut egui::Ui, text: &str, active: bool, min_width: f32) -> egui::Response {
    let text = crate::tr(text);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let dark = ON_GOLD();
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, dark);
    let size = egui::vec2((galley.size().x + 24.0).max(min_width), 24.0);
    let (rect, resp) = ui.allocate_exact_size(size, if active { egui::Sense::click() } else { egui::Sense::hover() });
    let (fill, fg) = if !active {
        (gray(0x2a), gray(0x66))
    } else if resp.is_pointer_button_down_on() {
        (GOLD_PRESSED(), dark)
    } else if resp.hovered() {
        (GOLD_HOVER(), dark)
    } else {
        (GOLD_FILL(), dark)
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, fill);
    if resp.has_focus() {
        painter.rect_stroke(rect, 0.0, Stroke::new(1.5, TEXT_STRONG()), egui::StrokeKind::Inside);
    }
    let g = painter.layout_no_wrap(text.to_string(), egui::TextStyle::Button.resolve(ui.style()), fg);
    painter.galley(rect.center() - g.size() / 2.0, g, fg);
    resp
}

/// Secondary button (close, cancel, side actions): framed grey, as high as [`main_button`], never gold – gold stays
/// with the one main button of a window. `icon`: a symbol before the text (e.g. [`Icon::X`] for closing). Arrow
/// pointer (no hand). The caller adds the tooltip (`hover_tip` / `tip_key`).
pub fn secondary_button(ui: &mut egui::Ui, icon: Option<Icon>, text: &str) -> egui::Response {
    secondary_button_min(ui, icon, text, 0.0)
}

/// [`secondary_button`] at least `min_w` wide (the content centred).
pub fn secondary_button_min(ui: &mut egui::Ui, icon: Option<Icon>, text: &str, min_w: f32) -> egui::Response {
    secondary_button_sized(ui, icon, text, min_w, 24.0)
}

/// [`secondary_button`] across the full available width: the single side action at the start of a card, flush with
/// the full-width menus, tabs and [`segmented_full`] around it.
pub fn secondary_button_full(ui: &mut egui::Ui, icon: Option<Icon>, text: &str) -> egui::Response {
    let w = visible_width(ui);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let label = crate::tr(text);
    let icon_w = if icon.is_some() { 18.0 } else { 0.0 };
    let natural = ui.painter().layout_no_wrap(label.to_string(), font.clone(), TEXT()).size().x + 20.0 + icon_w;
    if natural <= w + 0.5 {
        return secondary_button_min(ui, icon, text, w);
    }
    // too narrow for the caption: shortened with "…", the whole name as tooltip
    let room = (w - 20.0 - icon_w).max(12.0);
    let mut shown = label.to_string();
    while shown.chars().count() > 1 && ui.painter().layout_no_wrap(format!("{shown}…"), font.clone(), TEXT()).size().x > room {
        shown.pop();
    }
    let shown = format!("{}…", shown.trim_end());
    // the shortened caption is its own text, not a key: no translation
    let r = secondary_button_min(ui, icon, &shown, w);
    hover_tip(ui, &r, &label);
    r
}

/// Secondary buttons as one calm row: side by side at the same width when every caption fits its half, else one below the
/// other, each at the full width. Returns the responses in the order of `texts`; the caller adds the tooltips.
pub fn secondary_button_row(ui: &mut egui::Ui, texts: &[&str]) -> Vec<egui::Response> {
    let gap = 8.0;
    let width = ui.available_width();
    let n = texts.len().max(1) as f32;
    let half = ((width - gap * (n - 1.0)) / n).floor();
    let font = egui::TextStyle::Button.resolve(ui.style());
    let widest = texts.iter().map(|t| ui.painter().layout_no_wrap(crate::tr(t).to_string(), font.clone(), TEXT()).size().x).fold(0.0, f32::max);
    let mut out = Vec::new();
    if texts.len() <= 1 || widest + 20.0 <= half {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 24.0), egui::Sense::hover());
        for (i, t) in texts.iter().enumerate() {
            let x = rect.left() + i as f32 * (half + gap);
            let w = if texts.len() == 1 { width } else { half };
            let mut child = ui.new_child(egui::UiBuilder::new().id_salt(("button-row", i)).max_rect(egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(w, 24.0))));
            out.push(secondary_button_min(&mut child, None, t, w));
        }
    } else {
        for (i, t) in texts.iter().enumerate() {
            if i > 0 {
                ui.add_space(6.0);
            }
            out.push(secondary_button_min(ui, None, t, width));
        }
    }
    out
}

/// [`secondary_button`] that never runs out of its row: when its caption does not fit the room left, only the symbol
/// shows (the caller's tooltip still names it). Without a symbol it is the plain button.
pub fn secondary_button_fit(ui: &mut egui::Ui, icon: Icon, text: &str) -> egui::Response {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let full = ui.painter().layout_no_wrap(crate::tr(text).to_string(), font, TEXT()).size().x + 20.0 + 18.0;
    if full <= ui.available_width() + 0.5 {
        secondary_button(ui, Some(icon), text)
    } else {
        secondary_button_sized(ui, Some(icon), "", 0.0, 24.0)
    }
}

/// [`secondary_button_min`] with its own height (e.g. [`CONTROL_H`] in a panel row). Disabled (`ui.is_enabled()`
/// false): the frame stays, symbol and text greyed, no hover.
pub fn secondary_button_sized(ui: &mut egui::Ui, icon: Option<Icon>, text: &str, min_w: f32, h: f32) -> egui::Response {
    let text = crate::tr(text);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, TEXT());
    // symbol alone (no caption): only the symbol's own 12 pt, so it sits in the middle
    let icon_w = match icon {
        Some(_) if text.is_empty() => 12.0,
        Some(_) => 18.0,
        None => 0.0,
    };
    let content = galley.size().x + 20.0 + icon_w;
    let size = egui::vec2(content.max(min_w), h);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let enabled = ui.is_enabled();
    let fg = if enabled { TEXT() } else { DIMMED() };
    let (fill, frame) = if !enabled {
        (gray(0x26), gray(0x5a))
    } else if resp.is_pointer_button_down_on() {
        (gray(0x44), gray(0x9a))
    } else if resp.hovered() {
        (gray(0x3a), gray(0x8a))
    } else {
        (gray(0x26), gray(0x5a))
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, fill);
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0, frame), egui::StrokeKind::Inside);
    if resp.has_focus() {
        painter.rect_stroke(rect, 0.0, Stroke::new(1.5, TEXT_STRONG()), egui::StrokeKind::Inside);
    }
    let mut x = rect.left() + 10.0 + (size.x - content) / 2.0;
    if let Some(i) = icon {
        paint_icon(painter, egui::Rect::from_center_size(egui::pos2(x + 6.0, rect.center().y), egui::vec2(12.0, 12.0)), i, fg);
        x += icon_w;
    }
    painter.galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, fg);
    resp
}

/// Button of the tool rail on the right edge: icon 36 × 34, blue fill when active, no frame.
/// `available = false`: greyed out. Returns: clicked.
pub fn tool_rail_button(ui: &mut egui::Ui, icon: Icon, on: bool, available: bool, tip: &str) -> bool {
    tool_rail_button_rect(ui, icon, on, available, tip).0
}

/// [`tool_rail_button`], also returning the button's rectangle (the active one).
pub fn tool_rail_button_rect(ui: &mut egui::Ui, icon: Icon, on: bool, available: bool, tip: &str) -> (bool, egui::Rect) {
    tool_rail_button_marked(ui, icon, on, available, false, tip)
}

/// Draw the active rail marker. The open panel is a blue surface; the closed panel is an edge stroke.
pub fn rail_selection_marker(ui: &egui::Ui, id: egui::Id, rect: egui::Rect, side: crate::panel_zones::Side, open: bool) {
    // one animation per point: the area point and the open fach are marked at the same time, in different states
    let t = ui.ctx().animate_bool_with_time(id.with(("rail-selection", side)), open, 0.18);
    let t = t * t * (3.0 - 2.0 * t);
    let x = if side == crate::panel_zones::Side::Left { rect.left() - 5.0 } else { rect.right() + 3.0 };
    let line = egui::Rect::from_min_max(egui::pos2(x, rect.top() + 6.0), egui::pos2(x + 2.0, rect.bottom() - 6.0));
    let mix = |a: f32, b: f32| egui::lerp(a..=b, t);
    let shape = egui::Rect::from_min_max(egui::pos2(mix(line.left(), rect.left()), mix(line.top(), rect.top())), egui::pos2(mix(line.right(), rect.right()), mix(line.bottom(), rect.bottom())));
    // one colour on both sides and in both states: the edge stroke of the collapsed panel is the same blue as the filled
    // button of the open one (the left stroke was gold before, the right one blue)
    ui.painter().rect_filled(shape, RADIUS_INNER * t, BLUE());
}

/// Mark under a rail symbol whose tool changed the photo (`rail_marks`): [`TEXT`] on the rail, [`ON_BLUE`] on the
/// active tool's blue surface (both ≥ 3:1, contrast_tests).
#[allow(non_snake_case)]
pub fn RAIL_MARK() -> Color32 {
    TEXT()
}

/// [`tool_rail_button_rect`] with the mark `marked`: a small dot under the symbol, the tooltip adds
/// "verändert".
pub fn tool_rail_button_marked(ui: &mut egui::Ui, icon: Icon, on: bool, available: bool, marked: bool, tip: &str) -> (bool, egui::Rect) {
    let response = tool_rail_button_response(ui, icon, on, available, marked, tip, false);
    (response.clicked() && available, response.rect)
}

/// Shared rail button; the response also supports the tool's context menu.
pub fn tool_rail_button_response(ui: &mut egui::Ui, icon: Icon, on: bool, available: bool, marked: bool, tip: &str, context_menu: bool) -> egui::Response {
    tool_rail_button_response_alpha(ui, icon, on, available, marked, tip, context_menu, 1.0)
}

/// Rail button with a gently animated icon (the background and hit target stay fixed).
pub fn tool_rail_button_response_alpha(ui: &mut egui::Ui, icon: Icon, on: bool, available: bool, marked: bool, tip: &str, context_menu: bool, alpha: f32) -> egui::Response {
    tool_rail_button_labeled(ui, icon, None, on, available, marked, tip, context_menu, alpha)
}

/// [`tool_rail_button_response_alpha`] with an optional word after the symbol: the button then takes the width of the
/// labelled rail (`rail_labels.rs`), the symbol stays where it stands in the narrow rail.
#[allow(clippy::too_many_arguments)]
pub fn tool_rail_button_labeled(ui: &mut egui::Ui, icon: Icon, label: Option<&str>, on: bool, available: bool, marked: bool, tip: &str, context_menu: bool, alpha: f32) -> egui::Response {
    tool_rail_button_labeled_marker(ui, icon, label, on, available, marked, tip, context_menu, alpha, None)
}

/// Rail button with the shared open/closed selection marker.
#[allow(clippy::too_many_arguments)]
pub fn tool_rail_button_labeled_marker(ui: &mut egui::Ui, icon: Icon, label: Option<&str>, on: bool, available: bool, marked: bool, tip: &str, context_menu: bool, alpha: f32, marker: Option<(crate::panel_zones::Side, bool)>) -> egui::Response {
    let sense = if context_menu { egui::Sense::click_and_drag() } else if available { egui::Sense::click() } else { egui::Sense::hover() };
    let size = if label.is_some() { egui::vec2(crate::rail_labels::width() - (RAIL_W - RAIL_BUTTON.x), RAIL_BUTTON.y) } else { RAIL_BUTTON };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    // 1.8: the active tool as a filled blue surface, its symbol in the text colour on blue (≥ 3:1, contrast_tests)
    let (fill, fg) = if on {
        (BLUE(), ON_BLUE())
    } else if resp.hovered() && available {
        (HOVER_FILL(), TEXT_STRONG())
    } else {
        (Color32::TRANSPARENT, if available { TEXT_DIM() } else { dimmed(DIMMED()) })
    };
    let painter = ui.painter();
    if let Some((side, open)) = marker {
        rail_selection_marker(ui, resp.id, rect, side, open);
    } else {
        painter.rect_filled(rect, RADIUS_INNER, fill);
    }
    let cell = egui::Rect::from_min_size(rect.min, RAIL_BUTTON);
    paint_icon(painter, egui::Rect::from_center_size(cell.center(), egui::vec2(20.0, 20.0)), icon, fg.gamma_multiply(alpha.clamp(0.0, 1.0)));
    if let Some(text) = label {
        // a title kept in capitals ("VERLAUF") is set like the other words
        let word = crate::tr(text);
        let word = if word.chars().any(|c| c.is_lowercase()) { word.to_string() } else { let mut c = word.chars(); c.next().map(|f| f.to_string() + &c.as_str().to_lowercase()).unwrap_or_default() };
        let g = painter.layout_no_wrap(word, egui::TextStyle::Button.resolve(ui.style()), fg);
        painter.galley(egui::pos2(cell.right() + 2.0, rect.center().y - g.size().y / 2.0), g, fg);
    }
    let marked = marked && available;
    if marked {
        // under the symbol (20 pt in a 34 pt cell), clear of it
        painter.circle_filled(egui::pos2(cell.center().x, cell.bottom() - 4.0), 1.75, if on { ON_BLUE() } else { RAIL_MARK() });
    }
    if resp.has_focus() {
        painter.rect_stroke(rect, RADIUS_INNER, Stroke::new(1.5, ACCENT()), egui::StrokeKind::Inside);
    }
    if marked {
        hover_tip(ui, &resp, &crate::trf!("{tip} · verändert", tip = tip));
    } else {
        hover_tip(ui, &resp, tip);
    }
    resp
}

/// Rail button that switches something on and off (no tray, no area): bright while on, never the blue of a tool.
pub fn rail_switch_button(ui: &mut egui::Ui, icon: Icon, label: Option<&str>, on: bool) -> egui::Response {
    let size = if label.is_some() { egui::vec2(crate::rail_labels::width() - (RAIL_W - RAIL_BUTTON.x), RAIL_BUTTON.y) } else { RAIL_BUTTON };
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let hover = resp.hovered();
    let fill = if hover { HOVER_FILL() } else if on { ICON_BTN_ON() } else { Color32::TRANSPARENT };
    let fg = if on || hover { TEXT_STRONG() } else { TEXT_DIM() };
    let painter = ui.painter();
    painter.rect_filled(rect, RADIUS_INNER, fill);
    let cell = egui::Rect::from_min_size(rect.min, RAIL_BUTTON);
    paint_icon(painter, egui::Rect::from_center_size(cell.center(), egui::vec2(20.0, 20.0)), icon, fg);
    if let Some(text) = label {
        let g = painter.layout_no_wrap(crate::tr(text).to_string(), egui::TextStyle::Button.resolve(ui.style()), fg);
        painter.galley(egui::pos2(cell.right() + 2.0, rect.center().y - g.size().y / 2.0), g, fg);
    }
    if resp.has_focus() {
        painter.rect_stroke(rect, RADIUS_INNER, Stroke::new(1.5, ACCENT()), egui::StrokeKind::Inside);
    }
    resp
}

/// Category header in the edit panel ("Light & Color", "Details" …): a band across the width,
/// followed by the sections of the category.
pub fn category(ui: &mut egui::Ui, text: &str) {
    // in a tray whose sections the user re-sorts, fixed category bands would group them
    // wrongly; the design shows none
    if crate::section_dock::in_scope() {
        return;
    }
    // Separator instead of a box: small dimmed title in capitals, a thin line to the edge on the right
    ui.add_space(14.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 18.0), egui::Sense::hover());
    category_paint(ui.painter(), rect, text);
    // sticks to the top of a long list while its content scrolls (a little air above and below the line)
    let owned = text.to_string();
    crate::sticky::register(crate::sticky::RANK_CATEGORY, ui.id().with(("kategorie", text)), rect.expand2(egui::vec2(0.0, 5.0)), move |p, bar, _| {
        category_paint(p, egui::Rect::from_center_size(bar.center(), egui::vec2(bar.width(), 18.0)), &owned);
    });
    ui.add_space(2.0);
}

/// [`category`] with controls at its right end (e.g. "?" or a toggle), `right` points wide; the line ends before them.
pub fn category_with<R>(ui: &mut egui::Ui, text: &str, right: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.add_space(12.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::hover());
    let line = rect.with_max_x((rect.right() - right - 6.0).max(rect.left()));
    category_paint(ui.painter(), egui::Rect::from_center_size(line.center(), egui::vec2(line.width(), 18.0)), text);
    let owned = text.to_string();
    crate::sticky::register(crate::sticky::RANK_CATEGORY, ui.scope_id().with(("kategorie", text)), rect.expand2(egui::vec2(0.0, 3.0)), move |p, bar, _| {
        category_paint(p, egui::Rect::from_center_size(bar.center(), egui::vec2(bar.width(), 18.0)), &owned);
    });
    let area = egui::Rect::from_min_max(egui::pos2((rect.right() - right).max(rect.left()), rect.top()), rect.max);
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(("category_with", text)).max_rect(area).layout(egui::Layout::right_to_left(egui::Align::Center)));
    let r = add(&mut child);
    ui.add_space(2.0);
    r
}

fn category_paint(painter: &egui::Painter, rect: egui::Rect, text: &str) {
    let g = caps(painter, text, egui::FontId::proportional(10.5), CATEGORY_LABEL());
    let links = rect.left() + TEXT_INSET;
    painter.galley(egui::pos2(links, rect.center().y - g.size().y / 2.0), g.clone(), CATEGORY_LABEL());
    let x = links + g.size().x + 10.0;
    if x < rect.right() {
        painter.line_segment([egui::pos2(x, rect.center().y), egui::pos2(rect.right(), rect.center().y)], egui::Stroke::new(1.0, gray(0x3a)));
    }
}

/// Toggle button with frame; light fill when on.
pub fn toggle(ui: &mut egui::Ui, on: &mut bool, label: &str) -> egui::Response {
    let r = ui.add(egui::Button::new(crate::tr(label)).selected(*on));
    if r.clicked() {
        *on = !*on;
    }
    r
}

/// Keep the beginning and end of a path or filename visible within a measured width.
fn middle_ellipsis(ui: &egui::Ui, text: &str, width: f32) -> String {
    middle_ellipsis_font(ui.painter(), text, &egui::TextStyle::Body.resolve(ui.style()), width)
}

/// [`middle_ellipsis`] for any font (e.g. a bold folder name or a small path line).
pub fn middle_ellipsis_font(painter: &egui::Painter, text: &str, font: &egui::FontId, width: f32) -> String {
    let measure = |s: &str| painter.layout_no_wrap(s.to_owned(), font.clone(), TEXT()).size().x;
    if measure(text) <= width { return text.to_owned(); }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0;
    let mut hi = chars.len();
    while lo < hi {
        let n = (lo + hi + 1) / 2;
        let left = n.div_ceil(2);
        let right = n / 2;
        let candidate = format!("{}…{}", chars[..left].iter().collect::<String>(), chars[chars.len() - right..].iter().collect::<String>());
        if measure(&candidate) <= width { lo = n; } else { hi = n - 1; }
    }
    let left = lo.div_ceil(2);
    let right = lo / 2;
    format!("{}…{}", chars[..left].iter().collect::<String>(), chars[chars.len() - right..].iter().collect::<String>())
}

/// A chosen value (folder, target, catalog) in its own field: slightly lighter ground, one line, paths shortened in
/// the middle, the full text as tooltip. `None`: the empty state, dimmed (e.g. "Noch nichts gewählt").
pub fn value_field(ui: &mut egui::Ui, value: Option<&str>, empty: &str) -> egui::Response {
    let w = ui.available_width();
    path_field(ui, value, empty, w)
}

/// A path shown read only (1.7 polish, one building block for every folder or file path): an inset field
/// ([`FIELD_FILL`], frame [`FIELD_FRAME`], [`CONTROL_H`] high, inner padding), the path in monospace with the home
/// folder as "~", shortened in the middle to `width`; the full path is the tooltip. Buttons that belong to it
/// ("Im Finder zeigen", "Ändern …") are [`secondary_button`]s placed by the caller at least [`PATH_GAP`] apart.
pub fn path_field(ui: &mut egui::Ui, value: Option<&str>, empty: &str, width: f32) -> egui::Response {
    let w = width.min(ui.available_width()).max(40.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, CONTROL_H), egui::Sense::hover());
    let p = ui.painter();
    p.rect(rect, RADIUS_INNER, FIELD_FILL(), egui::Stroke::new(1.0, FIELD_FRAME()), egui::StrokeKind::Inside);
    let font = egui::FontId::monospace(UI_SIZE - 1.0);
    let (text, color) = match value {
        Some(v) => (middle_ellipsis_font(p, &home_tilde(v), &font, rect.width() - 16.0), TEXT()),
        None => (crate::tr(empty).to_string(), TEXT_DIM()),
    };
    let g = p.layout_no_wrap(text, font, color);
    p.galley(egui::pos2(rect.left() + 8.0, rect.center().y - g.size().y / 2.0), g, color);
    if let Some(v) = value {
        hover_tip(ui, &resp, v);
    }
    resp
}

/// egui's checkbox with a visible box in every theme: its frame [`FIELD_FRAME`] (≥ 3:1 on panel and window, see
/// `contrast_tests`), the box on the field ground. The global style keeps buttons frameless, which left unticked boxes
/// almost invisible in the light theme.
pub fn checkbox(ui: &mut egui::Ui, checked: &mut bool, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.scope(|ui| {
        let v = ui.visuals_mut();
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
            w.bg_stroke = Stroke::new(1.0, FIELD_FRAME());
            w.bg_fill = FIELD_FILL();
        }
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, FIELD_FOCUS());
        ui.checkbox(checked, text)
    })
    .inner
}

/// Gap between a [`path_field`] and its buttons.
pub const PATH_GAP: f32 = 8.0;

/// "/Users/<name>/…" as "~/…" (only for showing; the tooltip keeps the full path).
pub fn home_tilde(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(h) if !h.is_empty() && h != "/" && (path == h || path.starts_with(&format!("{h}/"))) => format!("~{}", &path[h.len()..]),
        _ => path.to_string(),
    }
}

/// Start of a section in a dialog column: more air above, a thin rule, then the content (headings follow).
pub fn section_rule(ui: &mut egui::Ui) {
    ui.add_space(8.0);
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, egui::Stroke::new(1.0, gray(0x2c)));
    ui.add_space(4.0);
}

/// Does `text` fit into `width` on one line (body font)?
pub fn fits_width(ui: &egui::Ui, text: &str, width: f32) -> bool {
    let font = egui::TextStyle::Body.resolve(ui.style());
    ui.painter().layout_no_wrap(text.to_owned(), font, TEXT()).size().x <= width
}

/// `text` shortened at the start ("…/Fotos/2024/Rom") so that it fits into `width`: for paths, whose end says most.
fn start_ellipsis(ui: &egui::Ui, text: &str, width: f32) -> String {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let measure = |s: &str| ui.painter().layout_no_wrap(s.to_owned(), font.clone(), TEXT()).size().x;
    if measure(text) <= width {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let n = (lo + hi + 1) / 2;
        if measure(&format!("…{}", chars[chars.len() - n..].iter().collect::<String>())) <= width { lo = n; } else { hi = n - 1; }
    }
    format!("…{}", chars[chars.len() - lo..].iter().collect::<String>())
}

/// Gap between the label column and the value of a [`kv_row`].
const KV_GAP: f32 = 10.0;
/// The label column of [`kv_row`] takes at most this share of the width.
const KV_KEY_SHARE: f32 = 0.4;
/// …and at least this much (design 1.7: 96).
const KV_KEY_MIN: f32 = 96.0;

/// Width of the label column of the rows in `ui`: the longest label of the group – remembered from
/// the last frame, together with the labels of this frame so far – at most [`KV_KEY_SHARE`] of the width.
fn kv_key_column(ui: &egui::Ui, key_w: f32, width: f32) -> f32 {
    let id = ui.scope_id().with("kv-key-column");
    let pass = ui.ctx().cumulative_pass_nr();
    let (stored, cur, prev): (u64, f32, f32) = ui.data(|d| d.get_temp(id)).unwrap_or((pass, 0.0, 0.0));
    let (cur, prev) = if stored == pass { (cur.max(key_w), prev) } else { (key_w, cur) };
    ui.data_mut(|d| d.insert_temp(id, (pass, cur, prev)));
    cur.max(prev).min(width * KV_KEY_SHARE).ceil()
}

/// A metadata row: the label left-aligned in small spaced capitals, dimmed, in a column as wide as the longest label of
/// the group (at least 96, design 1.7), the value left-aligned after a fixed gap – one clear axis. Paths are shortened at the start, other long
/// values in the middle; values made of parts ("1/50 s · f/2,8 · ISO 400") wrap at their separators instead, a capture time at its spaces. The full
/// text as tooltip only where something is cut, plus "Kopieren" in the context menu.
/// Returns the value response, so callers can attach an action to it.
pub fn kv_row(ui: &mut egui::Ui, key: &str, value: &str, clickable: bool) -> egui::Response {
    kv_row_tip(ui, key, value, clickable, "")
}

/// Entries for the context menu of a metadata row, open over the whole row ([`kv_row_menu`], [`kv_row_lines`]).
pub type RowMenu<'a> = Option<&'a mut dyn FnMut(&mut egui::Ui)>;

/// The ground of a row with a context menu: takes the right-click beside the value (a click only, no tab stop).
fn row_ground(ui: &egui::Ui, rect: egui::Rect, key: &str, menu: &RowMenu) -> Option<egui::Response> {
    menu.is_some().then(|| ui.interact(rect, ui.scope_id().with(("kv-ground", key)), egui::Sense::CLICK))
}

/// [`kv_row`] with a tooltip for a clickable value (a shortened value names itself first). A clickable value is
/// highlighted while the pointer is over it (brighter, underlined; the arrow pointer stays).
pub fn kv_row_tip(ui: &mut egui::Ui, key: &str, value: &str, clickable: bool, tip: &str) -> egui::Response {
    kv_row_menu(ui, key, value, clickable, tip, None)
}

/// [`kv_row_tip`] with entries of the caller in the context menu.
pub fn kv_row_menu(ui: &mut egui::Ui, key: &str, value: &str, clickable: bool, tip: &str, mut menu: RowMenu) -> egui::Response {
    // never past the visible edge of the panel (its clip can end before the available width)
    let width = ui.available_width().min(ui.clip_rect().right() - ui.cursor().left()).max(0.0);
    let font = egui::TextStyle::Body.resolve(ui.style());
    // 1.7 (design): the label in small spaced capitals, left-aligned in a column at least 96 wide
    let key_galley = caps(ui.painter(), key, egui::FontId::proportional(SMALL_SIZE), TEXT_DIM());
    let key_w = key_galley.size().x;
    let key_col = kv_key_column(ui, key_w, width).max(KV_KEY_MIN.min(width * KV_KEY_SHARE)).floor();
    let value_width = (width - key_col - KV_GAP).max(0.0);
    let path = value.contains('/') && !value.contains(" · ") || value.contains('\\');
    let file_name = clickable || key == crate::tr("Dateiname");
    let fits = fits_width(ui, value, value_width);
    // date, time and zone: shortened in the middle, the zone would read as the time of day
    let moment = key == crate::tr("Aufnahme");
    let wrap = !fits && !path && !file_name && (moment || value.contains(" · "));
    let display = if fits || wrap {
        value.to_owned()
    } else if path {
        start_ellipsis(ui, value, value_width - 4.0)
    } else {
        middle_ellipsis(ui, value, value_width - 4.0)
    };
    // a value in parts wraps after a separator (" ·" kept at the line end), never inside a part: as many parts per
    // line as fit
    let shown = if wrap {
        let mut lines: Vec<String> = vec![String::new()];
        for part in display.split(" · ") {
            let last = lines.last_mut().expect("one line");
            let candidate = if last.is_empty() { part.to_string() } else { format!("{last} · {part}") };
            // the line must still fit with the " ·" it may get at its end (1.7 correction 3: otherwise the text layout
            // broke that dot onto a line of its own)
            if last.is_empty() || fits_width(ui, &format!("{candidate} ·"), value_width) {
                *last = candidate;
            } else {
                last.push_str(" ·");
                lines.push(part.to_string());
            }
        }
        lines.join("\n")
    } else {
        display.clone()
    };
    let lines = if wrap { ui.painter().layout(shown.clone(), font.clone(), TEXT(), value_width).rows.len().max(1) } else { 1 };
    let row_h = 20.0 + (lines as f32 - 1.0) * (font.size + 4.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, row_h), egui::Sense::hover());
    let ground = row_ground(ui, rect, key, &menu);
    let key_rect = egui::Rect::from_min_size(rect.min, egui::vec2(key_col, 20.0));
    let value_rect = egui::Rect::from_min_max(egui::pos2(rect.left() + key_col + KV_GAP, rect.top()), rect.max);
    let key_response = ui.interact(key_rect, ui.scope_id().with(("kv-key", key)), egui::Sense::hover());
    ui.painter().with_clip_rect(key_rect.intersect(ui.clip_rect())).galley(egui::pos2(key_rect.left(), key_rect.center().y - key_galley.size().y / 2.0), key_galley, TEXT_DIM());
    if key_w > key_col + 0.5 {
        hover_tip(ui, &key_response, key);
    }
    let shortened = display != value;
    let response = ui
        .scope_builder(egui::UiBuilder::new().max_rect(value_rect).layout(egui::Layout::left_to_right(egui::Align::Min)), |ui| {
            ui.set_min_height(20.0);
            let hot = clickable && ui.rect_contains_pointer(value_rect);
            let text = egui::RichText::new(shown).color(if hot { TEXT_STRONG() } else { TEXT() });
            let text = if hot { text.underline() } else { text };
            let label = egui::Label::new(text).selectable(!clickable);
            let label = if wrap { label.wrap() } else { label.truncate() };
            let label = if clickable { label.sense(egui::Sense::click()) } else { label };
            // one line: centred in the 20 pt row like the label
            ui.add_space(0.0);
            ui.allocate_ui_with_layout(egui::vec2(value_width, row_h), egui::Layout::left_to_right(if wrap { egui::Align::Min } else { egui::Align::Center }), |ui| ui.add(label)).inner
        })
        .inner;
    match (shortened, tip.is_empty()) {
        (true, true) => hover_tip(ui, &response, value),
        (true, false) => hover_tip(ui, &response, &format!("{value}\n{tip}")),
        (false, false) => hover_tip(ui, &response, tip),
        (false, true) => {}
    }
    if shortened || menu.is_some() {
        ground.map_or_else(|| response.clone(), |g| g.union(response.clone())).context_menu(|ui| {
            if let Some(entries) = menu.as_mut() {
                entries(ui);
            }
            if shortened && ui.button(crate::tr("Kopieren")).clicked() {
                ui.ctx().copy_text(value.to_owned());
                ui.close();
            }
        });
    }
    response
}

/// Row of a text of several lines (description): label column like [`kv_row_tip`], the whole value wrapped below
/// each other with its own line breaks, up to `max_lines` lines high; a longer text scrolls inside the value. The value
/// is clickable (`tip` on hover). Returns the value's response.
pub fn kv_row_lines(ui: &mut egui::Ui, key: &str, value: &str, max_lines: usize, tip: &str, mut menu: RowMenu) -> egui::Response {
    let width = ui.available_width().min(ui.clip_rect().right() - ui.cursor().left()).max(0.0);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let key_galley = caps(ui.painter(), key, egui::FontId::proportional(SMALL_SIZE), TEXT_DIM());
    let key_w = key_galley.size().x;
    let key_col = kv_key_column(ui, key_w, width).max(KV_KEY_MIN.min(width * KV_KEY_SHARE)).floor();
    // room for the scroll bar, so the wrapping does not change when it appears
    let value_width = (width - key_col - KV_GAP - 8.0).max(0.0);
    let text_h = ui.painter().layout(value.to_owned(), font.clone(), TEXT(), value_width).size().y;
    let line_h = ui.painter().layout_no_wrap("Ag".to_owned(), font.clone(), TEXT()).size().y;
    let max_h = line_h * max_lines as f32;
    let shown_h = text_h.min(max_h).max(line_h);
    let top = (20.0 - line_h).max(0.0) / 2.0;
    let row_h = (shown_h + 2.0 * top).max(20.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, row_h), egui::Sense::hover());
    let ground = row_ground(ui, rect, key, &menu);
    let key_rect = egui::Rect::from_min_size(rect.min, egui::vec2(key_col, 20.0));
    let key_response = ui.interact(key_rect, ui.scope_id().with(("kv-key", key)), egui::Sense::hover());
    ui.painter().with_clip_rect(key_rect.intersect(ui.clip_rect())).galley(egui::pos2(key_rect.left(), key_rect.center().y - key_galley.size().y / 2.0), key_galley, TEXT_DIM());
    if key_w > key_col + 0.5 {
        hover_tip(ui, &key_response, key);
    }
    // the first line sits where a one-line value would (centred in the 20 pt row)
    let value_rect = egui::Rect::from_min_max(egui::pos2(rect.left() + key_col + KV_GAP, rect.top() + top), rect.max);
    let response = ui
        .scope_builder(egui::UiBuilder::new().max_rect(value_rect).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("kv-lines", key))
                .max_height(max_h)
                .min_scrolled_height(max_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let hot = ui.rect_contains_pointer(value_rect);
                    let text = egui::RichText::new(value).color(if hot { TEXT_STRONG() } else { TEXT() });
                    let text = if hot { text.underline() } else { text };
                    ui.set_width(value_width);
                    ui.add(egui::Label::new(text).wrap().sense(egui::Sense::click()))
                })
                .inner
        })
        .inner;
    if !tip.is_empty() {
        hover_tip(ui, &response, tip);
    }
    if let (Some(entries), Some(ground)) = (menu.as_mut(), ground) {
        ground.union(response.clone()).context_menu(|ui| entries(ui));
    }
    response
}

/// Size of the on/off switch: square-cornered rocker, about as high as the slider text.
pub const SWITCH_SIZE: egui::Vec2 = egui::vec2(24.0, 12.0);
/// Operating area of a switch that stands in a row of icon buttons (section header, slider name line): as high as
/// the reset icon of a section header (22 pt), the drawing centred in it, never overlapping its neighbours.
pub const SWITCH_CELL: egui::Vec2 = egui::vec2(32.0, 22.0);
/// Hover fill of the small icon cells in a section header (reset, switch): one look for both.
#[allow(non_snake_case)]
pub fn HEAD_CELL_HOVER() -> Color32 {
    gray(0x44)
}

/// Switch in its own cell ([`SWITCH_CELL`]) at `cell`: own hit area; hover shows on the switch itself (no fill).
/// `look_enabled` = false shows it greyed (still clickable, e.g. automatic and off). Returns the response.
pub fn switch_cell(ui: &mut egui::Ui, cell: egui::Rect, id: egui::Id, on: bool, look_enabled: bool) -> egui::Response {
    let resp = ui.interact(cell, id, egui::Sense::click());
    crate::ui_overlap::fill(ui.layer_id(), cell.intersect(ui.clip_rect()), id);
    let t = ui.ctx().animate_bool(id.with("t"), on);
    switch_paint(ui.painter(), egui::Rect::from_center_size(cell.center(), SWITCH_SIZE), t, resp.hovered(), look_enabled);
    resp
}

/// Colors of the on/off switch, greys only: (track off, knob off, track on, knob on).
#[allow(non_snake_case)]
pub fn SWITCH_COLORS() -> (Color32, Color32, Color32, Color32) {
    (gray(0x28), gray(0x88), gray(0x58), gray(0xf4))
}

/// Paint the on/off switch into `rect` (see [`SWITCH_SIZE`]): off = dark track, knob left; on = light track, light
/// knob right. `t` = position 0..1 (animated), `hot` = hovered.
pub fn switch_paint(painter: &egui::Painter, rect: egui::Rect, t: f32, hot: bool, enabled: bool) {
    let (track_off, knob_off, track_on, knob_on) = SWITCH_COLORS();
    let mut track = track_off.lerp_to_gamma(track_on, t);
    let mut knob = knob_off.lerp_to_gamma(knob_on, t);
    if hot && enabled {
        knob = knob.lerp_to_gamma(TEXT_STRONG(), 0.5);
    }
    if !enabled {
        track = track.gamma_multiply(0.5);
        knob = knob.gamma_multiply(0.5);
    }
    painter.rect_filled(rect, 1.0, track);
    // hover: no box behind the switch, the switch itself answers (frame and knob one step brighter)
    let frame = if hot && enabled { TEXT_DIM() } else { knob_off.gamma_multiply(if enabled { 0.6 } else { 0.3 }) };
    painter.rect_stroke(rect, 1.0, egui::Stroke::new(1.0, frame), egui::StrokeKind::Inside);
    let k = rect.height() - 4.0;
    let x = egui::lerp(rect.left() + 2.0..=rect.right() - 2.0 - k, t);
    painter.rect_filled(egui::Rect::from_min_size(egui::pos2(x, rect.top() + 2.0), egui::vec2(k, k)), 0.0, knob);
}

/// On/off switch shared by the sidebars, dialogs and settings. Returns: toggled?
pub fn switch(ui: &mut egui::Ui, on: &mut bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(SWITCH_SIZE.x, SWITCH_CELL.y), egui::Sense::click());
    if response.clicked() { *on = !*on; }
    let t = ui.ctx().animate_bool(response.id, *on);
    let r = egui::Rect::from_center_size(rect.center(), SWITCH_SIZE);
    switch_paint(ui.painter(), r, t, response.hovered(), ui.is_enabled());
    response.clicked()
}

/// [`switch`] followed by a label written and coloured like the slider names (the label is clickable as well), for a
/// real on/off setting in a sidebar. Never wider than the
/// visible panel: a longer label ends in "…" and shows in full as tooltip (1.7 correction 3; it was cut hard).
/// Returns the response of switch and label; `clicked()` = toggled.
pub fn switch_label(ui: &mut egui::Ui, on: &mut bool, label: &str) -> egui::Response {
    switch_with(ui, on, label, true)
}

/// [`switch_label`] with the label in [`TEXT`], for dialogs (export, import).
pub fn switch_text(ui: &mut egui::Ui, on: &mut bool, label: &str) -> egui::Response {
    switch_with(ui, on, label, false)
}

/// `panel`: a switch of a sidebar, its label coloured like the slider names; otherwise a dialog row in [`TEXT`].
fn switch_with(ui: &mut egui::Ui, on: &mut bool, label: &str, panel: bool) -> egui::Response {
    let font = egui::FontId::proportional(UI_SIZE);
    let text = crate::tr(label).to_string();
    let spacing = 0.0;
    let job = |col: Color32, max: f32| {
        let mut j = egui::text::LayoutJob::default();
        j.append(&text, 0.0, egui::TextFormat { font_id: font.clone(), color: col, extra_letter_spacing: spacing, ..Default::default() });
        j.wrap = egui::text::TextWrapping { max_width: max, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        j
    };
    let natural = ui.painter().layout_job(job(TEXT(), f32::INFINITY)).size().x;
    let room = (visible_width(ui) - SWITCH_SIZE.x - 8.0).max(20.0);
    let w = natural.min(room);
    let (rect, mut resp) = ui.allocate_exact_size(egui::vec2(SWITCH_SIZE.x + 8.0 + w, SWITCH_CELL.y), egui::Sense::click());
    if resp.clicked() {
        *on = !*on;
        // callers ask `.changed()` (file type menu of the import window, "also as a look"): a click must report it
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let en = ui.is_enabled();
    let sw = egui::Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - SWITCH_SIZE.y / 2.0), SWITCH_SIZE);
    switch_paint(ui.painter(), sw, t, resp.hovered(), en);
    let col = if !en { TEXT_DIM() } else if resp.hovered() { TEXT_STRONG() } else if panel { SLIDER_NAME() } else { TEXT() };
    let g = ui.painter().layout_job(job(col, w + 0.5));
    ui.painter().galley(egui::pos2(sw.right() + 8.0, rect.center().y - g.size().y / 2.0), g, col);
    truncated_tip(ui, &resp, &text, natural > room + 0.5, None);
    resp
}

/// The small caption over a field of a tray ("ZIEL"): spaced capitals, faint, 9.5 pt, 18 pt high (`text` a key).
pub fn field_caption(ui: &mut egui::Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 18.0), egui::Sense::hover());
    let g = caps_spaced(ui.painter(), text, egui::FontId::monospace(9.5), gray(0x74), 1.2);
    ui.painter().galley(egui::pos2(rect.left() + 4.0, rect.bottom() - 2.0 - g.size().y), g, gray(0x74));
}

/// Label left of a control (same width as the slider names).
pub fn field_label(ui: &mut egui::Ui, text: &str) {
    field_label_w(ui, text, 96.0);
}

/// [`field_label`] with its own width: a block whose longest label is wider than 96 keeps one value column.
pub fn field_label_w(ui: &mut egui::Ui, text: &str, width: f32) {
    field_label_sized(ui, text, width, 20.0);
}

/// [`field_label_w`] `height` high, the name centred in it: in a row of controls [`CONTROL_H`] high the name stands on
/// their middle (a 20 pt label at the top of such a row sat 3 pt high).
pub fn field_label_sized(ui: &mut egui::Ui, text: &str, width: f32, height: f32) {
    // left-aligned like the slider names, fixed width for a clean column
    // a longer label widens its column instead of running under the control next to it
    let at = ui.cursor().min;
    let r = label_name(ui.painter(), egui::pos2(at.x, at.y + height / 2.0), text, if ui.is_enabled() { SLIDER_NAME() } else { DIMMED() });
    ui.allocate_exact_size(egui::vec2(width.max(r.width() + 10.0), height), egui::Sense::hover());
}

/// Options of a [`labeled_segmented`] row.
#[derive(Clone, Copy)]
pub struct SegRow<'a> {
    /// tooltip per segment (German text, empty = none)
    pub tips: &'a [&'a str],
    /// why a segment cannot be chosen, per segment (translated text, empty = free; as [`segmented_locked`])
    pub locked: &'a [&'a str],
    /// inner padding of a segment in the one-line form (as [`segmented_pad`])
    pub pad: f32,
    /// segments share the full remaining width (as [`segmented_full`]) instead of their natural width
    pub fill: bool,
    /// width of the label column (as [`field_label_w`])
    pub label_w: f32,
}

impl SegRow<'_> {
    pub const DEFAULT: SegRow<'static> = SegRow { tips: &[], locked: &[], pad: 10.0, fill: false, label_w: 96.0 };
}

/// Smallest inner padding of a segment before the row breaks (the same floor as [`segment_widths`]).
const SEG_MIN_PAD: f32 = 4.0;

/// Does a label column of `label_col` and segments of the text widths `text_w` (each at least its text plus
/// [`SEG_MIN_PAD`] on both sides) fit into `room` side by side? (pure, tested)
fn seg_row_fits(label_col: f32, text_w: &[f32], room: f32) -> bool {
    let seg_min: f32 = text_w.iter().map(|t| t + 2.0 * SEG_MIN_PAD).sum();
    label_col + seg_min <= room
}

/// Label + segmented choice ("Verfahren: Klassisch | Ohne Halos"), the only way to build such a row: one line with
/// [`field_label_w`] left and the segments right when both fit (segments never below their text width plus
/// padding); otherwise the label as a small line above and the segments across the full width. The form depends on
/// the width alone, so nothing jumps while the panel keeps its width. Returns: was the value changed?
pub fn labeled_segmented<T: PartialEq + Clone>(ui: &mut egui::Ui, label: &str, value: &mut T, options: &[(T, &str)], row: SegRow) -> bool {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text_w: Vec<f32> = options.iter().map(|(_, l)| ui.painter().layout_no_wrap(crate::tr(l).to_string(), font.clone(), TEXT()).size().x).collect();
    let name_w = name_galley(ui.painter(), label, TEXT()).size().x;
    let label_col = row.label_w.max(name_w + 10.0);
    let room = visible_width(ui);
    if seg_row_fits(label_col, &text_w, room) {
        ui.horizontal(|ui| {
            // the name on the middle of the segments
            field_label_sized(ui, label, row.label_w, CONTROL_H);
            if row.fill {
                segmented_fill(ui, value, options, row.tips, row.locked, row.pad, SEG_ACTIVE(), true)
            } else {
                segmented_fill(ui, value, options, row.tips, row.locked, row.pad, SEG_ACTIVE(), false)
            }
        })
        .inner
    } else {
        ui.vertical(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(room, 16.0), egui::Sense::hover());
            label_name(ui.painter(), egui::pos2(r.left(), r.center().y), label, if ui.is_enabled() { SLIDER_NAME() } else { DIMMED() });
            ui.set_max_width(room);
            segmented_fill(ui, value, options, row.tips, row.locked, row.pad, SEG_ACTIVE(), true)
        })
        .inner
    }
}

/// Clickable text (link): underlined on hover in `color`, normal arrow pointer. Not selectable: egui shows the
/// text cursor (I-beam) over every selectable label, even a clickable one – that suggests typing instead of a click.
pub fn link_text(ui: &mut egui::Ui, text: egui::RichText, color: Color32) -> egui::Response {
    let r = ui.add(egui::Label::new(text.color(color)).selectable(false).sense(egui::Sense::click()));
    if r.hovered() {
        ui.painter().hline(r.rect.x_range(), r.rect.bottom() - 1.0, egui::Stroke::new(1.0, color));
    }
    r
}

/// A quiet link at the right end of a row that opens a window ("Ändern ›", "Ansehen ›"; `text` a translation key):
/// small, in [`BLUE_TEXT`], with `tip` (finished, with its shortcut). In a narrow tray (`short`) without the "›".
/// Returns: clicked.
pub fn row_link(ui: &mut egui::Ui, text: &str, short: bool, tip: &str) -> bool {
    let r = link_text(ui, egui::RichText::new(row_link_text(text, short)).small(), BLUE_TEXT());
    hover_tip(ui, &r, tip);
    r.clicked()
}

/// The width of [`row_link`] (to reserve its room in a row).
pub fn row_link_width(ui: &egui::Ui, text: &str, short: bool) -> f32 {
    let font = egui::TextStyle::Small.resolve(ui.style());
    ui.painter().layout_no_wrap(row_link_text(text, short), font, BLUE_TEXT()).size().x + 2.0
}

fn row_link_text(text: &str, short: bool) -> String {
    if short { crate::tr(text).to_string() } else { format!("{} ›", crate::tr(text)) }
}

/// List entry across the full width: highlighted on hover, pointer cursor, optionally
/// with a marker dot for the active entry.
pub fn list_item(ui: &mut egui::Ui, text: &str, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), egui::Sense::click());
    let painter = ui.painter();
    if active {
        painter.rect_filled(rect, 0.0, gray(0x4a));
    } else if resp.hovered() {
        painter.rect_filled(rect, 0.0, gray(0x38));
    }
    let color = if active || resp.hovered() { TEXT_STRONG() } else { TEXT() };
    let text_rect = rect.shrink2(egui::vec2(8.0, 0.0));
    let font = egui::TextStyle::Body.resolve(ui.style());
    // too long for the row (long words in Spanish, a narrow panel): shortened with "…", whole in the tooltip
    let galley = elided_line(painter, text, font, color, text_rect.width());
    let shortened = galley.elided;
    painter.with_clip_rect(text_rect).galley(egui::pos2(text_rect.left(), text_rect.center().y - galley.size().y / 2.0), galley, color);
    truncated_tip(ui, &resp, text, shortened, None);
    resp
}

/// One line of `text` that ends in "…" when it is wider than `max_width` (`galley.elided` tells whether it was
/// shortened); pass that to [`truncated_tip`] so the full wording shows on hover.
pub fn elided_line(painter: &egui::Painter, text: &str, font: egui::FontId, color: Color32, max_width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping { max_width: max_width.max(1.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    painter.layout_job(job)
}

/// Text of the tooltip of an element whose label may be shortened: the full label only when it was shortened; an
/// element that has its own tooltip `tip` (already translated) keeps it, with the full label as first line in front.
pub fn truncated_tip_text(full: &str, shortened: bool, tip: Option<&str>) -> Option<String> {
    match (shortened, tip) {
        (true, Some(t)) => Some(format!("{full}\n{t}")),
        (true, None) => Some(full.to_owned()),
        (false, Some(t)) => Some(t.to_owned()),
        (false, None) => None,
    }
}

/// Tooltip of an element with a label that may end in "…" (list rows, filter columns, chips): see
/// [`truncated_tip_text`]. Nothing when the label shows in full and there is no own tooltip.
pub fn truncated_tip(ui: &egui::Ui, resp: &egui::Response, full: &str, shortened: bool, tip: Option<&str>) {
    if let Some(t) = truncated_tip_text(full, shortened, tip) {
        hover_tip(ui, resp, &t);
    }
}

pub use crate::split_row::{split_row, split_row_auto};

/// Keep a vertical section inside its available width even if a child requests more space.
/// Only the child's height is transferred to the parent; painting and pointer input are clipped.
pub fn bounded<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let available = ui.available_rect_before_wrap();
    let width = available.width().max(0.0);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(available).layout(egui::Layout::top_down(egui::Align::Min)));
    // clip only the width: in a scroll area `available` is just the first screenful of the content, so clipping its
    // height cut off everything below it once the page was scrolled (settings page "Entwickeln")
    let clip = child.clip_rect();
    child.set_clip_rect(clip.intersect(egui::Rect::from_x_y_ranges(available.x_range(), clip.y_range())));
    let result = add(&mut child);
    let height = (child.min_rect().bottom() - available.top()).max(0.0);
    ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    result
}

/// Test aid: sections and groups drawn in this frame (for the test matrix of image types).
pub fn remember_section(t: &str) {
    if RECORD_SECTIONS.load(std::sync::atomic::Ordering::Relaxed) {
        RECORDED_SECTIONS.with(|a| a.borrow_mut().push(t.to_string()));
    }
}

/// Enable recording (only the test matrix; otherwise it costs nothing).
pub fn remember_sections_on() {
    RECORD_SECTIONS.store(true, std::sync::atomic::Ordering::Relaxed);
}

static RECORD_SECTIONS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Fetch the recorded sections (and clear them).
pub fn take_sections() -> Vec<String> {
    RECORDED_SECTIONS.with(|a| std::mem::take(&mut *a.borrow_mut()))
}

thread_local!(static RECORDED_SECTIONS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) });

/// The size choice S/M/L of a display as a block of a menu (histogram block, detail graph): a dim title, the three
/// sizes with a checked circle for the chosen one, and a dim line on the double click. Returns the size chosen.
pub fn size_menu(ui: &mut egui::Ui, step: usize, enabled: bool) -> Option<usize> {
    let title = ui.label(egui::RichText::new(crate::tr("Größe")).size(UI_SIZE - 1.0).color(TEXT_DIM()));
    hover_tip(ui, &title, crate::tr("Doppelklick aufs Diagramm: Größe umschalten"));
    let mut chosen = None;
    for (i, name) in ["S", "M", "L"].into_iter().enumerate() {
        let icon = if i == step { Icon::CheckCircle } else { Icon::Circle };
        if menu_item_icon(ui, icon, name, enabled) {
            chosen = Some(i);
        }
    }
    chosen
}

/// A collapsible "Feineinstellung" (`text`) inside a section, closed by default (state per `id_salt`, kept across
/// sessions in `ui_memory` as `fold/<id_salt>`): caret and title; closed, `summary` stands dimmed at the right end of the row and a dot marks values that
/// differ from the standard (`changed`). `add` draws the block only while open.
pub fn fold_summary(ui: &mut egui::Ui, id_salt: &str, text: &str, summary: &str, changed: bool, add: impl FnOnce(&mut egui::Ui)) {
    subheading_gap(ui);
    let id = ui.scope_id().with(("fold-summary", id_salt));
    let first = engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var("GRAINEO_OPEN_SECTIONS").is_ok_and(|v| v.split(',').any(|t| t.trim() == text || t.trim() == id_salt));
    let memory_key = format!("fold/{id_salt}");
    let mut open: bool = crate::sections::runtime::is_open(&memory_key).unwrap_or(first);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), SUBHEAD_HEIGHT), egui::Sense::hover());
    let r = ui.interact(rect, id.with("hit"), egui::Sense::click());
    let color = if r.hovered() { TEXT() } else { SUBHEAD_LABEL() };
    let tx = paint_fold_caret(ui.painter(), rect.left(), rect.center().y, FOLD_CARET_SIZE, open, if r.hovered() { TEXT_STRONG() } else { color });
    let g = caps_spaced(ui.painter(), crate::tr(text), egui::FontId::proportional(SUBHEAD_SIZE), color, SUBHEAD_SPACING);
    let gw = g.size().x;
    ui.painter().galley(egui::pos2(tx, rect.center().y - g.size().y / 2.0), g, color);
    let mut right = rect.right();
    if changed {
        ui.painter().circle_filled(egui::pos2(right - 4.0, rect.center().y), 3.0, ACCENT());
        right -= 14.0;
    }
    if !open && !summary.is_empty() {
        let left = tx + gw + 10.0;
        // too long for the room right of the title: its leading parts (" · ") are left out, never a cut word
        let font = egui::FontId::proportional(SUBHEAD_SIZE + 1.0);
        let mut shown = summary;
        while ui.painter().layout_no_wrap(shown.to_string(), font.clone(), TEXT_DIM()).size().x > right - left {
            match shown.split_once(" · ") {
                Some((_, rest)) => shown = rest,
                None => {
                    shown = "";
                    break;
                }
            }
        }
        if !shown.is_empty() {
            ui.painter().text(egui::pos2(right, rect.center().y), egui::Align2::RIGHT_CENTER, shown, font, TEXT_DIM());
        }
    }
    hover_tip(ui, &r, if open { "Zuklappen" } else { "Aufklappen" });
    if r.clicked() {
        open = !open;
        crate::sections::runtime::set_open(&memory_key, open);
    }
    if open {
        ui.add_space(2.0);
        fold_body(ui, FOLD_INDENT, add);
    }
}

/// Look of a header button ([`DRAWN_ICON_BUTTON`]): [`TEXT_DIM`]; `lit` (under the pointer, its menu open) on a rounded
/// [`HOVER_FILL`] in [`TEXT`]. The menu symbol ⋮ is drawn as three dots as heavy as the Phosphor strokes.
pub fn head_button_paint(p: &egui::Painter, rect: egui::Rect, icon: Icon, lit: bool) {
    if lit {
        p.rect_filled(rect, RADIUS_INNER, HOVER_FILL());
    }
    let fg = if lit { TEXT() } else { TEXT_DIM() };
    if icon == Icon::DotsThreeVertical {
        for dy in [-5.0, 0.0, 5.0] {
            p.circle_filled(rect.center() + egui::vec2(0.0, dy), 1.4, fg);
        }
    } else {
        paint_icon(p, egui::Rect::from_center_size(rect.center(), egui::vec2(14.0, 14.0)), icon, fg);
    }
}

/// Histogram with clipping triangles on the left (shadows) and right (highlights).
/// Returns: was a triangle clicked (toggle clipping display)?
/// Area of the histogram that can be dragged directly.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum HistRegion {
    Shadows,
    Exposure,
    Highlights,
}

impl HistRegion {
    /// Change of the slider value (shadows, exposure, highlights) for a drag by `dx` (fraction of the width).
    /// All three areas alike: to the right = positive value = brighter.
    pub fn slider_delta(self, dx: f64) -> f64 {
        match self {
            HistRegion::Shadows | HistRegion::Highlights => dx * 4.0,
            HistRegion::Exposure => dx * 3.0,
        }
    }
    fn span(self) -> (f32, f32) {
        match self {
            HistRegion::Shadows => (0.0, 0.3),
            HistRegion::Exposure => (0.3, 0.7),
            HistRegion::Highlights => (0.7, 1.0),
        }
    }
}

#[derive(Default)]
pub struct HistResponse {
    /// Clipping triangle clicked
    pub toggle_clipping: bool,
    /// Dragged: area and shift as a fraction of the width
    pub drag: Option<(HistRegion, f32)>,
    /// Double click outside the clipping triangles (next size of the display)
    pub double_clicked: bool,
    /// Pointer over the display: its position as a tone value 0–1 (histogram: along the SDR part; parade and
    /// waveform: height); shown by `hist_readout`
    pub hover: Option<f32>,
    /// Histogram: the SDR part, where tone values 0–255 lie from left to right (marks of `hist_readout`)
    pub marks: Option<egui::Rect>,
    /// Parade and waveform: the area of the traces (pointer marks of `scope_pointer`)
    pub plot: Option<egui::Rect>,
}

/// Height of the histogram (and of the other displays at the top of the Edit panel).
pub const HISTOGRAM_H: f32 = 96.0;

pub fn histogram(ui: &mut egui::Ui, h: &[Vec<u32>; 3], show_clipping: bool) -> HistResponse {
    histogram_h(ui, h, show_clipping, HISTOGRAM_H, None)
}

use engine::hdr_preview::HdrHistogram;

/// Width of one stop above SDR white as a fraction of the SDR part: +2 EV take a fifth of the whole width. The sRGB
/// scale gives the last stop below white about a quarter of the SDR part; half of that keeps the part above white
/// compact (at most 3 EV = 27 %) and still readable.
pub const HDR_WIDTH_PER_EV: f32 = 0.125;

/// [`histogram`] with its own height (the pinned histogram gets smaller in low windows). `hdr`: photo with HDR on –
/// the histogram goes on to the right above SDR white (then `h` is not used).
pub fn histogram_h(ui: &mut egui::Ui, h: &[Vec<u32>; 3], show_clipping: bool, height: f32, hdr: Option<&HdrHistogram>) -> HistResponse {
    histogram_h_inner(ui, h, show_clipping, height, hdr)
}

fn histogram_h_inner(ui: &mut egui::Ui, h: &[Vec<u32>; 3], show_clipping: bool, height: f32, hdr: Option<&HdrHistogram>) -> HistResponse {
    let (full, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::click_and_drag());
    let painter = ui.painter_at(full);
    painter.rect_filled(full, 0.0, SCOPE_BG());
    let h = hdr.map_or(h, |d| &d.sdr);
    // HDR on: the SDR part gets narrower, the stops above white follow on the right
    let above: Option<(&[Vec<u32>; 3], f32)> = hdr.filter(|d| d.above[0].len() > 0).map(|d| (&d.above, d.headroom.max(0.1)));
    let rect = match above {
        Some((_, ev)) => {
            let w = full.width() / (1.0 + HDR_WIDTH_PER_EV * ev);
            egui::Rect::from_min_max(full.min, egui::pos2(full.left() + w, full.bottom()))
        }
        None => full,
    };
    if above.is_some() {
        painter.vline(rect.right(), full.y_range(), Stroke::new(1.0, HIST_SDR_WHITE()));
    }
    let n = h[0].len();
    // scale: without the end bins that collect the clipped values (black, white or the headroom limit)
    let max = match above {
        Some((a, _)) => {
            let k = a[0].len();
            h.iter().flat_map(|v| v[1..].iter()).chain(a.iter().flat_map(|v| v[..k - 1].iter())).copied().max()
        }
        None => h.iter().flat_map(|v| v[1..n - 1].iter()).copied().max(),
    }
    .unwrap_or(1)
    .max(1) as f32;
    let colors = HIST_CHANNELS();
    for (c, bins) in h.iter().enumerate() {
        let y = |v: u32| rect.bottom() - rect.height() * (v as f32 / max).min(1.0);
        let mut pts = vec![rect.left_bottom()];
        for (i, &v) in bins.iter().enumerate() {
            let x = rect.left() + rect.width() * i as f32 / (n - 1) as f32;
            pts.push(egui::pos2(x, y(v)));
        }
        if let Some((a, _)) = above {
            let k = a[c].len();
            for (j, &v) in a[c].iter().enumerate() {
                pts.push(egui::pos2(rect.right() + (full.right() - rect.right()) * (j + 1) as f32 / k as f32, y(v)));
            }
        }
        pts.push(full.right_bottom());
        painter.add(egui::Shape::line(pts, Stroke::new(1.2, colors[c])));
    }
    // Clipping triangles: bright when clipped; outlined when the display is active. HDR on: the right one lights
    // when values reach the headroom limit.
    let total = (h[1].iter().sum::<u32>() + above.map_or(0, |(a, _)| a[1].iter().sum::<u32>())).max(1) as f32;
    let lo = h.iter().map(|v| v[0]).max().unwrap_or(0) as f32 / total;
    let hi = match above {
        Some((a, _)) => a.iter().map(|v| v.last().copied().unwrap_or(0)).max().unwrap_or(0),
        None => h.iter().map(|v| v[n - 1]).max().unwrap_or(0),
    } as f32
        / total;
    let tri = |at: egui::Pos2, right: bool, lit: bool| {
        let s = 7.0;
        let pts = if right {
            vec![at, at + egui::vec2(-s, 0.0), at + egui::vec2(0.0, s)]
        } else {
            vec![at, at + egui::vec2(s, 0.0), at + egui::vec2(0.0, s)]
        };
        let fill = clip_triangle(lit);
        let stroke = if show_clipping { Stroke::new(1.0, ACCENT()) } else { Stroke::NONE };
        painter.add(egui::Shape::convex_polygon(pts, fill, stroke));
    };
    tri(rect.left_top() + egui::vec2(3.0, 3.0), false, lo > 0.001);
    tri(full.right_top() + egui::vec2(-3.0, 3.0), true, hi > 0.001);

    // Highlight the area under the mouse pointer; while dragging, the start area stays active
    let mut out = HistResponse::default();
    let region_id = resp.id.with("region");
    let at = |p: egui::Pos2| {
        let u = (p.x - rect.left()) / rect.width();
        [HistRegion::Shadows, HistRegion::Exposure, HistRegion::Highlights].into_iter().find(|r| u < r.span().1).unwrap_or(HistRegion::Highlights)
    };
    if resp.drag_started() {
        if let Some(p) = resp.interact_pointer_pos() {
            ui.data_mut(|d| d.insert_temp(region_id, at(p) as u8));
        }
    }
    let region = if resp.dragged() {
        ui.data(|d| d.get_temp::<u8>(region_id)).map(|r| [HistRegion::Shadows, HistRegion::Exposure, HistRegion::Highlights][r as usize])
    } else {
        resp.hover_pos().filter(|p| p.y > rect.top() + 14.0).map(at)
    };
    let corner = |p: egui::Pos2| p.y < rect.top() + 14.0 && (p.x < rect.left() + 14.0 || p.x > full.right() - 14.0);
    if let Some(r) = region {
        let (a, b) = r.span();
        let band = egui::Rect::from_x_y_ranges(rect.left() + rect.width() * a..=rect.left() + rect.width() * b, rect.y_range());
        painter.rect_filled(band, 0.0, overlay(10));
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        if resp.dragged() {
            out.drag = Some((r, resp.drag_delta().x / rect.width()));
        }
    }
    let clicked = resp.clicked() && resp.interact_pointer_pos().is_some_and(corner);
    let hovered = resp.hovered();
    crate::help::question_mark(ui, full.right_bottom() + egui::vec2(-10.0, -10.0), resp.id.with("hilfe"), hovered, "Histogramm", "", &crate::help::HISTOGRAM, "");
    out.toggle_clipping = clicked;
    out.double_clicked = resp.double_clicked() && !resp.interact_pointer_pos().is_some_and(corner);
    out.hover = resp.hover_pos().filter(|p| p.x <= rect.right()).map(|p| (p.x - rect.left()) / rect.width());
    out.marks = Some(rect);
    out
}

/// RGB parade or waveform in the sensor module (choice is remembered).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Scope {
    #[default]
    Parade,
    Waveform,
    /// Waveform with red, green and blue overlaid (colored traces)
    RgbWaveform,
}

impl Scope {
    pub const ALL: [Scope; 3] = [Scope::Parade, Scope::Waveform, Scope::RgbWaveform];
    pub fn label(self) -> &'static str {
        match self {
            Scope::Parade => "RGB-Parade",
            Scope::Waveform => "Waveform",
            Scope::RgbWaveform => "RGB-Waveform",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Scope::Parade => "parade",
            Scope::Waveform => "waveform",
            Scope::RgbWaveform => "rgb-waveform",
        }
    }
    pub fn from_key(s: &str) -> Self {
        Self::ALL.into_iter().find(|m| m.key() == s.trim()).unwrap_or_default()
    }
}

const SCOPE_COLS: usize = 384;
pub(crate) const SCOPE_ROWS: usize = 128;

/// Waveform or RGB parade of the photo as shown (8 bit) as an image (column = column of the shown photo,
/// height = tone value, brightness = frequency). One pass over the pixels, a few ms.
pub fn scope_image(px: &engine::shown_pixels::ShownPixels, scope: Scope) -> egui::ColorImage {
    let (cols, rows) = (SCOPE_COLS, SCOPE_ROWS);
    let parade = scope == Scope::Parade;
    let rgb_wave = scope == Scope::RgbWaveform;
    // Count grid: waveform has one (luminance), parade three side by side (cols/3 columns each)
    let lane = if parade { cols / 3 } else { cols };
    let mut counts = vec![[0u32; 3]; cols * rows];
    let width = px.width;
    if width > 0 {
        let col_of: Vec<usize> = (0..width).map(|x| x * lane / width).collect();
        let row = |v: u8| (rows - 1) - (v as usize * rows / 256);
        px.for_each(|x, p| {
            let c = col_of[x];
            if parade || rgb_wave {
                let off = |k: usize| if parade { k * lane } else { 0 };
                for k in 0..3 {
                    counts[row(p[k]) * cols + off(k) + c][k] += 1;
                }
            } else {
                // Luma Rec. 709 on the display values, as in video editors
                let l = (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32 + 0.5) as u8;
                let cell = &mut counts[row(l) * cols + c];
                cell[0] += 1;
            }
        });
    }
    // mean occupancy per cell as the scale → bright traces even for large images
    let mean = (px.count() as f32 / (lane as f32 * rows as f32)).max(1.0);
    let lum = |n: u32| ((n as f32 / mean).sqrt() * 0.32).min(1.0);
    let tint: [[f32; 3]; 3] = [[1.0, 0.32, 0.30], [0.35, 1.0, 0.40], [0.38, 0.55, 1.0]];
    // computed on a worker: the chosen theme of the interface decides the look of the image
    let t = ui_theme();
    let pixels = counts
        .iter()
        .map(|c| {
            if parade || rgb_wave {
                let mut o = [0.0f32; 3];
                for k in 0..3 {
                    let v = lum(c[k]);
                    for j in 0..3 {
                        o[j] += v * tint[k][j];
                    }
                }
                scope_pixel(t, o)
            } else {
                let v = lum(c[0]);
                match t {
                    Theme::Dark => scope_pixel(t, [v * 225.0 / 255.0, v * 240.0 / 255.0, v * 225.0 / 255.0]),
                    // luminance trace: dark grey ink on the light ground
                    Theme::Light => Color32::from_rgba_premultiplied((v * 0x30 as f32) as u8, (v * 0x34 as f32) as u8, (v * 0x30 as f32) as u8, (v * 255.0) as u8),
                    Theme::Medium => scope_pixel(t, [v * 225.0 / 255.0, v * 240.0 / 255.0, v * 225.0 / 255.0]),
                }
            }
        })
        .collect();
    egui::ColorImage { size: [cols, rows], source_size: egui::vec2(cols as f32, rows as f32), pixels }
}

/// Waveform/parade, same height as the histograms (no jumping when switching).
pub fn scope_view(ui: &mut egui::Ui, tex: Option<&egui::TextureHandle>, scope: Scope) {
    let _ = scope_view_h(ui, tex, scope, 96.0, false);
}

/// Like [`scope_view`], with selectable height and optionally a percent scale on the left (0 … 100 %).
/// Returns: double clicked (next size of the display).
pub fn scope_view_h(ui: &mut egui::Ui, tex: Option<&egui::TextureHandle>, scope: Scope, height: f32, scale: bool) -> bool {
    scope_view_h_inner(ui, tex, scope, height, scale, false).double_clicked
}

/// [`scope_view_h`] whose height can be dragged like the histogram ([`histogram_h`]): the band under the pointer –
/// shadows at the bottom, exposure in the middle, highlights at the top – is lit, dragging upwards brightens it.
/// Returns the double click and the drag (points as a fraction of the width, like the histogram; upwards positive).
pub fn scope_view_drag(ui: &mut egui::Ui, tex: Option<&egui::TextureHandle>, scope: Scope, height: f32, scale: bool) -> HistResponse {
    scope_view_h_inner(ui, tex, scope, height, scale, true)
}

/// Area of a waveform or parade at height `v` (0 = bottom/black … 1 = top/white): the spans of the histogram, upright.
pub fn scope_region(v: f32) -> HistRegion {
    [HistRegion::Shadows, HistRegion::Exposure, HistRegion::Highlights].into_iter().find(|r| v < r.span().1).unwrap_or(HistRegion::Highlights)
}

fn scope_view_h_inner(ui: &mut egui::Ui, tex: Option<&egui::TextureHandle>, scope: Scope, height: f32, scale: bool, drag: bool) -> HistResponse {
    let sense = if drag { egui::Sense::click_and_drag() } else { egui::Sense::click() };
    let (outer, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), sense);
    let rect = if scale { egui::Rect::from_min_max(outer.min + egui::vec2(34.0, 6.0), outer.max - egui::vec2(0.0, 6.0)) } else { outer };
    if scale {
        let p = ui.painter();
        p.rect_filled(outer, 0.0, SCOPE_BG());
        for q in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
            let y = rect.bottom() - rect.height() * q;
            p.text(egui::pos2(outer.left() + 30.0, y), egui::Align2::RIGHT_CENTER, format!("{:.0}%", q * 100.0), egui::FontId::proportional(10.0), scope_gray(0x70));
        }
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, SCOPE_BG());
    if let Some(t) = tex {
        painter.image(t.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
    }
    // Guide lines at 25/50/75 %, for the parade also separators between the channels
    let grid = Stroke::new(1.0, overlay(14));
    let qs: &[f32] = if scale { &[0.0, 0.25, 0.5, 0.75, 1.0] } else { &[0.25, 0.5, 0.75] };
    for &q in qs {
        let y = rect.bottom() - rect.height() * q;
        painter.hline(rect.x_range(), y, grid);
    }
    if scope == Scope::Parade {
        for q in [1.0 / 3.0, 2.0 / 3.0] {
            painter.vline(rect.left() + rect.width() * q, rect.y_range(), Stroke::new(1.0, overlay(28)));
        }
    }
    let (title, card) = match scope {
        Scope::Parade => ("RGB-Parade", &crate::help::SCOPE_PARADE),
        Scope::RgbWaveform => ("RGB-Waveform", &crate::help::SCOPE_RGB_WAVE),
        _ => ("Waveform", &crate::help::SCOPE_WAVE),
    };
    let mut out = HistResponse { double_clicked: resp.double_clicked(), plot: Some(rect), ..Default::default() };
    if drag {
        // as the histogram: the band under the pointer is lit; while dragging, the start band stays active
        let region_id = resp.id.with("region");
        let at = |p: egui::Pos2| scope_region(((rect.bottom() - p.y) / rect.height()).clamp(0.0, 1.0));
        if resp.drag_started() {
            if let Some(p) = resp.interact_pointer_pos() {
                ui.data_mut(|d| d.insert_temp(region_id, at(p) as u8));
            }
        }
        let region = if resp.dragged() {
            ui.data(|d| d.get_temp::<u8>(region_id)).map(|r| [HistRegion::Shadows, HistRegion::Exposure, HistRegion::Highlights][r as usize])
        } else {
            resp.hover_pos().filter(|p| rect.contains(*p)).map(at)
        };
        if let Some(r) = region {
            let (a, b) = r.span();
            let band = egui::Rect::from_x_y_ranges(rect.x_range(), rect.bottom() - rect.height() * b..=rect.bottom() - rect.height() * a);
            painter.rect_filled(band, 0.0, overlay(10));
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            if resp.dragged() {
                // per point as in the histogram (fraction of the width), so both displays react alike
                out.drag = Some((r, -resp.drag_delta().y / rect.width()));
            }
        }
    }
    out.hover = resp.hover_pos().filter(|p| rect.contains(*p)).map(|p| (rect.bottom() - p.y) / rect.height());
    crate::help::question_mark(ui, outer.right_top() + egui::vec2(-10.0, 10.0), resp.id.with("hilfe"), resp.hovered(), title, "", card, "");
    out
}

/// Color wheel for color grading: angle = hue, distance from the centre = saturation.
/// Dragging sets both, ⇧ while dragging locks the hue, double-click = neutral.
pub fn color_wheel(ui: &mut egui::Ui, label: &str, value: &mut [f32; 2], size: f32) -> bool {
    let hsv = |h: f32, s: f32| Color32::from(egui::ecolor::Hsva::new(h / 360.0, s * 0.85, 0.62, 1.0));
    color_wheel_with(ui, label, value, size, &hsv)
}

/// [`color_wheel`] whose colours come from `color(hue, strength)` (colour grading: the tint of the picture,
/// `grading_color`): the disc in rings, so a colour that is not linear in the strength is shown right.
pub fn color_wheel_with(ui: &mut egui::Ui, label: &str, value: &mut [f32; 2], size: f32, color: &dyn Fn(f32, f32) -> Color32) -> bool {
    let before = *value;
    ui.vertical(|ui| {
        ui.set_width(size);
        // fixed ID per wheel (see tone_curve)
        let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
        let resp = ui.interact(rect, egui::Id::unique(("lr-color-wheel", label)), egui::Sense::click_and_drag());
        wheel_test(ui, label, value);
        let c = rect.center();
        let r = size * 0.5 - 3.0;
        let mut mesh = egui::Mesh::default();
        let n = 72;
        let rings = 6;
        for k in 0..=rings {
            let f = k as f32 / rings as f32;
            for i in 0..=n {
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                // 0° = red on the right, counterclockwise; strength = distance from the centre
                mesh.colored_vertex(c + egui::vec2(a.cos(), -a.sin()) * r * f, color(a.to_degrees(), f));
            }
        }
        let row = (n + 1) as u32;
        for k in 0..rings as u32 {
            for i in 0..n as u32 {
                let a = k * row + i;
                mesh.add_triangle(a, a + 1, a + row + 1);
                mesh.add_triangle(a, a + row + 1, a + row);
            }
        }
        ui.painter().add(egui::Shape::mesh(mesh));
        ui.painter().circle_stroke(c, r, Stroke::new(1.0, gray(0x50)));
        // ⇧ keeps the hue (strength only), ⌘ keeps the strength (hue only)
        let (shift, command) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
        if resp.double_clicked() {
            crate::history::reset_gesture();
            value[1] = 0.0;
        } else if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()) {
            let d = p - c;
            let sat = (d.length() / r).clamp(0.0, 1.0);
            if !shift {
                value[0] = (-d.y).atan2(d.x).to_degrees().rem_euclid(360.0);
            }
            if !command || shift {
                value[1] = sat;
            }
        }
        let a = value[0].to_radians();
        let dot = c + egui::vec2(a.cos(), -a.sin()) * r * value[1];
        ui.painter().circle(dot, 4.0, color(value[0], value[1].max(0.3)), Stroke::new(1.5, TEXT_STRONG()));
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        // the three wheels of colour grading: own keys ("Schatten" alone is the white-balance preset "Shade")
        let shown = match label {
            "Schatten" => crate::menu::i18n::german_or(label, crate::tr("Schatten (Color Grading)")),
            "Mitte" => crate::menu::i18n::german_or(label, crate::tr("Mitte (Color Grading)")),
            "Lichter" => crate::menu::i18n::german_or(label, crate::tr("Lichter (Color Grading)")),
            _ => crate::tr(label),
        };
        // one line of fixed height, never wrapped (a wrapping label changed the height while turning the wheel, and a
        // floating field swung between "scroll bar shown" and "hidden"): the name while neutral,
        // compactly the value once set (the name stays in the tooltip)
        let txt = if value[1] > 0.0 { format!("{:.0}° · {:.0} %", value[0], value[1] * 100.0) } else { shown.to_string() };
        let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), WHEEL_LABEL_H), egui::Sense::hover());
        let font = egui::TextStyle::Small.resolve(ui.style());
        ui.painter().with_clip_rect(line).text(line.center(), egui::Align2::CENTER_CENTER, txt, font, if value[1] > 0.0 { TEXT() } else { TEXT_DIM() });
        let keys = format!("{} · {}", crate::shortcuts::display("grade_strength"), crate::shortcuts::display("grade_hue"));
        if value[1] > 0.0 {
            hover_tip(ui, &resp, &format!("{shown} ({keys})"));
        } else {
            hover_tip(ui, &resp, &keys);
        }
    });
    *value != before
}

/// Test hook (own data folder only): `GRAINEO_WHEEL_TEST="<label>=<hue>,<sat>@<s>;…"` sets the wheel `label` to that
/// value once per step, s seconds after start, as a drag would (layout checks while the value changes).
fn wheel_test(ui: &egui::Ui, label: &str, value: &mut [f32; 2]) {
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return;
    }
    let Ok(spec) = engine::env::var("GRAINEO_WHEEL_TEST") else { return };
    let now = ui.input(|i| i.time);
    for (n, step) in spec.split(';').enumerate() {
        let Some((name, rest)) = step.split_once('=') else { continue };
        let Some((v, at)) = rest.split_once('@') else { continue };
        let Some((h, sat)) = v.split_once(',') else { continue };
        let (Ok(h), Ok(sat), Ok(at)) = (h.parse::<f32>(), sat.parse::<f32>(), at.parse::<f64>()) else { continue };
        if name != label {
            continue;
        }
        let done = egui::Id::unique(("wheel-test", label, n));
        if now >= at && !ui.ctx().data(|d| d.get_temp::<bool>(done).unwrap_or(false)) {
            ui.ctx().data_mut(|d| d.insert_temp(done, true));
            *value = [h, sat.clamp(0.0, 1.0)];
        } else if now < at {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}

/// Height of the one-line label under a colour wheel.
pub const WHEEL_LABEL_H: f32 = 14.0;

/// Light subsection (e.g. preset folder): small arrow, semibold title, count.
pub fn subsection<R>(ui: &mut egui::Ui, title: &str, count: usize, open: bool, add: impl FnOnce(&mut egui::Ui) -> R) {
    let id = ui.make_persistent_id(("lr-subsection", title));
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, open);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::click());
    if resp.clicked() {
        state.toggle(ui);
    }
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(rect, RADIUS_INNER, HOVER_FILL());
    }
    let openness = state.openness(ui.ctx());
    // the Phosphor caret of the section headers (1.7; was a filled triangle), its ink flush with the content edge
    let title_x = paint_fold_caret(painter, rect.left(), rect.center().y, 11.0, openness > 0.5, if resp.hovered() { TEXT_STRONG() } else { TEXT_DIM() });
    let color = if resp.hovered() { TEXT_STRONG() } else { TEXT() };
    painter.text(egui::pos2(title_x, rect.center().y), egui::Align2::LEFT_CENTER, crate::tr(title), semibold(12.5), color);
    painter.text(egui::pos2(rect.right() - 6.0, rect.center().y), egui::Align2::RIGHT_CENTER, count.to_string(), egui::TextStyle::Small.resolve(ui.style()), TEXT_DIM());
    state.show_body_unindented(ui, |ui| {
        ui.indent(id.with("body"), |ui| {
            ui.spacing_mut().indent = 10.0;
            bounded(ui, add)
        });
    });
    state.store(ui.ctx());
}

/// Curve color per channel (RGB, red, green, blue).
#[allow(non_snake_case)]
fn CURVE_COLORS() -> [Color32; 4] {
    [
    gray(0xdc),
    Color32::from_rgb(0xe0, 0x62, 0x58),
    Color32::from_rgb(0x6c, 0xc4, 0x64),
    Color32::from_rgb(0x6c, 0x9a, 0xea),
]
}

/// Tone curve (point curve) for channel `channel` (0 = RGB, 1 … 3 =
/// red, green, blue): square field with grid and a subtle histogram behind it.
/// Clicking sets a point on the curve, dragging moves it, double-click or dragging out of
/// the field removes it (end points: double-click resets them). Below is a fixed row
/// with input/output (0 … 255). Returns: changed?
pub fn tone_curve(ui: &mut egui::Ui, curve: &mut develop::ToneCurve, channel: usize, hist: Option<&[Vec<u32>; 3]>) -> bool {
    use develop::curve::{is_identity, Spline};
    let before = curve.clone();
    // as wide as the other controls of the panel (1.7 correction 3: capped at 280 it ended 12 pt short of them), up to
    // 400 in a widened panel
    let size = visible_width(ui).min(400.0).max(120.0);
    // fixed ID: the section header above gets additional controls on a change –
    // an automatic ID would then change and abort the drag
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let resp = ui.interact(rect, egui::Id::unique("lr-tone-curve"), egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect.expand(6.0));
    // the curve's points stay 5 pt inside the field (the end points' circles stood over its edge)
    let area = rect.shrink(5.0);
    let to_screen = |p: [f32; 2]| egui::pos2(area.left() + p[0] * area.width(), area.bottom() - p[1] * area.height());
    let from_screen = |q: egui::Pos2| [((q.x - area.left()) / area.width()).clamp(0.0, 1.0), ((area.bottom() - q.y) / area.height()).clamp(0.0, 1.0)];
    let color = CURVE_COLORS()[channel.min(3)];

    // Background, histogram, grid
    painter.rect_filled(rect, 0.0, PANEL_DARK());
    if let Some(h) = hist {
        let n = h[0].len();
        let bins: Vec<f32> = (0..n)
            .map(|i| if channel == 0 { (h[0][i] + h[1][i] + h[2][i]) as f32 / 3.0 } else { h[channel - 1][i] as f32 })
            .collect();
        let max = bins[1..n - 1].iter().copied().fold(1.0f32, f32::max);
        let fill = if channel == 0 { overlay(18) } else { color.gamma_multiply(0.16) };
        for (i, &v) in bins.iter().enumerate() {
            let hgt = (v / max).min(1.0).sqrt() * rect.height() * 0.85;
            if hgt < 0.5 {
                continue;
            }
            let x0 = rect.left() + rect.width() * i as f32 / n as f32;
            let x1 = rect.left() + rect.width() * (i + 1) as f32 / n as f32;
            painter.rect_filled(egui::Rect::from_min_max(egui::pos2(x0, rect.bottom() - hgt), egui::pos2(x1 + 0.3, rect.bottom())), 0.0, fill);
        }
    }
    let grid = Stroke::new(1.0, gray(0x38));
    for k in 1..4 {
        let t = k as f32 / 4.0;
        painter.vline(rect.left() + t * rect.width(), rect.y_range(), grid);
        painter.hline(rect.x_range(), rect.top() + t * rect.height(), grid);
    }
    painter.line_segment([area.left_bottom(), area.right_top()], Stroke::new(1.0, gray(0x44)));
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0, gray(0x4a)), egui::StrokeKind::Inside);

    // Interaction: pressing selects the nearest point or sets a new one on the curve
    let mut work: Vec<[f32; 2]> = {
        let p = curve.channel(channel);
        if p.is_empty() { vec![[0.0, 0.0], [1.0, 1.0]] } else { p.clone() }
    };
    let drag_id = resp.id.with("punkt");
    let mut drag: Option<usize> = ui.data(|d| d.get_temp(drag_id));
    let pointer = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()));
    let nearest = |work: &[[f32; 2]], q: egui::Pos2| -> Option<usize> {
        work.iter()
            .enumerate()
            .map(|(i, p)| (i, to_screen(*p).distance(q)))
            .filter(|(_, d)| *d <= 9.0)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    };
    let mut changed_pts = false;
    if resp.double_clicked() {
        if let Some(i) = pointer.and_then(|q| nearest(&work, q)) {
            let n = work.len();
            if i == 0 {
                work[0] = [0.0, 0.0];
            } else if i == n - 1 {
                work[n - 1] = [1.0, 1.0];
            } else {
                work.remove(i);
            }
            changed_pts = true;
        }
        drag = None;
    } else if resp.hovered() && ui.input(|i| i.pointer.primary_pressed()) {
        if let Some(q) = pointer {
            drag = nearest(&work, q).or_else(|| {
                let x = from_screen(q)[0];
                let at = work.partition_point(|p| p[0] < x);
                let gap_ok = (at == 0 || x - work[at - 1][0] >= 0.01) && (at == work.len() || work[at][0] - x >= 0.01);
                (gap_ok && at > 0 && at < work.len()).then(|| {
                    let y = Spline::new(&work).map_or(x, |s| s.eval(x));
                    work.insert(at, [x, y]);
                    changed_pts = true;
                    at
                })
            });
        }
    }
    if let Some(i) = drag.filter(|&i| i < work.len()) {
        if ui.input(|inp| inp.pointer.primary_down()) {
            if let Some(q) = ui.input(|inp| inp.pointer.interact_pos()) {
                let n = work.len();
                let outside = !rect.expand(24.0).contains(q);
                if outside && i > 0 && i < n - 1 {
                    // dragged out of the field: remove the point
                    work.remove(i);
                    drag = None;
                } else {
                    let p = from_screen(q);
                    let lo = if i == 0 { 0.0 } else { work[i - 1][0] + 0.01 };
                    let hi = if i == n - 1 { 1.0 } else { work[i + 1][0] - 0.01 };
                    work[i] = [p[0].clamp(lo, hi.max(lo)), p[1]];
                }
                changed_pts = true;
            }
        } else {
            drag = None;
        }
    } else {
        drag = None;
    }
    // store as `usize` (it is read as `usize` above as well) – an `Option<usize>` here
    // would never be found again, the drag would end after the first frame
    ui.data_mut(|d| match drag {
        Some(i) => {
            d.insert_temp(drag_id, i);
        }
        None => {
            d.remove::<usize>(drag_id);
        }
    });
    if changed_pts {
        // Only the two end points on the diagonal = no curve
        if work.len() == 2 && is_identity(&work) {
            work.clear();
        }
        *curve.channel_mut(channel) = work.clone();
        if work.is_empty() {
            work = vec![[0.0, 0.0], [1.0, 1.0]];
        }
    }

    // Other channels with an effect faintly behind, the active channel strong
    let samples = |p: &[[f32; 2]]| -> Vec<egui::Pos2> {
        let sp = Spline::new(p);
        (0..=128).map(|k| {
            let x = k as f32 / 128.0;
            to_screen([x, sp.as_ref().map_or(x, |s| s.eval(x))])
        }).collect()
    };
    for k in 0..4 {
        if k != channel && !is_identity(curve.channel(k)) {
            painter.add(egui::Shape::line(samples(curve.channel(k)), Stroke::new(1.0, CURVE_COLORS()[k].gamma_multiply(0.35))));
        }
    }
    painter.add(egui::Shape::line(samples(&work), Stroke::new(1.6, color)));
    // while a point is dragged: guide lines through it to both axes and its values input → output next to it
    // test aid (own data folder only): GRAINEO_CURVE_GUIDE=<point> shows the guides of that point as while dragging
    let guide_test = engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var("GRAINEO_CURVE_GUIDE").ok()).and_then(|v| v.parse::<usize>().ok());
    if let Some(p) = drag.or(guide_test).and_then(|i| work.get(i)).copied() {
        let at = to_screen(p);
        let guide = Stroke::new(1.0, color.gamma_multiply(0.55));
        painter.extend(egui::Shape::dashed_line(&[egui::pos2(at.x, rect.top()), egui::pos2(at.x, rect.bottom())], guide, 3.0, 3.0));
        painter.extend(egui::Shape::dashed_line(&[egui::pos2(rect.left(), at.y), egui::pos2(rect.right(), at.y)], guide, 3.0, 3.0));
        let text = format!("{:.0} → {:.0}", p[0] * 255.0, p[1] * 255.0);
        let font = egui::FontId::proportional(10.0);
        let g = painter.layout_no_wrap(text, font, TEXT_STRONG());
        // beside the point, kept inside the field (left of it near the right edge, below it near the top)
        let x = if at.x + 8.0 + g.size().x + 4.0 > rect.right() { at.x - 8.0 - g.size().x } else { at.x + 8.0 };
        let y = if at.y - 8.0 - g.size().y < rect.top() { at.y + 8.0 } else { at.y - 8.0 - g.size().y };
        let r = egui::Rect::from_min_size(egui::pos2(x, y), g.size()).expand2(egui::vec2(3.0, 1.0));
        painter.rect_filled(r, 2.0, PANEL_DARK().gamma_multiply(0.9));
        painter.galley(r.min + egui::vec2(3.0, 1.0), g, TEXT_STRONG());
    }
    let hover_pt = if drag.is_none() { pointer.filter(|_| resp.hovered()).and_then(|q| nearest(&work, q)) } else { None };
    for (i, p) in work.iter().enumerate() {
        let active = drag == Some(i) || hover_pt == Some(i);
        let fill = if active { color } else { PANEL_DARK() };
        painter.circle(to_screen(*p), if active { 4.5 } else { 3.5 }, fill, Stroke::new(1.4, color));
    }
    if drag.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    } else if hover_pt.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    } else if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }

    // Fixed value row – nothing below it shifts
    let (text, bright) = if let Some(i) = drag.filter(|&i| i < work.len()) {
        (crate::trf!("Eingabe {a}  ·  Ausgabe {b}", a = format!("{:.0}", work[i][0] * 255.0), b = format!("{:.0}", work[i][1] * 255.0)), true)
    } else if let Some(q) = pointer.filter(|_| resp.hovered()) {
        let x = from_screen(q)[0];
        (crate::trf!("Eingabe {a}  ·  Ausgabe {b}", a = format!("{:.0}", x * 255.0), b = format!("{:.0}", develop::curve::eval(&work, x) * 255.0)), false)
    } else {
        // short enough for the narrowest panel and a floating field; the rest is on the "?" card
        ("Klick: Punkt · Doppelklick: löschen".to_string(), false)
    };
    ui.allocate_ui_with_layout(egui::vec2(size, 16.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.add(egui::Label::new(egui::RichText::new(crate::tr(&text)).small().color(if bright { TEXT() } else { TEXT_DIM() })).truncate());
    });
    *curve != before
}

/// Icons from the free Phosphor Icons set (weight "Light", MIT license, embedded).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Icon {
    /// Phosphor "sidebar-simple" mirrored pair and caret: collapse buttons of the 1.7 panels
    CollapseLeft,
    CollapseRight,
    CollapseDown,
    /// Phosphor "columns" (side panels switch of the top bar)
    SidePanels,
    /// Phosphor "lightbulb" (lights switch of the top bar)
    Lightbulb,
    /// Phosphor "graphics-card" (top bar mark while graineo runs without the graphics card, struck through there)
    GraphicsCard,
    Camera,
    Auto,
    Sun,
    Cloud,
    Shade,
    Bulb,
    Tube,
    Flash,
    Custom,
    Picker,
    Pencil,
    Chevron,
    Film,
    /// Crop: level horizontally/vertically, straighten (ruler)
    ArrowsH,
    ArrowsV,
    Ruler,
    Lock,
    LockOpen,
    Perspective,
    /// Tool rail on the right
    Mask,
    Sparkle,
    /// Darkroom toggle
    CornersOut,
    CopySimple,
    SquaresFour,
    /// rail points of the areas Darkroom (flask) and Print (printer)
    Flask,
    Printer,
    ImageSquare,
    /// Workspace and sensor view
    Info,
    Sliders,
    Grid,
    Image,
    Export,
    Crosshair,
    Aperture,
    Waveform,
    Target,
    Warning,
    Checkerboard,
    Drop,
    CircleHalf,
    ChartLine,
    GridNine,
    Stack,
    XSquare,
    Crop,
    SplitH,
    RotCw,
    RotCcw,
    Star,
    Flag,
    X,
    Before,
    /// Phosphor "clock-counter-clockwise": the fach VERLAUF (history) in the rail
    ClockCounterClockwise,
    ZoomIn,
    ZoomOut,
    FolderOpen,
    Smiley,
    /// Filter bar of the library
    Funnel,
    Video,
    Images,
    SortDown,
    SortUp,
    Minus,
    /// Special rows of the library's left panel
    PlusCircle,
    TrayArrowDown,
    ImageBroken,
    LinkBreak,
    Copy,
    User,
    FolderDashed,
    /// Flag states: pick, none, reject
    Check,
    CheckCircle,
    CircleDashed,
    XCircle,
    /// Zoom: fit the photo
    FrameCorners,
    /// Phosphor "picture-in-picture": the navigator (small frame in the corner of the photo)
    Navigator,
    /// Pin of the histogram at the top of the Edit trays
    PushPin,
    /// Retouch tool of the rail
    Bandaids,
    /// Masks tray: on/off, menu, combination of parts
    Eye,
    EyeSlash,
    DotsThree,
    DotsThreeVertical,
    Plus,
    Intersect,
    /// Masks tray: kinds of new masks
    UserFocus,
    Users,
    CursorClick,
    PaintBrush,
    Gradient,
    Circle,
    SunDim,
    Palette,
    /// Grid and filmstrip: expand / collapse all series
    ArrowsOutLineH,
    ArrowsInLineH,
    /// "Reset all settings" in the footer of the editing trays
    ArrowArcLeft,
    /// its mirror image: redo beside undo
    ArrowArcRight,
    /// Slideshow bar
    CaretLeft,
    Play,
    Pause,
    /// 1.7: the info bar in the photo (more / fewer rows), the open folder (folder, "?")
    CaretDown,
    CaretUp,
    CaretRight,
    Folder,
    Question,
    /// Edit panel: paste settings, grip of a section, detach / put back a section
    Clipboard,
    /// templates of the metadata
    Tag,
    /// Masks: tiles of the scene classes
    Tree,
    Waves,
    Mountains,
    Path,
    RoadHorizon,
    Buildings,
    Car,
    TShirt,
    DotsSixVertical,
    ArrowSquareOut,
    /// Phosphor "arrow-circle-up": move an edit to the current process version (Edit tray header, menus)
    ArrowCircleUp,
    ArrowSquareIn,
    /// Phosphor "push-pin-slash" and "arrow-counter-clockwise": menu entries of the section headers
    PushPinSlash,
    ArrowCounterClockwise,
    /// Phosphor "dots-nine": film grain (the grain loupe's card in the darkroom toolbar)
    DotsNine,
    /// Phosphor "list": the menu button of the web build (top bar)
    List,
    ListNumbers,
    /// Phosphor "pulse": the activity status of the top bar while nothing runs (`activity.rs`)
    Pulse,
    /// Photo menu: into a collection, commands on the file, to the trash
    FolderPlus,
    File,
    Trash,
}

impl Icon {
    /// Glyph in the Phosphor font
    pub fn glyph(self) -> char {
        match self {
            Icon::Camera => '\u{e10e}',
            Icon::Auto => '\u{e6b6}',
            Icon::Sun => '\u{e472}',
            Icon::Cloud => '\u{e1aa}',
            Icon::Shade => '\u{e2c2}',
            Icon::Bulb => '\u{e63c}',
            Icon::Tube => '\u{e638}',
            Icon::Flash => '\u{e2de}',
            Icon::Custom => '\u{e4cc}',
            Icon::Picker => '\u{e568}',
            Icon::Pencil => '\u{e3b4}',
            Icon::Chevron => '\u{e13a}',
            Icon::Film => '\u{e792}',
            Icon::ArrowsH => '\u{eb06}',
            Icon::ArrowsV => '\u{eb04}',
            Icon::Ruler => '\u{e6b8}',
            Icon::Lock => '\u{e308}',
            Icon::LockOpen => '\u{e30a}',
            Icon::Perspective => '\u{ebe6}',
            Icon::Mask => '\u{e602}',
            Icon::Sparkle => '\u{e6a2}',
            Icon::SidePanels => '\u{e546}',
            Icon::CollapseLeft => '\u{ec24}',
            Icon::CollapseRight => '\u{eab6}',
            Icon::CollapseDown => '\u{e136}',
            Icon::Lightbulb => '\u{e2dc}',
            Icon::GraphicsCard => '\u{e612}',
            Icon::CornersOut => '\u{e1d0}',
            Icon::CopySimple => '\u{e1cc}',
            Icon::SquaresFour => '\u{e464}',
            Icon::ImageSquare => '\u{e2cc}',
            Icon::Info => '\u{e2ce}',
            Icon::Sliders => '\u{e434}',
            Icon::Grid => '\u{e296}',
            Icon::Image => '\u{e2ca}',
            Icon::Export => '\u{eaf0}',
            Icon::Crosshair => '\u{e1d6}',
            Icon::Aperture => '\u{e00a}',
            Icon::Waveform => '\u{e802}',
            Icon::Target => '\u{e47c}',
            Icon::Warning => '\u{e4e0}',
            Icon::Smiley => '\u{e436}',
            Icon::Checkerboard => '\u{e8c4}',
            Icon::Drop => '\u{e210}',
            Icon::CircleHalf => '\u{e18c}',
            Icon::ChartLine => '\u{e154}',
            Icon::GridNine => '\u{ec8c}',
            Icon::Stack => '\u{e466}',
            Icon::Flask => '\u{e79e}',
            Icon::Printer => '\u{e3dc}',
            Icon::XSquare => '\u{e4fa}',
            Icon::Crop => '\u{e1d4}',
            Icon::SplitH => '\u{e870}',
            Icon::RotCw => '\u{e036}',
            Icon::RotCcw => '\u{e038}',
            Icon::Star => '\u{e46a}',
            Icon::Flag => '\u{e244}',
            Icon::X => '\u{e4f6}',
            Icon::Before => '\u{e1a0}',
            Icon::ClockCounterClockwise => '\u{e1a0}',
            Icon::ZoomIn => '\u{e310}',
            Icon::ZoomOut => '\u{e30e}',
            Icon::FolderOpen => '\u{e256}',
            Icon::Funnel => '\u{e266}',
            Icon::Video => '\u{e4da}',
            Icon::Images => '\u{e836}',
            Icon::SortDown => '\u{e444}',
            Icon::SortUp => '\u{e446}',
            Icon::Minus => '\u{e32a}',
            Icon::PlusCircle => '\u{e3d6}',
            Icon::TrayArrowDown => '\u{e010}',
            Icon::ImageBroken => '\u{e7a8}',
            Icon::LinkBreak => '\u{e2e4}',
            Icon::Copy => '\u{e1ca}',
            Icon::User => '\u{e4c2}',
            Icon::FolderDashed => '\u{e8f8}',
            Icon::Check => '\u{e182}',
            Icon::CheckCircle => '\u{e184}',
            Icon::CircleDashed => '\u{e602}',
            Icon::XCircle => '\u{e4f8}',
            Icon::FrameCorners => '\u{e626}',
            Icon::Navigator => '\u{e64c}',
            Icon::PushPin => '\u{e3e2}',
            Icon::Bandaids => '\u{e0b2}',
            Icon::Eye => '\u{e220}',
            Icon::EyeSlash => '\u{e224}',
            Icon::DotsThree => '\u{e1fe}',
            Icon::DotsNine => '\u{e1fc}',
            Icon::List => '\u{e2f0}',
            Icon::ListNumbers => '\u{e2f6}',
            Icon::Tree => '\u{e6da}',
            Icon::Waves => '\u{e6de}',
            Icon::Mountains => '\u{e7ae}',
            Icon::Path => '\u{e39c}',
            Icon::RoadHorizon => '\u{e838}',
            Icon::Buildings => '\u{e102}',
            Icon::Car => '\u{e112}',
            Icon::TShirt => '\u{e670}',
            Icon::Pulse => '\u{e000}',
            Icon::FolderPlus => '\u{e258}',
            Icon::File => '\u{e230}',
            Icon::Trash => '\u{e4a6}',
            Icon::DotsThreeVertical => '\u{e208}',
            Icon::Plus => '\u{e3d4}',
            Icon::Intersect => '\u{e2d2}',
            Icon::UserFocus => '\u{e6fc}',
            Icon::Users => '\u{e4d6}',
            Icon::CursorClick => '\u{e7c8}',
            Icon::PaintBrush => '\u{e6f0}',
            Icon::Gradient => '\u{eb42}',
            Icon::Circle => '\u{e18a}',
            Icon::SunDim => '\u{e474}',
            Icon::Palette => '\u{e6c8}',
            Icon::ArrowsOutLineH => '\u{e534}',
            Icon::ArrowsInLineH => '\u{e530}',
            Icon::ArrowArcLeft => '\u{e014}',
            Icon::ArrowArcRight => '\u{e016}',
            Icon::CaretLeft => '\u{e138}',
            Icon::Play => '\u{e3d0}',
            Icon::Pause => '\u{e39e}',
            Icon::CaretDown => '\u{e136}',
            Icon::CaretUp => '\u{e13c}',
            Icon::CaretRight => '\u{e13a}',
            Icon::Folder => '\u{e24a}',
            Icon::Question => '\u{e3e8}',
            Icon::Tag => '\u{e478}',
            Icon::Clipboard => '\u{e198}',
            Icon::DotsSixVertical => '\u{e1fc}',
            Icon::ArrowSquareOut => '\u{e5de}',
            Icon::ArrowCircleUp => '\u{e030}',
            Icon::ArrowSquareIn => '\u{e5dc}',
            Icon::PushPinSlash => '\u{e3e4}',
            Icon::ArrowCounterClockwise => '\u{e038}',
        }
    }
}

/// Symbol of a flag state (tick / circle / cross): `flag` 1 pick (tick in a
/// circle), −1 rejected (cross in a circle), 0 none (dashed circle). `filled`: the active state – a full disc in
/// `color` with the tick or cross cut out dark. `size`: edge of the square the symbol fills (like the other icons).
pub fn paint_flag(painter: &egui::Painter, center: egui::Pos2, size: f32, flag: i8, filled: bool, color: Color32) {
    let r = egui::Rect::from_center_size(center, egui::vec2(size, size));
    match (flag, filled) {
        (1 | -1, true) => {
            painter.circle_filled(center, size * 0.42, color);
            let mark = if flag == 1 { Icon::Check } else { Icon::X };
            paint_icon(painter, egui::Rect::from_center_size(center, egui::vec2(size * 0.62, size * 0.62)), mark, gray(0x16));
        }
        (1, false) => paint_icon(painter, r, Icon::CheckCircle, color),
        (-1, false) => paint_icon(painter, r, Icon::XCircle, color),
        _ => paint_icon(painter, r, Icon::CircleDashed, color),
    }
}

/// Round dark plaque behind a symbol on the image: a disc concentric with the symbol, `radius` of
/// the symbol plus a rim of 3.5 pt – the same for every badge on photos (quick collection, flag).
pub fn image_plaque(painter: &egui::Painter, center: egui::Pos2, radius: f32) {
    painter.circle_filled(center, radius + 3.5, Color32::from_black_alpha(170));
}

/// Space kept free beside a shown scroll bar (bar and gap), see the scroll style in [`apply_theme`].
pub const SCROLL_BAND: f32 = 9.0;

/// Font of the icons (Phosphor Light).
pub fn icon_font(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name("icons".into()))
}

/// Paints `icon` centred in `rect`.
pub fn paint_icon(painter: &egui::Painter, rect: egui::Rect, icon: Icon, color: Color32) {
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, icon.glyph(), icon_font(rect.height().max(10.0)), color);
}

/// `icon` laid out at glyph `size`, with the box of its visible ink relative to the galley's top left. A Phosphor
/// glyph sits centred in a square advance, so its ink starts well right of the galley's edge (the caret ▸ about a
/// third of the size); the ink box comes from the rasterised glyph itself, so it holds for every glyph and size.
fn icon_ink(painter: &egui::Painter, icon: Icon, size: f32) -> (std::sync::Arc<egui::Galley>, egui::Rect) {
    let galley = painter.layout_no_wrap(icon.glyph().to_string(), icon_font(size), Color32::WHITE);
    let mut ink = egui::Rect::NOTHING;
    for row in &galley.rows {
        for g in &row.row.glyphs {
            if !g.uv_rect.is_nothing() {
                ink = ink.union(egui::Rect::from_min_size(row.pos + g.pos.to_vec2() + g.uv_rect.offset, g.uv_rect.size));
            }
        }
    }
    if !ink.is_positive() {
        ink = egui::Rect::from_min_size(egui::Pos2::ZERO, galley.size());
    }
    (galley, ink)
}

/// Paints `icon` at glyph `size` so that its visible ink starts exactly at `left` (not its glyph box), vertically
/// centred on `center_y` as [`paint_icon`] does. Returns the ink box.
pub fn paint_icon_flush_left(painter: &egui::Painter, left: f32, center_y: f32, size: f32, icon: Icon, color: Color32) -> egui::Rect {
    let (galley, ink) = icon_ink(painter, icon, size);
    let pos = egui::pos2(left - ink.left(), center_y - galley.size().y / 2.0);
    // laid out once in a neutral colour (shared by every caller): painted in `color`
    painter.galley_with_override_text_color(pos, galley, color);
    ink.translate(pos.to_vec2())
}

/// Glyph size of the caret of a fold row ([`paint_fold_caret`]).
pub const FOLD_CARET_SIZE: f32 = 10.0;
/// Room between the right end of the closed caret ▸ and the title of a fold row. Before the carets were drawn flush
/// (1.8.0-test.9) the title stood this far after the visible ▸; the gap is kept, the title moved left with the caret.
pub const FOLD_CARET_GAP: f32 = 8.0;

/// Where the title of a fold row starts whose caret ([`paint_fold_caret`], glyph `size`) begins at `left`: after
/// the closed caret ▸ and [`FOLD_CARET_GAP`], the same for open and closed (the title never moves).
pub fn fold_title_x(painter: &egui::Painter, left: f32, size: f32) -> f32 {
    left + icon_ink(painter, Icon::CaretRight, size).1.width() + FOLD_CARET_GAP
}

/// The caret ▸/▾ of a fold row (collapsible subheading, group head, "Feineinstellung"): its visible left edge stands
/// exactly at `left`, the line where the names of the controls around it begin. Returns the x of the title
/// ([`fold_title_x`]).
pub fn paint_fold_caret(painter: &egui::Painter, left: f32, center_y: f32, size: f32, open: bool, color: Color32) -> f32 {
    paint_icon_flush_left(painter, left, center_y, size, if open { Icon::CaretDown } else { Icon::CaretRight }, color);
    fold_title_x(painter, left, size)
}

/// A combo box with the Phosphor caret ([`combo_icon`]) instead of egui's triangle (1.7: same symbols everywhere).
pub fn combo<'a>(id_salt: impl std::hash::Hash + std::fmt::Debug) -> egui::ComboBox<'a> {
    egui::ComboBox::from_id_salt(id_salt).icon(combo_icon)
}

/// A short side text at the right inside a closed combo box, left of the caret ("JPEG 92" in the template field);
/// `resp` is the combo's response, `selected` the text it shows. Left out when it would run into that text.
pub fn combo_note(ui: &egui::Ui, resp: &egui::Response, selected: &str, note: &str) {
    if note.is_empty() {
        return;
    }
    let font = egui::TextStyle::Small.resolve(ui.style());
    let painter = ui.painter();
    let note_w = painter.layout_no_wrap(note.to_string(), font.clone(), TEXT_DIM()).size().x;
    let text_w = painter.layout_no_wrap(selected.to_string(), egui::TextStyle::Button.resolve(ui.style()), TEXT()).size().x;
    let room = resp.rect.width() - 8.0 - 24.0;
    if text_w + note_w + 10.0 <= room {
        painter.text(egui::pos2(resp.rect.right() - 24.0, resp.rect.center().y), egui::Align2::RIGHT_CENTER, note, font, TEXT_DIM());
    }
}

/// The caret of a combo box: Phosphor caret down (up while open), dimmed text colour, strong when hovered.
pub fn combo_icon(ui: &egui::Ui, rect: egui::Rect, visuals: &egui::style::WidgetVisuals, open: bool) {
    let colour = if visuals.fg_stroke.color == ui.visuals().widgets.hovered.fg_stroke.color || open { TEXT_STRONG() } else { TEXT_DIM() };
    let r = egui::Rect::from_center_size(rect.center(), egui::vec2(11.0, 11.0));
    paint_icon(ui.painter(), r, if open { Icon::CaretUp } else { Icon::CaretDown }, colour);
}

/// Grid of icon buttons with capital labels below (e.g. white balance presets).
/// Fixed column count so nothing jumps. Returns: clicked entry.
pub fn icon_grid(ui: &mut egui::Ui, id: &str, items: &[(Icon, &str, &str)], selected: Option<usize>, cols: usize) -> Option<usize> {
    let w = ui.available_width();
    let gap = 4.0;
    let cell_w = (w - gap * (cols as f32 - 1.0)) / cols as f32;
    let cell_h = 38.0;
    let rows = items.len().div_ceil(cols);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, rows as f32 * cell_h + (rows as f32 - 1.0) * gap), egui::Sense::hover());
    let mut clicked = None;
    for (i, (icon, label, tip)) in items.iter().enumerate() {
        let (r, c) = (i / cols, i % cols);
        let cell = egui::Rect::from_min_size(rect.min + egui::vec2(c as f32 * (cell_w + gap), r as f32 * (cell_h + gap)), egui::vec2(cell_w, cell_h));
        let resp = ui.interact(cell, ui.scope_id().with((id, i)), egui::Sense::click());
        let on = selected == Some(i);
        let painter = ui.painter();
        let (fill, stroke) = if on {
            (gray(0x2c), gray(0x8a))
        } else if resp.hovered() {
            (gray(0x22), gray(0x44))
        } else {
            (Color32::TRANSPARENT, gray(0x2c))
        };
        painter.rect_filled(cell, 0.0, fill);
        painter.rect_stroke(cell, 0.0, Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
        let color = if on { TEXT_STRONG() } else if resp.hovered() { gray(0xe0) } else { gray(0x9a) };
        paint_icon(painter, egui::Rect::from_center_size(cell.center_top() + egui::vec2(0.0, 14.0), egui::vec2(17.0, 17.0)), *icon, color);
        // the label keeps a margin inside its tile: closer letters, then a smaller size where the tile is narrow
        // ("PERSPEKTIVE" filled the tile edge to edge)
        let room = cell_w - 8.0;
        let mut g = caps_spaced(painter, label, egui::FontId::proportional(10.0), color, 0.6);
        for (size, spacing) in [(10.0, 0.0), (9.0, 0.0)] {
            if g.size().x <= room {
                break;
            }
            g = caps_spaced(painter, label, egui::FontId::proportional(size), color, spacing);
        }
        painter.with_clip_rect(cell.shrink(2.0)).galley(egui::pos2(cell.center().x - g.size().x / 2.0, cell.bottom() - 4.0 - g.size().y), g, color);
        if resp.clicked() {
            clicked = Some(i);
        }
        if !tip.is_empty() {
            hover_tip(ui, &resp, tip);
        }
    }
    clicked
}

/// Row of round color dots (e.g. black & white filters); the selected one gets a ring.
/// Returns: clicked entry.
pub fn color_chips(ui: &mut egui::Ui, id: &str, items: &[(Color32, &str)], selected: Option<usize>) -> Option<usize> {
    let d = 16.0;
    let gap = 10.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), d + 8.0), egui::Sense::hover());
    let mut clicked = None;
    for (i, (color, tip)) in items.iter().enumerate() {
        let c = egui::pos2(rect.left() + 4.0 + d / 2.0 + i as f32 * (d + gap), rect.center().y);
        let resp = ui.interact(egui::Rect::from_center_size(c, egui::vec2(d + 6.0, d + 6.0)), ui.scope_id().with((id, i)), egui::Sense::click());
        let painter = ui.painter();
        if selected == Some(i) {
            painter.circle_stroke(c, d / 2.0 + 3.0, Stroke::new(1.5, gray(0xe8)));
        } else if resp.hovered() {
            painter.circle_stroke(c, d / 2.0 + 3.0, Stroke::new(1.0, gray(0x60)));
        }
        painter.circle_filled(c, d / 2.0, *color);
        painter.circle_stroke(c, d / 2.0, Stroke::new(1.0, Color32::from_black_alpha(90)));
        if resp.clicked() {
            clicked = Some(i);
        }
        hover_tip(ui, &resp, tip);
    }
    clicked
}

/// "Edited" badge (pencil on a dark field) at the lower right corner `corner`; with `film` also a filmstrip icon to its left.
pub fn edit_badge_film(painter: &egui::Painter, corner: egui::Pos2, film: bool) {
    let r = egui::Rect::from_min_max(corner - egui::vec2(17.0, 17.0), corner - egui::vec2(3.0, 3.0));
    // on a fixed dark plaque the symbol stays light in every theme (gray() turned dark in Light)
    painter.rect_filled(r, 0.0, Color32::from_black_alpha(170));
    paint_icon(painter, r.shrink(1.5), Icon::Pencil, Color32::from_gray(0xe8));
    if film {
        let f = r.translate(egui::vec2(-16.0, 0.0));
        painter.rect_filled(f, 0.0, Color32::from_black_alpha(170));
        paint_icon(painter, f.shrink(1.5), Icon::Film, Color32::from_gray(0xe8));
    }
}

/// Area of the quick collection badge at the top right of a photo (`image`): a dark translucent plaque like
/// the edit badges at the bottom right, so the dot stays readable on a bright sky as on a dark ground.
pub fn quick_badge_rect(image: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_max(egui::pos2(image.right() - 17.0, image.top() + 3.0), egui::pos2(image.right() - 3.0, image.top() + 17.0))
}

/// Quick collection badge: in the collection a white filled dot; `offer` (hover, not in it) an empty ring for adding.
pub fn quick_badge(painter: &egui::Painter, image: egui::Rect, inside: bool, hovered: bool) {
    let r = quick_badge_rect(image);
    let c = r.center();
    image_plaque(painter, c, 4.5);
    if inside {
        painter.circle_filled(c, 4.0, if hovered { TEXT_STRONG() } else { gray(0xe8) });
    } else {
        painter.circle_stroke(c, 4.0, egui::Stroke::new(1.2, if hovered { TEXT_STRONG() } else { gray(0xb0) }));
    }
}

/// What a click on [`orientation_toggle`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrientationClick {
    None,
    /// The other segment was clicked (`landscape` changed)
    Changed,
    /// The segment that is already active was clicked
    Active,
}

/// Two small icon buttons landscape/portrait (lying and standing rectangle).
pub fn orientation_toggle(ui: &mut egui::Ui, landscape: &mut bool) -> OrientationClick {
    let (h, w) = (CONTROL_H, 24.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(2.0 * w, h), egui::Sense::hover());
    let painter = ui.painter().clone();
    seg_frame(&painter, rect);
    let mut click = OrientationClick::None;
    for (i, (value, tip)) in [(true, "Querformat (X)"), (false, "Hochformat (X)")].into_iter().enumerate() {
        let seg = egui::Rect::from_min_size(rect.min + egui::vec2(i as f32 * w, 0.0), egui::vec2(w, h));
        let resp = ui.interact(seg, ui.scope_id().with(("lr-orientation", i)), egui::Sense::click());
        let active = *landscape == value;
        seg_ground(&painter, seg, active, resp.hovered(), SEG_ACTIVE());
        let color = if active { TEXT_STRONG() } else if resp.hovered() { TEXT() } else { TEXT_DIM() };
        let size = if value { egui::vec2(13.0, 9.0) } else { egui::vec2(9.0, 13.0) };
        painter.rect_stroke(egui::Rect::from_center_size(seg.center(), size), 0.0, Stroke::new(1.2, color), egui::StrokeKind::Middle);
        if resp.clicked() {
            if active {
                click = OrientationClick::Active;
            } else {
                *landscape = value;
                click = OrientationClick::Changed;
            }
        }
        hover_tip(ui, &resp, tip);
    }
    click
}



/// Result of [`thumb_grid_fav`].
#[derive(Default)]
pub struct ThumbGridResponse {
    pub clicked: Option<usize>,
    pub hovered: Option<usize>,
    /// Star clicked (toggle favourite)
    pub star: Option<usize>,
    pub visible: Vec<usize>,
    pub hide: Option<usize>,
    /// image area of each visible tile (for marks drawn on top, e.g. the number in the look comparison)
    pub rects: Vec<(usize, egui::Rect)>,
    /// whole tile (image and name) of each visible tile: anchor for tooltips, so they sit below the name
    pub cells: Vec<(usize, egui::Rect)>,
}

/// Like [`thumb_grid`], with a star at the top right of each preview: filled for favourites, otherwise
/// only visible on hover.
pub fn thumb_grid_fav(ui: &mut egui::Ui, id: &str, items: &[(Option<egui::TextureHandle>, &str)], selected: Option<usize>, cols: usize, stars: &[bool]) -> ThumbGridResponse {
    thumb_grid_fav_menu(ui, id, items, selected, cols, stars, false)
}

pub fn thumb_grid_fav_menu(ui: &mut egui::Ui, id: &str, items: &[(Option<egui::TextureHandle>, &str)], selected: Option<usize>, cols: usize, stars: &[bool], hide: bool) -> ThumbGridResponse {
    thumb_grid_fav_available(ui,id,items,selected,cols,stars,hide,&[])
}

/// Offline profiles stay visible but trigger neither selection nor a preview job.
pub fn thumb_grid_fav_available(ui: &mut egui::Ui, id: &str, items: &[(Option<egui::TextureHandle>, &str)], selected: Option<usize>, cols: usize, stars: &[bool], hide: bool, available:&[bool]) -> ThumbGridResponse {
    let tiles: Vec<Tile> = items
        .iter()
        .enumerate()
        .map(|(i, (tex, name))| Tile {
            tex: tex.clone(),
            name,
            sub: "",
            star: Some(stars.get(i).copied().unwrap_or(false)),
            available: available.get(i).copied().unwrap_or(true),
        })
        .collect();
    tile_grid(ui, id, &tiles, selected, cols, hide)
}

/// One tile of [`tile_grid`].
pub struct Tile<'a> {
    pub tex: Option<egui::TextureHandle>,
    pub name: &'a str,
    /// dimmed second line (film, pack, "CUSTOM"); empty: none
    pub sub: &'a str,
    /// favourite star: `None` = the tile has none
    pub star: Option<bool>,
    pub available: bool,
}

/// Tile grid of "Film & Look" (camera looks, Sigma modes, film looks, packs): an image field in the shape of the photo,
/// below it the name (up to two rows) and an optional dimmed second line. No card, no padding;
/// a frame only for the selection (bright) and on hover. The text height follows the content of
/// the whole grid (one row when all names fit into one), so all tiles of a grid have the same size
/// and the height stays the same from frame to frame.
pub fn tile_grid(ui: &mut egui::Ui, id: &str, tiles: &[Tile], selected: Option<usize>, cols: usize, hide: bool) -> ThumbGridResponse {
    const NAME_SIZE: f32 = 10.0;
    const SUB_SIZE: f32 = 9.5;
    const NAME_TOP: f32 = 5.0;
    let w = ui.available_width();
    let gap = 6.0;
    let cols = cols.max(1);
    let cell_w = ((w - gap * (cols as f32 - 1.0)) / cols as f32).floor();
    // image field in the shape of the photo (portrait photos get portrait tiles, no black bars); all tiles show the same photo
    let shape = tiles.iter().find_map(|t| t.tex.as_ref()).map(|t| t.size_vec2()).filter(|s| s.x > 0.0).map_or(2.0 / 3.0, |s| (s.y / s.x).clamp(0.5, 1.5));
    let img_h = (cell_w * shape).round();
    let name_job = |text: &str, color: Color32| {
        let mut job = egui::text::LayoutJob::simple(text.to_string(), egui::FontId::proportional(NAME_SIZE), color, cell_w);
        job.wrap.max_rows = 2;
        job
    };
    let row_h = |size: f32| ui.painter().layout_no_wrap("Ag".into(), egui::FontId::proportional(size), TEXT_STRONG()).size().y;
    let name_rows = tiles.iter().map(|t| ui.painter().layout_job(name_job(t.name, TEXT())).rows.len()).max().unwrap_or(1).clamp(1, 2);
    let with_sub = tiles.iter().any(|t| !t.sub.is_empty());
    let sub_h = row_h(SUB_SIZE);
    let text_h = NAME_TOP + name_rows as f32 * row_h(NAME_SIZE) + if with_sub { 1.0 + sub_h } else { 0.0 };
    let cell_h = img_h + text_h.ceil();
    // rows a little further apart than the columns, so the text belongs to the image above it
    let row_gap = gap + 4.0;
    let rows = tiles.len().div_ceil(cols);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, rows as f32 * cell_h + (rows.max(1) as f32 - 1.0) * row_gap), egui::Sense::hover());
    let mut out = ThumbGridResponse::default();
    for (i, t) in tiles.iter().enumerate() {
        let available = t.available;
        let (r, c) = (i / cols, i % cols);
        let cell = egui::Rect::from_min_size(rect.min + egui::vec2(c as f32 * (cell_w + gap), r as f32 * (cell_h + row_gap)), egui::vec2(cell_w, cell_h));
        if !ui.is_rect_visible(cell) {
            continue;
        }
        out.visible.push(i);
        let img = egui::Rect::from_min_size(cell.min, egui::vec2(cell_w, img_h));
        out.rects.push((i, img));
        out.cells.push((i, cell));
        let star_rect = egui::Rect::from_center_size(img.right_top() + egui::vec2(-10.0, 10.0), egui::vec2(16.0, 16.0));
        let star = t.star.map(|_| ui.interact(star_rect, ui.scope_id().with((id, i, "stern")), egui::Sense::click()));
        let resp = ui.interact(cell, ui.scope_id().with((id, i)), egui::Sense::click());
        if hide {
            resp.context_menu(|ui| {
                if ui.button(crate::tr("Ausblenden")).clicked() { out.hide = Some(i); ui.close(); }
            });
        }
        let on = selected == Some(i);
        let star_hovered = star.as_ref().is_some_and(|s| s.hovered());
        let painter = ui.painter();
        painter.rect_filled(img, 0.0, PANEL_DARK());
        if let Some(tex) = &t.tex {
            let s = tex.size_vec2();
            let k = (img.width() / s.x).min(img.height() / s.y);
            painter.image(tex.id(), egui::Rect::from_center_size(img.center(), s * k), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), if available { Color32::WHITE } else { Color32::from_gray(80) });
        } else {
            painter.text(img.center(), egui::Align2::CENTER_CENTER, if available { "…" } else { crate::tr("Nicht verfügbar") }, egui::FontId::proportional(if available { 12.0 } else { 8.5 }), TEXT_DIM());
        }
        let hot = resp.hovered() || star_hovered || test_hover(id, i);
        if on {
            painter.rect_stroke(img, 0.0, Stroke::new(2.0, gray(0xf0)), egui::StrokeKind::Inside);
        } else if hot {
            painter.rect_stroke(img, 0.0, Stroke::new(1.0, gray(0x80)), egui::StrokeKind::Inside);
        }
        if let Some(fav) = t.star.filter(|&f| f || hot) {
            // favourite star on the photo: a small dark plaque with a light outline star (gold and filled when set);
            // fixed colours, because it lies on the photo (gray() turns dark in the light theme)
            let c = star_rect.center();
            painter.circle_filled(c, 7.5, Color32::from_black_alpha(if star_hovered { 200 } else { 140 }));
            if fav {
                paint_star_filled(painter, c, 5.2, Color32::from_rgb(0xf0, 0xc8, 0x50));
            } else {
                let col = Color32::from_gray(if star_hovered { 0xff } else { 0xd0 });
                paint_icon(painter, egui::Rect::from_center_size(c - egui::vec2(0.0, 0.5), egui::vec2(11.0, 11.0)), Icon::Star, col);
            }
        }
        if let Some(s) = &star {
            let fav = t.star == Some(true);
            hover_tip(ui, s, crate::tr(if fav { "Aus den Favoriten entfernen" } else { "Zu den Favoriten" }));
        }
        let color = if !available { gray(0x7a) } else if on { TEXT_STRONG() } else if hot { gray(0xe8) } else { gray(0xb4) };
        let g = painter.layout_job(name_job(t.name, color));
        let name_h = g.size().y;
        painter.galley(egui::pos2(cell.left(), img.bottom() + NAME_TOP), g, color);
        if !t.sub.is_empty() {
            // directly below the name (a one-row name leaves the free row at the bottom of the tile)
            let sub_color = if available { gray(0x80) } else { gray(0x5a) };
            let mut job = egui::text::LayoutJob::simple(t.sub.to_string(), egui::FontId::proportional(SUB_SIZE), sub_color, cell_w);
            job.wrap.max_rows = 1;
            let g = painter.layout_job(job);
            painter.galley(egui::pos2(cell.left(), img.bottom() + NAME_TOP + name_h + 1.0), g, sub_color);
        }
        if star.as_ref().is_some_and(|s| s.clicked()) {
            out.star = Some(i);
        } else if available && resp.clicked() {
            out.clicked = Some(i);
        }
        if hot && available {
            out.hovered = Some(i);
        }
    }
    out
}

/// One rating star of `size` points (info panel, import, cards): set = filled [`STAR_ON`], empty = outline
/// [`STAR_OFF`], under the pointer the outline in [`STAR_HOVER`] (a set star stays filled).
pub fn paint_rating_star(painter: &egui::Painter, c: egui::Pos2, size: f32, on: bool, hovered: bool) {
    if on {
        paint_star_filled(painter, c, size * 0.5, STAR_ON());
    } else {
        paint_icon(painter, egui::Rect::from_center_size(c, egui::vec2(size, size)), Icon::Star, if hovered { STAR_HOVER() } else { STAR_OFF() });
    }
}

/// Filled five-pointed star (`r` = outer radius) as one triangle fan, so no seams appear between its parts.
pub fn paint_star_filled(painter: &egui::Painter, c: egui::Pos2, r: f32, color: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(c, color);
    for k in 0..10 {
        let a = -std::f32::consts::FRAC_PI_2 + k as f32 * std::f32::consts::PI / 5.0;
        let rr = if k % 2 == 0 { r } else { r * 0.42 };
        mesh.colored_vertex(c + egui::vec2(a.cos(), a.sin()) * rr, color);
    }
    for k in 0..10u32 {
        mesh.add_triangle(0, 1 + k, 1 + (k + 1) % 10);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// Test hook `GRAINEO_TILE_HOVER="<grid id prefix>:<index>"` (only with `GRAINEO_DATA_DIR`): the tile is drawn as hovered
/// in every grid whose id starts with the prefix,
/// for screenshots of the hover state without mouse control (e.g. `film-looks:0`; the grid ids are the `id` of
/// [`tile_grid`]).
fn test_hover(id: &str, i: usize) -> bool {
    static SPEC: std::sync::OnceLock<Option<(String, usize)>> = std::sync::OnceLock::new();
    SPEC.get_or_init(|| {
        engine::env::var_os("GRAINEO_DATA_DIR")?;
        let v = engine::env::var("GRAINEO_TILE_HOVER").ok()?;
        let (g, n) = v.rsplit_once(':')?;
        Some((g.to_string(), n.trim().parse().ok()?))
    })
    .as_ref()
    .is_some_and(|(g, n)| id.starts_with(g.as_str()) && *n == i)
}

/// Toggle button with icon and short label (toolbars): clearly filled when active.
/// Fixed width so nothing jumps. Returns: clicked.
pub fn icon_toggle(ui: &mut egui::Ui, icon: Icon, label: &str, on: bool, width: f32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 24.0), egui::Sense::click());
    let painter = ui.painter();
    let enabled = ui.is_enabled();
    let (fill, fg) = if on {
        (gray(0x38), TEXT_STRONG())
    } else if resp.hovered() && enabled {
        (gray(0x2a), gray(0xe0))
    } else {
        (gray(0x1e), if enabled { TEXT() } else { DIMMED() })
    };
    painter.rect_filled(rect, 0.0, fill);
    // the brighter fill already shows "on" clearly; only focus gets a frame
    if resp.has_focus() {
        painter.rect_stroke(rect, 0.0, egui::Stroke::new(1.5, ACCENT()), egui::StrokeKind::Inside);
    }
    let ir = egui::Rect::from_center_size(egui::pos2(rect.left() + 13.0, rect.center().y), egui::vec2(15.0, 15.0));
    paint_icon(painter, ir, icon, fg);
    let clip = painter.with_clip_rect(rect.shrink(2.0));
    clip.text(egui::pos2(rect.left() + 25.0, rect.center().y), egui::Align2::LEFT_CENTER, crate::tr(label), egui::FontId::proportional(10.5), fg);
    resp.clicked() && enabled
}

/// Icon button without label (toolbar), 26 × 24, filled when active. The hint names
/// the keyboard shortcut from the central table (`shortcuts`), so it is learned while using it.
pub fn icon_button(ui: &mut egui::Ui, icon: Icon, on: bool) -> bool {
    let (tip, shortcut) = match icon {
        Icon::Info => ("Informationen", ""),
        Icon::Sliders => ("Bearbeiten", "tab_edit"),
        Icon::Flag | Icon::CheckCircle => ("Als Auswahl markieren", "pick"),
        Icon::X => ("Als abgelehnt markieren", "reject"),
        Icon::RotCw => ("Nach rechts drehen", "rotate_right"),
        Icon::RotCcw => ("Nach links drehen", "rotate_left"),
        Icon::Aperture => ("Sensor-Ansicht", ""),
        Icon::Sun => ("HDR-Anzeige", ""),
        Icon::Warning => ("Clipping-Warnung", "clipping"),
        Icon::Smiley => ("Gesichter anzeigen", ""),
        Icon::Crop => ("Freistellen und Ausrichten", "crop"),
        Icon::ZoomIn => ("Vergrößern", ""),
        Icon::ZoomOut => ("Verkleinern", ""),
        Icon::Image => ("Nachher", ""),
        Icon::SplitH => ("Standardentwicklung | Aktuell", "compare"),
        Icon::Before => ("Standardentwicklung", "before"),
        Icon::Camera => ("Kamera-JPEG", "camera_jpeg"),
        _ => ("", ""),
    };
    let tip = with_shortcut(tip, shortcut);
    icon_button_hint(ui, icon, on, &tip)
}

/// Id of the "more" cell of the bar below the photo (only one bar is drawn at a time).
pub fn more_button_id() -> egui::Id {
    egui::Id::new("toolbar-more")
}

/// Is the menu of the "more" cell open?
pub fn more_menu_open(ctx: &egui::Context) -> bool {
    egui::Popup::is_id_open(ctx, more_button_id().with("popup"))
}

/// The "more" cell of a tool bar (groups that did not fit): the three-dots symbol in a bar cell, with a hint.
/// Returns the response so the caller can attach its popup menu.
pub fn more_button(ui: &mut egui::Ui) -> egui::Response {
    // a fixed id: the open state of its menu must not depend on what was drawn before it (issue #50)
    let (rect, _) = ui.allocate_exact_size(egui::vec2(BAR_CELL, BAR_H), egui::Sense::hover());
    let resp = ui.interact(rect, more_button_id(), egui::Sense::click());
    if resp.hovered() || resp.is_pointer_button_down_on() || more_menu_open(ui.ctx()) {
        ui.painter().rect_filled(rect, 5.0, HOVER_FILL());
    }
    paint_icon(ui.painter(), egui::Rect::from_center_size(rect.center(), egui::vec2(16.0, 16.0)), Icon::DotsThree, TEXT());
    hover_tip(ui, &resp, crate::tr("Weitere Werkzeuge"));
    resp
}

/// Hint text (translated) with the keyboard shortcut from the central table in brackets, e.g. "Als Auswahl markieren (P)".
pub fn with_shortcut(tip: &str, shortcut: &str) -> String {
    let k = if shortcut.is_empty() { String::new() } else { crate::shortcuts::display(shortcut) };
    match (tip.is_empty(), k.is_empty()) {
        (true, _) => String::new(),
        (false, true) => crate::tr(tip).to_string(),
        (false, false) => format!("{} ({k})", crate::tr(tip)),
    }
}

/// Like [`icon_button`] with its own hint text (appears after a short hover delay).
pub fn icon_button_hint(ui: &mut egui::Ui, icon: Icon, on: bool, tip: &str) -> bool {
    icon_button_sized(ui, icon, on, tip, egui::vec2(26.0, 24.0), 16.0)
}

/// [`icon_button_hint`] with its own size of the field and of the symbol (head rows with small controls).
pub fn icon_button_sized(ui: &mut egui::Ui, icon: Icon, on: bool, tip: &str, size: egui::Vec2, icon_px: f32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let enabled = ui.is_enabled();
    let painter = ui.painter();
    let (fill, fg) = if on {
        (gray(0x38), TEXT_STRONG())
    } else if resp.hovered() && enabled {
        (gray(0x2a), gray(0xe8))
    } else {
        (Color32::TRANSPARENT, if enabled { TEXT() } else { DIMMED() })
    };
    painter.rect_filled(rect, 0.0, fill);
    if on || resp.has_focus() {
        painter.rect_stroke(rect, 0.0, egui::Stroke::new(if resp.has_focus() { 1.5 } else { 1.0 }, ACCENT()), egui::StrokeKind::Inside);
    }
    paint_icon(painter, egui::Rect::from_center_size(rect.center(), egui::vec2(icon_px, icon_px)), icon, fg);
    if !tip.is_empty() && enabled {
        hover_tip(ui, &resp, tip);
    }
    resp.clicked() && enabled
}

/// Gap between elements of a row (1.7 polish): at least the least gap between a text and a control that
/// `GRAINEO_UI_OVERLAP=tight` checks (ui_overlap.rs `GAP_TEXT`), so nothing glues to its neighbour.
pub const ITEM_GAP: f32 = 8.0;

/// Height of the fields in the filter bar (search field, groups, selection): one shared grid.
pub const BAR_H: f32 = 28.0;

/// Content of a cell in [`cell_group`].
#[derive(Clone, Copy)]
pub enum Cell<'a> {
    Symbol(Icon, Color32),
    Text(&'a str, f32, Color32),
    /// Flag state ([`paint_flag`]: 1 pick, 0 none, −1 rejected); filled when the cell is active
    Flag(i8),
    /// Color swatch (active: white ring instead of a fill)
    Color(Color32),
    /// A rating star ([`paint_rating_star`]: filled when set); drawn like the stars of grid and Info (same shape and colour)
    Star(bool),
}

/// Group of equally wide cells in a frame like the search field (height [`BAR_H`]). Active cells
/// are filled inside, with a gap to the frame, so fill and frame never overlap.
/// Each cell shows its hint after a short hover delay. Returns: clicked cell.
pub fn cell_group(ui: &mut egui::Ui, salt: &str, cells: &[(Cell, bool, &str)], cell_w: f32) -> Option<usize> {
    cell_group_rect(ui, salt, cells, cell_w).0
}

/// [`cell_group`] with a width per cell.
pub fn cell_group_w(ui: &mut egui::Ui, salt: &str, cells: &[(Cell, bool, &str)], widths: &[f32]) -> Option<usize> {
    let h = BAR_H;
    let total: f32 = widths.iter().sum();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(total, h), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, GROUP_FILL());
    let mut click = None;
    let mut x = 0.0;
    for (i, (cell, active, tip)) in cells.iter().enumerate() {
        let r = egui::Rect::from_min_size(rect.min + egui::vec2(x, 0.0), egui::vec2(widths[i], h));
        x += widths[i];
        let resp = ui.interact(r, ui.id().with((salt, i)), egui::Sense::click());
        let fill = if *active { ACTIVE_FILL() } else if resp.hovered() { gray(0x2e) } else { GROUP_FILL() };
        let inner = r.shrink(2.0);
        ui.painter().rect_filled(inner, 0.0, fill);
        match cell {
            Cell::Symbol(icon, color) => paint_icon(ui.painter(), egui::Rect::from_center_size(r.center(), egui::vec2(14.0, 14.0)), *icon, *color),
            Cell::Text(t, size, color) => {
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, *t, egui::FontId::proportional(*size), *color);
            }
            _ => {}
        }
        hover_tip(ui, &resp, crate::tr(tip));
        if resp.clicked() {
            click = Some(i);
        }
    }
    click
}

/// Like [`cell_group`], additionally returns the frame (for marks on the group).
pub fn cell_group_rect(ui: &mut egui::Ui, salt: &str, cells: &[(Cell, bool, &str)], cell_w: f32) -> (Option<usize>, egui::Rect) {
    cell_group_sized(ui, salt, cells, cell_w, BAR_H)
}

/// Like [`cell_group_rect`] with its own height (compact rows such as the filmstrip header).
pub fn cell_group_sized(ui: &mut egui::Ui, salt: &str, cells: &[(Cell, bool, &str)], cell_w: f32, h: f32) -> (Option<usize>, egui::Rect) {
    cell_group_enabled(ui, salt, cells, &[], cell_w, h)
}

/// Colour of a cell that cannot act in the current state.
#[allow(non_snake_case)]
#[inline]
pub fn CELL_DISABLED() -> Color32 {
    gray(0x55)
}

/// Like [`cell_group_sized`]; `enabled[i] == false` greys cell `i` (no hover, no click; its tooltip, which should say
/// why, still shows). Cells beyond `enabled` are enabled.
pub fn cell_group_enabled(ui: &mut egui::Ui, salt: &str, cells: &[(Cell, bool, &str)], enabled: &[bool], cell_w: f32, h: f32) -> (Option<usize>, egui::Rect) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(cell_w * cells.len() as f32, h), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, GROUP_FILL());
    let mut click = None;
    for (i, (cell, active, tip)) in cells.iter().enumerate() {
        let on = enabled.get(i).copied().unwrap_or(true);
        let r = egui::Rect::from_min_size(rect.min + egui::vec2(cell_w * i as f32, 0.0), egui::vec2(cell_w, h));
        let resp = ui.interact(r, ui.id().with((salt, i)), if on { egui::Sense::click() } else { egui::Sense::hover() });
        let inner = r;
        let is_color_cell = matches!(cell, Cell::Color(_));
        let active = &(*active && on);
        let fill = if *active && !is_color_cell {
            ACTIVE_FILL()
        } else if on && resp.hovered() {
            gray(0x2e)
        } else {
            Color32::TRANSPARENT
        };
        let painter = ui.painter();
        painter.rect_filled(inner, 0.0, fill);
        if *active && !is_color_cell {
            painter.rect_filled(egui::Rect::from_min_max(egui::pos2(inner.left(), inner.bottom() - 2.0), inner.max), 0.0, ACTIVE_MARK());
        }
        match cell {
            Cell::Symbol(icon, c) => paint_icon(painter, egui::Rect::from_center_size(r.center(), egui::vec2(16.0, 16.0)), *icon, if !on { CELL_DISABLED() } else if *active { TEXT_STRONG() } else { *c }),
            Cell::Flag(f) => paint_flag(painter, r.center(), 17.0, *f, *active, if *active { TEXT_STRONG() } else if resp.hovered() { gray(0xe0) } else { TEXT() }),
            Cell::Text(t, size_pt, c) => {
                painter.text(r.center(), egui::Align2::CENTER_CENTER, *t, egui::FontId::proportional(*size_pt), if on { *c } else { CELL_DISABLED() });
            }
            Cell::Star(set) => paint_rating_star(painter, r.center(), 13.0, *set, resp.hovered()),
            Cell::Color(c) => {
                let swatch = egui::Rect::from_center_size(r.center(), egui::vec2(13.0, 13.0));
                painter.rect_filled(swatch, 0.0, *c);
                if *active {
                    painter.rect_stroke(swatch.expand(3.0), 0.0, egui::Stroke::new(1.5, TEXT_STRONG()), egui::StrokeKind::Outside);
                }
            }
        }
        if !tip.is_empty() {
            hover_tip(ui, &resp, tip);
        }
        if on && resp.clicked() {
            click = Some(i);
        }
    }
    (click, rect)
}

/// Padding of a [`seg_cells`] group around its cells.
pub const SEG_PAD: f32 = 2.0;

/// Width of a [`seg_cells`] group with cells of `widths`.
/// Widths of text cells for [`seg_cells`]: each its text plus the same inner space `pad` left and right (rounded up to
/// whole points), so every label has the same air around it in every language (issue #43: fixed widths fitted the
/// German words and left "Comparar" floating in a wide cell while "Cuadrícula" was squeezed).
pub fn text_cell_widths(ui: &egui::Ui, texts: &[&str], size_pt: f32, pad: f32) -> Vec<f32> {
    texts.iter().map(|t| (ui.painter().layout_no_wrap(t.to_string(), egui::FontId::proportional(size_pt), TEXT()).size().x + 2.0 * pad).ceil()).collect()
}

pub const fn seg_cells_width(widths: &[f32]) -> f32 {
    let mut w = 2.0 * SEG_PAD;
    let mut i = 0;
    while i < widths.len() {
        w += widths[i];
        i += 1;
    }
    w
}

/// Group of cells of the 1.7 filter block and the Info panel (design): framed like every segmented choice
/// ([`seg_frame`]) with [`SEG_PAD`] around the cells, the chosen ones on [`SEG_ACTIVE`] (colour cells: the swatch ringed in
/// [`TEXT_STRONG`] instead); symbols [`TEXT_DIM`] or their own colour, chosen and hovered [`TEXT_STRONG`]. `h` is the
/// group's height. Returns the clicked cell.
pub fn seg_cells(ui: &mut egui::Ui, salt: &str, cells: &[(Cell, bool, &str)], widths: &[f32], h: f32) -> Option<usize> {
    let w = seg_cells_width(&widths[..cells.len().min(widths.len())]);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
    seg_frame(ui.painter(), rect);
    let mut click = None;
    let mut x = rect.left() + SEG_PAD;
    for (i, (cell, active, tip)) in cells.iter().enumerate() {
        let cw = widths.get(i).copied().unwrap_or(24.0);
        let r = egui::Rect::from_min_size(egui::pos2(x, rect.top() + SEG_PAD), egui::vec2(cw, h - 2.0 * SEG_PAD));
        x += cw;
        let resp = ui.interact(r, ui.id().with((salt, i)), egui::Sense::click());
        let hot = resp.hovered();
        let painter = ui.painter();
        if *active && !matches!(cell, Cell::Color(_)) {
            painter.rect_filled(r, 0.0, SEG_ACTIVE());
        } else if hot && !matches!(cell, Cell::Color(_)) {
            painter.rect_filled(r, 0.0, HOVER_FILL());
        }
        let fg = |own: Color32| if *active || hot { TEXT_STRONG() } else { own };
        match cell {
            Cell::Symbol(icon, c) => paint_icon(painter, egui::Rect::from_center_size(r.center(), egui::vec2(15.0, 15.0)), *icon, fg(*c)),
            Cell::Flag(f) => paint_flag(painter, r.center(), 15.0, *f, *active, fg(TEXT_DIM())),
            Cell::Text(t, size_pt, c) => {
                painter.text(r.center(), egui::Align2::CENTER_CENTER, *t, egui::FontId::proportional(*size_pt), fg(*c));
            }
            Cell::Star(set) => paint_rating_star(painter, r.center(), 13.0, *set, hot),
            Cell::Color(c) => {
                let swatch = egui::Rect::from_center_size(r.center(), egui::vec2(12.0, 12.0));
                painter.rect_filled(swatch, 2.0, *c);
                if *active {
                    painter.rect_stroke(swatch, 2.0, Stroke::new(1.0, TEXT_STRONG()), egui::StrokeKind::Outside);
                } else if hot {
                    painter.rect_stroke(swatch, 2.0, Stroke::new(1.0, TEXT_DIM()), egui::StrokeKind::Outside);
                }
            }
        }
        if !tip.is_empty() {
            hover_tip(ui, &resp, tip);
        }
        if resp.clicked() {
            click = Some(i);
        }
    }
    click
}

/// Side of a cell in the 1.7 toolbar below the photo (and other bars of that kind).
pub const BAR_CELL: f32 = 28.0;
/// Gap between two cells of a [`bar_cells`] group.
pub const BAR_CELL_GAP: f32 = 2.0;

/// Width of a [`bar_cells`] group of `n` cells, each `cell_w` wide.
pub fn bar_cells_width(n: usize, cell_w: f32) -> f32 {
    n as f32 * cell_w + n.saturating_sub(1) as f32 * BAR_CELL_GAP
}

/// How a [`bar_cells`] group shows its active cells.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CellOn {
    /// a choice (view, flag, fit): the cell is filled with [`ICON_BTN_ON`]
    Fill,
    /// an overlay switched on: a short 2 pt bar below the symbol in [`TEXT_STRONG`], no fill (as in the design)
    Mark,
}

/// Group of borderless cells of the 1.7 toolbar: `cell_w` × [`BAR_CELL`], [`BAR_CELL_GAP`] apart, no frame; hover
/// [`HOVER_FILL`], symbols in [`TEXT_DIM`] (active and hovered [`TEXT_STRONG`]). `enabled[i] == false` greys cell `i`
/// (its tooltip, which should say why, still shows). Returns the clicked cell and the group's rectangle.
pub fn bar_cells(ui: &mut egui::Ui, salt: &str, cells: &[(Cell, bool, &str)], enabled: &[bool], cell_w: f32, style: CellOn) -> (Option<usize>, egui::Rect) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(bar_cells_width(cells.len(), cell_w), BAR_CELL), egui::Sense::hover());
    let mut click = None;
    for (i, (cell, active, tip)) in cells.iter().enumerate() {
        let on = enabled.get(i).copied().unwrap_or(true);
        let r = egui::Rect::from_min_size(rect.min + egui::vec2((cell_w + BAR_CELL_GAP) * i as f32, 0.0), egui::vec2(cell_w, BAR_CELL));
        let resp = ui.interact(r, ui.scope_id().with((salt, i)), if on { egui::Sense::click() } else { egui::Sense::hover() });
        let active = *active && on;
        let hot = on && resp.hovered();
        let fill = if hot { HOVER_FILL() } else if active && style == CellOn::Fill && !matches!(cell, Cell::Color(_)) { ICON_BTN_ON() } else { Color32::TRANSPARENT };
        let painter = ui.painter();
        painter.rect_filled(r, RADIUS_INNER, fill);
        let fg = if !on { dimmed(DIMMED()) } else if active || hot { TEXT_STRONG() } else { TEXT_DIM() };
        match cell {
            // a colour other than TEXT marks a symbol that cannot act now (kept from the former groups)
            Cell::Symbol(icon, c) => paint_icon(painter, egui::Rect::from_center_size(r.center(), egui::vec2(16.0, 16.0)), *icon, if *c != TEXT() && !active && !hot { *c } else { fg }),
            Cell::Flag(f) => paint_flag(painter, r.center(), 16.0, *f, active, fg),
            Cell::Text(t, size_pt, c) => {
                painter.text(r.center(), egui::Align2::CENTER_CENTER, *t, egui::FontId::proportional(*size_pt), if on { *c } else { dimmed(DIMMED()) });
            }
            Cell::Star(set) => paint_rating_star(painter, r.center(), 13.0, *set, hot),
            Cell::Color(c) => {
                let swatch = egui::Rect::from_center_size(r.center(), egui::vec2(12.0, 12.0));
                painter.rect_filled(swatch, 0.0, *c);
                if active {
                    painter.rect_stroke(swatch.expand(3.0), 0.0, egui::Stroke::new(1.5, TEXT_STRONG()), egui::StrokeKind::Outside);
                }
            }
        }
        if active && style == CellOn::Mark {
            let m = egui::Rect::from_min_max(egui::pos2(r.left() + 11.0, r.bottom() - 5.0), egui::pos2(r.right() - 11.0, r.bottom() - 3.0));
            painter.rect_filled(m, 0.0, TEXT_STRONG());
        }
        if resp.has_focus() {
            painter.rect_stroke(r, RADIUS_INNER, Stroke::new(1.5, ACCENT()), egui::StrokeKind::Inside);
        }
        if !tip.is_empty() {
            hover_tip(ui, &resp, crate::tr(tip));
        }
        if on && resp.clicked() {
            click = Some(i);
        }
    }
    (click, rect)
}

/// Dropdowns (ComboBox) in the style of the bar fields: height [`BAR_H`], frame like the search field.
/// Applies to the rest of `ui` – so call it in its own `ui.scope`.
pub fn field_style(ui: &mut egui::Ui) {
    ui.spacing_mut().interact_size.y = BAR_H;
    let v = &mut ui.visuals_mut().widgets;
    for w in [&mut v.inactive, &mut v.hovered, &mut v.active, &mut v.open] {
        w.corner_radius = egui::CornerRadius::ZERO;
        w.bg_stroke = egui::Stroke::NONE;
    }
    v.inactive.weak_bg_fill = GROUP_FILL();
    v.inactive.bg_fill = GROUP_FILL();
}

/// Segment of icon buttons (exactly one active). Returns: newly selected index.
pub fn icon_segment(ui: &mut egui::Ui, icons: &[Icon], selected: usize) -> Option<usize> {
    let mut picked = None;
    let start = ui.cursor().min;
    ui.spacing_mut().item_spacing.x = 0.0;
    for (i, icon) in icons.iter().enumerate() {
        if icon_button(ui, *icon, i == selected) && i != selected {
            picked = Some(i);
        }
    }
    let r = egui::Rect::from_min_size(start, egui::vec2(26.0 * icons.len() as f32, 24.0));
    ui.painter().rect_stroke(r, 0.0, egui::Stroke::new(1.0, gray(0x3a)), egui::StrokeKind::Inside);
    ui.spacing_mut().item_spacing.x = 6.0;
    picked
}

/// Every scroll area of the app stops hard at its start and end. egui 0.37 rubber-bands by default
/// (`KineticScrollStyle::rubber_band`): a trackpad swipe, and above all the momentum the system sends after the
/// fingers lift, pushes the content past the edge and a spring pulls it back, so a panel scrolled to its top bounced
/// instead of standing still (report on 1.6.0). Off here, the offset is clamped at the edge; coasting after a touch
/// drag stays.
pub fn hard_edges(scroll: &mut egui::style::ScrollStyle) {
    scroll.kinetic.rubber_band = false;
}

/// Hover delay of the tooltips in seconds (common on macOS and Windows: about half a second).
pub const TIP_DELAY: f64 = 0.5;
/// After a tooltip was shown, the next one appears without delay for this long (moving along a toolbar).
const TIP_WARM: f32 = 0.6;

/// Tooltip of a control (all tooltips of the app go through here): appears after [`TIP_DELAY`] of hovering, right away
/// while moving on from another tooltip; below the control (above it when there is no room), so it never covers what
/// the pointer is on; disappears on a click. Keep the text short; a keyboard shortcut goes in brackets, see
/// [`with_shortcut`] and [`tip_key`].
/// Runs `f` (the `ScrollArea::show` call) and, when `placed` (the app set the scroll offset itself this frame),
/// with rubber band and coasting off. egui 0.37 still knows the content height of the previous frame in such a
/// frame; a target behind it counts as over-scrolling, the rubber band builds a huge velocity and the area coasts
/// for seconds to an unrelated place. `decay_time` 0 also clears the stored velocity.
pub fn with_placed_scroll<R>(ui: &mut egui::Ui, placed: bool, f: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let kinetic = ui.spacing().scroll.kinetic;
    if placed {
        ui.spacing_mut().scroll.kinetic.rubber_band = false;
        ui.spacing_mut().scroll.kinetic.decay_time = 0.0;
    }
    let r = f(ui);
    ui.spacing_mut().scroll.kinetic = kinetic;
    r
}

pub fn hover_tip(ui: &egui::Ui, resp: &egui::Response, text: &str) {
    hover_tip_at(ui, resp, text, false);
}

/// Controls that are locked for a reason: drawn disabled (they take no click), with the reason as the tooltip over
/// all of them. `reason` `None`: drawn as usual, with their own tooltips. The one way to lock something visibly: a
/// control that looks usable and drops the click says nothing, a disabled one without a reason neither. The reasons
/// of the Edit panel and the Film Lab: [`crate::lock_reason`]. Nested locks: the outermost reason is the one told.
pub fn locked<R>(ui: &mut egui::Ui, reason: Option<&str>, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    locked_around(ui, reason, egui::Rect::NOTHING, add)
}

/// [`locked`] around a control that stays usable inside the locked place (`free`, e.g. the switch in a slider's row):
/// over it only its own tooltip shows.
pub fn locked_around<R>(ui: &mut egui::Ui, reason: Option<&str>, free: egui::Rect, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let outer = lock_reason();
    let why = reason.filter(|w| !w.is_empty() && outer.is_none());
    let r = {
        let _inside = why.map(LockScope::enter);
        ui.add_enabled_ui(reason.is_none(), add)
    };
    if let Some(why) = why {
        let over = ui.interact(r.response.rect, r.response.id.with("locked"), egui::Sense::hover());
        if !ui.rect_contains_pointer(free) {
            hover_tip(ui, &over, why);
        }
    }
    r.inner
}

thread_local! {
    /// The reason of the [`locked`] block being drawn.
    static LOCK: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Why the controls being drawn are locked ([`locked`]); `None`: they are not, or nothing says why.
pub fn lock_reason() -> Option<String> {
    LOCK.with(|l| l.borrow().clone())
}

/// Inside a [`locked`] block, until dropped.
struct LockScope;

impl LockScope {
    fn enter(why: &str) -> LockScope {
        LOCK.with(|l| *l.borrow_mut() = Some(why.to_string()));
        LockScope
    }
}

impl Drop for LockScope {
    fn drop(&mut self) {
        LOCK.with(|l| *l.borrow_mut() = None);
    }
}

/// [`hover_tip`] above the element: for a tip that points to the row below it (which it would cover otherwise).
pub fn hover_tip_above(ui: &egui::Ui, resp: &egui::Response, text: &str) {
    hover_tip_at(ui, resp, text, true);
}

fn hover_tip_at(ui: &egui::Ui, resp: &egui::Response, text: &str, above: bool) {
    // inside a locked block only the reason shows, not what the control would do
    if text.is_empty() || LOCK.with(|l| l.borrow().is_some()) {
        return;
    }
    let id = resp.id.with("tipp-start");
    let now = ui.input(|i| i.time);
    let pressed = ui.input(|i| i.pointer.any_down());
    // a disabled control never reports `hovered`: there the pointer over it counts, so its tip (what it does, or why
    // it is locked) still shows
    let over = resp.hovered() || (!resp.enabled() && resp.contains_pointer());
    if over && !pressed && !resp.clicked() {
        let warm = egui::Tooltip::seconds_since_last_tooltip(ui.ctx()) < TIP_WARM;
        let start = ui.data_mut(|d| *d.get_temp_mut_or_insert_with(id, || if warm { now - TIP_DELAY } else { now }));
        if start.is_infinite() {
            // hidden after a click
        } else if now - start >= TIP_DELAY {
            let mut tip = egui::Tooltip::always_open(ui.ctx().clone(), resp.layer_id, resp.id, resp.rect);
            tip.popup = if above {
                tip.popup.align(egui::RectAlign::TOP_START).align_alternatives(&[egui::RectAlign::TOP_END, egui::RectAlign::BOTTOM_START, egui::RectAlign::BOTTOM_END])
            } else {
                tip.popup.align(egui::RectAlign::BOTTOM_START).align_alternatives(&[egui::RectAlign::TOP_START, egui::RectAlign::BOTTOM_END, egui::RectAlign::TOP_END])
            };
            tip.show(|ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                ui.label(egui::RichText::new(crate::tr(text)).size(UI_SIZE - 0.5).color(TEXT()))
            });
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f32(TIP_WARM));
        } else {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(TIP_DELAY - (now - start) + 0.01));
        }
    } else if pressed && over {
        // clicked: hidden until the pointer leaves the control
        ui.data_mut(|d| d.insert_temp(id, f64::INFINITY));
    } else if !over {
        ui.data_mut(|d| d.remove_temp::<f64>(id));
    }
}

/// [`hover_tip`] with the keyboard shortcut from the central table ([`crate::shortcuts`]), e.g. "Markieren (P)".
pub fn tip_key(ui: &egui::Ui, resp: &egui::Response, text: &str, shortcut: &str) {
    hover_tip(ui, resp, &with_shortcut(text, shortcut));
}

/// Extension for responses: `ui.add(…).tip(ui, "…")`.
pub trait Tip {
    fn tip(self, ui: &egui::Ui, text: &str) -> Self;
    fn tip_key(self, ui: &egui::Ui, text: &str, shortcut: &str) -> Self;
}

impl Tip for egui::Response {
    fn tip(self, ui: &egui::Ui, text: &str) -> Self {
        hover_tip(ui, &self, text);
        self
    }
    fn tip_key(self, ui: &egui::Ui, text: &str, shortcut: &str) -> Self {
        tip_key(ui, &self, text, shortcut);
        self
    }
}

/// Borderless icon button of the 1.7 bars (`size` × `size`, Phosphor glyph of `glyph_size`): [`TEXT_DIM`], on hover
/// [`HOVER_FILL`] and [`TEXT_STRONG`], switched on [`ICON_BTN_ON`]; disabled dimmed (still hovered for its tooltip).
pub fn ghost_icon_button(ui: &mut egui::Ui, icon: Icon, size: f32, glyph_size: f32, on: bool, enabled: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), if enabled { egui::Sense::click() } else { egui::Sense::hover() });
    let hover = resp.hovered() && enabled;
    let fill = if hover { HOVER_FILL() } else if on { ICON_BTN_ON() } else { Color32::TRANSPARENT };
    let fg = if !enabled { dimmed(DIMMED()) } else if on || hover { TEXT_STRONG() } else { TEXT_DIM() };
    let p = ui.painter();
    p.rect_filled(rect, RADIUS_INNER, fill);
    p.text(rect.center(), egui::Align2::CENTER_CENTER, icon.glyph(), icon_font(glyph_size), fg);
    if resp.has_focus() {
        p.rect_stroke(rect, RADIUS_INNER, Stroke::new(1.5, ACCENT()), egui::StrokeKind::Inside);
    }
    resp
}

/// Height of a [`steps`] control: label row and track as with [`slider`], plus one small line for the step names.
pub const STEPS_H: f32 = 44.0;

/// Steps control for ordered choices with few steps (in the style of SIGMA Photo Pro): name at the top left as with
/// [`slider`], the name of the chosen step at the top right; below a line across the width with one dot per step
/// (chosen dot filled and light, the others hollow) and the step names small and dimmed under their dots.
/// - Click or drag on the line jumps to the nearest step
/// - Double-click on name or line: `default`
/// - Mouse over the row + ↑/↓ moves one step
///
/// The help "?" behind the name comes from [`crate::help::for_slider`] (`hint` tells controls with the same name apart).
pub fn steps<T: PartialEq + Clone>(ui: &mut egui::Ui, label: &str, value: &mut T, options: &[(T, &str)], default: T, hint: &str) -> bool {
    let n = options.len();
    let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), STEPS_H), egui::Sense::hover());
    if n == 0 {
        return false;
    }
    let before = value.clone();
    let enabled = ui.is_enabled();
    let pad = 7.0;
    let label_rect = egui::Rect::from_min_size(row.min, egui::vec2(row.width() * 0.5, 17.0));
    let value_rect = egui::Rect::from_min_max(egui::pos2(row.center().x, row.top()), egui::pos2(row.right(), row.top() + 17.0));
    let line_y = row.top() + 17.0 + 7.0;
    let track_rect = egui::Rect::from_min_max(egui::pos2(row.left() + pad, row.top() + 17.0), egui::pos2(row.right() - pad, row.bottom()));
    let id = ui.scope_id().with(("lr-steps", label));
    let name = ui.interact(label_rect, id.with("name"), egui::Sense::click());
    let track = ui.interact(track_rect.expand2(egui::vec2(pad, 0.0)), id.with("track"), egui::Sense::click_and_drag());
    let x_of = |i: usize| if n == 1 { track_rect.center().x } else { track_rect.left() + track_rect.width() * i as f32 / (n - 1) as f32 };
    let nearest = |x: f32| (0..n).min_by(|a, b| (x_of(*a) - x).abs().total_cmp(&(x_of(*b) - x).abs())).unwrap_or(0);

    if enabled {
        if name.double_clicked() || track.double_clicked() {
            crate::history::reset_gesture();
            *value = default.clone();
        } else if track.clicked() || track.drag_started() || track.dragged() {
            if let Some(p) = track.interact_pointer_pos() {
                *value = options[nearest(p.x)].0.clone();
            }
        }
    }
    let hot = enabled && (ui.rect_contains_pointer(row) || track.dragged());
    if hot {
        let (up, down) = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown)));
        if let Some(i) = options.iter().position(|(v, _)| v == value) {
            if up && i + 1 < n {
                *value = options[i + 1].0.clone();
            }
            if down && i > 0 {
                *value = options[i - 1].0.clone();
            }
        }
    }
    let sel = options.iter().position(|(v, _)| v == value);
    let def = options.iter().position(|(v, _)| *v == default);
    let changed = *value != default;
    let painter = ui.painter();

    // Name and chosen step, coloured as with the sliders
    let name_color = slider_text_color(enabled, hot, changed);
    let name_text = label_name(painter, label_rect.left_center(), label, name_color);
    if let Some(i) = sel {
        let c = name_color;
        value_edge(value_rect.right() - VALUE_RIGHT_INSET);
        painter.text(value_rect.right_center() - egui::vec2(VALUE_RIGHT_INSET, 0.0), egui::Align2::RIGHT_CENTER, crate::tr(options[i].1), egui::FontId::proportional(UI_SIZE), c);
    }

    // Line; the stretch from the default to the chosen step slightly brighter (like the slider fill)
    let dim = if enabled { 1.0 } else { 0.55 };
    let rail = if hot { gray(0x5a) } else { gray(0x46) };
    painter.line_segment([egui::pos2(x_of(0), line_y), egui::pos2(x_of(n - 1), line_y)], Stroke::new(1.0, rail.gamma_multiply(dim)));
    if let (Some(a), Some(b)) = (def, sel) {
        if a != b {
            let fill = if enabled { if hot { gray(0xe0) } else { gray(0xb0) } } else { gray(0x5c) };
            painter.line_segment([egui::pos2(x_of(a.min(b)), line_y), egui::pos2(x_of(a.max(b)), line_y)], Stroke::new(2.0, fill));
        }
    }
    let pointer_step = track.hover_pos().filter(|_| enabled).map(|p| nearest(p.x));
    for (i, (_, text)) in options.iter().enumerate() {
        let c = egui::pos2(x_of(i), line_y);
        let on = sel == Some(i);
        if on {
            let knob = if !enabled { gray(0x66) } else if hot { TEXT_STRONG() } else { gray(0xd8) };
            painter.circle_filled(c, 5.5, Color32::from_black_alpha(140));
            painter.circle_filled(c, 4.5, knob);
        } else {
            let ring = if pointer_step == Some(i) { gray(0xd0) } else { gray(0x80) }.gamma_multiply(dim);
            painter.circle_filled(c, 3.5, PANEL());
            painter.circle_stroke(c, 3.5, Stroke::new(1.0, ring));
        }
        // Step names: small and dimmed; the outer ones aligned to the edges so they stay inside the panel
        let tc = if on && enabled { gray(0xc4) } else if enabled { DIMMED() } else { dimmed(DIMMED()) };
        let (align, x) = if n > 1 && i == 0 {
            (egui::Align2::LEFT_TOP, row.left() + 2.0)
        } else if n > 1 && i == n - 1 {
            (egui::Align2::RIGHT_TOP, row.right() - 6.0)
        } else {
            (egui::Align2::CENTER_TOP, c.x)
        };
        painter.text(egui::pos2(x, line_y + 8.0), align, crate::tr(text), egui::FontId::proportional(9.5), tc);
    }
    name_hover(ui, name, name_text, id, hot, label, hint, "Klicken: Stufe wählen · Doppelklick: zurücksetzen · ↑/↓ über dem Regler");
    *value != before
}

/// Name above a control, as with the sliders (capitals, left). Returns: row, text rect, id for the help "?".
fn label_above(ui: &mut egui::Ui, label: &str) -> (egui::Rect, egui::Rect, egui::Id) {
    label_above_within(ui, label, f32::INFINITY)
}

/// [`label_above`] with a name at most `room` wide (shortened with "…").
fn label_above_within(ui: &mut egui::Ui, label: &str, room: f32) -> (egui::Rect, egui::Rect, egui::Id) {
    // empty label: the caller draws a subheading above instead (no extra row)
    if label.is_empty() {
        let at = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), 0.0));
        return (at, at, ui.scope_id().with(("lr-choice", label)));
    }
    let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 17.0), egui::Sense::hover());
    let color = if ui.is_enabled() { SLIDER_NAME() } else { DIMMED() };
    let text = if slider_name_width(ui.painter(), label) <= room {
        label_name(ui.painter(), row.left_center(), label, color)
    } else {
        let mut job = egui::text::LayoutJob::simple_singleline(crate::tr(label).to_string(), egui::FontId::proportional(UI_SIZE), color);
        job.wrap = egui::text::TextWrapping { max_width: room.max(6.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let g = ui.painter().layout_job(job);
        let at = egui::Align2::LEFT_CENTER.anchor_size(row.left_center(), g.size());
        ui.painter().galley(at.min, g, color);
        at
    };
    (row, text, ui.scope_id().with(("lr-choice", label)))
}

/// Either-or choice (Color | Black & White, Off | Profile | Manual …): name above as with the sliders, segments
/// across the full width below. `hint` selects the help card as with the sliders (may be empty); the "?" appears
/// behind the name while the control is hovered.
pub fn choice<T: PartialEq + Clone>(ui: &mut egui::Ui, label: &str, value: &mut T, options: &[(T, &str)], hint: &str) -> bool {
    let (row, text, id) = label_above(ui, label);
    let (changed, seg) = segmented_full_rect(ui, value, options);
    let hot = ui.is_enabled() && ui.rect_contains_pointer(row.union(seg));
    if let Some(card) = crate::help::for_slider(label, hint) {
        crate::help::question_mark(ui, egui::pos2(text.right() + 10.0, text.center().y), id.with("hilfe"), hot, label, hint, card, "");
    }
    ui.add_space(4.0);
    changed
}

/// Like [`choice`], with a short tooltip on the name row (what the choice affects).
pub fn choice_tip<T: PartialEq + Clone>(ui: &mut egui::Ui, label: &str, value: &mut T, options: &[(T, &str)], hint: &str, tip: &str) -> bool {
    let (top, w) = (ui.cursor().min, ui.available_width());
    let changed = choice(ui, label, value, options, hint);
    let r = ui.interact(egui::Rect::from_min_size(top, egui::vec2(w, 17.0)), ui.scope_id().with(("lr-choice-tip", label)), egui::Sense::hover());
    hover_tip(ui, &r, tip);
    changed
}

/// Like [`choice`], with a short state at the right end of the name row (e.g. "×4 · 1356 × 904"), in dim text.
pub fn choice_state<T: PartialEq + Clone>(ui: &mut egui::Ui, label: &str, state: &str, value: &mut T, options: &[(T, &str)], hint: &str) -> bool {
    choice_status(ui, label, &Status { texts: &[state.to_string()], ..Default::default() }, value, options, hint).0
}

/// State of a [`choice_status`].
#[derive(Default)]
pub struct Status<'a> {
    /// what it says, the longest version first: the first one that fits beside the name shows (the last one in any case)
    pub texts: &'a [String],
    /// something is wrong: in the warning colour
    pub warn: bool,
    /// tooltip over the text (translated)
    pub tip: String,
    /// a click on the text does something
    pub click: bool,
    /// share done of the work that runs for the choice, as a line inside its frame
    pub progress: Option<f32>,
}

/// Like [`choice_state`], with a state that can warn, take a click and show progress. The row and the choice keep their
/// height in every state. Returns (value changed, state clicked).
pub fn choice_status<T: PartialEq + Clone>(ui: &mut egui::Ui, label: &str, state: &Status, value: &mut T, options: &[(T, &str)], hint: &str) -> (bool, bool) {
    let font = egui::TextStyle::Small.resolve(ui.style());
    // flush with the values of the sliders around it; the name gives way only to the shortest version
    const GAP: f32 = 8.0;
    let width = ui.available_width() - VALUE_RIGHT_INSET;
    let name = slider_name_width(ui.painter(), label);
    let mut shown: Option<std::sync::Arc<egui::Galley>> = None;
    for t in state.texts {
        let g = ui.painter().layout_no_wrap(t.clone(), font.clone(), Color32::PLACEHOLDER);
        let fits = name + GAP + g.size().x <= width;
        shown = Some(g);
        if fits {
            break;
        }
    }
    let shown = shown.filter(|g| g.size().x > 0.0);
    let (row, text, id) = label_above_within(ui, label, shown.as_ref().map_or(f32::INFINITY, |g| width - GAP - g.size().x));
    let right = row.right() - VALUE_RIGHT_INSET;
    value_edge(right);
    let state_left = shown.as_ref().map_or(row.right(), |g| right - g.size().x);
    let mut clicked = false;
    if let Some(g) = shown {
        let at = egui::Align2::RIGHT_CENTER.anchor_size(egui::pos2(right, row.center().y), g.size());
        let mut color = if state.warn { STATE_WARN() } else { TEXT_DIM() };
        if state.click || !state.tip.is_empty() {
            let r = ui.interact(at.expand2(egui::vec2(4.0, 1.0)).intersect(row), id.with("state"), if state.click { egui::Sense::click() } else { egui::Sense::hover() });
            hover_tip(ui, &r, &state.tip);
            clicked = state.click && r.clicked();
            if state.click && r.hovered() {
                color = TEXT_STRONG();
            }
        }
        ui.painter().galley(at.min, g, color);
    }
    let (changed, seg) = segmented_full_rect(ui, value, options);
    if let Some(p) = state.progress {
        // along the lower edge, inside the frame
        let line = egui::Rect::from_min_max(egui::pos2(seg.left() + 1.0, seg.bottom() - 3.0), egui::pos2(seg.right() - 1.0, seg.bottom() - 1.0));
        ui.painter().rect_filled(line.with_max_x(line.left() + line.width() * p.clamp(0.0, 1.0)), 0.0, SLIDER_FILL());
    }
    let hot = ui.is_enabled() && ui.rect_contains_pointer(row.union(seg));
    if let Some(card) = crate::help::for_slider(label, hint).filter(|_| text.right() + 18.0 < state_left) {
        crate::help::question_mark(ui, egui::pos2(text.right() + 10.0, text.center().y), id.with("hilfe"), hot, label, hint, card, "");
    }
    ui.add_space(4.0);
    (changed, clicked)
}

/// Like [`choice`], with a tooltip per segment (`tips`, German texts) for choices whose names need a word of
/// explanation.
pub fn choice_tips<T: PartialEq + Clone>(ui: &mut egui::Ui, label: &str, value: &mut T, options: &[(T, &str)], tips: &[&str], hint: &str) -> bool {
    let (row, text, id) = label_above(ui, label);
    let (changed, seg) = segmented_full_tips(ui, value, options, tips);
    let hot = ui.is_enabled() && ui.rect_contains_pointer(row.union(seg));
    if let Some(card) = crate::help::for_slider(label, hint) {
        crate::help::question_mark(ui, egui::pos2(text.right() + 10.0, text.center().y), id.with("hilfe"), hot, label, hint, card, "");
    }
    ui.add_space(4.0);
    changed
}

/// Like [`segmented`], but across the full available width (the segments share the spare width).
pub fn segmented_full<T: PartialEq + Clone>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    segmented_full_rect(ui, value, options).0
}

fn segmented_full_rect<T: PartialEq + Clone>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)]) -> (bool, egui::Rect) {
    segmented_full_tips(ui, value, options, &[])
}

/// [`segmented_full`] with a tooltip per segment (`tips[i]`, German text, empty = none).
pub fn segmented_full_with_tips<T: PartialEq + Clone>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)], tips: &[&str]) -> bool {
    segmented_full_tips(ui, value, options, tips).0
}

/// [`segmented_full_rect`] with a tooltip per segment (`tips[i]`, German text, empty = none).
fn segmented_full_tips<T: PartialEq + Clone>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)], tips: &[&str]) -> (bool, egui::Rect) {
    segmented_fill_rect(ui, value, options, tips, &[], 8.0, SEG_ACTIVE(), true)
}

/// Icon and name in one line (for [`icon_select`]); `PLACEHOLDER` takes the text colour of the widget.
fn icon_text(icon: Icon, text: &str) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let fmt = |font_id: egui::FontId| egui::TextFormat { font_id, color: Color32::PLACEHOLDER, valign: egui::Align::Center, ..Default::default() };
    job.append(&icon.glyph().to_string(), 0.0, fmt(icon_font(13.0)));
    job.append(text, 8.0, fmt(egui::FontId::proportional(UI_SIZE)));
    job
}

/// Room the arrow and the paddings of a drop-down field take from its width.
const COMBO_ARROW_W: f32 = 30.0;

/// Compact choice with icons: name above as with the sliders, below a drop-down list (icon and name per entry,
/// the chosen one visible with its icon) and on the right an icon button (e.g. picker).
/// `shown`: what the list shows when no entry is chosen (e.g. own white balance).
/// Returns: (chosen entry, icon button clicked).
#[allow(clippy::too_many_arguments)]
pub fn icon_select(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    items: &[(Icon, &str)],
    selected: Option<usize>,
    shown: (Icon, &str),
    button: Icon,
    button_on: bool,
    button_tip: &str,
) -> (Option<usize>, bool) {
    label_above(ui, label);
    let mut picked = None;
    let mut pressed = false;
    let w = ui.available_width();
    ui.allocate_ui_with_layout(egui::vec2(w, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (icon, text) = selected.and_then(|i| items.get(i).copied()).unwrap_or(shown);
        let combo_w = (w - 26.0 - 6.0).max(60.0);
        // fixed width: a long name is cut with an ellipsis (the whole name in the tooltip), never widens the panel
        let name = crate::tr(text);
        let full_w = ui.painter().layout_job(icon_text(icon, name)).size().x;
        // (a truncating field takes all the width it is offered, so it gets exactly its own)
        let r = ui
            .allocate_ui_with_layout(egui::vec2(combo_w, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_max_width(combo_w);
                crate::lr::combo(("lr-icon-select", id)).selected_text(icon_text(icon, name)).width(combo_w).truncate().height(f32::INFINITY).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show_ui(ui, |ui| {
                    list_menu(ui, ("lr-icon-select", id), items.len(), |ui, f| {
                        for (i, (icon, text)) in items.iter().enumerate().filter(|(_, (_, t))| f.shows(crate::tr(t))) {
                            if ui.selectable_label(selected == Some(i), icon_text(*icon, crate::tr(text))).clicked() || f.take_enter() {
                                picked = Some(i);
                                ui.close();
                            }
                        }
                    });
                })
            })
            .inner;
        if full_w > combo_w - COMBO_ARROW_W {
            hover_tip(ui, &r.response, name);
        }
        pressed = icon_button_hint(ui, button, button_on, button_tip);
    });
    ui.add_space(4.0);
    (picked, pressed)
}

#[cfg(test)]
mod tests {
    /// A shortened label is detected (`elided`) and only then gives a tooltip; an own tooltip gets the full label in
    /// front instead of a second tooltip.
    #[test]
    fn truncated_tip_only_when_shortened() {
        let ctx = egui::Context::default();
        let mut long = false;
        let mut short = true;
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            let p = ui.painter();
            let font = egui::FontId::proportional(11.5);
            let text = "Canon RF 24-105mm F4-7.1 IS STM with a very long name";
            long = super::elided_line(p, text, font.clone(), egui::Color32::WHITE, 60.0).elided;
            short = super::elided_line(p, text, font, egui::Color32::WHITE, 2000.0).elided;
        });
        assert!(long);
        assert!(!short);
        assert_eq!(super::truncated_tip_text("Lens", false, None), None);
        assert_eq!(super::truncated_tip_text("Lens", true, None).as_deref(), Some("Lens"));
        assert_eq!(super::truncated_tip_text("Lens", false, Some("Tip")).as_deref(), Some("Tip"));
        assert_eq!(super::truncated_tip_text("Lens", true, Some("Tip")).as_deref(), Some("Lens\nTip"));
    }

    /// A section dragged by its header with real pointer events keeps its press while its box closes and is let go in
    /// its new place (1.8.0-test.4: the closing box was drawn in a child ui with another id, the press was lost the
    /// moment the box began to close: no copy at the pointer, no drop, the gap stayed open).
    #[test]
    fn a_header_drag_with_real_events_drops_the_section() {
        let ctx = egui::Context::default();
        let panel = "header-drag-test";
        let titles = ["Weißabgleich", "Tonwert", "Präsenz"];
        let mut t = 0.0;
        let mut frame = |events: Vec<egui::Event>| {
            t += 0.05;
            let input = egui::RawInput { events, time: Some(t), screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 800.0))), ..Default::default() };
            let _ = ctx.run_ui(input, |ui| {
                crate::section_dock::scope(ui, panel, |ui| {
                    let mut sections = crate::sections::dispatch::Tray::<()>::new();
                    for title in titles {
                        sections.add(title, move |ui, _| {
                            let mut off = false;
                            crate::sections::Section::new(title).default_open(false).switch(&mut off).show(ui, |ui| {
                                ui.label("body");
                            });
                        });
                    }
                    sections.run(ui, &mut ());
                });
            });
        };
        frame(vec![]);
        frame(vec![]);
        // the headers: dragged widgets one header high, top to bottom
        let heads: Vec<egui::Rect> = {
            let mut v: Vec<egui::Rect> = ctx.viewport(|v| {
                let w = &v.prev_pass.widgets;
                w.layer_ids().flat_map(|l| w.get_layer(l).filter(|r| r.sense.senses_drag() && (r.rect.height() - super::SECTION_HEAD_H).abs() < 0.5).map(|r| r.rect).collect::<Vec<_>>()).collect()
            });
            v.sort_by(|a, b| a.top().total_cmp(&b.top()));
            v
        };
        assert_eq!(heads.len(), 3, "{heads:?}");
        let from = heads[0].center();
        let to = egui::pos2(from.x, heads[2].bottom() + 12.0);
        let button = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        frame(vec![egui::Event::PointerMoved(from)]);
        frame(vec![button(from, true)]);
        let mut held_frames = 0;
        for i in 1..=24 {
            let p = from + (to - from) * (i as f32 / 24.0);
            frame(vec![egui::Event::PointerMoved(p)]);
            held_frames += usize::from(crate::sections::interact::is_dragging(panel, "white_balance"));
        }
        assert!(held_frames >= 20, "the drag must stay held while the box closes ({held_frames} of 24 frames)");
        frame(vec![button(to, false)]);
        for _ in 0..12 {
            frame(vec![]);
        }
        assert!(!crate::sections::interact::is_dragging(panel, "white_balance"), "letting go ends the drag");
        let order = crate::sections::geometry::shown_order(panel);
        let at = |k: &str| order.iter().position(|o| o == k);
        assert!(at("white_balance") > at("presence"), "dropped below the last section: {order:?}");
    }

    /// Slider values: whole values without decimals (design: "0", "5244"), fractions as the step needs them,
    /// exposure always with two decimals.
    #[test]
    fn slider_values_whole_without_decimals() {
        use super::slider_value_text as t;
        assert_eq!(t(0.0, 2, true, false), "0");
        assert_eq!(t(1.0, 2, true, false), "+1");
        assert_eq!(t(-0.35, 2, true, false), "-0.35");
        assert_eq!(t(0.5, 2, true, false), "+0.50");
        assert_eq!(t(5244.0, 0, false, false), "5244");
        assert_eq!(t(0.0, 2, true, true), "0.00");
        assert_eq!(t(0.3, 2, true, true), "+0.30");
        // a value that rounds to a whole number at the shown precision counts as whole
        assert_eq!(t(0.999, 2, false, false), "1");
    }

    /// A slider shows as many decimals as its step needs (before: Sigma's noise steps 0.25/0.75 read "0.2"
    /// and "0.8"); every step value reads back exactly.
    #[test]
    fn slider_decimals_fit_the_step() {
        assert_eq!([decimals(1.0), decimals(5.0), decimals(0.1), decimals(0.5), decimals(0.25), decimals(0.05), decimals(0.01), decimals(0.005), decimals(0.001), decimals(2.5)], [0, 0, 1, 1, 2, 2, 2, 3, 3, 1]);
        for (step, lo, hi) in [(0.25, 0.0, 1.0), (0.25, -2.0, 3.0), (0.05, 0.0, 2.0), (0.005, 0.0, 2.0), (2.5, 0.0, 100.0)] {
            let n = ((hi - lo) / step) as i32;
            for i in 0..=n {
                let v: f64 = lo + step * i as f64;
                let shown = slider_value_text(v, decimals(step), lo < 0.0, false);
                assert!((shown.parse::<f64>().unwrap() - v).abs() < 1e-9, "step {step}: {v} shown as {shown}");
            }
        }
        assert_eq!(slider_value_text(0.25, decimals(0.25), false, false), "0.25");
        assert_eq!(slider_value_text(0.75, decimals(0.25), false, false), "0.75");
        assert_eq!(slider_value_text(0.5, decimals(0.25), false, false), "0.50");
    }

    use super::*;

    /// Dragging the histogram to the right makes the image brighter in all three areas (positive slider value).
    #[test]
    fn histogram_drag_right_is_brighter() {
        for r in [HistRegion::Shadows, HistRegion::Exposure, HistRegion::Highlights] {
            assert!(r.slider_delta(0.1) > 0.0, "{r:?} right");
            assert!(r.slider_delta(-0.1) < 0.0, "{r:?} left");
        }
    }

    /// Cursor egui asks for when the pointer rests over the widget drawn by `add` (a few passes: hover needs the rect of the previous one).
    fn cursor_over(add: impl Fn(&mut egui::Ui) -> egui::Response) -> egui::CursorIcon {
        let ctx = egui::Context::default();
        let mut pos = egui::pos2(-100.0, -100.0);
        let mut icon = egui::CursorIcon::Default;
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 200.0))),
                events: vec![egui::Event::PointerMoved(pos)],
                ..Default::default()
            };
            let out = crate::ui_test::run(&ctx, input, |ui| {
                pos = add(ui).rect.center();
            });
            icon = out.platform_output.cursor_icon;
        }
        icon
    }

    /// "White balance" is a subheading over its control; the help "?" appears behind the heading
    /// while the pointer is over the control below it, and not when the pointer is elsewhere.
    #[test]
    fn subheading_over_a_block_shows_its_help_mark() {
        for title in ["Weißabgleich"] {
            assert!(crate::help::for_slider(title, "").is_some(), "{title}: no help card");
            let marks = |pointer: egui::Pos2| {
                let ctx = egui::Context::default();
                let mut n = 0;
                for _ in 0..3 {
                    let input = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 200.0))),
                        events: vec![egui::Event::PointerMoved(pointer)],
                        ..Default::default()
                    };
                    let out = crate::ui_test::run(&ctx, input, |ui| {
                        subheading_help(ui, title, "", |ui| {
                            ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), egui::Sense::hover());
                        });
                    });
                    n = out.shapes.iter().filter(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "?")).count();
                }
                n
            };
            // the pointer over the block (below the heading row) vs. far below it
            assert_eq!(marks(egui::pos2(100.0, 40.0)), 1, "{title}: no ? while the block is hovered");
            assert_eq!(marks(egui::pos2(100.0, 190.0)), 0, "{title}: ? without hover");
        }
    }

    #[test]
    fn bounded_section_clips_an_oversized_child() {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 200.0))),
            ..Default::default()
        };
        let mut extent = 0.0;
        let output = crate::ui_test::run(&ctx, input, |ui| {
            ui.allocate_ui(egui::vec2(180.0, 100.0), |ui| {
                ui.set_width(180.0);
                let start = ui.cursor().left();
                bounded(ui, |ui| {
                    ui.add_sized([500.0, 20.0], egui::Label::new("x".repeat(200)));
                });
                extent = ui.min_rect().right() - start;
            });
        });
        assert!(extent <= 180.1, "parent expanded to {extent}");
        assert!(output.shapes.iter().all(|shape| shape.clip_rect.right() <= 180.1), "drawing escapes the section");
    }

    #[test]
    fn standard_dialog_bounds_long_content_in_all_languages() {
        for language in crate::menu::i18n::Language::ALL {
            let _guard = crate::menu::i18n::locale::TestLanguage::set(language);
            let ctx = egui::Context::default();
            let mut clipped_width = f32::INFINITY;
            for frame in 0..2 {
                let input = egui::RawInput { time: Some(frame as f64), screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0))), ..Default::default() };
                let _ = crate::ui_test::run(&ctx, input, |_ui| {
                    crate::dialog::show(&ctx, "long-content", "Test", 300.0, |ui| {
                        clipped_width = ui.clip_rect().width();
                        ui.add_sized([700.0, 20.0], egui::Label::new("ä長".repeat(100)));
                    }, crate::dialog::Buttons::confirm(crate::tr("OK"), true));
                });
            }
            assert!(clipped_width <= 300.1, "dialog content too wide in {language:?}: {clipped_width}");
        }
    }

    #[test]
    fn bounded_section_draws_below_the_first_screenful() {
        let ctx = egui::Context::default();
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 400.0))), ..Default::default() };
        let mut lowest_clip = 0.0f32;
        let _ = crate::ui_test::run(&ctx, input, |ui| {
            // a page taller than the window, as in a scroll area: content below 100 must not be clipped away
            ui.allocate_ui(egui::vec2(300.0, 100.0), |ui| {
                bounded(ui, |ui| {
                    ui.add_space(250.0);
                    lowest_clip = ui.clip_rect().bottom();
                    ui.label("unten");
                });
            });
        });
        assert!(lowest_clip >= 300.0, "content below the first screenful is clipped at {lowest_clip}");
    }

    #[test]
    fn bounded_section_keeps_controls_clickable() {
        let ctx = egui::Context::default();
        let mut clicked = false;
        for events in [
            vec![egui::Event::PointerMoved(egui::pos2(30.0, 10.0))],
            vec![egui::Event::PointerButton { pos: egui::pos2(30.0, 10.0), button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE }],
            vec![egui::Event::PointerButton { pos: egui::pos2(30.0, 10.0), button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }],
        ] {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 200.0))), events, ..Default::default() };
            let _ = crate::ui_test::run(&ctx, input, |ui| {
                bounded(ui, |ui| { clicked |= ui.button("OK").clicked(); });
            });
        }
        assert!(clicked);
    }

    /// The sliders of the Masks tray (slider_plain) reset on a double-click on the name or the track, as in Edit.
    #[test]
    fn plain_slider_resets_on_double_click() {
        for at in [egui::pos2(20.0, 10.0), egui::pos2(150.0, 28.0)] {
            let ctx = egui::Context::default();
            let mut value = 0.7f32;
            let mut changed = false;
            let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            for (i, events) in [vec![egui::Event::PointerMoved(at)], vec![press(true)], vec![press(false)], vec![press(true)], vec![press(false)], vec![]].into_iter().enumerate() {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 100.0))), time: Some(i as f64 * 0.05), events, ..Default::default() };
                let _ = crate::ui_test::run(&ctx, input, |ui| {
                    changed |= slider_plain_f32(ui, "Belichtung", &mut value, -3.0..=3.0, 0.0, 0.01);
                });
            }
            assert!(changed, "no change at {at:?}");
            assert_eq!(value, 0.0, "double-click at {at:?} did not reset");
        }
    }

    #[test]
    fn long_metadata_stays_within_its_row() {
        let ctx = egui::Context::default();
        let long = "Langer-Dateiname-".repeat(20);
        for width in [120.0, 180.0, 260.0, 400.0] {
            let mut right = 0.0;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 200.0))),
                ..Default::default()
            };
            let output = crate::ui_test::run(&ctx, input, |ui| {
                ui.allocate_ui(egui::vec2(width, 100.0), |ui| {
                    ui.set_width(width);
                    let start = ui.cursor().left();
                    let response = kv_row(ui, &long, &long, true);
                    let path = format!("/Fotos/{}/bild.jpg", "ä".repeat(200));
                    let shortened = middle_ellipsis(ui, &path, 100.0);
                    assert!(shortened.starts_with('/') && shortened.ends_with(".jpg") && shortened.contains('…'));
                    right = response.rect.right() - start;
                });
            });
            assert!(right <= width + 0.1, "long text exceeds {width}: {right}");
            drop(output);
        }
    }

    /// Labels right-aligned in one column (as wide as the longest label), values left-aligned on one
    /// axis; values in parts wrap at their separators, paths are shortened at the start.
    #[test]
    fn metadata_rows_share_one_axis() {
        let ctx = egui::Context::default();
        let width = 300.0;
        let mut lefts: Vec<f32> = Vec::new();
        let mut keys_right: Vec<f32> = Vec::new();
        let mut heights: Vec<f32> = Vec::new();
        let mut path_text = String::new();
        for _pass in 0..2 {
            lefts.clear();
            keys_right.clear();
            heights.clear();
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0))), ..Default::default() };
            let _ = crate::ui_test::run(&ctx, input, |ui| {
                ui.allocate_ui(egui::vec2(width, 300.0), |ui| {
                    ui.set_width(width);
                    let start = ui.cursor().left();
                    for (k, v) in [("Ort", "kurz"), ("Belichtung", "1/50 s · f/2,8 · ISO 400 · 30 mm (45 mm KB)"), ("Ordner", "/Users/x/Bilder/2024/Urlaub/Rom/Tag 1")] {
                        let top = ui.cursor().top();
                        let r = kv_row(ui, k, v, false);
                        lefts.push(r.rect.left() - start);
                        heights.push(ui.cursor().top() - top);
                        assert!(r.rect.right() - start <= width + 0.1, "{k} runs out: {}", r.rect.right() - start);
                        let col = kv_key_column(ui, 0.0, width);
                        keys_right.push(col);
                    }
                    let path = "/Users/x/Bilder/2024/Urlaub/Rom/Tag 1/sehr/lang/noch/länger";
                    path_text = start_ellipsis(ui, path, 120.0);
                });
            });
        }
        // the second frame knows the longest label: every value starts at the same x
        assert!(lefts.windows(2).all(|w| (w[0] - w[1]).abs() < 0.5), "{lefts:?}");
        assert!(lefts[0] > 0.0 && lefts[0] <= width * KV_KEY_SHARE + KV_GAP + 0.5);
        // the exposure wraps (two rows) instead of being cut, the short rows keep one line
        assert!(heights[1] > heights[0] + 5.0, "{heights:?}");
        assert!(path_text.starts_with('…') && path_text.ends_with("länger"), "{path_text}");
    }

    /// A scroll area keeps a band free for its bar – content (rows, highlights, numbers on the right)
    /// never reaches the bar.
    #[test]
    fn content_keeps_clear_of_the_scroll_bar() {
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let mut inner_right = 0.0;
        let mut outer_right = 0.0;
        for _pass in 0..3 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 200.0))), ..Default::default() };
            let _ = crate::ui_test::run(&ctx, input, |ui| {
                outer_right = ui.max_rect().right();
                egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
                    for i in 0..40 {
                        ui.label(format!("Zeile {i}"));
                    }
                    inner_right = ui.max_rect().right();
                });
            });
        }
        assert!(outer_right - inner_right >= SCROLL_BAND - 0.5, "content up to {inner_right}, bar area ends at {outer_right}");
    }

    #[test]
    fn clickable_text_shows_arrow_not_text_cursor() {
        // cause: a clickable label is selectable by default and then shows the I-beam
        let plain = cursor_over(|ui| ui.add(egui::Label::new("Anna").sense(egui::Sense::click())));
        assert_eq!(plain, egui::CursorIcon::Text);
        // fix: arrow pointer
        let link = cursor_over(|ui| link_text(ui, egui::RichText::new("Anna"), TEXT()));
        assert_eq!(link, egui::CursorIcon::Default);
    }

    /// One slider drawn headless, frame by frame, with the pointer events of each frame.
    struct SliderProbe {
        ctx: egui::Context,
        row: egui::Rect,
    }

    impl SliderProbe {
        fn new() -> Self {
            Self { ctx: egui::Context::default(), row: egui::Rect::NOTHING }
        }

        /// Draws `value` with `range` (default `default`, step `step`); returns what the slider reported.
        fn frame(&mut self, events: Vec<egui::Event>, value: &mut f64, range: std::ops::RangeInclusive<f64>, default: f64, step: f64) -> bool {
            let input = egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0))), ..Default::default() };
            let mut changed = false;
            let mut row = egui::Rect::NOTHING;
            let _ = self.ctx.run_ui(input, |ui| {
                let top = ui.cursor().min;
                row = egui::Rect::from_min_size(top + egui::vec2(0.0, SLIDER_AIR / 2.0), egui::vec2(ui.available_width(), 31.0));
                changed = slider_gradient(ui, "Testregler", value, range.clone(), default, step, "", GRADIENT_TEMP);
            });
            self.row = row;
            changed
        }

        /// A point on the track at fraction `f` (0 … 1).
        fn track(&self, f: f32) -> egui::Pos2 {
            egui::pos2(self.row.left() + 1.0 + (self.row.width() - 2.0) * f, self.row.top() + 25.0)
        }

        fn name(&self) -> egui::Pos2 {
            self.row.left_top() + egui::vec2(10.0, 8.0)
        }
    }

    fn press(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
    }

    /// Regression: a value outside the range (as-shot 50000 K on a narrower slider, tint −200) was clamped while the
    /// slider was only drawn, and the slider reported that as a change (the white balance turned "custom").
    #[test]
    fn drawing_a_value_outside_the_range_changes_nothing() {
        for (start, range, default, step) in [(50000.0, 2000.0..=12000.0, 5000.0, 50.0), (-200.0, -150.0..=150.0, 0.0, 1.0), (1500.0, 2000.0..=50000.0, 5000.0, 50.0)] {
            let mut p = SliderProbe::new();
            let mut v = start;
            for _ in 0..3 {
                assert!(!p.frame(vec![], &mut v, range.clone(), default, step), "no change reported for {start}");
            }
            // hovering the track and the value field neither
            let over = vec![egui::Event::PointerMoved(p.track(0.5))];
            assert!(!p.frame(over, &mut v, range.clone(), default, step));
            let field = egui::Event::PointerMoved(egui::pos2(p.row.right() - 20.0, p.row.top() + 8.0));
            assert!(!p.frame(vec![field], &mut v, range.clone(), default, step));
            assert!(!p.frame(vec![], &mut v, range.clone(), default, step));
            assert_eq!(v, start, "the value outside the range is kept as it is");
        }
    }

    /// Values inside the range: drawing reports nothing, a click on the track sets the value there.
    #[test]
    fn a_click_on_the_track_still_changes_the_value() {
        let mut p = SliderProbe::new();
        let mut v = 0.0;
        assert!(!p.frame(vec![], &mut v, -100.0..=100.0, 0.0, 1.0));
        let at = p.track(0.75);
        p.frame(vec![egui::Event::PointerMoved(at)], &mut v, -100.0..=100.0, 0.0, 1.0);
        let a = p.frame(vec![press(at, true)], &mut v, -100.0..=100.0, 0.0, 1.0);
        let b = p.frame(vec![press(at, false)], &mut v, -100.0..=100.0, 0.0, 1.0);
        assert!(a || b, "the click is reported");
        assert!((v - 50.0).abs() <= 1.0, "value at 3/4 of the track: {v}");
        // clicking a slider whose value lies outside: the value jumps into the range, reported as a change
        let mut p = SliderProbe::new();
        let mut v = 50000.0;
        p.frame(vec![], &mut v, 2000.0..=12000.0, 5000.0, 50.0);
        let at = p.track(0.5);
        p.frame(vec![egui::Event::PointerMoved(at)], &mut v, 2000.0..=12000.0, 5000.0, 50.0);
        let a = p.frame(vec![press(at, true)], &mut v, 2000.0..=12000.0, 5000.0, 50.0);
        let b = p.frame(vec![press(at, false)], &mut v, 2000.0..=12000.0, 5000.0, 50.0);
        assert!(a || b);
        assert!((v - 7000.0).abs() <= 50.0, "{v}");
    }

    /// A double-click on the name resets to the default value, also from outside the range.
    #[test]
    fn a_double_click_resets_the_slider() {
        for start in [37.0, 250.0] {
            let mut p = SliderProbe::new();
            let mut v = start;
            p.frame(vec![], &mut v, -100.0..=100.0, 0.0, 1.0);
            let at = p.name();
            let mut reported = false;
            reported |= p.frame(vec![egui::Event::PointerMoved(at)], &mut v, -100.0..=100.0, 0.0, 1.0);
            for _ in 0..2 {
                reported |= p.frame(vec![press(at, true)], &mut v, -100.0..=100.0, 0.0, 1.0);
                reported |= p.frame(vec![press(at, false)], &mut v, -100.0..=100.0, 0.0, 1.0);
            }
            assert!(reported, "the reset is reported ({start})");
            assert_eq!(v, 0.0);
        }
    }

    /// ↑ over the slider steps the value (and clamps it into the range on the way).
    #[test]
    fn arrow_keys_over_the_slider_step_the_value() {
        let key = |k| egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        let mut p = SliderProbe::new();
        let mut v = 10.0;
        p.frame(vec![], &mut v, -100.0..=100.0, 0.0, 1.0);
        let at = p.track(0.2);
        p.frame(vec![egui::Event::PointerMoved(at)], &mut v, -100.0..=100.0, 0.0, 1.0);
        assert!(p.frame(vec![key(egui::Key::ArrowUp)], &mut v, -100.0..=100.0, 0.0, 1.0));
        assert_eq!(v, 11.0);
        let mut v = 130.0;
        assert!(p.frame(vec![key(egui::Key::ArrowDown)], &mut v, -100.0..=100.0, 0.0, 1.0));
        assert_eq!(v, 100.0);
    }
}

/// Vector symbols in the line style of the [`Icon`] glyphs (for symbols the icon font lacks).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DrawnIcon {
    /// Darkroom: enlarger (lamp house on a column, lens, light cone onto the baseboard)
    Enlarger,
    /// Comparison in fields: two frames side by side
    TwoFields,
    /// A 3D LUT: a cube in a plain isometric outline
    Cube,
    /// Timeline of the grid: a vertical rail with month ticks and a position stroke
    Timeline,
    /// Grid options: two sliders (a line each with a knob)
    GridOptions,
}

/// Paints `icon` into `rect` (square, thin lines like Phosphor Light).
pub fn paint_drawn_icon(painter: &egui::Painter, rect: egui::Rect, icon: DrawnIcon, color: Color32) {
    let k = rect.width().min(rect.height()) / 16.0;
    let o = rect.center() - egui::vec2(8.0, 8.0) * k;
    let p = |x: f32, y: f32| o + egui::vec2(x, y) * k;
    let line = egui::Stroke::new(1.1 * k.max(1.0), color);
    match icon {
        DrawnIcon::Enlarger => {
            // baseboard with the paper (easel) on it, column on the right
            painter.line_segment([p(1.0, 14.5), p(15.0, 14.5)], line);
            painter.rect_stroke(egui::Rect::from_min_max(p(2.0, 12.0), p(10.0, 14.5)), 0.5 * k, line, egui::StrokeKind::Middle);
            painter.line_segment([p(13.0, 1.0), p(13.0, 14.5)], line);
            // arm carrying the lamp house
            painter.line_segment([p(13.0, 4.0), p(10.5, 4.0)], line);
            painter.rect_stroke(egui::Rect::from_min_max(p(2.0, 1.5), p(10.5, 6.5)), 1.0 * k, line, egui::StrokeKind::Middle);
            // lens below the lamp house
            painter.rect_stroke(egui::Rect::from_min_max(p(4.75, 6.5), p(7.75, 9.0)), 0.5 * k, line, egui::StrokeKind::Middle);
        }
        DrawnIcon::TwoFields => {
            painter.rect_stroke(egui::Rect::from_min_max(p(1.0, 3.0), p(7.3, 13.0)), 1.0 * k, line, egui::StrokeKind::Middle);
            painter.rect_stroke(egui::Rect::from_min_max(p(8.7, 3.0), p(15.0, 13.0)), 1.0 * k, line, egui::StrokeKind::Middle);
        }
        DrawnIcon::Cube => {
            // hexagon outline, the three edges meeting at the front corner
            let (top, ur, lr_, bottom, ll, ul, c) = (p(8.0, 1.0), p(14.0, 4.5), p(14.0, 11.5), p(8.0, 15.0), p(2.0, 11.5), p(2.0, 4.5), p(8.0, 8.0));
            painter.add(egui::Shape::closed_line(vec![top, ur, lr_, bottom, ll, ul], line));
            painter.line_segment([ul, c], line);
            painter.line_segment([ur, c], line);
            painter.line_segment([c, bottom], line);
        }
        DrawnIcon::Timeline => {
            painter.line_segment([p(12.0, 1.0), p(12.0, 15.0)], line);
            for (y, len) in [(2.0, 4.0), (4.5, 2.0), (7.0, 2.0), (9.5, 4.0), (12.0, 2.0), (14.0, 2.0)] {
                painter.line_segment([p(12.0 - len, y), p(12.0, y)], line);
            }
            // the position stroke across the rail
            painter.line_segment([p(2.5, 6.0), p(14.5, 6.0)], egui::Stroke::new(1.8 * k.max(1.0), color));
        }
        DrawnIcon::GridOptions => {
            for (y, x) in [(4.5, 5.0), (11.5, 11.0)] {
                painter.line_segment([p(1.5, y), p(14.5, y)], line);
                painter.circle_filled(p(x, y), 2.4 * k, PANEL());
                painter.circle_stroke(p(x, y), 2.4 * k, line);
            }
        }
    }
}

/// Size of [`drawn_icon_button_at`] (as the toolbar's icon buttons).
pub const DRAWN_ICON_BUTTON: egui::Vec2 = egui::vec2(26.0, 24.0);

/// Like [`icon_button_hint`] (26 × 24, light fill when on, hint after a short hover delay),
/// with a vector symbol. Placed at a fixed `rect` (e.g. inside a row already allocated) without
/// moving the layout cursor; size [`DRAWN_ICON_BUTTON`].
pub fn drawn_icon_button_at(ui: &mut egui::Ui, rect: egui::Rect, salt: &str, icon: DrawnIcon, on: bool, tip: &str) -> bool {
    let enabled = ui.is_enabled();
    drawn_icon_button_tip(ui, rect, salt, icon, on, enabled, if enabled { tip } else { "" })
}

/// [`drawn_icon_button_at`] that can be locked on its own (`enabled` false: dimmed, no click) and still shows its
/// tooltip then – the tooltip of a locked button says why it is locked.
#[allow(clippy::too_many_arguments)]
pub fn drawn_icon_button_tip(ui: &mut egui::Ui, rect: egui::Rect, salt: &str, icon: DrawnIcon, on: bool, enabled: bool, tip: &str) -> bool {
    let enabled = enabled && ui.is_enabled();
    let resp = ui.interact(rect, ui.scope_id().with(("lr-drawn-icon", salt)), if enabled { egui::Sense::click() } else { egui::Sense::hover() });
    let painter = ui.painter();
    let (fill, fg) = if on {
        (gray(0x38), TEXT_STRONG())
    } else if resp.hovered() && enabled {
        (gray(0x2a), gray(0xe8))
    } else {
        (Color32::TRANSPARENT, if enabled { TEXT() } else { DIMMED() })
    };
    painter.rect_filled(rect, 0.0, fill);
    if on || resp.has_focus() {
        painter.rect_stroke(rect, 0.0, egui::Stroke::new(if resp.has_focus() { 1.5 } else { 1.0 }, ACCENT()), egui::StrokeKind::Inside);
    }
    paint_drawn_icon(painter, egui::Rect::from_center_size(rect.center(), egui::vec2(16.0, 16.0)), icon, fg);
    if !tip.is_empty() {
        hover_tip(ui, &resp, tip);
    }
    resp.clicked() && enabled
}

/// Entry of a context or pop-up menu: text on the left, shortcut right-aligned in its own column (dimmed).
/// Commands that open a dialog end with "…" in their text. Closes the menu when clicked. Returns: clicked.
pub fn menu_item(ui: &mut egui::Ui, text: &str, shortcut: &str, enabled: bool) -> bool {
    let mut b = egui::Button::new(text);
    if !shortcut.is_empty() {
        b = b.shortcut_text(egui::RichText::new(shortcut).color(TEXT_DIM()));
    }
    let clicked = ui.add_enabled(enabled, b).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// A tool menu (the ⋯ menus of the photo toolbars) of [`ToolMenu::row`]s with a fixed width: `body` first runs
/// in an invisible sizing pass that measures the widest row (symbol, name, gap, widest shortcut, check column),
/// then once for real with exactly that width (at most the window width minus a margin), so the menu fits its
/// content and never changes width between frames. Taller than `max_height`: the rows scroll inside the menu.
/// `body` must not act in the sizing pass: [`ToolMenu::row`] returns `false` there.
pub fn tool_menu(ui: &mut egui::Ui, max_height: f32, mut body: impl FnMut(&mut egui::Ui, &ToolMenu)) {
    let sizing = ToolMenu { measuring: true, width: std::cell::Cell::new(0.0), name_w: std::cell::Cell::new(0.0), key_w: std::cell::Cell::new(0.0) };
    let mut hidden = ui.new_child(egui::UiBuilder::new().invisible().sizing_pass());
    body(&mut hidden, &sizing);
    let gap = if sizing.key_w.get() > 0.0 { MENU_KEY_GAP } else { 0.0 };
    let needed = MENU_TEXT_X + sizing.name_w.get() + gap + sizing.key_w.get() + MENU_CHECK_W;
    let width = needed.max(MENU_MIN_W).min(ui.ctx().content_rect().width() - 32.0);
    let real = ToolMenu { measuring: false, width: std::cell::Cell::new(width), name_w: sizing.name_w, key_w: sizing.key_w };
    ui.set_width(width);
    egui::ScrollArea::vertical().max_height(max_height.max(120.0)).auto_shrink([true, true]).show(ui, |ui| {
        ui.set_width(width);
        body(ui, &real);
    });
}

const MENU_TEXT_X: f32 = 30.0;
const MENU_KEY_GAP: f32 = 24.0;
const MENU_CHECK_W: f32 = 26.0;
const MENU_MIN_W: f32 = 200.0;

/// Rows of a [`tool_menu`].
pub struct ToolMenu {
    measuring: bool,
    width: std::cell::Cell<f32>,
    name_w: std::cell::Cell<f32>,
    key_w: std::cell::Cell<f32>,
}

impl ToolMenu {
    /// One row: symbol or colour swatch, name, the keyboard shortcut right-aligned and dimmed (`key`, display text
    /// from [`crate::shortcuts`], empty = none) and a check symbol in a fixed column for switched-on toggles.
    /// Returns: clicked (never in the sizing pass).
    pub fn row(&self, ui: &mut egui::Ui, icon: Option<Icon>, swatch: Option<Color32>, name: &str, key: &str, on: bool) -> bool {
        let font = egui::TextStyle::Body.resolve(ui.style());
        let painter = ui.painter().clone();
        let name_g = painter.layout_no_wrap(name.to_string(), font.clone(), TEXT());
        let key_g = painter.layout_no_wrap(key.to_string(), font, TEXT_DIM());
        if self.measuring {
            self.name_w.set(self.name_w.get().max(name_g.size().x));
            self.key_w.set(self.key_w.get().max(key_g.size().x));
            ui.allocate_exact_size(egui::vec2(1.0, 24.0), egui::Sense::hover());
            return false;
        }
        let (r, resp) = ui.allocate_exact_size(egui::vec2(self.width.get(), 24.0), egui::Sense::click());
        if resp.hovered() {
            painter.rect_filled(r, 0.0, gray(0x36));
        }
        let icon_rect = egui::Rect::from_center_size(egui::pos2(r.left() + 14.0, r.center().y), egui::vec2(15.0, 15.0));
        if let Some(ic) = icon {
            paint_icon(&painter, icon_rect, ic, TEXT());
        }
        if let Some(c) = swatch {
            painter.rect_filled(icon_rect.shrink(2.0), 0.0, c);
        }
        painter.galley(egui::pos2(r.left() + MENU_TEXT_X, r.center().y - name_g.size().y / 2.0), name_g, TEXT());
        if !key.is_empty() {
            painter.galley(egui::pos2(r.right() - MENU_CHECK_W - key_g.size().x, r.center().y - key_g.size().y / 2.0), key_g, TEXT_DIM());
        }
        if on {
            let c = egui::pos2(r.right() - MENU_CHECK_W / 2.0, r.center().y);
            paint_icon(&painter, egui::Rect::from_center_size(c, egui::vec2(14.0, 14.0)), Icon::Check, TEXT());
        }
        resp.clicked()
    }
}

/// [`menu_item`] of a toggle: the check symbol ([`Icon::Check`]) in a fixed column before the text while on,
/// the same room empty while off. Closes the menu when clicked. Returns: clicked.
pub fn menu_item_checked(ui: &mut egui::Ui, on: bool, text: &str, shortcut: &str, enabled: bool) -> bool {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    let mark = if on { TEXT_DIM() } else { Color32::TRANSPARENT };
    job.append(&Icon::Check.glyph().to_string(), 0.0, egui::TextFormat { font_id: icon_font(font.size), color: mark, valign: egui::Align::Center, ..Default::default() });
    job.append(text, 8.0, egui::TextFormat { font_id: font, color: Color32::PLACEHOLDER, valign: egui::Align::Center, ..Default::default() });
    let mut b = egui::Button::new(job);
    if !shortcut.is_empty() {
        b = b.shortcut_text(egui::RichText::new(shortcut).color(TEXT_DIM()));
    }
    let clicked = ui.add_enabled(enabled, b).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// [`menu_item`] with a small Phosphor icon before the text ([`TEXT_DIM`], one size and indent for all entries of a
/// menu). A disabled entry is dimmed together with its icon. Closes the menu when clicked. Returns: clicked.
pub fn menu_item_icon(ui: &mut egui::Ui, icon: Icon, text: &str, enabled: bool) -> bool {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    job.append(&icon.glyph().to_string(), 0.0, egui::TextFormat { font_id: icon_font(font.size + 1.0), color: TEXT_DIM(), valign: egui::Align::Center, ..Default::default() });
    // PLACEHOLDER: the text takes the button's own colour (hover, disabled)
    job.append(text, 8.0, egui::TextFormat { font_id: font, color: Color32::PLACEHOLDER, valign: egui::Align::Center, ..Default::default() });
    let clicked = ui.add_enabled(enabled, egui::Button::new(job)).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// [`menu_item_icon`] that, while disabled, tells why: `why` as a tooltip ([`hover_tip`], as [`menu_item_why`]).
pub fn menu_item_icon_why(ui: &mut egui::Ui, icon: Icon, text: &str, enabled: bool, why: &str) -> bool {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    job.append(&icon.glyph().to_string(), 0.0, egui::TextFormat { font_id: icon_font(font.size + 1.0), color: TEXT_DIM(), valign: egui::Align::Center, ..Default::default() });
    job.append(text, 8.0, egui::TextFormat { font_id: font, color: Color32::PLACEHOLDER, valign: egui::Align::Center, ..Default::default() });
    let resp = ui.add_enabled(enabled, egui::Button::new(job));
    if !enabled && !why.is_empty() {
        // a disabled widget reports no hover: a hover area of its own over the same place
        let probe = ui.interact(resp.rect, resp.id.with("warum"), egui::Sense::hover());
        hover_tip(ui, &probe, why);
    }
    let clicked = resp.clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// [`menu_item_icon`] with a dim hint after the text (e.g. the gesture that does the same, "Doppelklick").
pub fn menu_item_icon_hint(ui: &mut egui::Ui, icon: Icon, text: &str, hint: &str, enabled: bool) -> bool {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    job.append(&icon.glyph().to_string(), 0.0, egui::TextFormat { font_id: icon_font(font.size + 1.0), color: TEXT_DIM(), valign: egui::Align::Center, ..Default::default() });
    job.append(text, 8.0, egui::TextFormat { font_id: font.clone(), color: Color32::PLACEHOLDER, valign: egui::Align::Center, ..Default::default() });
    job.append(hint, 16.0, egui::TextFormat { font_id: font, color: TEXT_DIM(), valign: egui::Align::Center, ..Default::default() });
    let clicked = ui.add_enabled(enabled, egui::Button::new(job)).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// A menu entry that switches something on and off: a tick before the text while on (the column stays when off, so
/// the texts of the menu stand flush). Returns: clicked (the caller switches).
pub fn menu_item_check(ui: &mut egui::Ui, text: &str, on: bool) -> bool {
    let clicked = menu_tick(ui, text, "", on, true).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// [`menu_item_check`] that leaves the menu open, for menus with several ticks; `hint` stands dim after the text.
pub fn menu_tick(ui: &mut egui::Ui, text: &str, hint: &str, on: bool, enabled: bool) -> egui::Response {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    let tick = if on { TEXT() } else { Color32::TRANSPARENT };
    job.append(&Icon::Check.glyph().to_string(), 0.0, egui::TextFormat { font_id: icon_font(font.size + 1.0), color: tick, valign: egui::Align::Center, ..Default::default() });
    job.append(text, 8.0, egui::TextFormat { font_id: font.clone(), color: Color32::PLACEHOLDER, valign: egui::Align::Center, ..Default::default() });
    if !hint.is_empty() {
        job.append(hint, 16.0, egui::TextFormat { font_id: font, color: TEXT_DIM(), valign: egui::Align::Center, ..Default::default() });
    }
    ui.add_enabled(enabled, egui::Button::new(job))
}

/// From this many entries a list menu ([`list_menu`]) shows a search field at its top.
const LIST_MENU_SEARCH_FROM: usize = 15;

/// Filter state of a [`list_menu`] for one frame: which entries to show and whether Enter picks the first one.
pub struct ListFilter {
    query: String,
    enter: std::cell::Cell<bool>,
}

impl ListFilter {
    /// Is the entry with this text shown (empty query: all; otherwise case-insensitive part of the text)?
    pub fn shows(&self, text: &str) -> bool {
        self.query.is_empty() || text.to_lowercase().contains(&self.query)
    }
    /// For the first shown, selectable entry: was Enter pressed in the search field with a query typed? True at most once per frame;
    /// the caller then takes the entry as if clicked and closes the menu.
    pub fn take_enter(&self) -> bool {
        !self.query.is_empty() && self.enter.take()
    }
}

/// Body of a long list menu (pop-up menu, context submenu or the list of a ComboBox): the entries scroll inside a
/// height bounded by the window (they never run past the window edge), and from [`LIST_MENU_SEARCH_FROM`] entries a
/// search field sits fixed at the top, focused when the menu opens. Typing filters at once (case-insensitive part of
/// the text, checked by the caller with [`ListFilter::shows`]), Enter takes the first shown entry
/// ([`ListFilter::take_enter`]), Esc closes the menu. A ComboBox using it should get a large `.height(…)`, so only
/// this list scrolls.
pub fn list_menu<R>(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, count: usize, add: impl FnOnce(&mut egui::Ui, &ListFilter) -> R) -> R {
    let id = egui::Id::new(("list-menu", id));
    let mut filter = ListFilter { query: String::new(), enter: std::cell::Cell::new(false) };
    if count >= LIST_MENU_SEARCH_FROM {
        // (frame last shown, text): a menu shown again after a pause starts empty and takes the focus
        let frame = ui.ctx().cumulative_frame_nr();
        let (last, mut text) = ui.data_mut(|d| d.get_temp::<(u64, String)>(id)).unwrap_or((0, String::new()));
        let fresh = last + 1 < frame;
        if fresh {
            text.clear();
        }
        let r = edit_field(ui, egui::TextEdit::singleline(&mut text).hint_text(crate::tr("Suchen …")).desired_width(ui.available_width().max(160.0)));
        if fresh {
            r.request_focus();
        }
        let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if esc {
            ui.close();
        }
        filter.enter.set(enter && (r.has_focus() || r.lost_focus()));
        filter.query = text.trim().to_lowercase();
        ui.data_mut(|d| d.insert_temp(id, (frame, text)));
        ui.add_space(2.0);
    }
    // the window height minus room for the menu's own position and the search field
    let max_h = (ui.ctx().content_rect().height() - 120.0).max(120.0);
    // The popup is measured in an invisible pass, where a low row in `ui.horizontal` (small text, a heading) counts less
    // than it takes when shown. A scroll area keeps to the height it is offered, so the last entries stayed below the
    // edge; with a minimum it takes what its content needs (it still shrinks to a short list).
    egui::ScrollArea::vertical().id_salt(id.with("scroll")).max_height(max_h).min_scrolled_height(max_h).show(ui, |ui| add(ui, &filter)).inner
}

/// [`menu_item`] that, while disabled, tells why: `why` as a tooltip after the usual delay ([`hover_tip`]). Enabled
/// entries look and act as [`menu_item`].
pub fn menu_item_why(ui: &mut egui::Ui, text: &str, shortcut: &str, enabled: bool, why: &str) -> bool {
    let mut b = egui::Button::new(text);
    if !shortcut.is_empty() {
        b = b.shortcut_text(egui::RichText::new(shortcut).color(TEXT_DIM()));
    }
    let resp = ui.add_enabled(enabled, b);
    if !enabled && !why.is_empty() {
        // a disabled widget reports no hover: a hover area of its own over the same place
        let probe = ui.interact(resp.rect, resp.id.with("warum"), egui::Sense::hover());
        hover_tip(ui, &probe, why);
    }
    let clicked = resp.clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// Input field (text or number) in the calm field style of the design (1.7): ground [`WINDOW()`], radius
/// [`RADIUS_INNER`], a 1 px frame [`FIELD_FRAME()`] that stays visible while the field is empty (it must read as a
/// field), [`FIELD_FOCUS()`] while it has the focus. Buttons stay frameless (surface only).
pub fn text_field(ui: &mut egui::Ui, widget: impl egui::Widget) -> egui::Response {
    let r = ui
        .scope(|ui| {
            // number fields (DragValue) are drawn like buttons: give them the field surface too
            field_visuals(ui);
            ui.add(widget)
        })
        .inner;
    field_outline(ui, &r);
    r
}

/// The field look for egui widgets drawn inside `ui`: number fields (DragValue, drawn like buttons) and text edits get
/// the inset [`FIELD_FILL`] ground, also while hovered or dragged.
fn field_visuals(ui: &mut egui::Ui) {
    let v = ui.visuals_mut();
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
        w.bg_fill = FIELD_FILL();
        w.weak_bg_fill = FIELD_FILL();
    }
    v.text_edit_bg_color = Some(FIELD_FILL());
}

/// [`text_field`] with a fixed size (`ui.add_sized`), e.g. the millimetre fields of Print.
pub fn text_field_sized(ui: &mut egui::Ui, size: impl Into<egui::Vec2>, widget: impl egui::Widget) -> egui::Response {
    let size = size.into();
    let r = ui
        .scope(|ui| {
            field_visuals(ui);
            ui.add_sized(size, widget)
        })
        .inner;
    field_outline(ui, &r);
    r
}

/// Text fields share enough vertical padding to match the surrounding buttons.
pub fn edit_field(ui: &mut egui::Ui, widget: egui::TextEdit<'_>) -> egui::Response {
    text_field(ui, widget.margin(egui::vec2(4.0, 5.0)))
}

/// An input field in the style of the design (1.7): ground [`WINDOW`], radius [`RADIUS_INNER`], frame
/// [`FIELD_STROKE`] only while it has the focus or holds text (like the library's search field). `height` 20 for the
/// small fields of the metadata columns. `framed`: no ground, always the frame (the design's field "Stichwort
/// hinzufügen", 28 high).
pub fn quiet_field(ui: &mut egui::Ui, text: &mut String, id: egui::Id, hint: &str, width: f32, height: f32, font_size: f32, framed: bool) -> egui::Response {
    let (frame, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let focus = ui.memory(|m| m.has_focus(id));
    let stroke = if focus { egui::Stroke::new(1.0, FIELD_FOCUS()) } else if framed || !text.is_empty() { egui::Stroke::new(1.0, FIELD_STROKE()) } else { egui::Stroke::NONE };
    ui.painter().rect(frame, RADIUS_INNER, if framed { Color32::TRANSPARENT } else { FIELD_FILL() }, stroke, egui::StrokeKind::Inside);
    let input = frame.shrink2(egui::vec2(6.0, 1.0));
    ui.put(
        input,
        egui::TextEdit::singleline(text)
            .id(id)
            .frame(egui::Frame::NONE)
            .font(egui::FontId::proportional(font_size))
            .text_color(TEXT_STRONG())
            .vertical_align(egui::Align::Center)
            .hint_text(egui::RichText::new(hint).color(TEXT_DIM()))
            .desired_width(input.width()),
    )
}

/// The 1 px frame of an input field around `r` ([`FIELD_FRAME`], [`FIELD_FOCUS`] while focused).
pub fn field_outline(ui: &egui::Ui, r: &egui::Response) {
    if ui.is_rect_visible(r.rect) {
        let colour = if r.has_focus() { FIELD_FOCUS() } else { FIELD_FRAME() };
        ui.painter().rect_stroke(r.rect, RADIUS_INNER, egui::Stroke::new(1.0, colour), egui::StrokeKind::Inside);
    }
}

/// Search field in the style of the library's: frame [`BAR_H`] high, magnifier inside on the left,
/// × to clear on the right once there is text. Returns the response of the text input.
pub fn search_field(ui: &mut egui::Ui, text: &mut String, salt: &str, hint: &str, width: f32) -> egui::Response {
    search_field_h(ui, text, salt, hint, width, BAR_H)
}

/// [`search_field`] of height `height` (in a panel: as high as its other controls, 24).
pub fn search_field_h(ui: &mut egui::Ui, text: &mut String, salt: &str, hint: &str, width: f32, height: f32) -> egui::Response {
    let id = ui.scope_id().with(("lr-search", salt));
    let (frame, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let focus = ui.memory(|m| m.has_focus(id));
    // the library's search (design): window ground, frame only with text or focus; the magnifier marks the field
    let stroke = if focus { egui::Stroke::new(1.0, FIELD_FOCUS()) } else if !text.is_empty() { egui::Stroke::new(1.0, FIELD_STROKE()) } else { egui::Stroke::NONE };
    ui.painter().rect(frame, RADIUS_INNER, FIELD_FILL(), stroke, egui::StrokeKind::Inside);
    let loupe = egui::pos2(frame.left() + 14.0, frame.center().y - 1.0);
    let lf = egui::Stroke::new(1.4, if focus { TEXT() } else { TEXT_DIM() });
    ui.painter().circle_stroke(loupe, 4.5, lf);
    ui.painter().line_segment([loupe + egui::vec2(3.4, 3.4), loupe + egui::vec2(7.5, 7.5)], lf);
    let empty = text.is_empty();
    let input = egui::Rect::from_min_max(frame.min + egui::vec2(28.0, 2.0), frame.max - egui::vec2(if empty { 8.0 } else { 26.0 }, 2.0));
    let r = ui.put(
        input,
        egui::TextEdit::singleline(text)
            .id(id)
            .frame(egui::Frame::NONE)
            .text_color(TEXT())
            .align(egui::Align2::LEFT_CENTER)
            .hint_text(egui::RichText::new(hint).color(TEXT_DIM()))
            .desired_width(input.width()),
    );
    if !empty {
        let cross = egui::Rect::from_center_size(egui::pos2(frame.right() - 14.0, frame.center().y), egui::vec2(18.0, 18.0));
        let resp = ui.interact(cross, id.with("clear"), egui::Sense::click());
        let kf = egui::Stroke::new(1.4, if resp.hovered() { TEXT_STRONG() } else { TEXT_DIM() });
        let c = cross.center();
        ui.painter().line_segment([c + egui::vec2(-3.5, -3.5), c + egui::vec2(3.5, 3.5)], kf);
        ui.painter().line_segment([c + egui::vec2(-3.5, 3.5), c + egui::vec2(3.5, -3.5)], kf);
        if resp.clicked() {
            text.clear();
            ui.memory_mut(|m| m.request_focus(id));
        }
    }
    r
}

/// Shared show/hide motion for panels: 0 hidden … 1 shown, about 180 ms ease-out, respects `animation_time = 0`.
pub fn slide(ctx: &egui::Context, id: &str, shown: bool) -> f32 {
    let duration = if ctx.global_style().animation_time > 0.0 { 0.18 } else { 0.0 };
    let t = ctx.animate_bool_with_time(egui::Id::new(("lr-slide", id)), shown, duration);
    if t > 0.0 && t < 1.0 {
        ctx.request_repaint();
    }
    1.0 - (1.0 - t).powi(3)
}

/// Puts the [`slide`] with this `id` at its end at once (no glide), e.g. when a view change brings another panel state.
pub fn slide_jump(ctx: &egui::Context, id: &str, shown: bool) {
    ctx.animate_bool_with_time(egui::Id::new(("lr-slide", id)), shown, 0.0);
}

/// Content of a sliding panel: laid out at its full size and clipped, so it glides in instead of squeezing.
/// `from_left`: the content enters from the left edge (left panels), otherwise from the right/bottom.
pub fn slid(ui: &mut egui::Ui, full: egui::Vec2, from_left: bool, add: impl FnOnce(&mut egui::Ui)) {
    let r = ui.max_rect();
    let min = if from_left { egui::pos2(r.right() - full.x, r.top()) } else { r.min };
    let inner = egui::Rect::from_min_size(min, egui::vec2(full.x, r.height()));
    ui.set_clip_rect(ui.clip_rect().intersect(r));
    ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)), |ui| add(ui));
}

/// Import (primary, gold, arrow in) or export (secondary surface, arrow out) with a small arrow left of the text;
/// the text is shortened when the button is narrow.
pub fn arrow_button(ui: &mut egui::Ui, text: &str, width: f32, primary: bool) -> egui::Response {
    arrow_button_gold(ui, text, width, primary, primary)
}

/// [`arrow_button`] with the arrow (`primary`: into the tray) and the gold fill chosen separately (one gold button
/// per window: a view with its own main button turns the import button plain).
pub fn arrow_button_gold(ui: &mut egui::Ui, text: &str, width: f32, primary: bool, gold: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 24.0), egui::Sense::click());
    let dark = ON_GOLD();
    let (fill, fg) = if gold {
        (if resp.is_pointer_button_down_on() { GOLD_PRESSED() } else if resp.hovered() { GOLD_HOVER() } else { GOLD_FILL() }, dark)
    } else {
        (if resp.hovered() { gray(0x36) } else { BUTTON_FILL() }, TEXT())
    };
    let p = ui.painter();
    p.rect_filled(rect, 0.0, fill);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, fg);
    job.wrap = egui::text::TextWrapping { max_width: (width - 34.0).max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let g = p.layout_job(job);
    let total = 14.0 + 6.0 + g.size().x;
    let x0 = rect.center().x - total / 2.0;
    let c = egui::pos2(x0 + 7.0, rect.center().y);
    let s = Stroke::new(1.4, fg);
    // arrow into a tray (import) or out of it (export)
    p.line_segment([egui::pos2(c.x - 6.0, c.y + 3.0), egui::pos2(c.x - 6.0, c.y + 6.0)], s);
    p.line_segment([egui::pos2(c.x - 6.0, c.y + 6.0), egui::pos2(c.x + 6.0, c.y + 6.0)], s);
    p.line_segment([egui::pos2(c.x + 6.0, c.y + 6.0), egui::pos2(c.x + 6.0, c.y + 3.0)], s);
    let (tip, tail) = if primary { (c.y + 2.5, c.y - 6.0) } else { (c.y - 6.0, c.y + 2.5) };
    p.line_segment([egui::pos2(c.x, tail), egui::pos2(c.x, tip)], s);
    let d = if primary { -3.0 } else { 3.0 };
    p.line_segment([egui::pos2(c.x - 3.0, tip + d), egui::pos2(c.x, tip)], s);
    p.line_segment([egui::pos2(c.x + 3.0, tip + d), egui::pos2(c.x, tip)], s);
    p.galley(egui::pos2(x0 + 20.0, rect.center().y - g.size().y / 2.0), g, fg);
    resp
}

#[cfg(test)]
pub(crate) mod theme_tests {
    use super::*;

    /// The theme is global state: tests that switch it run one after another.
    pub static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn dark_theme_is_identity_and_helpers_terminate() {
        let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // all palette helpers must return (a recursive helper once hung the app)
        set_test_theme(Some((0, false)));
        assert_eq!(theme(), Theme::Dark);
        for v in [0u8, 0x17, 0x80, 0xd0, 0xff] {
            assert_eq!(gray(v), Color32::from_gray(v));
        }
        assert_eq!(overlay(40), Color32::from_white_alpha(40));
        assert_eq!(TEXT_STRONG(), Color32::WHITE);
        assert_eq!(ui_rgb(0x17, 0x18, 0x1a), Color32::from_rgb(0x17, 0x18, 0x1a));
        assert_eq!(gray_alpha(0x20, 10), Color32::from_rgba_unmultiplied(0x20, 0x20, 0x20, 10));
        let _ = (PANEL(), TEXT(), GOLD(), BLUE_TEXT(), ui_accent(BLUE()));
        // one test only: the theme is global state
        set_test_theme(Some((2, false)));
        assert!(TEXT().r() < 0x40 && PANEL().r() > 0xc0);
        assert_eq!(overlay(40), Color32::from_black_alpha(40));
        assert_eq!(image_zone(|| gray(0x17)), Color32::from_gray(0x17));
        assert!(gray(0x17).r() > 0xc0);
        set_test_theme(Some((1, false)));
        assert!(PANEL().r() > 0x30 && TEXT().r() > 0xc0);
        set_test_theme(None);
    }
}

#[cfg(test)]
mod contrast_tests {
    use super::*;

    fn lum(c: Color32) -> f64 {
        let ch = |v: u8| {
            let c = v as f64 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
    }

    /// WCAG 2.2 contrast ratio.
    pub fn ratio(a: Color32, b: Color32) -> f64 {
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// Every text/symbol color of the palette against every ground it is drawn on, per theme and
    /// contrast mode: text ≥ 4.5:1, dimmed text and non-text (frames, marks, tracks) ≥ 3:1.
        #[test]
    fn wcag_contrast_of_the_palette() {
        let _lock = super::theme_tests::LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut failures = Vec::new();
        let mut table = String::from("| Thema | Kontrast | Paar | Verhältnis | Grenze |\n|---|---|---|---|---|\n");
        for (t, tn) in [(0u8, "Dunkel"), (1, "Mittel"), (2, "Hell")] {
            for hc in [false, true] {
                set_test_theme(Some((t, hc)));
                let grounds = [("PANEL", PANEL()), ("PANEL_DARK", PANEL_DARK()), ("GROUP_FILL", GROUP_FILL()), ("BUTTON_FILL", BUTTON_FILL()), ("WINDOW", WINDOW()), ("IMAGE_BG", IMAGE_BG()), ("HOVER_FILL", HOVER_FILL())];
                let mut checks: Vec<(String, f64, f64)> = Vec::new();
                // 1.7: the surfaces stand apart from the window ground (the top bar, the gaps)
                checks.push(("PANEL / IMAGE_BG".into(), ratio(PANEL(), IMAGE_BG()), 1.1));
                // jump bar of the grid (grid_jump_bar.rs): marks on the widened strip, position stroke at rest on the grid
                checks.push(("TEXT_DIM / PANEL (timeline marks)".into(), ratio(TEXT_DIM(), PANEL()), 3.0));
                checks.push(("gray 8c / IMAGE_BG (timeline position at rest)".into(), ratio(gray(0x8c), IMAGE_BG()), 3.0));
                // primary text and symbols on the chosen segment
                for (n, c, min) in [("TEXT", TEXT(), 4.5), ("TEXT_STRONG", TEXT_STRONG(), 4.5)] {
                    checks.push((format!("{n} / SEG_ACTIVE"), ratio(c, SEG_ACTIVE()), min));
                }
                // section headers: icon buttons hovered (light icon on ICON_BTN_ON), the dimmed icons
                // and the caret on a hovered header (HOVER_FILL)
                checks.push(("TEXT_STRONG / ICON_BTN_ON".into(), ratio(TEXT_STRONG(), ICON_BTN_ON()), 3.0));
                // 1.8 marks under the rail symbols of tools that changed the photo (rail_marks.rs): on the rail (panel,
                // window ground), under the pointer, and on the active tool's blue surface
                for (n, g) in [("PANEL", PANEL()), ("IMAGE_BG", IMAGE_BG()), ("HOVER_FILL", HOVER_FILL())] {
                    checks.push((format!("RAIL_MARK / {n} (rail mark)"), ratio(RAIL_MARK(), g), 3.0));
                }
                checks.push(("ON_BLUE / BLUE (rail mark, active tool)".into(), ratio(ON_BLUE(), BLUE()), 3.0));
                checks.push(("TEXT_DIM / HOVER_FILL (icons)".into(), ratio(TEXT_DIM(), HOVER_FILL()), 3.0));
                // hairlines: a quiet separator (not held to 3:1), but visible on the panel and on the window
                checks.push(("RULE / PANEL".into(), ratio(RULE(), PANEL()).min(ratio(RULE(), WINDOW())), 1.05));
                // the section cards lie on the window's ground (sections/card.rs): the gaps around them have to be clearly
                // visible (not 1.1:1)
                checks.push(("IMAGE_BG / PANEL (section cards on the window ground)".into(), ratio(IMAGE_BG(), PANEL()), 1.2));
                // the empty fill below the last card (crate::sections::card::column_filled): set off from the cards and from the
                // ground, quieter than a card
                checks.push(("CARD_REST / PANEL (fill below the cards)".into(), ratio(CARD_REST(), PANEL()), 1.05));
                checks.push(("CARD_REST / IMAGE_BG (fill below the cards)".into(), ratio(CARD_REST(), IMAGE_BG()), 1.05));
                // sliders of the panels: track, fill and knob on the panel
                for (n, c) in [("SLIDER_RAIL", SLIDER_RAIL()), ("SLIDER_FILL", SLIDER_FILL()), ("SLIDER_KNOB", SLIDER_KNOB())] {
                    checks.push((format!("{n} / PANEL"), ratio(c, PANEL()), 3.0));
                }
                // colour labels (cards, filter row, info panel): graphical objects on the panel
                for l in 1..=5u8 {
                    checks.push((format!("LABEL_{l} / PANEL"), ratio(LABEL(l), PANEL()), 3.0));
                }
                // dots of other programs' colours in the label mapping (foreign_ui_mapping.rs)
                for c in ["orange", "pink", "cyan", "brown", "gray"] {
                    checks.push((format!("FOREIGN_DOT {c} / PANEL"), ratio(FOREIGN_DOT(c), PANEL()), 3.0));
                    checks.push((format!("FOREIGN_DOT {c} / GROUP_FILL"), ratio(FOREIGN_DOT(c), GROUP_FILL()), 3.0));
                }
                // grid cards (1.7): state marks, name, number and stars on the card, hovered and selected
                // (the state marks sit on a small disc in PANEL, so they are checked on it alone; empty stars of a
                // selected card take TEXT_DIM instead of DIMMED)
                checks.push(("STATE_MISSING / PANEL".into(), ratio(STATE_MISSING(), PANEL()), 3.0));
                checks.push(("STATE_OFFLINE / PANEL".into(), ratio(STATE_OFFLINE(), PANEL()), 3.0));
                // state texts (verdicts, warnings) on the panel and in dialogs
                // coloured interface texts through `ui_accent` (warnings, notes) on the panel and in dialogs
                for v in [0xe06c5a_u32, 0xe0786f, 0xe08c70, 0xe0b040, 0xe0c070, 0xe0c24a, 0xe8be78] {
                    let c = ui_accent(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8));
                    checks.push((format!("ui_accent({v:06x}) / PANEL+WINDOW (text)"), ratio(c, PANEL()).min(ratio(c, WINDOW())), 4.5));
                }
                // top bar mark "Ohne Grafikkarte": the symbol on the top bar's ground (IMAGE_BG), hovered (HOVER_FILL) and
                // with its card open (ICON_BTN_ON); the same symbol in the card on the window ground
                checks.push(("CAUTION / IMAGE_BG+HOVER_FILL+ICON_BTN_ON (symbol)".into(), ratio(CAUTION(), IMAGE_BG()).min(ratio(CAUTION(), HOVER_FILL())).min(ratio(CAUTION(), ICON_BTN_ON())), 3.0));
                checks.push(("CAUTION / WINDOW (symbol in the card)".into(), ratio(CAUTION(), WINDOW()), 3.0));
                checks.push(("SMOOTH_CURVE / PANEL (detail graph)".into(), ratio(SMOOTH_CURVE(), PANEL()), 3.0));
                checks.push(("CAUTION / PANEL (detail graph)".into(), ratio(CAUTION(), PANEL()), 3.0));
                checks.push(("TEXT_STRONG / DANGER_FILL".into(), ratio(TEXT_STRONG(), DANGER_FILL()), 4.5));
                checks.push(("STATE_ERROR / DANGER_FILL (frame)".into(), ratio(STATE_ERROR(), DANGER_FILL()), 1.5));
                for (n, c) in [("STATE_OK", STATE_OK()), ("STATE_WARN", STATE_WARN()), ("STATE_ERROR", STATE_ERROR())] {
                    checks.push((format!("{n} / PANEL+WINDOW (text)"), ratio(c, PANEL()).min(ratio(c, WINDOW())), 4.5));
                }
                // "In den Papierkorb …" of the photo menu under the pointer
                checks.push(("STATE_ERROR / HOVER_FILL (text)".into(), ratio(STATE_ERROR(), HOVER_FILL()), 3.0));
                // the quiet ✓ of a history row (STATE_OK at 85 %, blended over the ground) as a secondary mark
                for (bg_name, bg) in [("PANEL", PANEL()), ("WINDOW", WINDOW()), ("HOVER_FILL", HOVER_FILL()), ("ICON_BTN_ON", ICON_BTN_ON()), ("CARD_FILL", CARD_FILL())] {
                    let c = history_row::mark_ok_color();
                    let a = c.a() as f32 / 255.0;
                    let mix = |f: u8, b: u8| (f as f32 + (1.0 - a) * b as f32).round().min(255.0) as u8;
                    let blended = Color32::from_rgb(mix(c.r(), bg.r()), mix(c.g(), bg.g()), mix(c.b(), bg.b()));
                    checks.push((format!("history ✓ (STATE_OK 85 %) / {bg_name}"), ratio(blended, bg), 3.0));
                }
                for (bg_name, bg) in [("PANEL", PANEL()), ("HOVER_FILL", HOVER_FILL()), ("ICON_BTN_ON", ICON_BTN_ON())] {
                    checks.push((format!("TEXT / {bg_name} (card)"), ratio(TEXT(), bg), 4.5));
                    checks.push((format!("TEXT_DIM / {bg_name} (card)"), ratio(TEXT_DIM(), bg), 3.0));
                }
                // stack plates: the front plate ≥ 3:1 on the card, still apart from a hovered/selected card and a
                // series ground; the rear plate a visible surface on each of them
                // active grid tile (quieter than ICON_BTN_ON): its frame ≥ 3:1 on its fill and on the window ground, its
                // fill apart from the selection fill (HOVER_FILL) and the ground
                checks.push(("TILE_ACTIVE_RING / TILE_ACTIVE".into(), ratio(TILE_ACTIVE_RING(), TILE_ACTIVE()), 3.0));
                checks.push(("TILE_ACTIVE_RING / IMAGE_BG (ring)".into(), ratio(TILE_ACTIVE_RING(), IMAGE_BG()), 3.0));
                checks.push(("TILE_ACTIVE / HOVER_FILL".into(), ratio(TILE_ACTIVE(), HOVER_FILL()), 1.03));
                checks.push(("TILE_ACTIVE / IMAGE_BG".into(), ratio(TILE_ACTIVE(), IMAGE_BG()), 1.1));
                checks.push(("TEXT / TILE_ACTIVE (card)".into(), ratio(TEXT(), TILE_ACTIVE()), 4.5));
                checks.push(("DIMMED / TILE_ACTIVE (card)".into(), ratio(TEXT_DIM(), TILE_ACTIVE()), 3.0));
                // grid tile header at rest (number TILE_HEAD, name TEXT_DIM) on the plain ground and the series tones
                for (n, bg) in [("IMAGE_BG".to_string(), IMAGE_BG())].into_iter().chain(SERIES_TONES().into_iter().map(|t| (format!("series {t:?}"), t))) {
                    checks.push((format!("TILE_HEAD / {n} (tile header)"), ratio(TILE_HEAD(), bg), 3.0));
                    checks.push((format!("TEXT_DIM / {n} (tile name)"), ratio(TEXT_DIM(), bg), 3.0));
                }
                for t in SERIES_TONES() {
                    checks.push((format!("TILE_ACTIVE_RING / series tile {t:?}"), ratio(TILE_ACTIVE_RING(), t), 3.0));
                }
                checks.push(("STACK_PLATE / PANEL".into(), ratio(STACK_PLATE(), PANEL()), 3.0));
                for (n, g) in [("PANEL", PANEL()), ("HOVER_FILL", HOVER_FILL()), ("ICON_BTN_ON", ICON_BTN_ON()), ("SERIES_1", SERIES_TONES()[0]), ("SERIES_2", SERIES_TONES()[1])] {
                    checks.push((format!("STACK_PLATE / {n} (hovered, selected, group)"), ratio(STACK_PLATE(), g), 1.5));
                    checks.push((format!("stack_plate_back / {n}"), ratio(stack_plate_back(g), g), 1.3));
                }
                // stars (1.9.0): empty, set, hovered and gold on every ground they are drawn on: panel and popup
                // (WINDOW), segment buttons, hovered/selected/active cards, the photo bar, the series tones
                let mut star_grounds = vec![("PANEL", PANEL()), ("WINDOW", WINDOW()), ("BUTTON_FILL", BUTTON_FILL()), ("GROUP_FILL", GROUP_FILL()), ("HOVER_FILL", HOVER_FILL()), ("ICON_BTN_ON", ICON_BTN_ON()), ("TILE_ACTIVE", TILE_ACTIVE()), ("IMAGE_BG", IMAGE_BG())];
                star_grounds.push(("SERIES_1", SERIES_TONES()[0]));
                star_grounds.push(("SERIES_2", SERIES_TONES()[1]));
                for (gn, g) in &star_grounds {
                    for (n, c) in [("STAR_OFF", STAR_OFF()), ("STAR_ON", STAR_ON()), ("STAR_HOVER", STAR_HOVER())] {
                        checks.push((format!("{n} / {gn} (star)"), ratio(c, *g), 3.0));
                    }
                }
                for (gn, g) in [("PANEL", PANEL()), ("WINDOW", WINDOW()), ("BUTTON_FILL", BUTTON_FILL()), ("HOVER_FILL", HOVER_FILL()), ("IMAGE_BG", IMAGE_BG())] {
                    checks.push((format!("STAR_GOLD / {gn} (star)"), ratio(STAR_GOLD(), g), 3.0));
                }
                // empty and set stars stand apart from each other (the shape adds to it: set stars are filled or gold)
                checks.push(("STAR_ON / STAR_OFF (set vs empty)".into(), ratio(STAR_ON(), STAR_OFF()), 1.3));
                // filmstrip cells: three steps (active on ICON_BTN_ON with TEXT_STRONG ring, selected on HOVER_FILL with
                // a thin ring, hovered fainter than selected), each apart from the strip's panel and from each other
                checks.push(("TEXT_STRONG / ICON_BTN_ON (strip ring)".into(), ratio(TEXT_STRONG(), ICON_BTN_ON()), 3.0));
                checks.push(("STRIP_PICKED_RING / HOVER_FILL+PANEL".into(), ratio(STRIP_PICKED_RING(), HOVER_FILL()).min(ratio(STRIP_PICKED_RING(), PANEL())), 3.0));
                checks.push(("HOVER_FILL / PANEL (strip selected)".into(), ratio(HOVER_FILL(), PANEL()), 1.1));
                checks.push(("STRIP_HOVER / PANEL".into(), ratio(STRIP_HOVER(), PANEL()), 1.03));
                checks.push(("HOVER_FILL / STRIP_HOVER".into(), ratio(HOVER_FILL(), STRIP_HOVER()), 1.05));
                // grip mark of panel widths and filmstrip height on the gap (window ground) and on the panels beside it
                for (n, c) in [("GRIP_MARK", GRIP_MARK()), ("GRIP_MARK_ACTIVE", GRIP_MARK_ACTIVE())] {
                    checks.push((format!("{n} / IMAGE_BG+PANEL (grip)"), ratio(c, IMAGE_BG()).min(ratio(c, PANEL())), 3.0));
                }
                checks.push(("DIMMED / HOVER_FILL (card stars)".into(), ratio(DIMMED(), HOVER_FILL()), 3.0));
                // chips and groups of the filter block: text on the window ground, chosen cells
                checks.push(("TEXT / WINDOW (chip)".into(), ratio(TEXT(), WINDOW()), 4.5));
                checks.push(("TEXT_DIM / WINDOW (filter cells)".into(), ratio(TEXT_DIM(), WINDOW()), 3.0));
                checks.push(("TEXT_STRONG / SEG_ACTIVE".into(), ratio(TEXT_STRONG(), SEG_ACTIVE()), 4.5));
                // full-width segments ("Farbe | Schwarzweiß", orientation): the chosen part on SEG_ACTIVE (it was a fixed
                // grey, 3.8:1 in Light, 1.7 correction 3), the hovered one on HOVER_FILL
                checks.push(("TEXT / HOVER_FILL (segment)".into(), ratio(TEXT(), HOVER_FILL()), 4.5));
                // badges on photos: text through the floating surface
                checks.push(("PANEL / TEXT_STRONG (filter badge)".into(), ratio(PANEL(), TEXT_STRONG()), 4.5));
                {
                    // floating surfaces (info bar on the photo, detached sections): text through the field over a
                    // black and a white photo
                    // (Color32 keeps premultiplied channels: blend the unmultiplied colour)
                    let [fr, fg, fb, fa] = PANEL_FLOAT().to_srgba_unmultiplied();
                    let a = fa as f64 / 255.0;
                    let over = |photo: f64| {
                        let m = |c: u8| (c as f64 * a + photo * (1.0 - a)).round() as u8;
                        Color32::from_rgb(m(fr), m(fg), m(fb))
                    };
                    // slider names and values of a floating field rest in SLIDER_NAME_CHANGED (`ON_PHOTO`)
                    for (n, c) in [("TEXT", TEXT()), ("TEXT_STRONG", TEXT_STRONG()), ("SLIDER_NAME_CHANGED", SLIDER_NAME_CHANGED())] {
                        checks.push((format!("{n} / PANEL_FLOAT+photo"), ratio(c, over(0.0)).min(ratio(c, over(255.0))), 4.5));
                    }
                    assert!(a >= PANEL_FLOAT_ALPHA as f64 - 0.01, "the floating field is never thinner than the design");
                }
                {
                    // 1.9: the opacity measured per backdrop. Over every grey from black to white (and over a pair of
                    // the extremes) every text keeps its contrast through the field; never below the floor.
                    let p = PANEL();
                    for (lo, hi) in (0..=255u8).step_by(5).map(|v| (v, v)).chain([(0, 255), (0, 128), (128, 255), (40, 220)]) {
                        let (d, l) = (Color32::from_gray(lo), Color32::from_gray(hi));
                        let a = panel_float_alpha_over(d, l);
                        assert!(a >= PANEL_FLOAT_MIN_ALPHA - 1e-6 && a <= 1.0);
                        for b in [d, l] {
                            let m = |c: u8, x: u8| (c as f32 * a + x as f32 * (1.0 - a)).round() as u8;
                            let g = Color32::from_rgb(m(p.r(), b.r()), m(p.g(), b.g()), m(p.b(), b.b()));
                            for (n, c, min) in [("TEXT", TEXT(), 4.5), ("TEXT_STRONG", TEXT_STRONG(), 4.5), ("SLIDER_NAME_CHANGED", SLIDER_NAME_CHANGED(), 4.5), ("TEXT_DIM", TEXT_DIM(), 3.0)] {
                                checks.push((format!("{n} / float({a:.2}) over {lo}..{hi}"), ratio(c, g), min));
                            }
                        }
                    }
                }
                for (n, c, min) in [("TEXT", TEXT(), 4.5), ("TEXT_STRONG", TEXT_STRONG(), 4.5), ("SLIDER_LABEL", SLIDER_LABEL(), 4.5), ("SLIDER_NAME", SLIDER_NAME(), 4.5), ("SLIDER_NAME_CHANGED", SLIDER_NAME_CHANGED(), 4.5), ("CATEGORY_LABEL", CATEGORY_LABEL(), 4.5), ("TEXT_DIM", TEXT_DIM(), 3.0), ("SUBHEAD_LABEL", SUBHEAD_LABEL(), 3.0), ("DIMMED", DIMMED(), 3.0)] {
                    let (gn, w) = grounds.iter().map(|(gn, g)| (*gn, ratio(c, *g))).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
                    checks.push((format!("{n} / {gn}"), w, min));
                }
                for (n, c, min) in [("TEXT", TEXT(), 4.5), ("TEXT_STRONG", TEXT_STRONG(), 4.5), ("TEXT_DIM", TEXT_DIM(), 3.0)] {
                    checks.push((format!("{n} / ACTIVE_FILL"), ratio(c, ACTIVE_FILL()), min));
                }
                // plain egui slider tracks (thumbnail size …) on every ground they sit on
                for (gn, g) in grounds.iter().filter(|(gn, _)| *gn != "IMAGE_BG") {
                    checks.push((format!("SLIDER_TRACK / {gn}"), ratio(SLIDER_TRACK(), *g), 3.0));
                }
                // input fields (1.7): frame visible on the panel and on a dialog's window ground, focus apart from it,
                // text and placeholder on the field's ground
                checks.push(("FIELD_FRAME / PANEL+WINDOW+GROUP_FILL".into(), ratio(FIELD_FRAME(), PANEL()).min(ratio(FIELD_FRAME(), WINDOW())).min(ratio(FIELD_FRAME(), GROUP_FILL())), 3.0));
                checks.push(("FIELD_FOCUS / PANEL+WINDOW".into(), ratio(FIELD_FOCUS(), PANEL()).min(ratio(FIELD_FOCUS(), WINDOW())), 3.0));
                checks.push(("FIELD_FOCUS / FIELD_FRAME".into(), ratio(FIELD_FOCUS(), FIELD_FRAME()), 1.4));
                checks.push(("TEXT_STRONG / WINDOW (field)".into(), ratio(TEXT_STRONG(), WINDOW()), 4.5));
                // the inset field ground (FIELD_FILL): text, placeholder and frame on it
                checks.push(("TEXT / FIELD_FILL".into(), ratio(TEXT(), FIELD_FILL()), 4.5));
                checks.push(("TEXT_STRONG / FIELD_FILL".into(), ratio(TEXT_STRONG(), FIELD_FILL()), 4.5));
                checks.push(("TEXT_DIM / FIELD_FILL (placeholder)".into(), ratio(TEXT_DIM(), FIELD_FILL()), 3.0));
                checks.push(("FIELD_FRAME / FIELD_FILL".into(), ratio(FIELD_FRAME(), FIELD_FILL()), 3.0));
                // metadata columns of the filter block (1.7 correction 2): a selected row on SEG_ACTIVE (name strong,
                // count TEXT), a hovered one on HOVER_FILL; the search field on PANEL; dimmed values on the column
                checks.push(("TEXT_STRONG / SEG_ACTIVE (row)".into(), ratio(TEXT_STRONG(), SEG_ACTIVE()), 4.5));
                checks.push(("TEXT / SEG_ACTIVE (row count)".into(), ratio(TEXT(), SEG_ACTIVE()), 4.5));
                checks.push(("TEXT_STRONG / HOVER_FILL (row)".into(), ratio(TEXT_STRONG(), HOVER_FILL()), 4.5));
                checks.push(("TEXT_DIM / HOVER_FILL (row count)".into(), ratio(TEXT_DIM(), HOVER_FILL()), 3.0));
                checks.push(("TEXT_DIM / PANEL (column search)".into(), ratio(TEXT_DIM(), PANEL()), 3.0));
                checks.push(("DIMMED / GROUP_FILL (row without hits)".into(), ratio(DIMMED(), GROUP_FILL()), 3.0));
                // plain grid cells (no card surface): name and empty stars on the grid's ground and on the fills of
                // hover, selection and the active photo; the active photo's frame against its fill
                for (gn, g) in [("IMAGE_BG", IMAGE_BG()), ("PANEL", PANEL()), ("HOVER_FILL", HOVER_FILL()), ("ICON_BTN_ON", ICON_BTN_ON())] {
                    checks.push((format!("TEXT / {gn} (grid cell)"), ratio(TEXT(), g), 4.5));
                    checks.push((format!("TEXT_DIM / {gn} (grid cell)"), ratio(TEXT_DIM(), g), 3.0));
                }
                checks.push(("DIMMED / IMAGE_BG+PANEL (grid cell stars)".into(), ratio(DIMMED(), IMAGE_BG()).min(ratio(DIMMED(), PANEL())), 3.0));
                checks.push(("DIMMED / ICON_BTN_ON (active cell frame)".into(), ratio(DIMMED(), ICON_BTN_ON()), 1.8));
                for (n, c) in [("FIELD_STROKE", FIELD_STROKE()), ("ACCENT", ACCENT()), ("ACTIVE_MARK", ACTIVE_MARK()), ("GOLD", GOLD()), ("BLUE", BLUE())] {
                    let w = ratio(c, PANEL()).min(ratio(c, PANEL_DARK()));
                    checks.push((format!("{n} / PANEL"), w, 3.0));
                }
                {
                    // texts under the veil of an unused panel area (DIM_VEIL over PANEL)
                    // DIM_VEIL is PANEL with an opacity (its r/g/b read back premultiplied, so blend PANEL itself)
                    let (a, v) = (DIM_VEIL().a() as f64 / 255.0, PANEL());
                    let under = |c: Color32| {
                        let m = |t: u8, b: u8| (t as f64 * (1.0 - a) + b as f64 * a).round() as u8;
                        Color32::from_rgb(m(c.r(), v.r()), m(c.g(), v.g()), m(c.b(), v.b()))
                    };
                    for (n, c) in [("TEXT", TEXT()), ("SUBHEAD_LABEL", SUBHEAD_LABEL()), ("TEXT_DIM", TEXT_DIM()), ("DIMMED", DIMMED())] {
                        checks.push((format!("{n}+DIM_VEIL / PANEL"), ratio(under(c), PANEL()), 3.0));
                    }
                    // disabled controls (DIM_OPACITY / dimmed()) on PANEL: the same blend as the veil
                    checks.push(("dimmed(TEXT_DIM) / PANEL".into(), ratio(under(TEXT_DIM()), PANEL()), 3.0));
                    checks.push(("dimmed(DIMMED) / PANEL".into(), ratio(under(DIMMED()), PANEL()), 3.0));
                    assert!((DIM_OPACITY() - (1.0 - a as f32)).abs() < 1e-6);
                    // the dimming stays visible: primary text loses at least 30 % of its contrast
                    checks.push(("TEXT / TEXT+DIM_VEIL".into(), ratio(TEXT(), PANEL()) / ratio(under(TEXT()), PANEL()), 1.4));
                }
                {
                    // on/off switch: knob against its track in both states and against the panel; the two tracks apart
                    // from each other (on = lighter), like the steps of the glow levels
                    let (track_off, knob_off, track_on, knob_on) = SWITCH_COLORS();
                    checks.push(("SWITCH_KNOB_OFF / SWITCH_TRACK_OFF".into(), ratio(knob_off, track_off), 3.0));
                    checks.push(("SWITCH_KNOB_ON / SWITCH_TRACK_ON".into(), ratio(knob_on, track_on), 3.0));
                    checks.push(("SWITCH_TRACK_ON / SWITCH_TRACK_OFF".into(), ratio(track_on, track_off), 1.3));
                    checks.push(("SWITCH_KNOB_ON / PANEL".into(), ratio(knob_on, PANEL()).min(ratio(knob_on, PANEL_DARK())), 3.0));
                    checks.push(("SWITCH_KNOB_OFF / PANEL".into(), ratio(knob_off, PANEL()).min(ratio(knob_off, PANEL_DARK())), 3.0));
                }
                checks.push(("BLUE_TEXT / PANEL".into(), ratio(BLUE_TEXT(), PANEL()), 4.5));
                checks.push(("ON_GOLD / GOLD_FILL".into(), ratio(ON_GOLD(), GOLD_FILL()), 4.5));
                checks.push(("ON_GOLD / GOLD_HOVER".into(), ratio(ON_GOLD(), GOLD_HOVER()), 4.5));
                checks.push(("ON_GOLD / GOLD_PRESSED".into(), ratio(ON_GOLD(), GOLD_PRESSED()), 4.5));
                // the main button's surface stands apart from the panel (meaning carried by the text, like RULE)
                checks.push(("GOLD_FILL / PANEL (main button surface)".into(), ratio(GOLD_FILL(), PANEL()), 1.5));
                // 14.12.2026 tokens of the placeholder editor (lr/token.rs): text ≥ 4.5:1 on every group's tint, the tint
                // set off from the field and the panel by its hue (quiet surface, ≥ 1.1 like RULE)
                for g in TokenGroup::ALL {
                    let (fill, text) = token_colors(g);
                    checks.push((format!("token {g:?} text / fill"), ratio(text, fill), 4.5));
                    checks.push((format!("token {g:?} fill / FIELD_FILL+PANEL"), ratio(fill, FIELD_FILL()).min(ratio(fill, PANEL())), 1.1));
                }
                {
                    // RAW+JPEG badges on a photo (library_pair_view.rs): text against the badge, the floating surface
                    // composited over a black and a white photo; the gold surface is opaque
                    let over = |fill: Color32, photo: f64| {
                        let u = fill.to_srgba_unmultiplied();
                        let a = u[3] as f64 / 255.0;
                        let m = |c: u8| (c as f64 * a + photo * (1.0 - a)).round() as u8;
                        Color32::from_rgb(m(u[0]), m(u[1]), m(u[2]))
                    };
                    for (gold, behind, n, min) in [(false, false, "PAIR_BADGE R+J", 4.5), (true, false, "PAIR_BADGE J+R gold", 4.5), (false, true, "PAIR_BADGE behind", 3.0)] {
                        let (fill, text) = pair_badge_colors(gold, behind);
                        checks.push((format!("{n} / photo"), ratio(text, over(fill, 0.0)).min(ratio(text, over(fill, 255.0))), min));
                    }
                }
                // 14.12.2026 card windows (lr/card_palette.rs): texts on card, tiles, wells, template list and notice;
                // the frame of the chosen tile and of a notice card set off from the card (non-text, ≥ 3:1)
                for (gn, g) in [("CARD_FILL", CARD_FILL()), ("TILE_FILL", TILE_FILL()), ("TILE_ON_FILL", TILE_ON_FILL()), ("SIDE_FILL", SIDE_FILL())] {
                    for (n, c, min) in [("TEXT", TEXT(), 4.5), ("TEXT_STRONG", TEXT_STRONG(), 4.5), ("TEXT_DIM", TEXT_DIM(), 3.0), ("SUBHEAD_LABEL", SUBHEAD_LABEL(), 3.0)] {
                        checks.push((format!("{n} / {gn} (card windows)"), ratio(c, g), min));
                    }
                }
                // struck-through tiles and the crumb separators (never on the chosen tile)
                for (gn, g) in [("CARD_FILL", CARD_FILL()), ("TILE_FILL", TILE_FILL()), ("SIDE_FILL", SIDE_FILL())] {
                    checks.push((format!("DIMMED / {gn} (card windows)"), ratio(DIMMED(), g), 3.0));
                }
                checks.push(("TILE_ON_FRAME / CARD_FILL (chosen tile)".into(), ratio(TILE_ON_FRAME(), CARD_FILL()), 3.0));
                checks.push(("NOTICE_FRAME / CARD_FILL (notice card)".into(), ratio(NOTICE_FRAME(), CARD_FILL()), 3.0));
                checks.push(("STATE_WARN / CARD_FILL (notice card summary)".into(), ratio(STATE_WARN(), CARD_FILL()), 4.5));
                for (n, c) in [("TEXT_STRONG", TEXT_STRONG()), ("STATE_WARN", STATE_WARN())] {
                    checks.push((format!("{n} / NOTICE_FILL (notice bar)"), ratio(c, NOTICE_FILL()), 4.5));
                }
                // error bar: text in TEXT, symbol and frame in STATE_ERROR
                checks.push(("TEXT / DANGER_FILL (error bar)".into(), ratio(TEXT(), DANGER_FILL()), 4.5));
                checks.push(("STATE_ERROR / DANGER_FILL (error bar symbol)".into(), ratio(STATE_ERROR(), DANGER_FILL()), 3.0));
                checks.push(("ON_BLUE / BLUE".into(), ratio(ON_BLUE(), BLUE()), 4.5));
                // 1.8: active tool of the rail (symbol on the blue surface, the surface on the panel)
                checks.push(("rail symbol ON_BLUE / BLUE".into(), ratio(ON_BLUE(), BLUE()), 3.0));
                checks.push(("rail BLUE / PANEL".into(), ratio(BLUE(), PANEL()), 3.0));
                {
                    // image info box on the photo (every theme): text against the box composited over a black and a
                    // white photo
                    let fill = info_box_fill();
                    let a = fill.a() as f64 / 255.0;
                    let over = |photo: f64| {
                        let m = |c: u8| (c as f64 * a + photo * (1.0 - a)).round() as u8;
                        Color32::from_rgb(m(fill.r()), m(fill.g()), m(fill.b()))
                    };
                    let (main, name, notice) = info_box_text();
                    for (n, c) in [("INFO_TEXT", main), ("INFO_NAME", name), ("INFO_NOTICE", notice)] {
                        checks.push((format!("{n} / INFO_BOX+photo"), ratio(c, over(0.0)).min(ratio(c, over(255.0))), 4.5));
                    }
                }
                for hot in [false, true] {
                    // label chips on the photo (pane names of the comparisons, angle labels, state labels)
                    let fill = photo_chip_fill(hot);
                    let u = fill.to_srgba_unmultiplied();
                    let a = u[3] as f64 / 255.0;
                    let over = |photo: f64| {
                        let m = |c: u8| (c as f64 * a + photo * (1.0 - a)).round() as u8;
                        Color32::from_rgb(m(u[0]), m(u[1]), m(u[2]))
                    };
                    let c = photo_chip_text();
                    let n = if hot { "PHOTO_CHIP_TEXT / PHOTO_CHIP_HOT+photo" } else { "PHOTO_CHIP_TEXT / PHOTO_CHIP+photo" };
                    checks.push((n.into(), ratio(c, over(0.0)).min(ratio(c, over(255.0))), 4.5));
                    if !hot {
                        // colour label line under a filmstrip photo (strip_marks::paint_label, `label_on`): on every cell ground
                        for l in 1..=5u8 {
                            for (g, gn) in [(PANEL(), "PANEL"), (crate::strip_cell_fill(false, false, true), "STRIP_HOVER"), (crate::strip_cell_fill(false, true, false), "STRIP_PICKED"), (crate::strip_cell_fill(true, false, false), "STRIP_ACTIVE")] {
                                let g = if g.a() == 0 { PANEL() } else { g };
                                checks.push((format!("STRIP_LABEL_{l} / {gn}"), ratio(label_on(l, g), g), 3.0));
                            }
                        }
                        // info bar of the filmstrip (strip_marks.rs): its symbols on every cell ground
                        for (bright, name) in [(false, "STRIP_BAR"), (true, "STRIP_BAR_BRIGHT")] {
                            let c = crate::strip_marks::bar_color(bright);
                            for (g, gn) in [(PANEL(), "PANEL"), (crate::strip_cell_fill(false, false, true), "STRIP_HOVER"), (crate::strip_cell_fill(false, true, false), "STRIP_PICKED"), (crate::strip_cell_fill(true, false, false), "STRIP_ACTIVE")] {
                                if bright || gn == "PANEL" {
                                    checks.push((format!("{name} / {gn}"), ratio(c, g), 3.0));
                                }
                            }
                        }
                    }
                }
                {
                    // mini tone equalizer on the photo: its bars through the info box over a black and a white photo
                    let fill = info_box_fill();
                    let a = fill.a() as f64 / 255.0;
                    let over = |photo: f64| {
                        let m = |c: u8| (c as f64 * a + photo * (1.0 - a)).round() as u8;
                        Color32::from_rgb(m(fill.r()), m(fill.g()), m(fill.b()))
                    };
                    let (bar, hot) = teq_bars();
                    for (n, c) in [("TEQ_BAR", bar), ("TEQ_BAR_HOT", hot)] {
                        checks.push((format!("{n} / INFO_BOX+photo"), ratio(c, over(0.0)).min(ratio(c, over(255.0))), 3.0));
                    }
                    checks.push(("TEQ_BAR_HOT / TEQ_BAR".into(), ratio(hot, bar), 1.3));
                }
                // measuring displays: curves, clipping marks and labels against their ground
                for (k, c) in HIST_CHANNELS().into_iter().enumerate() {
                    checks.push((format!("HIST_{} / SCOPE_BG", ["R", "G", "B"][k]), ratio(c, SCOPE_BG()), 3.0));
                }
                {
                    // readout box of the display (hist_readout.rs): info box text over the display ground, the
                    // channel dots ≥ 3:1 as graphics
                    let fill = info_box_fill();
                    let u = fill.to_srgba_unmultiplied();
                    let a = u[3] as f64 / 255.0;
                    let over = |g: Color32| {
                        let m = |c: u8, b: u8| (c as f64 * a + b as f64 * (1.0 - a)).round() as u8;
                        Color32::from_rgb(m(u[0], g.r()), m(u[1], g.g()), m(u[2], g.b()))
                    };
                    for (gn, g) in [("SCOPE_BG", SCOPE_BG()), ("IMAGE_BG", IMAGE_BG())] {
                        checks.push((format!("HIST_READOUT_TEXT / INFO_BOX+{gn}"), ratio(info_box_text().0, over(g)), 4.5));
                        for (k, c) in HIST_CHANNELS().into_iter().enumerate() {
                            checks.push((format!("HIST_READOUT_DOT_{} / INFO_BOX+{gn}", ["R", "G", "B"][k]), ratio(c, over(g)), 3.0));
                        }
                        checks.push((format!("SCOPE_CLIP_RAW_TEXT / INFO_BOX+{gn}"), ratio(SCOPE_CLIP_RAW_TEXT(), over(g)), 4.5));
                    }
                }
                checks.push(("CLIP_LIT / SCOPE_BG".into(), ratio(clip_triangle(true), SCOPE_BG()), 3.0));
                {
                    // clipping rings of the pointer dots on their dark halo over the display ground
                    let h = SCOPE_CLIP_HALO().to_srgba_unmultiplied();
                    let a = h[3] as f64 / 255.0;
                    let g = SCOPE_BG();
                    let m = |c: u8, b: u8| (c as f64 * a + b as f64 * (1.0 - a)).round() as u8;
                    let halo = Color32::from_rgb(m(h[0], g.r()), m(h[1], g.g()), m(h[2], g.b()));
                    checks.push(("SCOPE_CLIP_DISPLAY / HALO+SCOPE_BG".into(), ratio(SCOPE_CLIP_DISPLAY(), halo), 3.0));
                    checks.push(("SCOPE_CLIP_RAW / HALO+SCOPE_BG".into(), ratio(SCOPE_CLIP_RAW(), halo), 3.0));
                    checks.push(("SCOPE_CLIP_DISPLAY / SCOPE_CLIP_RAW".into(), ratio(SCOPE_CLIP_DISPLAY(), SCOPE_CLIP_RAW()), 1.5));
                }
                checks.push(("HIST_SDR_WHITE / SCOPE_BG".into(), ratio(HIST_SDR_WHITE(), SCOPE_BG()), 3.0));
                // glowing areas on the photo: visible over a dark photo, and the three steps apart from each other
                let glow = GLOW_LEVELS();
                for (k, c) in glow.iter().enumerate() {
                    checks.push((format!("GLOW_{k} / photo-black"), ratio(*c, Color32::BLACK), 3.0));
                }
                checks.push(("GLOW_0 / GLOW_1".into(), ratio(glow[0], glow[1]), 1.3));
                checks.push(("GLOW_1 / GLOW_2".into(), ratio(glow[1], glow[2]), 1.3));
                checks.push(("SCOPE_LABEL / SCOPE_BG".into(), ratio(scope_gray(0xc4), SCOPE_BG()), 4.5));
                checks.push(("SCOPE_RIM / SCOPE_BG".into(), ratio(scope_gray(0x70), SCOPE_BG()), 3.0));
                if t == 2 {
                    // light theme: the vectorscope/parade ink at full density
                    for (k, l) in [[1.0f32, 0.32, 0.30], [0.35, 1.0, 0.40], [0.38, 0.55, 1.0]].into_iter().enumerate() {
                        let p = scope_pixel(Theme::Light, l);
                        let a = p.a() as f64 / 255.0;
                        let g = SCOPE_BG();
                        let m = |pc: u8, gc: u8| (pc as f64 + gc as f64 * (1.0 - a)).round().min(255.0) as u8;
                        let c = Color32::from_rgb(m(p.r(), g.r()), m(p.g(), g.g()), m(p.b(), g.b()));
                        checks.push((format!("SCOPE_INK_{} / SCOPE_BG", ["R", "G", "B"][k]), ratio(c, g), 3.0));
                    }
                }
                let mode = if hc { "Hoch" } else { "Standard" };
                for (pair, w, min) in checks {
                    let ok = w >= min;
                    table += &format!("| {tn} | {mode} | {pair} | {w:.2} | {min} {} |\n", if ok { "" } else { "✗" });
                    let key = format!("{tn}/{mode} {}", pair.split(' ').next().unwrap());
                    if !ok {
                        failures.push(format!("{key}: {w:.2} < {min}"));
                    }
                }
            }
        }
        set_test_theme(None);
        println!("{table}");
        assert!(failures.is_empty(), "contrast below WCAG: {failures:#?}");
    }
}

#[cfg(test)]
mod value_edge_tests {
    use super::*;

    /// All slider kinds of a panel end their values at the same right edge, whatever the width of the value, a
    /// switch in the name line, the decimals or the disabled state.
    #[test]
    fn values_share_one_right_edge() {
        let ctx = egui::Context::default();
        VALUE_EDGES.with(|v| v.borrow_mut().clear());
        let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 900.0))), ..Default::default() }, |ui| {
            egui::CentralPanel::default().show_inside(ui, |ui| {
                let mut a = 0.0;
                slider(ui, "Belichtung", &mut a, -5.0..=5.0, 0.0, 0.01);
                let mut b = -12.5;
                slider(ui, "Kontrast", &mut b, -100.0..=100.0, 0.0, 0.1);
                let mut c = 2.0;
                let top = ui.cursor().top();
                let left = ui.cursor().left();
                let cell = slider_switch_cell(ui.painter(), left, top, "HDR-Leuchtkraft", true);
                ui.add_enabled_ui(false, |ui| slider_hint_switch(ui, "HDR-Leuchtkraft", &mut c, 0.0..=4.0, 2.0, 0.1, "", cell));
                let mut d = 100.0;
                slider(ui, "Körnung", &mut d, 0.0..=100.0, 0.0, 1.0);
                let mut e = 0u8;
                steps(ui, "Rauschbremse", &mut e, &[(0, "Aus"), (1, "Farbe"), (2, "Farbe + Korn")], 0, "");
                let mut h = [10.0, 40.0];
                hue_range(ui, "Bereich", &mut h, [10.0, 40.0], 5.0, |_| Color32::GRAY, "");
                let mut on = true;
                choice_state(ui, "Binning", "×4", &mut on, &[(false, "Aus"), (true, "An")], "");
            });
        });
        let edges = VALUE_EDGES.with(|v| v.borrow().clone());
        assert_eq!(edges.len(), 7, "{edges:?}");
        for e in &edges {
            assert!((e - edges[0]).abs() < 0.5, "value edges differ: {edges:?}");
        }
    }
}

#[cfg(test)]
mod segment_tests {
    use super::segment_widths;

    #[test]
    fn labeled_segment_row_breaks_only_when_too_narrow() {
        use super::seg_row_fits;
        // label 96 + two segments of 60 and 70 text at 4 pt padding each side = 242
        assert!(seg_row_fits(96.0, &[60.0, 70.0], 242.0));
        assert!(!seg_row_fits(96.0, &[60.0, 70.0], 241.0));
    }

    #[test]
    fn segments_never_exceed_the_room() {
        let t = [30.0, 40.0, 50.0];
        assert_eq!(segment_widths(&t, 10.0, 500.0), vec![50.0, 60.0, 70.0], "room enough: as before");
        let w = segment_widths(&t, 10.0, 150.0);
        assert!(w.iter().sum::<f32>() <= 150.0 && w[0] >= 30.0, "less padding first: {w:?}");
        let w = segment_widths(&t, 10.0, 90.0);
        assert!(w.iter().sum::<f32>() <= 90.0, "then narrower: {w:?}");
    }
}

#[cfg(test)]
mod track_tests {
    use super::*;

    #[test]
    fn log_track_steps_by_the_same_factor() {
        // 4 … 150: the middle of the track is the geometric mean
        let mid = track_v(0.5, 4.0, 150.0, true);
        assert!((mid - (4.0f64 * 150.0).sqrt()).abs() < 1e-9);
        for v in [4.0, 10.0, 24.0, 150.0] {
            assert!((track_v(track_t(v, 4.0, 150.0, true), 4.0, 150.0, true) - v).abs() < 1e-9);
        }
        // linear stays linear
        assert!((track_t(77.0, 4.0, 150.0, false) - 0.5).abs() < 1e-9);
    }
}

#[cfg(test)]
mod caret_tests {
    use super::*;

    /// Paints `f` in one frame at 2× and returns the left edge of the ink it produced (vertices of the glyph quads, whose
    /// texels are the rasterised glyph) in points, and the colours of those vertices.
    fn ink_left_of(f: impl Fn(&egui::Painter)) -> (f32, Vec<Color32>) {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(2.0);
        load_fonts(&ctx);
        let input = || egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 100.0))), ..Default::default() };
        // the first frame only loads the fonts
        let _ = ctx.run_ui(input(), |_| {});
        let out = ctx.run_ui(input(), |ui| f(ui.painter()));
        let mut left = f32::INFINITY;
        let mut colours = Vec::new();
        for p in ctx.tessellate(out.shapes, 2.0) {
            if let egui::epaint::Primitive::Mesh(m) = p.primitive {
                for v in &m.vertices {
                    left = left.min(v.pos.x);
                    colours.push(v.color);
                }
            }
        }
        (left, colours)
    }

    /// The visible caret of a fold row starts at the row's left edge (1.8.0-test.9: the Phosphor glyph centred in its
    /// box stood about 6 pt right of the names of the sliders around it), open and closed, at every glyph size used.
    #[test]
    fn fold_caret_ink_starts_at_the_left_edge() {
        for size in [9.0, FOLD_CARET_SIZE, 11.0] {
            for open in [false, true] {
                let colour = Color32::from_rgb(0x8a, 0x64, 0x18);
                let (left, colours) = ink_left_of(|p| {
                    paint_fold_caret(p, 40.0, 50.0, size, open, colour);
                });
                // one physical pixel at 2×
                assert!((left - 40.0).abs() <= 0.5, "size {size} open {open}: ink starts at {left}");
                // painted in the colour asked for (the glyph is laid out once in a neutral one)
                assert!(!colours.is_empty() && colours.iter().all(|c| *c == colour), "size {size} open {open}: {colours:?}");
            }
        }
    }

    /// The title after the caret stands at the same place open and closed, the old distance after the visible ▸.
    #[test]
    fn fold_title_does_not_move_with_the_caret() {
        let ctx = egui::Context::default();
        load_fonts(&ctx);
        let _ = ctx.run_ui(egui::RawInput::default(), |_| {});
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            let p = ui.painter();
            let closed = paint_fold_caret(p, 10.0, 20.0, FOLD_CARET_SIZE, false, Color32::WHITE);
            let open = paint_fold_caret(p, 10.0, 20.0, FOLD_CARET_SIZE, true, Color32::WHITE);
            assert_eq!(closed, open);
            let gap = closed - 10.0;
            assert!((10.0..=14.0).contains(&gap), "title {gap} pt after the caret's left edge");
        });
    }
}

#[cfg(test)]
mod more_button_tests {
    use super::*;

    /// Issue #50: the "more" cell keeps its id, so its open menu survives whatever was drawn before it.
    #[test]
    fn more_button_id_does_not_depend_on_earlier_widgets() {
        let ctx = egui::Context::default();
        let mut ids = Vec::new();
        for before in [0, 1, 4, 9] {
            let _ = ctx.run_ui(Default::default(), |ui| {
                for _ in 0..before {
                    ui.label("x");
                }
                ui.scope(|ui| {
                    ids.push(more_button(ui).id);
                });
            });
        }
        assert!(ids.windows(2).all(|w| w[0] == w[1]), "{ids:?}");
        assert_eq!(ids[0], more_button_id());
        // its menu is remembered under the id the helper looks at
        assert!(!more_menu_open(&ctx));
        egui::Popup::open_id(&ctx, more_button_id().with("popup"));
        assert!(more_menu_open(&ctx));
    }
}
