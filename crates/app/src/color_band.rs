//! Colour band of the colour mixer (1.8): one band over the hue circle instead of eight sliders per property.
//!
//! The band shows the hues from left to right (red at the left edge, magenta on the right), the vertical position is
//! the value of the shown property (hue, saturation or luminance, −1 … +1). The eight colour ranges are points on the
//! band; the curve between them is the exact weighting the calculation uses (`develop::look::mixer_weights`: soft
//! raised-cosine bells since process 3, linear crossfades before), so it shows how far each value reaches into the neighbouring hues.
//! Below the band a strip shows how much of each hue the photo contains (hue histogram of the coloured pixels before
//! the mixer, see [`collect`]).
//!
//! Operation: pressing anywhere in the band takes the nearest point, dragging moves it up or down (relative, the point
//! never jumps to the pointer; ⌥ fine). Double-click resets the nearest point. A click selects the point; the value
//! row below then shows it, and a double-click on the value (or Enter while the band has the focus) opens a number
//! field. With the focus: ↑/↓ step the value (⇧ coarse, ⌥ fine), ←/→ select the neighbour, Esc ends the selection.
//! The mouse wheel never changes a value (it scrolls the tray).
//!
//! Pipette: while it is on, the hue of the pixel under the pointer over the photo is marked in the band, and a click
//! on the photo selects the nearest point. The line is shown whenever the band is on screen. The stored values and
//! the calculation are unchanged (`Settings::hsl`, `develop::color_eq`), only the operation differs.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use eframe::egui::{self, Color32, Stroke};

use develop::Settings;

use crate::lr;

/// Number of colour ranges (points).
pub const NODES: usize = 8;
/// Left edge of the band in hue degrees: red is not cut in half, magenta lies before the right edge.
const START_HUE: f32 = -30.0;
/// Bins of the hue histogram (5° each).
pub const HIST_BINS: usize = 72;
/// Heights (pt): band, histogram strip, value row.
const BAND_H: f32 = 112.0;
const HIST_H: f32 = 16.0;
const VALUE_H: f32 = 24.0;
/// Pixels with less chroma (max − min of the 8-bit channels, as a fraction) do not count in the histogram.
const MIN_CHROMA: f32 = 0.06;
/// Most pixels sampled for the histogram (every n-th pixel beyond that).
const HIST_SAMPLES: usize = 120_000;
/// Keyboard steps.
const KEY_STEP: f32 = 0.01;
const BIG_STEP: f32 = 0.1;
/// Dragging: one band height = this change of the value (the full range −1 … +1); with ⌥ a fifth.
const DRAG_PER_HEIGHT: f32 = 2.0;
const FINE: f32 = 0.2;

pub const NAMES: [&str; NODES] = ["Rot", "Orange", "Gelb", "Grün", "Aquamarin", "Blau", "Lila", "Magenta"];

// ---------------------------------------------------------------------------------------------------------------
// geometry and values (pure, tested)

/// Hue (degrees, any) → position 0 … 1 across the band.
pub fn hue_to_x(hue: f32) -> f32 {
    (hue - START_HUE).rem_euclid(360.0) / 360.0
}

/// Position 0 … 1 across the band → hue 0 … 360.
pub fn x_to_hue(x: f32) -> f32 {
    (START_HUE + x.clamp(0.0, 1.0) * 360.0).rem_euclid(360.0)
}

/// Value −1 … +1 → height 0 (bottom) … 1 (top).
pub fn value_to_y(v: f32) -> f32 {
    (v.clamp(-1.0, 1.0) + 1.0) * 0.5
}

/// Height 0 (bottom) … 1 (top) → value −1 … +1.
#[cfg(test)]
pub fn y_to_value(y: f32) -> f32 {
    y.clamp(0.0, 1.0) * 2.0 - 1.0
}

/// Shortest distance of two hues in degrees (0 … 180).
fn hue_distance(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d)
}

/// The colour range whose centre is nearest to `hue`.
pub fn nearest_node(hue: f32) -> usize {
    (0..NODES).min_by(|&a, &b| hue_distance(hue, develop::look::HSL_CENTERS[a]).total_cmp(&hue_distance(hue, develop::look::HSL_CENTERS[b]))).unwrap_or(0)
}

/// Value the calculation applies at `hue` for the range values `values` (the curve of the band).
pub fn curve_value(values: &[f32; NODES], width: &[f32; NODES], smooth: bool, hue: f32) -> f32 {
    let w = develop::look::mixer_weights(hue, width, smooth);
    (0..NODES).map(|k| w[k] * values[k]).sum()
}

/// Distance (degrees) from the centre of range `k` to its neighbour's centre on the right (`right`) or left.
pub fn side_span(k: usize, right: bool) -> f32 {
    let c = develop::look::HSL_CENTERS;
    if right {
        (if k == NODES - 1 { c[0] + 360.0 } else { c[k + 1] }) - c[k]
    } else {
        c[k] - if k == 0 { c[NODES - 1] - 360.0 } else { c[k - 1] }
    }
}

/// Hue of the width handle of range `k` on one side: where its weight falls to one half.
pub fn handle_hue(k: usize, width: f32, right: bool) -> f32 {
    let d = side_span(k, right) * width * 0.5;
    develop::look::HSL_CENTERS[k] + if right { d } else { -d }
}

/// Width of range `k` from a handle dragged to `hue` on one side (limited, rounded to 0.01).
pub fn width_from_handle(k: usize, hue: f32, right: bool) -> f32 {
    let d = (hue - develop::look::HSL_CENTERS[k] + 540.0).rem_euclid(360.0) - 180.0;
    let d = if right { d } else { -d };
    snap_width(d / (side_span(k, right) * 0.5))
}

/// Width rounded to 0.01 and limited to the range of the calculation.
pub fn snap_width(w: f32) -> f32 {
    ((w / 0.01).round() * 0.01).clamp(develop::look::HSL_WIDTH_MIN, develop::look::HSL_WIDTH_MAX)
}

/// Value rounded to 0.01 and limited to −1 … +1 (as the sliders stored it).
pub fn snap(v: f32) -> f32 {
    ((v / 0.01).round() * 0.01).clamp(-1.0, 1.0)
}

/// Parse a typed value ("+0,35", "−0.2", "1").
pub fn parse_value(t: &str) -> Option<f32> {
    t.trim().replace('\u{2212}', "-").replace(',', ".").trim_start_matches('+').parse::<f32>().ok().filter(|v| v.is_finite())
}

/// Shown value (as the former slider: two decimals, sign, comma in German).
pub fn value_text(v: f32) -> String {
    use crate::menu::i18n::DeComma;
    lr::slider_value_text(v as f64, 2, true, false).de_comma()
}

/// HSV hue (degrees) and chroma (0 … 1) of an 8-bit colour.
pub fn hue_chroma(c: [u8; 3]) -> (f32, f32) {
    let f = c.map(|v| v as f32 / 255.0);
    let (h, _, _) = develop::look::rgb_to_hsv(f);
    let chroma = f[0].max(f[1]).max(f[2]) - f[0].min(f[1]).min(f[2]);
    (h, chroma)
}

/// Hue histogram (pixels with some colour) of an 8-bit RGB image, normalised to a maximum of 1 (all zero for a grey image).
pub fn hue_histogram(rgb: &[u8]) -> [f32; HIST_BINS] {
    let mut h = [0f32; HIST_BINS];
    let n = rgb.len() / 3;
    let stride = (n / HIST_SAMPLES).max(1);
    for i in (0..n).step_by(stride) {
        let (hue, chroma) = hue_chroma([rgb[3 * i], rgb[3 * i + 1], rgb[3 * i + 2]]);
        if chroma >= MIN_CHROMA {
            let b = ((hue.rem_euclid(360.0) / 360.0 * HIST_BINS as f32) as usize).min(HIST_BINS - 1);
            h[b] += 1.0;
        }
    }
    let max = h.iter().fold(0f32, |a, b| a.max(*b));
    if max > 0.0 {
        h.iter_mut().for_each(|v| *v /= max);
    }
    h
}

/// Colour of the band at hue `hue` for value `v` of property `tab` (0 hue, 1 saturation, 2 luminance): what a range
/// at this hue looks like with that value.
fn band_colour(tab: usize, hue: f32, v: f32) -> Color32 {
    let hsv = |h: f32, s: f32, b: f32| Color32::from(egui::ecolor::Hsva::new(h.rem_euclid(360.0) / 360.0, s, b, 1.0));
    match tab {
        0 => hsv(hue + v * 30.0, 0.7, 0.75),
        1 => hsv(hue, 0.4 + 0.4 * v, 0.75),
        _ => hsv(hue, 0.7, 0.6 + 0.35 * v),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// state shared with the photo view (pipette, pointer, histogram cache)

struct State {
    /// pass in which the band was last drawn (0 = never)
    drawn: u64,
    /// hue under the pointer over the photo and the pass that set it
    pointer: Option<(f32, u64)>,
    /// the line in the band glides towards that hue (scope_pointer.rs: spring, dead zone, fades), unwrapped degrees
    glide: crate::scope_pointer::Glide<1>,
    /// histogram of the view: (photo, address and length of the pixels, bins)
    hist: Option<(usize, Box<Settings>, [f32; HIST_BINS])>,
    /// photo for which a render for the histogram was asked
    requested: Option<usize>,
    /// a pipette click selected this point (taken by the next drawing of the band)
    picked: Option<usize>,
    /// photo whose histogram is out of date (something before the mixer changed while the mixer is active) and when
    /// the last render noticed it (ms of [`clock`]); renewed after [`SETTLE_MS`] of rest, never per slider step
    stale: Option<(usize, u64)>,
    /// photo for which the next render may render the colours before the mixer (the settings have rested)
    settled: Option<usize>,
}

/// Rest after the last change before an out-of-date histogram is computed again (it costs a second preview render).
const SETTLE_MS: u64 = 700;

static STATE: Mutex<State> = Mutex::new(State { drawn: 0, pointer: None, glide: crate::scope_pointer::Glide::new(GLIDE_DEAD_DEG), hist: None, requested: None, picked: None, stale: None, settled: None });
/// when the band was last drawn (ms of [`clock`]), for the render worker
/// Dead zone of the glided hue line in degrees.
const GLIDE_DEAD_DEG: f32 = 1.0;
static DRAWN_MS: AtomicU64 = AtomicU64::new(0);
static PICKING: AtomicBool = AtomicBool::new(false);
/// pass in which a pipette click ended the pipette (the photo view ignores that click as well)
static PICK_PASS: AtomicU64 = AtomicU64::new(0);
static FOCUS_PASS: AtomicU64 = AtomicU64::new(0);
static ESC_MS: AtomicU64 = AtomicU64::new(0);
/// The range the colour photo mode acts on (color_adjust.rs): pass « 4 | range, shown as the selection of the band.
static MARK: AtomicU64 = AtomicU64::new(0);

/// The colour photo mode marks range `node` in the band this frame (the band follows it, without taking the focus).
pub fn mark(ctx: &egui::Context, node: usize) {
    MARK.store(ctx.cumulative_pass_nr() << 4 | (node as u64 & 0xf), Ordering::Relaxed);
}

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn clock() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

fn recent(drawn: u64, now: u64) -> bool {
    drawn != 0 && now.saturating_sub(drawn) <= 1
}

/// Is the pipette on (and the band on screen)? Then a click on the photo selects a point instead of zooming.
pub fn picking(ctx: &egui::Context) -> bool {
    // the context is only asked when there is something to check (never while its lock may be held, see keyboard_focus)
    let (on, picked) = (PICKING.load(Ordering::Relaxed), PICK_PASS.load(Ordering::Relaxed));
    if !on && picked == 0 {
        return false;
    }
    let pass = ctx.cumulative_pass_nr();
    (on && recent(state().drawn, pass)) || recent(picked, pass)
}

/// Esc: ends the pipette; returns whether it was on.
pub fn end_pick() -> bool {
    PICKING.swap(false, Ordering::Relaxed)
}

/// Does the band have the keyboard focus? Then the arrow keys belong to it.
/// Called from inside `ctx.input_mut` (rating.rs) as well: the context is only asked when the band had the focus,
/// since asking it while its lock is held would wait forever.
pub fn keyboard_focus(ctx: &egui::Context) -> bool {
    let f = FOCUS_PASS.load(Ordering::Relaxed);
    f != 0 && recent(f, ctx.cumulative_pass_nr())
}

/// Did the band just take Esc to end its selection? Then the global Esc waits.
pub fn took_escape() -> bool {
    let f = ESC_MS.load(Ordering::Relaxed);
    f != 0 && clock().saturating_sub(f) < 300
}

/// The pointer over the shown photo (`image`, virtual copy `copy`) at `uv` (fractions of the shown view), or `None`;
/// `span`: [`crate::scope_pointer::SPAN_PT`] screen points in the same fractions. Marks the hue of the mean colour of
/// that neighbourhood in the band (texture and noise do not make it jump); with the pipette on, `clicked` selects the nearest point and ends the pipette.
pub fn photo_pointer(ctx: &egui::Context, image: i64, copy: Option<&str>, uv: Option<[f32; 2]>, span: [f32; 2], clicked: bool) {
    let pass = ctx.cumulative_pass_nr();
    let mut st = state();
    if !recent(st.drawn, pass) {
        st.pointer = None;
        return;
    }
    let colour = uv.and_then(|[u, v]| {
        let (w, h, px) = crate::photo_copy::view_of(image, copy)?;
        crate::scope_pointer::mean(w, h, &px, u, v, span).map(|m| m.map(|c| c.round().clamp(0.0, 255.0) as u8))
    });
    let hue = colour.map(hue_chroma).filter(|(_, c)| *c >= MIN_CHROMA).map(|(h, _)| h);
    let before = st.pointer.map(|p| p.0);
    st.pointer = hue.map(|h| (h, pass));
    if PICKING.load(Ordering::Relaxed) && uv.is_some() {
        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        if clicked {
            if let Some(h) = hue {
                st.picked = Some(nearest_node(h));
            }
            PICKING.store(false, Ordering::Relaxed);
            PICK_PASS.store(pass.max(1), Ordering::Relaxed);
        }
    }
    if before != st.pointer.map(|p| p.0) {
        ctx.request_repaint();
    }
}

// ---------------------------------------------------------------------------------------------------------------
// histogram of the colours before the mixer (computed by the render worker, jobs.rs)

/// The settings that decide the colours entering the mixer: all but the mixer values themselves. The histogram is
/// computed again only when these change (another white balance, exposure …) or another photo comes, never while a
/// point is dragged; so the strip stays calm and shows the photo's colours before the mixer.
pub fn premix_key(s: &Settings) -> Settings {
    let mut k = s.clone();
    k.hsl = [[0.0; 3]; NODES];
    k
}

/// Is the band on screen (drawn in the last two seconds)? Asked by the render worker.
pub fn wanted() -> bool {
    let d = DRAWN_MS.load(Ordering::Relaxed);
    d != 0 && clock().saturating_sub(d) < 2000
}

/// Does photo `index` need a new histogram for these settings (`key` from [`premix_key`])?
pub fn needs(index: usize, key: &Settings) -> bool {
    !matches!(&state().hist, Some((i, k, _)) if *i == index && **k == *key)
}

/// Store the histogram of photo `index` for the colours before the mixer under `key`.
pub fn store(index: usize, key: Settings, hist: [f32; HIST_BINS]) {
    state().hist = Some((index, Box::new(key), hist));
}

/// Should the app render photo `index` once more (the band is shown and has no histogram of it yet)? Asked once per
/// photo, like the tone equalizer graph.
pub fn needs_render(index: usize) -> bool {
    let mut st = state();
    // out of date and the settings have rested: one more render, which may render the colours before the mixer
    if wanted() && st.stale.is_some_and(|(i, t)| i == index && clock().saturating_sub(t) >= SETTLE_MS) {
        st.stale = None;
        st.settled = Some(index);
        return true;
    }
    if !wanted() || st.hist.as_ref().is_some_and(|(i, ..)| *i == index) || st.requested == Some(index) {
        return false;
    }
    st.requested = Some(index);
    true
}

/// Render worker: histogram of the colours before the mixer for photo `index`. `rgb` is the image just rendered
/// with `settings`; when the mixer is neutral it already is the image before the mixer, else `render_premix` renders
/// the photo once with the mixer neutral (only when something before the mixer changed).
pub fn collect(index: usize, settings: &Settings, rgb: &[u8], render_premix: impl FnOnce(&Settings) -> Vec<u8>) {
    if !wanted() {
        return;
    }
    let key = premix_key(settings);
    if !needs(index, &key) {
        return;
    }
    let hist = if key.hsl == settings.hsl {
        hue_histogram(rgb)
    } else {
        // the colours before the mixer cost a second render: right away only for a photo without a histogram,
        // otherwise once the settings have rested (`needs_render`), not for every step of a slider
        {
            let mut st = state();
            let first = !st.hist.as_ref().is_some_and(|(i, ..)| *i == index);
            if !first && st.settled != Some(index) {
                st.stale = Some((index, clock()));
                return;
            }
            st.settled = None;
            st.stale = None;
        }
        hue_histogram(&render_premix(&key))
    };
    store(index, key, hist);
}

/// The stored histogram of photo `index` (whatever the settings, so it never blinks while dragging).
fn histogram(index: usize) -> Option<[f32; HIST_BINS]> {
    state().hist.as_ref().filter(|(i, ..)| *i == index).map(|(.., h)| *h)
}

// ---------------------------------------------------------------------------------------------------------------
// test aid

/// `GRAINEO_COLOR_BAND_TEST="tab=<0|1|2>;set=<range>:<value>,…;width=<range>:<factor>,…;select=<range>;pointer=<hue>;pick=1"` (own data folder
/// only): presets the mixer once (screenshots).
struct TestAid {
    tab: Option<usize>,
    set: Vec<(usize, f32)>,
    width: Vec<(usize, f32)>,
    select: Option<usize>,
    pointer: Option<f32>,
    pick: bool,
}

fn test_aid() -> Option<&'static TestAid> {
    static T: std::sync::OnceLock<Option<TestAid>> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        crate::env::var_os("GRAINEO_DATA_DIR")?;
        let v = crate::env::var("GRAINEO_COLOR_BAND_TEST").ok()?;
        let mut t = TestAid { tab: None, set: Vec::new(), width: Vec::new(), select: None, pointer: None, pick: false };
        for part in v.split(';') {
            let (k, val) = part.split_once('=').unwrap_or((part, ""));
            match k.trim() {
                "tab" => t.tab = val.trim().parse().ok(),
                "set" => t.set = val.split(',').filter_map(|p| p.split_once(':')).filter_map(|(a, b)| Some((a.trim().parse::<usize>().ok()?.min(NODES - 1), parse_value(b)?))).collect(),
                "width" => t.width = val.split(',').filter_map(|p| p.split_once(':')).filter_map(|(a, b)| Some((a.trim().parse::<usize>().ok()?.min(NODES - 1), parse_value(b)?))).collect(),
                "select" => t.select = val.trim().parse::<usize>().ok().map(|n| n.min(NODES - 1)),
                "pointer" => t.pointer = parse_value(val),
                "pick" => t.pick = val.trim() == "1",
                _ => {}
            }
        }
        Some(t)
    })
    .as_ref()
}

// ---------------------------------------------------------------------------------------------------------------
// drawing

/// Selected point (temporary UI state, never stored).
#[derive(Clone, Copy, PartialEq)]
struct Selection {
    index: usize,
    node: usize,
}

/// The band for the colour mixer values `hsl` of photo `index`, property `tab`.
/// Returns whether a value changed.
pub fn show(ui: &mut egui::Ui, hsl: &mut [[f32; 3]; NODES], width: &mut [f32; NODES], smooth: bool, tab: &mut usize, index: usize) -> bool {
    let before = (*hsl, *width);
    let ctx = ui.ctx().clone();
    let pass = ctx.cumulative_pass_nr();
    let id = egui::Id::unique("color-band");
    let sel_id = id.with("sel");
    let edit_id = id.with("edit");
    let drag_id = id.with("drag");

    // test aid: once
    if let Some(t) = test_aid() {
        let once = id.with("test-done");
        if !ui.data(|d| d.get_temp::<bool>(once).unwrap_or(false)) {
            ui.data_mut(|d| d.insert_temp(once, true));
            if let Some(tb) = t.tab {
                *tab = tb.min(2);
            }
            for &(n, v) in &t.set {
                hsl[n][*tab] = snap(v);
            }
            for &(n, v) in &t.width {
                width[n] = snap_width(v);
            }
            if let Some(n) = t.select {
                ui.data_mut(|d| d.insert_temp(sel_id, Selection { index, node: n }));
            }
            if t.pick {
                PICKING.store(true, Ordering::Relaxed);
            }
        }
    }
    // tabs and pipette in one row
    let row_h = 24.0;
    let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), egui::Sense::hover());
    let pip_w = 28.0;
    let seg = egui::Rect::from_min_max(row.min, egui::pos2(row.right() - 2.0 * pip_w - 10.0, row.bottom()));
    let mut t = *tab;
    ui.scope_builder(egui::UiBuilder::new().max_rect(seg), |ui| {
        lr::segmented_full(ui, &mut t, &[(0, crate::tr("Farbton")), (1, crate::tr("Sättigung")), (2, crate::tr("Luminanz"))]);
    });
    *tab = t;
    let pip = egui::Rect::from_min_size(egui::pos2(row.right() - pip_w, row.top()), egui::vec2(pip_w, row_h));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(pip));
    if lr::icon_button_sized(&mut child, lr::Icon::Picker, PICKING.load(Ordering::Relaxed), &crate::tr("Farbe am Foto wählen"), pip.size(), 15.0) {
        PICKING.fetch_xor(true, Ordering::Relaxed);
    }
    // "Farben am Bild einstellen" (C, color_adjust.rs): left of the pipette, as the tone equalizer's target button
    let target = egui::Rect::from_min_size(egui::pos2(pip.left() - pip_w - 4.0, row.top()), egui::vec2(pip_w, row_h));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(target));
    let tip = lr::with_shortcut("Farben am Bild einstellen", crate::color_adjust::SHORTCUT);
    if lr::icon_button_sized(&mut child, lr::Icon::Target, crate::color_adjust::on(), &tip, target.size(), 15.0) {
        crate::color_adjust::cycle(&ctx, index);
    }
    ui.add_space(6.0);
    let tb = (*tab).min(2);

    // the band
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), BAND_H), egui::Sense::click_and_drag());
    let (hist_rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), HIST_H), egui::Sense::hover());
    let enabled = ui.is_enabled();
    let x_of = |hue: f32| rect.left() + rect.width() * hue_to_x(hue);
    let y_of = |v: f32| rect.bottom() - rect.height() * value_to_y(v);
    let hue_of = |x: f32| x_to_hue((x - rect.left()) / rect.width());

    {
        let mut st = state();
        st.drawn = pass.max(1);
        DRAWN_MS.store(clock(), Ordering::Relaxed);
        // an out-of-date histogram is renewed after the rest: wake the app then
        if st.stale.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(SETTLE_MS + 20));
        }
    }
    // selection: kept for this photo while the band has the focus or a point is held
    let mut sel: Option<usize> = ui.data(|d| d.get_temp::<Selection>(sel_id)).filter(|s| s.index == index).map(|s| s.node);
    let mark = MARK.load(Ordering::Relaxed);
    if mark != 0 && pass.saturating_sub(mark >> 4) <= 1 {
        sel = Some((mark & 0xf) as usize % NODES);
    }
    if let Some(n) = state().picked.take() {
        sel = Some(n);
        ui.memory_mut(|m| m.request_focus(resp.id));
    }

    let pointer = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()));
    let alt = ui.input(|i| i.modifiers.alt);
    if enabled {
        if resp.double_clicked() {
            if let Some(q) = pointer {
                let n = nearest_node(hue_of(q.x));
                hsl[n][tb] = 0.0;
                sel = Some(n);
                ui.data_mut(|d| d.remove::<String>(edit_id));
            }
        } else if resp.drag_started() || resp.clicked() {
            if let Some(q) = pointer {
                sel = Some(nearest_node(hue_of(q.x)));
            }
            resp.request_focus();
        }
        if resp.drag_started() {
            if let (Some(n), Some(q)) = (sel, pointer) {
                ui.data_mut(|d| d.insert_temp(drag_id, (n, hsl[n][tb], q.y)));
            }
        }
        if resp.dragged() {
            if let (Some((n, v0, y0)), Some(q)) = (ui.data(|d| d.get_temp::<(usize, f32, f32)>(drag_id)), pointer) {
                let k = if alt { FINE } else { 1.0 };
                hsl[n][tb] = snap(v0 + (y0 - q.y) / rect.height() * DRAG_PER_HEIGHT * k);
            }
        }
        if resp.drag_stopped() {
            ui.data_mut(|d| d.remove::<(usize, f32, f32)>(drag_id));
        }
    }

    // keyboard (with the focus)
    let editing_now = ui.data(|d| d.get_temp::<String>(edit_id)).is_some();
    FOCUS_PASS.store(if resp.has_focus() { pass.max(1) } else { 0 }, Ordering::Relaxed);
    if resp.has_focus() && !editing_now {
        ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, escape: true, ..Default::default() }));
        let (mut step, mut moved, mut esc, mut enter) = (0.0f32, 0i32, false, false);
        ui.input_mut(|i| {
            step += vertical_arrow_steps(i, KEY_STEP, BIG_STEP, KEY_STEP * 0.5);
            while i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight) {
                moved += 1;
            }
            while i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft) {
                moved -= 1;
            }
            esc = i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
            enter = i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
        });
        if esc {
            sel = None;
            ESC_MS.store(clock(), Ordering::Relaxed);
            ui.memory_mut(|m| m.surrender_focus(resp.id));
        } else if moved != 0 || step != 0.0 || enter || sel.is_some() {
            let n = (sel.unwrap_or(0) as i32 + moved).rem_euclid(NODES as i32) as usize;
            sel = Some(n);
            if step != 0.0 && enabled {
                hsl[n][tb] = snap(hsl[n][tb] + step);
            }
            if enter && enabled {
                ui.data_mut(|d| d.insert_temp(edit_id, value_text(hsl[n][tb])));
            }
        }
    } else if !resp.has_focus() && !editing_now && !resp.dragged() && ui.memory(|m| m.focused().is_some()) {
        // focus moved to another control: nothing stays selected
        sel = None;
    }
    ui.data_mut(|d| match sel {
        Some(node) => {
            d.insert_temp(sel_id, Selection { index, node });
        }
        None => {
            d.remove::<Selection>(sel_id);
        }
    });

    // painting
    let painter = ui.painter_at(rect.expand(6.0));
    let alpha = if enabled { 1.0 } else { 0.4 };
    {
        // coloured ground: columns over the hue, rows over the value
        let (cols, rows) = (90usize, 8usize);
        let mut mesh = egui::Mesh::default();
        for r in 0..=rows {
            let v = 1.0 - 2.0 * r as f32 / rows as f32;
            for c in 0..=cols {
                let x = c as f32 / cols as f32;
                let col = band_colour(tb, x_to_hue(x), v).gamma_multiply(0.85 * alpha);
                mesh.colored_vertex(egui::pos2(rect.left() + x * rect.width(), rect.top() + r as f32 / rows as f32 * rect.height()), col);
            }
        }
        let w = (cols + 1) as u32;
        for r in 0..rows as u32 {
            for c in 0..cols as u32 {
                let i = r * w + c;
                mesh.add_triangle(i, i + 1, i + w);
                mesh.add_triangle(i + 1, i + w + 1, i + w);
            }
        }
        painter.add(egui::Shape::mesh(mesh));
    }
    // zero line and range centres
    let ink = Color32::from_rgba_unmultiplied(0, 0, 0, 90);
    painter.line_segment([egui::pos2(rect.left(), y_of(0.0)), egui::pos2(rect.right(), y_of(0.0))], Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 110)));
    for &h in develop::look::HSL_CENTERS.iter() {
        painter.line_segment([egui::pos2(x_of(h), rect.top()), egui::pos2(x_of(h), rect.bottom())], Stroke::new(1.0, ink));
    }
    // hue of the pixel under the pointer over the photo
    let photo_hue = test_aid().and_then(|t| t.pointer).or_else(|| state().pointer.filter(|(_, p)| pass.saturating_sub(*p) <= 1).map(|(h, _)| h));
    // glides calmly like the scope marks (shared spring and dead zone); across 0/360 the short way
    let glided = {
        let now = ui.input(|i| i.time);
        let mut st = state();
        let near = st.glide.target().map(|[t]| t);
        let target = photo_hue.map(|h| [near.map_or(h, |n| crate::scope_pointer::unwrap_near(h, n, 360.0))]);
        if st.glide.step(target, now) {
            ui.ctx().request_repaint();
        }
        st.glide.value().map(|([h], a)| (h.rem_euclid(360.0), a))
    };
    if let Some((h, a)) = glided {
        let x = x_of(h);
        painter.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], Stroke::new(3.0, Color32::from_black_alpha(140).gamma_multiply(a)));
        painter.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], Stroke::new(1.0, Color32::WHITE.gamma_multiply(a)));
    }
    // the curve: exactly the weighting of the calculation
    let values: [f32; NODES] = std::array::from_fn(|k| hsl[k][tb]);
    let steps = (rect.width() / 2.0).max(16.0) as usize;
    let pts: Vec<egui::Pos2> = (0..=steps).map(|k| {
        let x = k as f32 / steps as f32;
        egui::pos2(rect.left() + x * rect.width(), y_of(curve_value(&values, width, smooth, x_to_hue(x))))
    }).collect();
    painter.add(egui::Shape::line(pts.clone(), Stroke::new(3.5, Color32::from_black_alpha((150.0 * alpha) as u8))));
    painter.add(egui::Shape::line(pts, Stroke::new(1.5, Color32::WHITE.gamma_multiply(alpha))));
    // points
    let hovered = if resp.hovered() && !resp.dragged() { pointer.filter(|q| rect.contains(*q)).map(|q| nearest_node(hue_of(q.x))) } else { None };
    for k in 0..NODES {
        let h = develop::look::HSL_CENTERS[k];
        let c = egui::pos2(x_of(h), y_of(values[k]));
        let fill = band_colour(tb, h, values[k]);
        let big = sel == Some(k) || hovered == Some(k);
        let r = if big { 6.0 } else { 4.5 };
        painter.circle(c, r, fill, Stroke::new(1.5, Color32::WHITE.gamma_multiply(alpha)));
        painter.circle_stroke(c, r + 1.2, Stroke::new(1.0, Color32::from_black_alpha(160)));
        if sel == Some(k) && resp.has_focus() {
            painter.circle_stroke(c, r + 3.5, Stroke::new(1.0, Color32::WHITE));
        }
    }
    // the selected point's reach: a soft bell of exactly its weight, with a handle on each flank (its width)
    if let Some(k) = sel {
        bell(ui, &painter, rect, k, width, smooth, enabled, id);
    }
    painter.rect_stroke(rect, 0.0, Stroke::new(1.0, lr::RULE()), egui::StrokeKind::Inside);

    // histogram strip: share of each hue in the photo
    if let Some(hist) = histogram(index) {
        let p = ui.painter_at(hist_rect);
        // baseline over the full width of the band, so a photo with few hues still shows the whole axis
        p.line_segment([egui::pos2(hist_rect.left(), hist_rect.bottom() - 0.5), egui::pos2(hist_rect.right(), hist_rect.bottom() - 0.5)], Stroke::new(1.0, lr::RULE()));
        let bw = hist_rect.width() / HIST_BINS as f32;
        for b in 0..HIST_BINS {
            let hue = (b as f32 + 0.5) * 360.0 / HIST_BINS as f32;
            let v = hist[b];
            // a trace below 0.3 % of the strongest hue is noise, not a colour of the photo
            if v < 0.003 {
                continue;
            }
            let x = hist_rect.left() + hue_to_x(hue) * hist_rect.width();
            // at least 2 pt: a little of a hue stays visible and differs from none
            let hh = ((hist_rect.height() - 2.0) * v.sqrt()).max(2.0);
            let bar = egui::Rect::from_min_max(egui::pos2(x - bw * 0.5, hist_rect.bottom() - hh), egui::pos2(x + bw * 0.5, hist_rect.bottom()));
            // the bar in its own hue, muted so the strip stays calm next to the band; on a light panel stronger and
            // darker, a pastel bar vanished on the light grey
            let (sat, val) = if ui.visuals().dark_mode { (0.45, 0.75) } else { (0.85, 0.62) };
            let ink = Color32::from(egui::ecolor::Hsva::new(hue / 360.0, sat, val, 1.0));
            p.rect_filled(bar, 0.0, ink);
        }
    }

    // tooltip: the point under the pointer and its value
    if let Some(k) = hovered {
        lr::hover_tip(ui, &resp, &format!("{} {}", crate::tr(NAMES[k]), value_text(hsl[k][tb])));
    }

    // value row: selected (or hovered) point; double-click on it or Enter in the band opens a number field
    value_row(ui, hsl, tb, sel.or(hovered), sel.is_some(), edit_id, resp.id);

    (*hsl, *width) != before
}

/// Height of the bell (fraction of the band) at full weight.
const BELL_H: f32 = 0.42;

/// Bell of range `k` (its weight over the hue, the same as the calculation) at the bottom of the band, with two
/// handles where the weight is one half: dragging one apart widens the range symmetrically (⌥ fine), a double-click
/// resets the width.
fn bell(ui: &mut egui::Ui, painter: &egui::Painter, rect: egui::Rect, k: usize, width: &mut [f32; NODES], smooth: bool, enabled: bool, id: egui::Id) {
    let x_at = |hue: f32| rect.left() + rect.width() * hue_to_x(hue);
    let y_at = |w: f32| rect.bottom() - rect.height() * BELL_H * w;
    let centre = develop::look::HSL_CENTERS[k];
    // samples over ±180° around the centre, cut where the band wraps (two pieces at most)
    let steps = 180usize;
    let mut pieces: Vec<Vec<(f32, f32)>> = vec![Vec::new()];
    let mut last_x: Option<f32> = None;
    for i in 0..=steps {
        let hue = centre - 180.0 + 360.0 * i as f32 / steps as f32;
        let w = develop::look::mixer_weights(hue, width, smooth)[k];
        let x = x_at(hue);
        if last_x.is_some_and(|lx| x < lx) {
            pieces.push(Vec::new());
        }
        last_x = Some(x);
        pieces.last_mut().unwrap().push((x, w));
    }
    let fill = Color32::from_white_alpha(if enabled { 46 } else { 20 });
    for p in pieces.iter().filter(|p| p.len() > 1) {
        // filled as vertical strips (the bell is not convex as a whole)
        let mut mesh = egui::Mesh::default();
        for (j, (x, w)) in p.iter().enumerate() {
            mesh.colored_vertex(egui::pos2(*x, rect.bottom()), fill);
            mesh.colored_vertex(egui::pos2(*x, y_at(*w)), fill);
            if j > 0 {
                let i = (2 * j) as u32;
                mesh.add_triangle(i - 2, i - 1, i);
                mesh.add_triangle(i - 1, i + 1, i);
            }
        }
        painter.add(egui::Shape::mesh(mesh));
        let line: Vec<egui::Pos2> = p.iter().map(|(x, w)| egui::pos2(*x, y_at(*w))).collect();
        painter.add(egui::Shape::line(line, Stroke::new(1.0, Color32::from_white_alpha(170))));
    }
    // the handles
    let alt = ui.input(|i| i.modifiers.alt);
    for right in [false, true] {
        let hue = handle_hue(k, width[k], right);
        let c = egui::pos2(x_at(hue), y_at(0.5));
        let hid = id.with(("width-handle", right));
        let r = ui.interact(egui::Rect::from_center_size(c, egui::vec2(14.0, 14.0)), hid, if enabled { egui::Sense::click_and_drag() } else { egui::Sense::hover() });
        if r.double_clicked() {
            width[k] = develop::look::HSL_WIDTH_DEFAULT;
        } else if r.drag_started() {
            ui.data_mut(|d| d.insert_temp(hid, (width[k], r.interact_pointer_pos().map_or(c.x, |p| p.x))));
        } else if r.dragged() {
            if let (Some((w0, x0)), Some(p)) = (ui.data(|d| d.get_temp::<(f32, f32)>(hid)), r.interact_pointer_pos()) {
                // the handle follows the pointer; ⌥: a fifth of the movement
                let dx = (p.x - x0) * if alt { FINE } else { 1.0 };
                let start = x_at(handle_hue(k, w0, right));
                let hue_now = x_to_hue((start + dx - rect.left()) / rect.width());
                width[k] = width_from_handle(k, hue_now, right);
            }
        }
        let hot = r.hovered() || r.dragged();
        painter.rect_filled(egui::Rect::from_center_size(c, egui::vec2(if hot { 7.0 } else { 6.0 }, if hot { 12.0 } else { 10.0 })), 1.5, Color32::WHITE);
        painter.rect_stroke(egui::Rect::from_center_size(c, egui::vec2(if hot { 7.0 } else { 6.0 }, if hot { 12.0 } else { 10.0 })), 1.5, Stroke::new(1.0, Color32::from_black_alpha(170)), egui::StrokeKind::Outside);
        if hot {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        lr::hover_tip(ui, &r, &crate::tr("Wirkungsbreite ziehen (Doppelklick: Standard)"));
    }
}

fn value_row(ui: &mut egui::Ui, hsl: &mut [[f32; 3]; NODES], tab: usize, shown: Option<usize>, active: bool, edit_id: egui::Id, band: egui::Id) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), VALUE_H), egui::Sense::click());
    let font = egui::FontId::proportional(lr::UI_SIZE);
    let painter = ui.painter_at(rect);
    let mut editing: Option<String> = ui.data(|d| d.get_temp(edit_id));
    let Some(k) = shown else {
        ui.data_mut(|d| d.remove::<String>(edit_id));
        painter.text(egui::pos2(rect.left(), rect.center().y), egui::Align2::LEFT_CENTER, "–", font, lr::TEXT_DIM());
        return;
    };
    let strong = if active { lr::TEXT() } else { lr::TEXT_DIM() };
    painter.text(egui::pos2(rect.left(), rect.center().y), egui::Align2::LEFT_CENTER, crate::tr(NAMES[k]), font.clone(), strong);
    if active && editing.is_none() && resp.double_clicked() && ui.is_enabled() {
        editing = Some(value_text(hsl[k][tab]));
    }
    match editing.as_mut() {
        Some(text) if active => {
            let field = egui::Rect::from_min_max(egui::pos2(rect.right() - 72.0, rect.center().y - 10.0), egui::pos2(rect.right(), rect.center().y + 10.0));
            let te = ui.put(field, egui::TextEdit::singleline(text).desired_width(68.0).align(egui::Align2::RIGHT_CENTER).id(edit_id.with("field")));
            if !te.has_focus() && !te.lost_focus() {
                te.request_focus();
            }
            let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
            if te.lost_focus() || enter || esc {
                if !esc {
                    if let Some(x) = parse_value(text) {
                        hsl[k][tab] = snap(x);
                    }
                }
                editing = None;
                ui.memory_mut(|m| m.request_focus(band));
            }
        }
        _ => {
            editing = None;
            painter.text(egui::pos2(rect.right(), rect.center().y), egui::Align2::RIGHT_CENTER, value_text(hsl[k][tab]), font, strong);
            if active {
                lr::hover_tip(ui, &resp, &crate::tr("Doppelklick: Wert eintippen"));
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
}

/// ↑/↓ with the modifiers: ⇧ `big`, ⌥ `fine`, plain `normal`. ⇧ and ⌥ are consumed first: `consume_key` with no
/// modifier ignores ⇧ and ⌥ (egui's logical match), so plain first would take ⇧↑ as a plain step (as detail_graph.rs).
pub(crate) fn vertical_arrow_steps(i: &mut egui::InputState, normal: f32, big: f32, fine: f32) -> f32 {
    let mut step = 0.0;
    for (m, k) in [(egui::Modifiers::SHIFT, big), (egui::Modifiers::ALT, fine), (egui::Modifiers::NONE, normal)] {
        while i.consume_key(m, egui::Key::ArrowUp) {
            step += k;
        }
        while i.consume_key(m, egui::Key::ArrowDown) {
            step -= k;
        }
    }
    step
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The band drawn in headless frames (as when "Farbmischer" is opened), every property, with an out-of-date
    /// histogram: it returns. 1.8.0-test.7 took the state lock a second time while holding it and froze the app on
    /// opening the section.
    #[test]
    fn drawing_the_band_returns() {
        let _state = state_lock();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let ctx = egui::Context::default();
            let s = develop::Settings::default();
            let (mut hsl, mut width) = (s.hsl, s.hsl_width);
            // an out-of-date histogram: the branch that took the lock again
            state().stale = Some((0, clock()));
            for tab in 0..3 {
                let mut t = tab;
                for _ in 0..3 {
                    let _ = crate::ui_test::run(&ctx, egui::RawInput::default(), |ui| {
                        show(ui, &mut hsl, &mut width, true, &mut t, 0);
                    });
                }
            }
            let _ = tx.send(());
        });
        assert!(rx.recv_timeout(std::time::Duration::from_secs(60)).is_ok(), "the colour band did not finish drawing (a lock taken twice?)");
    }

    /// The band's state is one per process ([`STATE`], [`DRAWN_MS`]): tests that draw the band or set its state run
    /// one at a time and never beside a whole app. `drawing_the_band_returns` sets the out-of-date mark for photo 0
    /// while `premix_render_waits_for_rest` waits for its own mark to rest (run together, the second always failed);
    /// and a band marked as drawn makes the render of an app test running meanwhile ask for one more render
    /// ([`needs_render`]), a job that test did not send (`proof::tests::switching_in_the_app_sends_no_job`).
    /// Afterwards the band counts as not shown and has no out-of-date mark (also when the test fails).
    fn state_lock() -> StateLock {
        StateLock(crate::ui_test::app_lock())
    }

    struct StateLock(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

    impl Drop for StateLock {
        fn drop(&mut self) {
            DRAWN_MS.store(0, Ordering::Relaxed);
            let mut st = state();
            st.stale = None;
            st.settled = None;
        }
    }

    /// ⇧↑ is the big step and ⌥↓ the fine one, not a plain step (the plain pattern ignores ⇧ and ⌥).
    #[test]
    fn modified_arrows_are_not_plain_steps() {
        let key = |key, modifiers| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
        let mut i = egui::InputState::default();
        i.events = vec![key(egui::Key::ArrowUp, egui::Modifiers::SHIFT), key(egui::Key::ArrowDown, egui::Modifiers::ALT), key(egui::Key::ArrowUp, egui::Modifiers::NONE)];
        let step = vertical_arrow_steps(&mut i, 1.0, 10.0, 0.25);
        assert_eq!(step, 10.0 - 0.25 + 1.0);
        assert!(i.events.is_empty());
    }

    /// With the mixer active, the colours before the mixer are rendered at once only for a photo without a histogram;
    /// an out-of-date one waits until the settings have rested (one render then, not one per slider step).
    #[test]
    fn premix_render_waits_for_rest() {
        let _state = state_lock();
        DRAWN_MS.store(clock().max(1), Ordering::Relaxed);
        let renders = std::sync::atomic::AtomicUsize::new(0);
        let rgb = vec![200u8, 100, 50, 30, 60, 200];
        let count = |_: &Settings| {
            renders.fetch_add(1, Ordering::Relaxed);
            rgb.clone()
        };
        let mut s = Settings::default();
        s.hsl[2][1] = 0.5;
        let index = 987_654;
        collect(index, &s, &rgb, count);
        assert_eq!(renders.load(Ordering::Relaxed), 1, "first histogram of the photo: right away");
        for k in 0..10 {
            s.exposure = 0.05 * (k + 1) as f64;
            collect(index, &s, &rgb, count);
        }
        assert_eq!(renders.load(Ordering::Relaxed), 1, "dragging a slider before the mixer: no render per step");
        assert!(!needs_render(index), "not before the rest");
        std::thread::sleep(std::time::Duration::from_millis(SETTLE_MS + 20));
        assert!(needs_render(index), "after the rest: render once more (stale {:?})", state().stale);
        collect(index, &s, &rgb, count);
        assert_eq!(renders.load(Ordering::Relaxed), 2, "after the rest: once");
        assert!(!needs(index, &premix_key(&s)));
    }

    #[test]
    fn hue_and_position_round_trip() {
        for h in [0.0f32, 15.0, 30.0, 120.0, 300.0, 329.0] {
            assert!((x_to_hue(hue_to_x(h)) - h).abs() < 1e-3, "{h}");
        }
        // red is not cut: it lies a twelfth in, magenta before the right edge
        assert!((hue_to_x(0.0) - 30.0 / 360.0).abs() < 1e-6);
        assert!(hue_to_x(300.0) < 1.0 && hue_to_x(300.0) > 0.9);
        assert!((hue_to_x(-30.0)).abs() < 1e-6);
    }

    #[test]
    fn value_and_height_round_trip() {
        assert_eq!(value_to_y(0.0), 0.5);
        assert_eq!(value_to_y(1.0), 1.0);
        assert_eq!(value_to_y(-1.0), 0.0);
        assert_eq!(value_to_y(3.0), 1.0);
        for v in [-1.0f32, -0.35, 0.0, 0.5, 1.0] {
            assert!((y_to_value(value_to_y(v)) - v).abs() < 1e-6);
        }
    }

    #[test]
    fn nearest_node_follows_range_centres() {
        assert_eq!(nearest_node(0.0), 0);
        assert_eq!(nearest_node(355.0), 0);
        assert_eq!(nearest_node(28.0), 1);
        assert_eq!(nearest_node(100.0), 3);
        assert_eq!(nearest_node(215.0), 5);
        assert_eq!(nearest_node(205.0), 4);
        assert_eq!(nearest_node(262.0), 6);
        assert_eq!(nearest_node(320.0), 7);
    }

    #[test]
    fn curve_is_the_calculation_weighting() {
        let mut v = [0f32; NODES];
        v[5] = -0.8; // blue luminance
        // at the range centre the full value, halfway to the neighbour half, at the neighbour nothing
        assert!((curve_value(&v, &[1.0; NODES], false, 240.0) + 0.8).abs() < 1e-6);
        assert!((curve_value(&v, &[1.0; NODES], false, 210.0) + 0.4).abs() < 1e-6);
        assert!(curve_value(&v, &[1.0; NODES], false, 180.0).abs() < 1e-6);
        assert!((curve_value(&v, &[1.0; NODES], false, 255.0) + 0.4).abs() < 1e-6);
        // wraps around red
        let mut r = [0f32; NODES];
        r[0] = 0.6;
        assert!((curve_value(&r, &[1.0; NODES], false, 330.0) - 0.3).abs() < 1e-5);
        assert!((curve_value(&r, &[1.0; NODES], false, 360.0) - 0.6).abs() < 1e-6);
    }

    #[test]
    fn snapping_and_typing() {
        assert_eq!(snap(0.123), 0.12);
        assert_eq!(snap(1.7), 1.0);
        assert_eq!(snap(-2.0), -1.0);
        assert_eq!(parse_value("+0,35"), Some(0.35));
        assert_eq!(parse_value("\u{2212}0.2"), Some(-0.2));
        assert_eq!(parse_value("abc"), None);
    }

    #[test]
    fn histogram_counts_coloured_pixels_by_hue() {
        // two blue pixels, one red, one grey
        let rgb = [0u8, 0, 255, 0, 0, 255, 255, 0, 0, 128, 128, 128];
        let h = hue_histogram(&rgb);
        let bin = |hue: f32| (hue / 360.0 * HIST_BINS as f32) as usize;
        assert_eq!(h[bin(240.0)], 1.0);
        assert!((h[bin(0.0)] - 0.5).abs() < 1e-6);
        assert_eq!(h.iter().filter(|v| **v > 0.0).count(), 2);
        assert!(hue_histogram(&[90, 90, 90]).iter().all(|v| *v == 0.0));
    }

    #[test]
    fn band_colour_follows_the_value() {
        // luminance: brighter at the top
        let lo = band_colour(2, 240.0, -1.0);
        let hi = band_colour(2, 240.0, 1.0);
        let sum = |c: Color32| c.r() as u32 + c.g() as u32 + c.b() as u32;
        assert!(sum(hi) > sum(lo));
        // hue +1 at red turns towards orange (more green)
        assert!(band_colour(0, 0.0, 1.0).g() > band_colour(0, 0.0, 0.0).g());
    }

    #[test]
    fn width_handles_round_trip_and_limits() {
        // blue (240°): neighbours 60° left (aqua 180°), 30° right (purple 270°)
        assert_eq!(handle_hue(5, 1.0, false), 210.0);
        assert_eq!(handle_hue(5, 1.0, true), 255.0);
        assert_eq!(width_from_handle(5, 210.0, false), 1.0);
        assert_eq!(width_from_handle(5, 270.0, true), 2.0);
        assert_eq!(width_from_handle(5, 239.0, true), develop::look::HSL_WIDTH_MIN);
        assert_eq!(width_from_handle(5, 60.0, false), develop::look::HSL_WIDTH_MAX);
        // red across the wrap: left neighbour magenta (300°), handle at 330° = −30°
        assert_eq!(handle_hue(0, 1.0, false), -30.0);
        assert_eq!(width_from_handle(0, 300.0, false), 2.0);
        assert_eq!(width_from_handle(0, -60.0, false), 2.0);
        // the handle sits where the weight of the calculation is one half
        for (k, w) in [(5usize, 1.7f32), (0, 0.6), (3, 2.4)] {
            let mut ws = [1.0f32; NODES];
            ws[k] = w;
            for right in [false, true] {
                let h = handle_hue(k, w, right);
                assert!((develop::look::hsl_weights_width(h, &ws)[k] - 0.5).abs() < 1e-4, "{k} {w} {right}");
                assert!((develop::look::mixer_weights(h, &ws, true)[k] - 0.5).abs() < 1e-4, "{k} {w} {right}");
            }
        }
    }

    #[test]
    fn curve_follows_the_width() {
        let mut v = [0f32; NODES];
        v[5] = -0.8;
        let mut w = [1.0f32; NODES];
        w[5] = 2.0;
        assert!((curve_value(&v, &w, false, 180.0) + 0.4).abs() < 1e-6);
        w[5] = 0.5;
        assert!(curve_value(&v, &w, false, 205.0).abs() < 1e-6);
    }
}
