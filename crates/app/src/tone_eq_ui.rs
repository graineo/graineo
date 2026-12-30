//! Section "Tonwert-Equalizer" in Edit (category "Licht & Farbe"): the main slider "Ausgleich" (highlights are never
//! touched when brightening, deep shadows never when darkening), below it a graph of the nine zones −8 … 0 EV, a value
//! row for the selected zone and a block with the mask settings (smoothing, edges, exposure, contrast, "Maske"). Calculation in
//! `develop::tone_eq`; acts for Sigma and all other cameras alike.
//!
//! The graph shows the correction that acts: the base shape of the main slider plus the zone curve, drawn exactly as
//! the calculation interpolates it ([`Curve`]); the base shape alone dashed, behind both the histogram of the zone
//! brightness of the photo (the same mask and exposure offset the equalizer uses, collected while the preview is
//! rendered, see `develop::tone_eq::collect`). Every interaction changes only the zone values (stored as before in
//! `zones`), never the main slider. The mouse wheel is never taken: it scrolls the panel. Nothing is selected until a
//! click or a drag selects a point (gold); dragging moves it relative to where it was grabbed (⇧ fine, catches at 0),
//! ↑/↓ step it (⇧ coarse, ⌥ fine), ←/→ select the neighbour, a double-click on the point sets it to 0 and a
//! double-click on the value rows opens a number field. Esc, a click outside the graph, another photo or a collapsed
//! section end the selection. Graph after the tone equalizer of darktable
//! (Aurélien Pierre); own implementation.
//!
//! While the graph is on screen, the pointer over the photo is marked in it (after darktable): the zone the pixel
//! under the pointer falls into is lit, a line stands at its exact zone brightness with the value in EV. It is the
//! brightness the equalizer works with (mask, exposure offset, compensation), read from a coarse map collected with
//! the zone histogram ([`develop::tone_eq::ZoneMap`]); hovering never renders.
//!
//! "Tonwerte am Bild einstellen" (button beside "Maske", T): a mode in which the photo itself adjusts the zones.
//! A notched mouse wheel over the photo raises or lowers the zone under the pointer (⇧ fine), a click and a vertical
//! drag does the same (the zone is fixed when the button goes down); two fingers on a trackpad keep panning and
//! zooming the view. Clicks and drags no longer pan or zoom in the mode. A pointer ring marks the spot; when the graph
//! is not fully visible in the panel (section collapsed, scrolled away, another tool), a mini equalizer in the lower
//! left of the photo shows the zones and the one under the pointer. Esc, T, the button, another photo or another view
//! end the mode. One drag or one wheel swing is one step of the history.
//!
//! The section sits in Edit and not in the tool rail: it has no interaction in the image (sliders belong to a
//! category, the rail is for tools). For the same reason a click into the photo does not pick a zone: clicks in the
//! photo already belong to zoom, the colour picker and the tools of the rail.

use crate::sections::Section;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use sysdirs::clock::Instant;

use develop::tone_eq::{balance_ev, Curve, ToneEq, ZoneMap, HIST_BINS, HIST_MIN_EV, HIST_PER_EV, MAX_EV, ZONES, ZONE_EV};
use develop::Settings;
use eframe::egui::{self, Stroke};

use crate::drag_keys::Grab;
use crate::drawn_pass::recent;
use crate::lr;

/// Title of the section (also the key of its help card and of the copy group).
pub const TITLE: &str = "Tonwert-Equalizer";

/// Names of the zones (fixed, short: they are in EV, the same in every language).
const ZONE_LABELS: [&str; ZONES] = ["−8 EV", "−7 EV", "−6 EV", "−5 EV", "−4 EV", "−3 EV", "−2 EV", "−1 EV", "0 EV"];

/// Hint of the main slider (also selects the help card of the section, see `help.rs`).
pub const BALANCE_HINT: &str = "+ hellt Schatten auf, Lichter bleiben · − dunkelt Lichter ab, Schatten bleiben";
/// Hint of the mask sliders (selects the help card of the mask, see `help.rs`).
const SMOOTHING_HINT: &str = "Größe der Maskenflächen in % der langen Bildkante";
const EDGES_HINT: &str = "Wie eng die Maske Kanten folgt – höher: weniger Lichthöfe";
const MASK_EXPOSURE_HINT: &str = "Maskenhelligkeit verschieben";
const MASK_CONTRAST_HINT: &str = "Maskenhelligkeit um −4 EV spreizen";

/// The section (the same for Sigma and other cameras). `off`: its on/off switch (`Bypass::tone_eq`).
pub fn section(ui: &mut egui::Ui, s: &mut Settings, index: usize, off: &mut bool) {
    debug_assert_eq!(ZONE_EV.len(), ZONES);
    let d = ToneEq::default();
    test_preset(s);
    let changed = s.tone_eq != d || s.tone_eq_mask;
    let open = engine::env::var_os("GRAINEO_TONE_EQ_OPEN").is_some();
    let reset = Section::new(TITLE).default_open(open).changed(changed).switch(off).show(ui, |ui| {
        crate::slider_registry::draw(ui, "tone_equalizer.amount", s, None);
        ui.add_space(4.0);
        graph(ui, s, index);
        ui.add_space(4.0);
        mask_rows(ui, s, &d, index);
    }).reset;
    if reset {
        s.tone_eq = d;
        s.tone_eq_mask = false;
    }
}

/// The mask block below the graph: left a 2 × 2 grid of four equally long short sliders (smoothing
/// | edges, mask exposure | contrast; name above the track, value right-aligned), right a narrow column with the two
/// symbol buttons "Tonwerte am Bild einstellen" (T) and "Maske zeigen" side by side, level with the first slider row,
/// and "Anpassen" (fit exposure and contrast to the photo's zone histogram, one ⌘Z) as wide as both below them, level
/// with the second row. Their explanation is in the help card of the section.
fn mask_rows(ui: &mut egui::Ui, s: &mut Settings, d: &ToneEq, index: usize) {
    let width = ui.available_width();
    let gap = 10.0;
    let font = egui::TextStyle::Button.resolve(ui.style());
    let fit_w = ui.fonts_mut(|f| f.layout_no_wrap(crate::tr("Anpassen").to_owned(), font, lr::TEXT()).size().x) + 20.0;
    let col_w = (2.0 * ICON_BUTTON.x + ICON_GAP).max(fit_w);
    let icon_w = (col_w - ICON_GAP) / 2.0;
    let slider_w = ((width - col_w - 3.0 * gap) / 2.0).max(40.0);
    let (block, _) = ui.allocate_exact_size(egui::vec2(width, 2.0 * MASK_ROW_HEIGHT), egui::Sense::hover());
    let cell = |col: usize, row: usize| egui::Rect::from_min_size(egui::pos2(block.left() + col as f32 * (slider_w + gap), block.top() + row as f32 * MASK_ROW_HEIGHT), egui::vec2(slider_w, MASK_ROW_HEIGHT));
    if mini_slider(ui, cell(0, 0), "Glättung", &mut s.tone_eq.smoothing, 1.0..=25.0, d.smoothing, 0.5, 1, SMOOTHING_HINT) {
        s.tone_eq.smoothing = (s.tone_eq.smoothing / 0.5).round() * 0.5;
    }
    mini_slider(ui, cell(1, 0), "Kanten", &mut s.tone_eq.edges, 0.0..=1.0, d.edges, 0.01, 2, EDGES_HINT);
    mini_slider(ui, cell(0, 1), "Belichtung", &mut s.tone_eq.mask_exposure, -6.0..=6.0, d.mask_exposure, 0.05, 2, MASK_EXPOSURE_HINT);
    mini_slider(ui, cell(1, 1), "Kontrast", &mut s.tone_eq.mask_contrast, develop::tone_eq::MASK_CONTRAST_MIN..=develop::tone_eq::MASK_CONTRAST_MAX, d.mask_contrast, 0.01, 2, MASK_CONTRAST_HINT);
    let col_x = block.right() - col_w;
    // the symbols: their top on the line of the first slider row's top
    let size = egui::vec2(icon_w, ICON_BUTTON.y);
    let k = egui::Rect::from_min_size(egui::pos2(col_x, block.top()), size);
    let tip = lr::with_shortcut("Tonwerte am Bild einstellen", ADJUST_SHORTCUT);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(k));
    if lr::icon_button_sized(&mut child, lr::Icon::Target, adjust_on(), &tip, size, 15.0) {
        toggle_adjust(ui.ctx(), index);
    }
    let m = egui::Rect::from_min_size(egui::pos2(k.right() + ICON_GAP, block.top()), size);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(m));
    if lr::icon_button_sized(&mut child, lr::Icon::CircleHalf, s.tone_eq_mask, "Maske zeigen: Zonen als Graustufen, Schwarz = −8 EV, Weiß = 0 EV", size, 15.0) {
        s.tone_eq_mask = !s.tone_eq_mask;
    }
    // "Anpassen": its top on the line of the second slider row's top
    let t = egui::Rect::from_min_size(egui::pos2(col_x, block.top() + MASK_ROW_HEIGHT), egui::vec2(col_w, 24.0));
    let hist = state().hist.as_ref().filter(|(i, _)| *i == index).map(|(_, h)| h.clone());
    // test aid (own data folder only): GRAINEO_TONE_EQ_FIT=<s> presses the button once after s seconds
    static HOOK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let hook = engine::env::var_os("GRAINEO_DATA_DIR").is_some()
        && engine::env::var("GRAINEO_TONE_EQ_FIT").ok().and_then(|v| v.parse::<f64>().ok()).is_some_and(|sec| ui.input(|i| i.time) >= sec)
        && hist.is_some()
        && !HOOK.swap(true, Ordering::Relaxed);
    let r = ui
        .add_enabled_ui(hist.is_some(), |ui| {
            ui.put(t, |ui: &mut egui::Ui| lr::secondary_button_min(ui, None, "Anpassen", col_w))
        })
        .inner;
    lr::hover_tip(ui, &r, if hist.is_some() { "Maske an den Helligkeitsumfang des Fotos anpassen" } else { "Wartet auf das Histogramm des Fotos" });
    if r.clicked() || hook {
        if let Some((e, c)) = hist.as_deref().and_then(|h| develop::tone_eq::fit_mask(h, &s.tone_eq)) {
            s.tone_eq.mask_exposure = e;
            s.tone_eq.mask_contrast = c;
            crate::history::reset_gesture();
            // the histogram belongs to the old compensation: wait for the next one before fitting again
            state().hist = None;
        }
    }
}

/// Short slider for the mask row: name above the track (cut with "…" if the column is too narrow), value right of
/// the name, track below; drag to change, double-click for the default. Number format as the other sliders.
#[allow(clippy::too_many_arguments)]
fn mini_slider(ui: &mut egui::Ui, rect: egui::Rect, label: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, default: f32, step: f32, decimals: usize, hint: &str) -> bool {
    let (lo, hi) = (*range.start(), *range.end());
    let resp = ui.interact(rect, egui::Id::unique(("tone-eq-mini", label)), egui::Sense::click_and_drag());
    let before = *value;
    let track_y = rect.bottom() - 7.0;
    let (x0, x1) = (rect.left() + 4.0, rect.right() - 4.0);
    if resp.double_clicked() {
        *value = default;
        crate::history::reset_gesture();
    } else if resp.drag_started() || resp.clicked() {
        if let Some(q) = ui.input(|i| i.pointer.interact_pos()) {
            let t = ((q.x - x0) / (x1 - x0)).clamp(0.0, 1.0);
            *value = (((lo + t * (hi - lo)) / step).round() * step).clamp(lo, hi);
        }
        let start = crate::drag_keys::Steps::new(f64::from(*value), crate::drag_keys::fine(ui));
        ui.data_mut(|d| d.insert_temp(resp.id, start));
    } else if resp.dragged() {
        *value = lr::drag_steps(ui, &resp, resp.id, f64::from(*value), x1 - x0, crate::drag_keys::fine(ui), f64::from(step), f64::from(lo)..=f64::from(hi), false) as f32;
    }
    let painter = ui.painter_at(rect);
    let font = egui::FontId::proportional(lr::UI_SIZE - 1.0);
    let val = number(*value, decimals);
    // name and value coloured like every slider: dimmed, brighter when adjusted, bright on hover and drag
    let color = lr::slider_text_color(ui.is_enabled(), resp.hovered() || resp.dragged(), (*value - default).abs() > step * 0.05);
    let val_g = painter.layout_no_wrap(val, font.clone(), color);
    let name_w = (rect.width() - val_g.size().x - 6.0).max(10.0);
    let name = lr::middle_ellipsis_font(&painter, crate::tr(label), &font, name_w);
    painter.text(egui::pos2(rect.left(), rect.top() + 7.0), egui::Align2::LEFT_CENTER, name, font, color);
    painter.galley(egui::pos2(rect.right() - val_g.size().x, rect.top() + 7.0 - val_g.size().y / 2.0), val_g, color);
    painter.hline(x0..=x1, track_y, Stroke::new(2.0, crate::lr::gray(0x44)));
    let x = x0 + (*value - lo) / (hi - lo) * (x1 - x0);
    painter.rect_filled(egui::Rect::from_center_size(egui::pos2(x, track_y), egui::vec2(3.0, 10.0)), 1.0, crate::lr::gray(0xd8));
    if !resp.dragged() {
        lr::hover_tip(ui, &resp, hint);
    }
    *value != before
}

/// Height of the graph (fixed: no layout jump with or without histogram).
const GRAPH_HEIGHT: f32 = 132.0;
/// Height of the EV scale below the graph.
const SCALE_HEIGHT: f32 = 14.0;
/// Shown range of zone brightness in EV: half a zone beyond the outer points.
const SHOW_MIN: f32 = -8.5;
const SHOW_MAX: f32 = 0.5;
/// Shown range of the correction in EV (main slider and zones together; beyond it the line is clipped).
const SHOW_RANGE: f32 = 3.0;
/// Steps of the arrow keys in EV: plain, with ⇧ and with ⌥.
const KEY_STEP: f32 = 0.05;
const BIG_STEP: f32 = 0.25;
const FINE_STEP: f32 = 0.01;
/// Dragging with ⇧: the point moves a fifth of the pointer movement.
const FINE_FACTOR: f32 = 0.2;
/// Dragging without ⇧ catches the value at 0 within this distance (EV).
const ZERO_CATCH: f32 = 0.04;
/// Height of the two value lines below the graph.
const VALUE_HEIGHT: f32 = 34.0;
/// Height of the mask row.
const MASK_ROW_HEIGHT: f32 = 30.0;

/// Zone histogram of the open photo and when the graph was last drawn (the render job collects the histogram only
/// while the graph is on screen).
struct GraphState {
    drawn: Option<Instant>,
    /// photo index and histogram (bins of `develop::tone_eq::hist_bin`)
    hist: Option<(usize, Vec<u32>)>,
    /// photo for which a render was already requested to collect the histogram (never twice in a row)
    requested: Option<usize>,
    /// photo index and zone map collected with the histogram
    map: Option<(usize, std::sync::Arc<ZoneMap>)>,
    /// pass in which the graph was last drawn, and whether it was (partly / fully) inside the visible part of the panel
    graph_pass: u64,
    visible: bool,
    full_visible: bool,
    /// zone brightness under the pointer over the photo: photo index, EV and the pass that set it
    pointer: Option<(usize, f32, u64)>,
    /// the line in the graph glides towards that brightness (scope_pointer.rs: spring, dead zone, fades)
    glide: crate::scope_pointer::Glide<1>,
}

static STATE: Mutex<GraphState> = Mutex::new(GraphState { drawn: None, hist: None, requested: None, map: None, graph_pass: 0, visible: false, full_visible: false, pointer: None, glide: crate::scope_pointer::Glide::new(GLIDE_DEAD_EV) });

/// Dead zone of the glided pointer line in EV (about the 0.75 of 255 of the scope marks over the shown range).
const GLIDE_DEAD_EV: f32 = 0.025;

fn state() -> std::sync::MutexGuard<'static, GraphState> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Is the graph on screen (drawn in the last two seconds) or the photo mode on? Then the preview render collects the
/// zone histogram and the zone map.
pub fn graph_wanted() -> bool {
    state().drawn.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) || adjust_on()
}

/// Was the graph drawn in this or the previous pass and (partly or, with `full`, completely) visible in the panel?
/// The panel is drawn before the photo, so the photo sees the state of this frame; a collapsed section, another tool
/// or another view leaves the pass behind.
fn graph_seen(ctx: &egui::Context, st: &GraphState, full: bool) -> bool {
    recent(st.graph_pass, ctx.cumulative_pass_nr()) && if full { st.full_visible } else { st.visible }
}

/// Result of the preview render: the zone histogram and zone map of photo `index` (`None`: not available for this
/// view; what belongs to another photo is dropped then).
pub fn store_hist(index: usize, hist: Option<Vec<u32>>, map: Option<ZoneMap>) {
    let mut st = state();
    match hist {
        Some(h) if h.len() == HIST_BINS => st.hist = Some((index, h)),
        _ => {
            if st.hist.as_ref().is_some_and(|(i, _)| *i != index) {
                st.hist = None;
            }
        }
    }
    match map {
        Some(m) => st.map = Some((index, std::sync::Arc::new(m))),
        None => {
            if st.map.as_ref().is_some_and(|(i, _)| *i != index) {
                st.map = None;
            }
        }
    }
}

/// The pointer over photo `index`: `at` is its position in the whole uncropped image as fractions of width and height
/// (`None`: not over the photo, or the photo shows something else, e.g. a comparison or the crop tool), `span` the
/// size of [`crate::scope_pointer::SPAN_PT`] screen points in the same fractions. Looks up the zone brightness there
/// (mean of that neighbourhood, so texture and noise do not make it jump) while the graph is on screen or the photo
/// mode is on; called every frame the photo is drawn.
pub fn photo_pointer(ctx: &egui::Context, index: usize, at: Option<[f32; 2]>, span: [f32; 2]) {
    let at = test_pointer().or(at);
    let mut st = state();
    let shown = graph_seen(ctx, &st, false) || adjust_on();
    let ev = at.filter(|_| shown).and_then(|[u, v]| st.map.as_ref().filter(|(i, _)| *i == index).and_then(|(_, m)| map_mean(m, u, v, span)));
    let before = st.pointer.map(|(i, e, _)| (i, e));
    st.pointer = ev.map(|e| (index, e, ctx.cumulative_pass_nr()));
    // the panel is drawn before the photo: show a change in the next frame
    if st.pointer.map(|(i, e, _)| (i, e)) != before {
        ctx.request_repaint();
    }
}

/// Zone brightness under the pointer over photo `index`, if the photo set it in this or the previous pass.
fn pointer_ev(ctx: &egui::Context, index: usize) -> Option<f32> {
    let pass = ctx.cumulative_pass_nr();
    state().pointer.filter(|(i, _, p)| *i == index && pass.saturating_sub(*p) <= 1).map(|(_, e, _)| e)
}

/// Mean zone brightness of the neighbourhood `span` (fractions of the image) around u,v: 5×5 samples of the map
/// (the map is finer than a screen point at fit, so this is the mean of the cells under the span).
fn map_mean(m: &ZoneMap, u: f32, v: f32, span: [f32; 2]) -> Option<f32> {
    m.at(u, v)?;
    let (mut sum, mut n) = (0.0f32, 0u32);
    for j in -2..=2 {
        for i in -2..=2 {
            if let Some(e) = m.at((u + span[0] * i as f32 / 4.0).clamp(0.0, 1.0), (v + span[1] * j as f32 / 4.0).clamp(0.0, 1.0)) {
                sum += e;
                n += 1;
            }
        }
    }
    (n > 0).then(|| sum / n as f32)
}

/// Exact brightness for the marker ("−3,42 EV"); the unit is the same in every language, as on the scale.
fn ev_text(ev: f32) -> String {
    let v = (ev * 100.0).round() / 100.0;
    if v < 0.0 { format!("−{} EV", number(v, 2)) } else { format!("{} EV", number(v, 2)) }
}

/// Should the open photo be rendered once more to collect the zone histogram (graph shown, none for this photo yet)?
/// Answers `true` only once per photo.
pub fn needs_render(index: usize) -> bool {
    let mut st = state();
    let shown = st.drawn.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) || adjust_on();
    if !shown || st.hist.as_ref().is_some_and(|(i, _)| *i == index) || st.requested == Some(index) {
        return false;
    }
    st.requested = Some(index);
    true
}

/// Value as the sliders show it: decimal separator of the language ("5,0", "0,50" in German).
fn number(v: f32, places: usize) -> String {
    use crate::menu::i18n::DeComma;
    format!("{:.places$}", v.abs()).de_comma()
}

/// Signed value ("+1,10", "−0,50", "0,00" in German), with the typographic minus of the EV labels.
fn signed(v: f32) -> String {
    use crate::menu::i18n::DeComma;
    if v.abs() >= 0.005 { format!("{v:+.2}").replace('-', "−").de_comma() } else { number(0.0, 2) }
}

/// Histogram folded onto `columns` columns over the shown range (counts outside go to the outer columns).
fn columns(hist: &[u32], columns: usize) -> Vec<f32> {
    let mut out = vec![0f32; columns];
    for (i, &n) in hist.iter().enumerate() {
        let ev = HIST_MIN_EV + (i as f32 + 0.5) / HIST_PER_EV as f32;
        let t = ((ev - SHOW_MIN) / (SHOW_MAX - SHOW_MIN)).clamp(0.0, 0.9999);
        out[(t * columns as f32) as usize] += n as f32;
    }
    out
}

/// Index of the zone closest to brightness `ev`.
fn zone_at(ev: f32) -> usize {
    ((ev - ZONE_EV[0]).round().max(0.0) as usize).min(ZONES - 1)
}

fn clock() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// Does the graph have the keyboard focus (drawn with focus in this pass or the previous one)? Then the arrow keys
/// belong to it: the global arrow shortcuts (next/previous photo, preset cursor) leave them alone. Counted in passes:
/// a pause of the user draws no frames and must not hand the arrow keys back.
pub fn keyboard_focus(ctx: &egui::Context) -> bool {
    let f = FOCUS_PASS.load(Ordering::Relaxed);
    f != 0 && recent(f, ctx.cumulative_pass_nr())
}

/// Pass in which the graph last had the keyboard focus (0 = never or not in its last drawing).
static FOCUS_PASS: AtomicU64 = AtomicU64::new(0);

/// When Esc last ended the selection of a point (milliseconds since [`clock`]; 0 = never).
static ESC_MS: AtomicU64 = AtomicU64::new(0);

/// Did the graph just take Esc to end its selection? Then the global Esc (back to the grid, leave fullscreen) waits.
pub fn took_escape() -> bool {
    let f = ESC_MS.load(Ordering::Relaxed);
    f != 0 && clock().saturating_sub(f) < 300
}

/// Parse a typed value ("+1,25", "−0.5", "2").
fn parse_value(t: &str) -> Option<f32> {
    t.trim().replace('−', "-").replace(',', ".").trim_start_matches('+').parse::<f32>().ok().filter(|v| v.is_finite())
}

/// The graph: the correction that acts (main slider plus zones) over the zone histogram, the base shape of the main
/// slider dashed. Every interaction changes only zone values; moving a point takes its neighbours along by half (⌘:
/// only the point; between the zones the line is the curve the calculation uses).
pub(crate) fn graph(ui: &mut egui::Ui, s: &mut Settings, index: usize) {
    let width = ui.available_width();
    let (outer, _) = ui.allocate_exact_size(egui::vec2(width, GRAPH_HEIGHT + SCALE_HEIGHT), egui::Sense::hover());
    let rect = egui::Rect::from_min_size(outer.min, egui::vec2(width, GRAPH_HEIGHT));
    // fixed ID (the section header gets more controls on a change, an automatic ID would abort the drag)
    let id = egui::Id::unique("tone-eq-graph");
    let resp = ui.interact(rect, id, egui::Sense::click_and_drag());
    let painter = ui.painter_at(outer);
    let x_of = |ev: f32| rect.left() + (ev - SHOW_MIN) / (SHOW_MAX - SHOW_MIN) * rect.width();
    let ev_of = |x: f32| SHOW_MIN + (x - rect.left()) / rect.width() * (SHOW_MAX - SHOW_MIN);
    let y_of = |v: f32| rect.center().y - v / SHOW_RANGE * (rect.height() / 2.0 - 6.0);
    let v_of = |y: f32| (rect.center().y - y) / (rect.height() / 2.0 - 6.0) * SHOW_RANGE;
    // base shape of the main slider "Ausgleich" at zone brightness `ev` (a surface of that brightness: the pixel's own
    // brightness equals its zone); the zones add to it
    let amount = s.tone_eq.amount;
    let base = move |ev: f32| if amount == 0.0 { 0.0 } else { balance_ev(amount, ev, ev) };
    let sel_id = id.with("selected");
    let editing_id = egui::Id::unique("tone-eq-value-edit");
    let editing = ui.data(|d| d.get_temp::<String>(editing_id)).is_some();
    // the selected point lives only as long as the graph keeps the keyboard focus (or its number field is open), for
    // this photo, and while the graph stays on screen (a collapsed section or another view ends it)
    let prev: Option<Selection> = ui.data(|d| d.get_temp(sel_id));
    // "stayed on screen": drawn in the previous pass. Counted in passes, not in time: egui draws no frame while nothing
    // happens, so a pause of the user (holding a point still, resting before an arrow key) is no gap (before:
    // holding the button still dropped the point)
    let pass = ui.ctx().cumulative_pass_nr();
    let seen = {
        let st = state();
        st.drawn.is_some() && recent(st.graph_pass, pass)
    };
    {
        let mut st = state();
        st.drawn = Some(Instant::now());
        st.graph_pass = ui.ctx().cumulative_pass_nr();
        st.visible = ui.is_rect_visible(rect);
        // fully visible with the scale below (a point of tolerance: no flicker while the panel scrolls by fractions)
        st.full_visible = ui.clip_rect().expand(1.0).contains_rect(outer);
    }
    // the pixel under the pointer over the photo (zone brightness as the equalizer sees it)
    let photo_ev = pointer_ev(ui.ctx(), index);
    // the line, the lit zone and the ring glide calmly towards it (shared with the scope marks); the value text stays
    // exact (spatial mean, no lag), as the readout box of the scopes does
    let glided = {
        let now = ui.input(|i| i.time);
        let mut st = state();
        if st.glide.step(photo_ev.map(|e| [e]), now) {
            ui.ctx().request_repaint();
        }
        st.glide.value().map(|([e], a)| (e, photo_ev.or(st.glide.target().map(|[t]| t)).unwrap_or(e), a))
    };
    // a point held with the button down stays selected from the press to the release
    let held = resp.dragged() || resp.drag_stopped() || resp.is_pointer_button_down_on();
    let mut sel: Option<usize> = prev.and_then(|p| p.keep(index, seen, held));
    if let Some(z) = test_select() {
        // test aid: what a click on the point does (select it, focus the graph)
        sel = Some(z);
        ui.memory_mut(|m| m.request_focus(id));
    }
    // background, histogram, grid
    painter.rect_filled(rect, 0.0, lr::PANEL_DARK());
    let hist = state().hist.as_ref().filter(|(i, _)| *i == index).map(|(_, h)| h.clone());
    if let Some(h) = hist {
        let n = (rect.width() / 2.0).round().max(8.0) as usize;
        let cols = columns(&h, n);
        let max = cols.iter().copied().fold(1.0f32, f32::max);
        for (i, &v) in cols.iter().enumerate() {
            let hgt = (v / max).sqrt() * rect.height() * 0.9;
            if hgt < 0.5 {
                continue;
            }
            let x0 = rect.left() + rect.width() * i as f32 / n as f32;
            let x1 = rect.left() + rect.width() * (i + 1) as f32 / n as f32;
            painter.rect_filled(egui::Rect::from_min_max(egui::pos2(x0, rect.bottom() - hgt), egui::pos2(x1 + 0.3, rect.bottom())), 0.0, crate::lr::overlay(20));
        }
    }
    // the zone of the pixel under the pointer over the photo, lit behind grid and curve
    if let Some((ev, _, a)) = glided {
        let z = zone_at(ev.clamp(ZONE_EV[0], 0.0));
        let band = egui::Rect::from_x_y_ranges(x_of(ZONE_EV[z] - 0.5)..=x_of(ZONE_EV[z] + 0.5), rect.y_range());
        painter.rect_filled(band, 0.0, crate::lr::overlay(16).gamma_multiply(a));
    }
    let grid = Stroke::new(1.0, crate::lr::gray(0x2c));
    for ev in ZONE_EV {
        painter.vline(x_of(ev), rect.y_range(), grid);
    }
    for v in [-2.0, -1.0, 1.0, 2.0] {
        painter.hline(rect.x_range(), y_of(v), grid);
    }
    painter.hline(rect.x_range(), y_of(0.0), Stroke::new(1.0, crate::lr::gray(0x48)));
    // keyboard focus (arrow keys act only then): one step brighter than the normal frame
    let frame = if resp.has_focus() { crate::lr::gray(0x5a) } else { crate::lr::gray(0x4a) };
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0, frame), egui::StrokeKind::Inside);
    let small = egui::FontId::proportional(9.5);
    painter.text(egui::pos2(rect.left() + 3.0, y_of(2.0)), egui::Align2::LEFT_BOTTOM, "+2", small.clone(), lr::TEXT_DIM());
    painter.text(egui::pos2(rect.left() + 3.0, y_of(-2.0)), egui::Align2::LEFT_TOP, "−2", small.clone(), lr::TEXT_DIM());
    // EV scale below: −8 … 0 (highlights on the right)
    for ev in ZONE_EV {
        let t = if ev == 0.0 { "0 EV".to_string() } else { format!("−{}", -ev as i32) };
        let (x, align) = if ev == 0.0 { (outer.right(), egui::Align2::RIGHT_CENTER) } else { (x_of(ev), egui::Align2::CENTER_CENTER) };
        painter.text(egui::pos2(x, rect.bottom() + SCALE_HEIGHT / 2.0 + 1.0), align, t, small.clone(), lr::TEXT_DIM());
    }

    // interaction: the mouse wheel is never taken (it scrolls the panel); only a click or a drag selects a point and
    // only a selected point changes (drag, arrow keys, double-click, number field)
    let pointer = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()));
    let near = |q: egui::Pos2, zones: &[f32; ZONES]| -> Option<usize> {
        let i = zone_at(ev_of(q.x));
        (egui::pos2(x_of(ZONE_EV[i]), y_of(base(ZONE_EV[i]) + zones[i])).distance(q) <= 10.0).then_some(i)
    };
    let drag_id = id.with("drag");
    if resp.clicked() || resp.drag_started() || resp.double_clicked() {
        resp.request_focus();
        // the nearest point, or the zone under the pointer (a column is easy to hit)
        if let Some(q) = pointer {
            let z = near(q, &s.tone_eq.zones).unwrap_or_else(|| zone_at(ev_of(q.x)));
            sel = Some(z);
            if resp.drag_started() {
                // relative drag: the point never jumps to the pointer, it follows the movement from here (all zones
                // kept, so the neighbours that follow are moved from their own start values)
                let grab = Grab::new(s.tone_eq.zones, q.y, crate::drag_keys::fine(ui));
                ui.data_mut(|d| d.insert_temp(drag_id, grab));
            }
        }
    }
    if let Some(z) = sel {
        if resp.double_clicked() {
            if pointer.and_then(|q| near(q, &s.tone_eq.zones)) == Some(z) {
                s.tone_eq.zones[z] = 0.0;
                crate::history::reset_gesture();
            }
        } else if resp.dragged() {
            let grab: Option<Grab<[f32; ZONES]>> = ui.data(|d| d.get_temp(drag_id));
            if let (Some(mut grab), Some(q)) = (grab, ui.input(|inp| inp.pointer.interact_pos())) {
                let (fine, solo) = (crate::drag_keys::fine(ui), ui.input(|i| i.modifiers.command));
                let down = grab.moved(s.tone_eq.zones, q.y, fine, FINE_FACTOR);
                ui.data_mut(|d| d.insert_temp(drag_id, grab));
                let z0 = grab.from;
                let v = drag_value(z0[z], v_of(down) - v_of(0.0), fine);
                s.tone_eq.zones = with_neighbours(&z0, z, v - z0[z], !solo);
            }
        }
    }
    if resp.drag_stopped() {
        ui.data_mut(|d| d.remove::<Grab<[f32; ZONES]>>(drag_id));
    }
    // keyboard (only while the graph has the focus): ↑/↓ step the selected zone, ←/→ select the neighbour, Esc ends
    FOCUS_PASS.store(if resp.has_focus() { pass.max(1) } else { 0 }, Ordering::Relaxed);
    if resp.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(id, egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, escape: true, ..Default::default() }));
        let mut step = 0.0;
        let mut solo = false;
        let mut moved = 0i32;
        let mut esc = false;
        ui.input_mut(|i| {
            step += crate::color_band::vertical_arrow_steps(i, KEY_STEP, BIG_STEP, FINE_STEP);
            // ⌘: only this point, the neighbours stay
            while i.consume_key(egui::Modifiers::COMMAND, egui::Key::ArrowUp) {
                step += KEY_STEP;
                solo = true;
            }
            while i.consume_key(egui::Modifiers::COMMAND, egui::Key::ArrowDown) {
                step -= KEY_STEP;
                solo = true;
            }
            while i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight) {
                moved += 1;
            }
            while i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft) {
                moved -= 1;
            }
            esc = i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
        });
        if esc && !editing {
            sel = None;
            ESC_MS.store(clock(), Ordering::Relaxed);
            ui.memory_mut(|m| m.surrender_focus(id));
        } else if moved != 0 || step != 0.0 || sel.is_some() {
            // focus without a selection (reached with Tab): the arrow keys start at the middle zone
            let z = (sel.unwrap_or(ZONES / 2) as i32 + moved).clamp(0, ZONES as i32 - 1) as usize;
            sel = Some(z);
            if step != 0.0 {
                let v = snap(s.tone_eq.zones[z] + step);
                s.tone_eq.zones = with_neighbours(&s.tone_eq.zones, z, v - s.tone_eq.zones[z], !solo);
            }
        }
    } else if !editing && !resp.dragged() {
        // focus elsewhere (click outside the graph, another control, Tab): nothing stays selected
        sel = None;
    }
    ui.data_mut(|d| match sel {
        Some(zone) => {
            d.insert_temp(sel_id, Selection { index, zone });
        }
        None => {
            d.remove::<Selection>(sel_id);
        }
    });

    // the base shape of the main slider alone, dashed (what comes from "Ausgleich")
    let steps = (rect.width() / 2.0).max(16.0) as usize;
    let at = |k: usize| SHOW_MIN + (SHOW_MAX - SHOW_MIN) * k as f32 / steps as f32;
    if amount != 0.0 {
        let shape: Vec<egui::Pos2> = (0..=steps).map(|k| egui::pos2(x_of(at(k)), y_of(base(at(k).clamp(ZONE_EV[0], 0.0))))).collect();
        painter.extend(egui::Shape::dashed_line(&shape, Stroke::new(1.0, crate::lr::gray(0x80)), 4.0, 3.0));
    }
    // the correction that acts: main slider plus zones, exactly as calculated (flat beyond −8 and 0 EV)
    let curve = Curve::new(&s.tone_eq.zones);
    let line: Vec<egui::Pos2> = (0..=steps)
        .map(|k| {
            let ev = at(k).clamp(ZONE_EV[0], 0.0);
            egui::pos2(x_of(at(k)), y_of(base(ev) + curve.ev(ev)))
        })
        .collect();
    // the exact zone brightness under the pointer over the photo: a line and its value (below the curve)
    if let Some((ev, exact, a)) = glided {
        let x = x_of(ev.clamp(SHOW_MIN, SHOW_MAX));
        painter.vline(x, rect.y_range(), Stroke::new(1.0, crate::lr::gray(0xc8).gamma_multiply(a)));
        let (at, align) = if x > rect.center().x { (egui::pos2(x - 4.0, rect.top() + 3.0), egui::Align2::RIGHT_TOP) } else { (egui::pos2(x + 4.0, rect.top() + 3.0), egui::Align2::LEFT_TOP) };
        painter.text(at, align, ev_text(exact), small.clone(), lr::TEXT().gamma_multiply(a));
    }
    painter.add(egui::Shape::line(line, Stroke::new(1.5, lr::GOLD())));
    if let Some((ev, _, a)) = glided {
        // where the pixel sits on the correction
        let e = ev.clamp(ZONE_EV[0], 0.0);
        let c = egui::pos2(x_of(ev.clamp(SHOW_MIN, SHOW_MAX)), y_of(base(e) + curve.ev(e)));
        painter.circle_stroke(c, 4.0, Stroke::new(1.5, crate::lr::gray(0xf0).gamma_multiply(a)));
    }
    // the points (base shape plus zone value); the selected one gold, a hovered one lighter (display only)
    let hovered = if resp.hovered() && !resp.dragged() { pointer.and_then(|q| near(q, &s.tone_eq.zones)) } else { None };
    let hovered_col = if resp.hovered() { pointer.map(|q| zone_at(ev_of(q.x))) } else { None };
    for i in 0..ZONES {
        let c = egui::pos2(x_of(ZONE_EV[i]), y_of(base(ZONE_EV[i]) + s.tone_eq.zones[i]));
        if sel == Some(i) {
            painter.circle(c, 4.5, lr::GOLD(), Stroke::new(1.0, lr::PANEL_DARK()));
        } else {
            let fill = if hovered == Some(i) { crate::lr::gray(0xf0) } else { crate::lr::gray(0xb8) };
            painter.circle(c, 3.5, fill, Stroke::new(1.0, lr::PANEL_DARK()));
        }
    }
    // no tooltip: it would cover the value rows; the controls are in the help card of the section.
    // The value rows show the selected zone; without a selection the zone under the pointer in the graph or, failing
    // that, over the photo (dimmed, read only).
    let photo_zone = photo_ev.map(|ev| zone_at(ev.clamp(ZONE_EV[0], 0.0)));
    let shown = sel.map(|z| (z, true)).or_else(|| hovered_col.or(photo_zone).map(|z| (z, false)));
    if value_row(ui, s, shown.map(|(z, active)| (z, base(ZONE_EV[z]), active))) {
        // back to the graph after Enter/Esc in the number field: the point stays selected
        ui.memory_mut(|m| m.request_focus(id));
    }
}

/// Rows below the graph (two fixed lines, no layout jump, short enough for every language): the zone and the
/// correction that acts there, below it the parts (main slider and point). `shown`: zone, base shape there and
/// whether it is the selected point (else the zone under the pointer, dimmed). Double-click on the selected point's
/// rows opens a number field for the zone value (Enter takes it, Esc cancels). Returns whether a field just closed.
fn value_row(ui: &mut egui::Ui, s: &mut Settings, shown: Option<(usize, f32, bool)>) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), VALUE_HEIGHT), egui::Sense::click());
    let edit_id = egui::Id::unique("tone-eq-value-edit");
    let mut editing: Option<String> = ui.data(|d| d.get_temp(edit_id));
    let mut closed = false;
    let font = egui::FontId::proportional(lr::UI_SIZE - 0.5);
    let line1 = egui::pos2(rect.left(), rect.top() + VALUE_HEIGHT * 0.27);
    let line2 = egui::pos2(rect.left(), rect.top() + VALUE_HEIGHT * 0.75);
    let painter = ui.painter_at(rect);
    match shown {
        None => {
            editing = None;
            painter.text(line1, egui::Align2::LEFT_CENTER, "–", font, lr::TEXT_DIM());
        }
        Some((sel, base, active)) => {
            let v = s.tone_eq.zones[sel];
            if !active {
                editing = None;
            } else if resp.double_clicked() && editing.is_none() {
                editing = Some(signed(v));
            }
            let head = crate::trf!("Zone {z}", z = ZONE_LABELS[sel]);
            match editing.as_mut() {
                Some(text) => {
                    painter.text(line1, egui::Align2::LEFT_CENTER, &head, font.clone(), lr::TEXT_DIM());
                    painter.text(line2, egui::Align2::LEFT_CENTER, crate::tr("Punkt"), font, lr::TEXT_DIM());
                    let field = egui::Rect::from_min_max(egui::pos2(rect.right() - 72.0, rect.center().y - 10.0), egui::pos2(rect.right(), rect.center().y + 10.0));
                    let te = ui.put(field, egui::TextEdit::singleline(text).desired_width(68.0).align(egui::Align2::RIGHT_CENTER).id(edit_id.with("field")));
                    if !te.has_focus() && !te.lost_focus() {
                        te.request_focus();
                    }
                    let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
                    if te.lost_focus() || enter || esc {
                        if !esc {
                            if let Some(x) = parse_value(text) {
                                s.tone_eq.zones[sel] = snap(x);
                            }
                        }
                        editing = None;
                        closed = true;
                    }
                }
                None => {
                    let strong = if active { crate::lr::gray(0xd0) } else { lr::TEXT_DIM() };
                    painter.text(line1, egui::Align2::LEFT_CENTER, &head, font.clone(), strong);
                    painter.text(egui::pos2(rect.right(), line1.y), egui::Align2::RIGHT_CENTER, signed(base + v), font.clone(), strong);
                    let parts = crate::trf!("Ausgleich {b} · Punkt {v}", b = signed(base), v = signed(v));
                    painter.text(line2, egui::Align2::LEFT_CENTER, parts, font, lr::TEXT_DIM());
                }
            }
        }
    }
    ui.data_mut(|d| match editing {
        Some(t) => {
            d.insert_temp(edit_id, t);
        }
        None => {
            d.remove::<String>(edit_id);
        }
    });
    closed
}

/// The selected point: photo and zone (temporary UI state, never stored with the photo).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Selection {
    index: usize,
    zone: usize,
}

impl Selection {
    /// Does the selection survive into this frame? Only for the same photo and while the graph stayed on screen, or
    /// while its point is held with the button down (`held`: from press to release, however long the pause).
    fn keep(self, index: usize, seen: bool, held: bool) -> Option<usize> {
        (self.index == index && (seen || held)).then_some(self.zone.min(ZONES - 1))
    }
}

/// Zone value rounded to 0.01 EV and limited.
fn snap(v: f32) -> f32 {
    ((v / 0.01).round() * 0.01).clamp(-MAX_EV, MAX_EV)
}

/// Share of a point's movement that its two neighbours take along (soft editing: a single zone rarely wants to move
/// alone; ⌘ moves only the point). It is the value at one zone distance of a smooth raised-cosine falloff that reaches
/// zero at two zones, so overlapping edits blend like overlapping range weights instead of forming steps (credit in
/// the changelog); it only shapes the editing gesture, the stored zones and the calculation are unchanged.
const NEIGHBOUR_SHARE: f32 = 0.5;

/// Zones after moving zone `z` by `delta` from `start`: with `follow` the direct neighbours move by
/// [`NEIGHBOUR_SHARE`] of it (limited and rounded like every zone value), the other zones stay.
fn with_neighbours(start: &[f32; ZONES], z: usize, delta: f32, follow: bool) -> [f32; ZONES] {
    let mut out = *start;
    out[z] = snap(start[z] + delta);
    if follow {
        for n in [z.wrapping_sub(1), z + 1] {
            if n < ZONES {
                out[n] = snap(start[n] + delta * NEIGHBOUR_SHARE);
            }
        }
    }
    out
}

/// Zone value while dragging: start value plus the vertical movement (in EV of the graph). Not `fine`, the value catches at
/// 0 (within [`ZERO_CATCH`]), so the neutral point is easy to hit; a value close to it only once it moves.
fn drag_value(start: f32, moved: f32, fine: bool) -> f32 {
    let v = start + moved;
    if !fine && moved != 0.0 && v.abs() < ZERO_CATCH {
        0.0
    } else {
        snap(v)
    }
}

/// Test aid (own data folder only): `GRAINEO_TONE_EQ_TEST="amount=1.5;zones=…;mask=1"` sets the main slider, the
/// zones (from −8 EV to 0 EV) and "show mask" once, for screenshots.
fn test_preset(s: &mut Settings) {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() || DONE.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Ok(v) = engine::env::var("GRAINEO_TONE_EQ_TEST") else { return };
    DONE.store(true, std::sync::atomic::Ordering::Relaxed);
    for part in v.split(';') {
        match part.split_once('=') {
            Some(("zones", z)) => {
                for (i, x) in z.split(',').filter_map(|x| x.trim().parse::<f32>().ok()).take(ZONES).enumerate() {
                    s.tone_eq.zones[i] = x;
                }
            }
            Some(("mask", m)) => s.tone_eq_mask = m == "1",
            Some(("amount", a)) => s.tone_eq.amount = a.trim().parse().unwrap_or(0.0),
            _ => {}
        }
    }
}

/// Test aid (own data folder only): `select=<zone 0–8>@<seconds>` in `GRAINEO_TONE_EQ_TEST` selects that point once,
/// the given seconds after the first call (as a click would), for screenshots of the selected state.
fn test_select() -> Option<usize> {
    static FIRST: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() || DONE.load(Ordering::Relaxed) {
        return None;
    }
    let v = engine::env::var("GRAINEO_TONE_EQ_TEST").ok()?;
    let (z, t) = v.split(';').find_map(|p| p.strip_prefix("select="))?.split_once('@')?;
    let (z, t): (usize, f32) = (z.trim().parse().ok()?, t.trim().parse().ok()?);
    if FIRST.get_or_init(Instant::now).elapsed().as_secs_f32() < t {
        return None;
    }
    DONE.store(true, Ordering::Relaxed);
    Some(z.min(ZONES - 1))
}

/// Shortcut of the photo mode (shortcuts.rs).
pub const ADJUST_SHORTCUT: &str = "tone_eq_adjust";
/// Size of the mode button in the mask row.
/// Smallest symbol button of the mask block, and the gap between the two.
const ICON_BUTTON: egui::Vec2 = egui::vec2(26.0, 24.0);
const ICON_GAP: f32 = 4.0;
/// One notch of a mouse wheel in the mode (EV), with ⇧.
const WHEEL_STEP: f32 = 0.05;
const WHEEL_FINE: f32 = 0.01;
/// Dragging in the mode: points of vertical movement per EV (⇧ or ⌥: a fifth as fast).
const DRAG_PER_EV: f32 = 150.0;
/// Radius of the pointer ring in the mode.
const RING: f32 = 12.0;
/// Size of the mini equalizer on the photo and its distance from the edge.
const MINI: egui::Vec2 = egui::vec2(200.0, 112.0);
const MINI_MARGIN: f32 = 14.0;

/// One change gesture in the mode: the zone it acts on (fixed when it starts), the zones at its start and how far it
/// moved the zone in EV.
#[derive(Clone, Copy, Debug)]
struct Gesture {
    zone: usize,
    start: [f32; ZONES],
    total: f32,
}

impl Gesture {
    fn new(zone: usize, zones: &[f32; ZONES]) -> Self {
        Self { zone, start: *zones, total: 0.0 }
    }

    /// Move by `d` EV (the zone stays within ±2 EV) and give the zones (neighbours follow by half, as in the graph).
    fn moved(&mut self, d: f32) -> [f32; ZONES] {
        let z = self.zone;
        self.total = (self.total + d).clamp(-MAX_EV - self.start[z], MAX_EV - self.start[z]);
        with_neighbours(&self.start, z, self.total, true)
    }
}

/// The photo mode: photo, the pass in which the photo last saw it, the running wheel swing and drag
/// (shared input of the photo modes, on_image.rs).
#[derive(Debug)]
struct Adjust {
    index: usize,
    pass: u64,
    gestures: crate::on_image::Gestures<Gesture>,
}

static ADJUST: Mutex<Option<Adjust>> = Mutex::new(None);

fn adjust() -> std::sync::MutexGuard<'static, Option<Adjust>> {
    ADJUST.lock().unwrap_or_else(|e| e.into_inner())
}

/// Is the photo mode on?
pub fn adjust_on() -> bool {
    adjust().is_some()
}

/// Switch the photo mode for photo `index` on or off (button, shortcut).
pub fn toggle_adjust(ctx: &egui::Context, index: usize) {
    let mut a = adjust();
    *a = match a.take() {
        Some(_) => None,
        None => Some(Adjust { index, pass: ctx.cumulative_pass_nr(), gestures: Default::default() }),
    };
    let on = a.is_some();
    drop(a);
    engine::log(&format!("tone equalizer photo mode {}", if on { "on" } else { "off" }));
    if on {
        crate::photo_modes::activated(crate::photo_modes::Mode::ToneEq);
    }
    ctx.request_repaint();
}

/// End the photo mode because another one was switched on (photo_modes.rs); returns whether it was on.
pub fn end_quiet() -> bool {
    adjust().take().is_some()
}

/// End the photo mode from the mini equalizer's menu.
fn end_adjust_menu() {
    if adjust().take().is_some() {
        engine::log("tone equalizer photo mode off (menu)");
    }
}

/// End the photo mode (Esc). Returns whether it was on.
pub fn end_adjust() -> bool {
    let was = adjust().take().is_some();
    if was {
        engine::log("tone equalizer photo mode off (Esc)");
    }
    was
}

/// Is a change of the mode still running (a drag, or a wheel swing that may go on)? The history waits for its end,
/// so one swing is one step.
pub fn gesture_running() -> bool {
    adjust().as_ref().is_some_and(|a| a.gestures.running())
}

/// The photo mode on the photo shown (called every frame the photo is drawn, after [`photo_pointer`]). `alive`: the
/// photo shows the plain developed image in Develop (no crop tool, comparison, before view …), else the mode ends,
/// as it does for another photo. `pointer`: the pointer over the photo, `at`: its position in the whole image.
/// Changes the zones by wheel notches and vertical drags, draws the pointer ring and, when the graph in the panel is
/// not fully visible, the mini equalizer.
#[allow(clippy::too_many_arguments)]
pub fn photo_mode(ui: &egui::Ui, resp: &egui::Response, painter: &egui::Painter, area: egui::Rect, index: usize, pointer: Option<egui::Pos2>, at: Option<[f32; 2]>, alive: bool, s: &mut Settings) {
    test_adjust(ui.ctx(), index);
    let ctx = ui.ctx();
    let mut guard = adjust();
    let Some(a) = guard.as_mut() else { return };
    if !alive || a.index != index || ctx.cumulative_pass_nr().saturating_sub(a.pass) > 2 {
        *guard = None;
        engine::log("tone equalizer photo mode off (view or photo changed)");
        return;
    }
    a.pass = ctx.cumulative_pass_nr();
    // the spatial mean of photo_pointer (called just before): the lit zone is exactly the zone a wheel notch or a
    // drag changes, so it does not glide; the mean keeps it from flickering on texture
    let ev = at.or(test_pointer()).and_then(|_| pointer_ev(ctx, index));
    let zone = ev.map(|e| zone_at(e.clamp(ZONE_EV[0], 0.0)));
    // click and drag vertically or a notched wheel (on_image.rs): the zone is fixed when the gesture starts
    let f = crate::on_image::Frame::read(ui, resp, pointer.is_some());
    let zones = s.tone_eq.zones;
    let mut changed = None;
    let swung = a.gestures.step(f, DRAG_PER_EV * WHEEL_STEP, || zone.map(|z| Gesture::new(z, &zones)), |g, i| {
        let step = if i.wheel { if i.shift { WHEEL_FINE } else { WHEEL_STEP } } else { WHEEL_STEP * if i.shift || i.alt { FINE_FACTOR } else { 1.0 } };
        changed = Some(g.moved(i.amount * step));
    });
    if let Some(z) = changed {
        s.tone_eq.zones = z;
    }
    if swung {
        // the history records the swing once it ends
        ctx.request_repaint_after(crate::on_image::SWING_END + Duration::from_millis(50));
    }
    let active = a.gestures.active().map(|g| g.zone);
    drop(guard);
    // pointer: crosshair with a ring (never the panning hand)
    if let Some(p) = pointer {
        crate::on_image::ring(ctx, painter, p, RING);
    }
    let full = graph_seen(ctx, &state(), true);
    // pinned (1.7): it stays on the photo also while the graph in the panel is visible
    if !full || mini_pinned() {
        mini(ui, painter, area, &s.tone_eq.zones, active.or(zone), ev);
    }
}

/// Key in `settings.json`: the mini equalizer is pinned.
pub const MINI_PIN_KEY: &str = "toneEqMiniPinned";

/// 0 = not read yet, 1 = off, 2 = on.
static MINI_PIN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Is the mini equalizer pinned (stays visible beside the graph)? Stored per user, default off.
pub fn mini_pinned() -> bool {
    match MINI_PIN.load(Ordering::Relaxed) {
        0 => {
            let on = library::settings::value(MINI_PIN_KEY).as_bool().unwrap_or(false);
            MINI_PIN.store(if on { 2 } else { 1 }, Ordering::Relaxed);
            on
        }
        v => v == 2,
    }
}

pub fn set_mini_pinned(on: bool) {
    MINI_PIN.store(if on { 2 } else { 1 }, Ordering::Relaxed);
    library::settings::set(MINI_PIN_KEY, serde_json::json!(on));
}

thread_local!(static MINI_SHOWN: std::cell::Cell<Option<(egui::Rect, u64)>> = const { std::cell::Cell::new(None) });

/// Where the mini equalizer was drawn in this frame or the last one (the loading spinner keeps clear of it).
pub fn mini_rect(ctx: &egui::Context) -> Option<egui::Rect> {
    let (r, pass) = MINI_SHOWN.with(|m| m.get())?;
    recent(pass, ctx.cumulative_pass_nr()).then_some(r)
}

/// Mini equalizer in the lower left of the photo: the nine zones as bars from the middle line (±2 EV), the zone under
/// the pointer (or the one being changed) lit, above them "−4 EV · +0,30" (zone and its value). Grounds and colours
/// are those of the image info box ([`lr::info_box_fill`], [`lr::teq_bars`]), checked in `lr::contrast_tests`.
fn mini(ui: &egui::Ui, painter: &egui::Painter, area: egui::Rect, zones: &[f32; ZONES], zone: Option<usize>, ev: Option<f32>) {
    let rect = egui::Rect::from_min_size(egui::pos2(area.left() + MINI_MARGIN, area.bottom() - MINI_MARGIN - MINI.y), MINI);
    if rect.width() > area.width() || rect.height() > area.height() {
        return;
    }
    // lights dimmed or off: fades out (150 ms) like the floating fields
    let gone = crate::panel_buttons::lights_off_fade(ui.ctx(), egui::Id::unique("tone-eq-mini"));
    if gone >= 1.0 {
        return;
    }
    let mut faded = painter.clone();
    faded.multiply_opacity(1.0 - gone);
    let painter = &faded;
    MINI_SHOWN.with(|m| m.set(Some((rect, ui.ctx().cumulative_pass_nr()))));
    // 1.7: a floating surface like the fields and the info bar ([`lr::PANEL_FLOAT`] over the blurred photo)
    crate::float_backdrop::paint(painter, rect, lr::RADIUS_SURFACE);
    let text = lr::TEXT_STRONG();
    let (bar, hot) = lr::teq_bars();
    let font = egui::FontId::proportional(lr::UI_SIZE - 1.0);
    let head = zone.map(|z| format!("{} · {}", ZONE_LABELS[z], signed(zones[z])));
    // header like a floating field (1.7): title flush left, the menu ⋮ on the right (no pin, no bare "–")
    let menu = egui::Rect::from_min_size(egui::pos2(rect.right() - 26.0, rect.top() + 2.0), egui::vec2(24.0, 22.0));
    let title = lr::caps(painter, crate::tr("Tonwerte am Bild"), lr::semibold(lr::UI_SIZE), text);
    painter.galley(egui::pos2(rect.left() + 8.0, menu.center().y - title.size().y / 2.0), title, text);
    let r = ui.interact(menu, egui::Id::unique("tone-eq-mini-menu"), egui::Sense::click());
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&r));
    lr::head_button_paint(painter, menu, lr::Icon::DotsThreeVertical, r.hovered() || open);
    lr::hover_tip(ui, &r, crate::tr("Weitere Aktionen"));
    let on = mini_pinned();
    egui::Popup::menu(&r).show(|ui| {
        if lr::menu_item_icon(ui, if on { lr::Icon::PushPinSlash } else { lr::Icon::PushPin }, crate::tr(if on { "Nicht mehr festhalten" } else { "Festhalten: auch neben der großen Grafik zeigen" }), true) {
            set_mini_pinned(!on);
            ui.close();
        }
        if lr::menu_item_icon(ui, lr::Icon::X, &lr::with_shortcut("Tonwerte am Bild beenden", ADJUST_SHORTCUT), true) {
            end_adjust_menu();
            ui.close();
        }
    });
    // the zone under the pointer (or being changed) and its value; the brightness at the pointer on the right
    let small = egui::FontId::proportional(lr::UI_SIZE - 2.0);
    if let Some(head) = head {
        painter.text(egui::pos2(rect.left() + 8.0, rect.top() + 33.0), egui::Align2::LEFT_CENTER, head, small.clone(), lr::TEXT());
    }
    if let Some(e) = ev {
        painter.text(egui::pos2(rect.right() - 8.0, rect.top() + 33.0), egui::Align2::RIGHT_CENTER, ev_text(e), small, lr::TEXT_DIM());
    }
    let plot = egui::Rect::from_min_max(egui::pos2(rect.left() + 8.0, rect.top() + 42.0), egui::pos2(rect.right() - 8.0, rect.bottom() - 6.0));
    let mid = plot.center().y;
    let cell = plot.width() / ZONES as f32;
    for (i, &v) in zones.iter().enumerate() {
        let x0 = plot.left() + cell * i as f32;
        let lit = zone == Some(i);
        if lit {
            painter.rect_filled(egui::Rect::from_min_max(egui::pos2(x0, plot.top()), egui::pos2(x0 + cell, plot.bottom())), 0.0, crate::lr::overlay(26));
        }
        let h = (v / MAX_EV).clamp(-1.0, 1.0) * plot.height() / 2.0;
        let col = if lit { hot } else { bar };
        let b = egui::Rect::from_min_max(egui::pos2(x0 + 3.0, mid - h.max(0.0)), egui::pos2(x0 + cell - 3.0, mid - h.min(0.0)));
        painter.rect_filled(if b.height() < 1.5 { egui::Rect::from_center_size(egui::pos2(b.center().x, mid), egui::vec2(b.width(), 1.5)) } else { b }, 0.0, col);
    }
    painter.hline(plot.x_range(), mid, Stroke::new(1.0, bar.gamma_multiply(0.6)));
}

/// Test aid (own data folder only): `adjust=<s>` in `GRAINEO_TONE_EQ_TEST` switches the photo mode on once, s seconds
/// after the photo was first drawn (as the button would).
fn test_adjust(ctx: &egui::Context, index: usize) {
    static FIRST: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if DONE.load(Ordering::Relaxed) || engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return;
    }
    let Some(t) = engine::env::var("GRAINEO_TONE_EQ_TEST").ok().and_then(|v| v.split(';').find_map(|p| p.strip_prefix("adjust=").and_then(|t| t.trim().parse::<f32>().ok()))) else { return };
    if FIRST.get_or_init(Instant::now).elapsed().as_secs_f32() < t {
        ctx.request_repaint_after(Duration::from_millis(200));
        return;
    }
    DONE.store(true, Ordering::Relaxed);
    if !adjust_on() {
        toggle_adjust(ctx, index);
    }
}

/// Test aid (own data folder only): `pointer=<u>,<v>` in `GRAINEO_TONE_EQ_TEST` stands for the pointer over the photo
/// at that position of the whole image (fractions of width and height), also when the real pointer is over the photo
/// (a screenshot run must not depend on where the mouse happens to be), for screenshots of the marker.
pub fn test_pointer() -> Option<[f32; 2]> {
    engine::env::var_os("GRAINEO_DATA_DIR")?;
    let v = engine::env::var("GRAINEO_TONE_EQ_TEST").ok()?;
    let (u, w) = v.split(';').find_map(|p| p.strip_prefix("pointer="))?.split_once(',')?;
    Some([u.trim().parse().ok()?, w.trim().parse().ok()?])
}

/// The mask view is for the screen only: jobs that write files or thumbnails never show it.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_match_zones() {
        for (i, ev) in ZONE_EV.iter().enumerate() {
            let n = ev.abs() as i32;
            assert!(ZONE_LABELS[i].starts_with(if n == 0 { "0" } else { "−" }));
            assert!(ZONE_LABELS[i].contains(&format!("{n} EV")));
            assert_eq!(zone_at(*ev), i);
        }
    }

    #[test]
    fn selection_ends_with_photo_or_hidden_graph() {
        let s = Selection { index: 3, zone: 5 };
        assert_eq!(s.keep(3, true, false), Some(5));
        assert_eq!(s.keep(4, true, false), None);
        assert_eq!(s.keep(3, false, false), None);
    }

    /// Regression: holding a point with the button down and the pointer still dropped the selection. A
    /// held point stays selected from the press to the release, even when the graph counts as unseen in between.
    #[test]
    fn a_held_point_stays_selected_until_release() {
        let s = Selection { index: 3, zone: 5 };
        assert_eq!(s.keep(3, false, true), Some(5));
        // another photo still ends it
        assert_eq!(s.keep(4, false, true), None);
    }

    #[test]
    fn drag_is_relative_fine_and_catches_zero() {
        assert_eq!(drag_value(0.5, 0.0, false), 0.5);
        assert!((drag_value(0.5, 0.25, false) - 0.75).abs() < 1e-6);
        assert!((drag_value(0.5, 0.05, true) - 0.55).abs() < 1e-6);
        assert_eq!(drag_value(0.2, -0.17, false), 0.0);
        assert!((drag_value(0.2, -0.17, true) - 0.03).abs() < 1e-6);
        assert_eq!(drag_value(0.0, 10.0, false), MAX_EV);
    }

    #[test]
    fn neighbours_follow_by_half_unless_solo() {
        let z0 = [0.0; ZONES];
        let a = with_neighbours(&z0, 4, 1.0, true);
        assert_eq!((a[3], a[4], a[5]), (0.5, 1.0, 0.5));
        assert_eq!((a[2], a[6]), (0.0, 0.0));
        let b = with_neighbours(&z0, 4, 1.0, false);
        assert_eq!((b[3], b[4], b[5]), (0.0, 1.0, 0.0));
        // edge zones have one neighbour; a neighbour keeps its own start value
        let mut z1 = z0;
        z1[1] = 0.3;
        let c = with_neighbours(&z1, 0, -0.4, true);
        assert!((c[0] + 0.4).abs() < 1e-6 && (c[1] - 0.1).abs() < 1e-6);
        let d = with_neighbours(&z0, ZONES - 1, 0.2, true);
        assert!((d[ZONES - 2] - 0.1).abs() < 1e-6);
    }

    #[test]
    fn signed_uses_typographic_minus() {
        assert!(!signed(-0.15).contains('-'));
        assert!(signed(-0.15).starts_with('−'));
        assert_eq!(parse_value(&signed(-0.15)), Some(-0.15));
    }

    #[test]
    fn marker_value_text() {
        assert!(ev_text(-3.4199).starts_with('−') && ev_text(-3.4199).ends_with(" EV"));
        assert!(!ev_text(-0.001).contains('−'), "rounds to zero without a sign");
        assert!(ev_text(0.25).ends_with(" EV") && !ev_text(0.25).contains('−'));
    }

    #[test]
    fn mode_gesture_keeps_its_zone_and_range() {
        let mut g = Gesture::new(4, &[0.0; ZONES]);
        let z = g.moved(0.3);
        assert!((z[4] - 0.3).abs() < 1e-6 && (z[3] - 0.15).abs() < 1e-6 && (z[5] - 0.15).abs() < 1e-6);
        // past the limit and back: the way back starts at once
        g.moved(10.0);
        let z = g.moved(-0.5);
        assert!((z[4] - (MAX_EV - 0.5)).abs() < 1e-6, "{}", z[4]);
    }

    #[test]
    fn wheel_counts_only_notches() {
        let ctx = egui::Context::default();
        let wheel = |unit, delta, shift| egui::Event::MouseWheel { unit, delta, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: if shift { egui::Modifiers::SHIFT } else { egui::Modifiers::NONE } };
        let mut got = Vec::new();
        for events in [
            vec![wheel(egui::MouseWheelUnit::Line, egui::vec2(0.0, 2.0), false)],
            vec![wheel(egui::MouseWheelUnit::Point, egui::vec2(0.0, 30.0), false)],
            vec![wheel(egui::MouseWheelUnit::Line, egui::vec2(-1.0, 0.0), true)],
        ] {
            let _ = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                got.push(ui.input(crate::on_image::wheel_notches));
            });
        }
        assert_eq!(got, vec![(2.0, false), (0.0, false), (-1.0, true)]);
    }

    #[test]
    fn typed_values() {
        assert_eq!(parse_value("+1,25"), Some(1.25));
        assert_eq!(parse_value("−0.5"), Some(-0.5));
        assert_eq!(parse_value(" 2 "), Some(2.0));
        assert_eq!(parse_value("x"), None);
    }

    #[test]
    fn histogram_columns_keep_counts() {
        let h: Vec<u32> = (0..HIST_BINS as u32).collect();
        let c = columns(&h, 37);
        assert_eq!(c.iter().sum::<f32>() as u64, h.iter().map(|&v| v as u64).sum::<u64>());
    }
}
