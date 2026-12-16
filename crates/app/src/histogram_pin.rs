//! The display at the top of the Edit, Masks and Retouch trays (histogram / parade / waveform / vectorscope, with the
//! head row above it and, in Edit, the auto row below it: hist_block.rs) and its pin: pinned, the display stays at the
//! top while the tray below it scrolls. The choice is a program setting (`settings.json`, key [`KEY`], default off) and
//! applies to every tray with this display. The pin mechanics (setting, pin cell, card above the scroll area) are shared
//! with the masks card of the Masks tool: tray_pin.rs.
//!
//! Pinned and unpinned the display sits in the same place (the scroll area starts right below it), so switching does
//! not move anything while the tray is scrolled to the top. In a low window the pinned display gets lower; if even
//! then too little would be left for the tray, it scrolls along again for as long as the window stays this low (the
//! setting is kept).
//!
//! Size: three steps S/M/L ([`SIZES`], cells in the head row, double click on the display = next step), one setting
//! for every kind of display (key [`SIZE_KEY`]), so switching between histogram and vectorscope never changes the
//! height. Pinned, the step is the upper limit: a low window still shrinks the display as before.
//!
//! The parade, waveform and vectorscope images are computed off the frame by one worker ([`request`]) from the photo
//! as shown (upright, straightened, cropped: `engine::shown_pixels::ShownPixels`, the same pixels as the histogram); a change of
//! the kind or of the vectorscope zoom therefore needs no new render.

use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::Mutex;

use eframe::egui;

use engine::shown_pixels::ShownPixels;
use crate::{lr, vectorscope, App};

/// Key in `settings.json`.
pub const KEY: &str = "pinHistogram";
/// Id of the shortcut ([`crate::shortcuts`]).
pub const SHORTCUT: &str = "pin_histogram";

/// Key in `settings.json`: size step of the display ("s", "m", "l").
pub const SIZE_KEY: &str = "displaySize";
/// Heights of the display for the size steps S, M, L (the vectorscope uses them as its diameter).
pub const SIZES: [f32; 3] = [lr::HISTOGRAM_H, 180.0, 260.0];
const SIZE_NAMES: [&str; 3] = ["s", "m", "l"];

/// 0 = not read yet, otherwise step + 1.
static SIZE: AtomicU8 = AtomicU8::new(0);

/// Size step from a value of `settings.json` (missing or unknown: S).
pub fn size_from_value(v: &serde_json::Value) -> usize {
    v.as_str().and_then(|s| SIZE_NAMES.iter().position(|n| *n == s)).unwrap_or(0)
}

/// Current size step (0 S, 1 M, 2 L).
pub fn size_step() -> usize {
    match SIZE.load(Ordering::Relaxed) {
        0 => {
            let s = size_from_value(&library::settings::value(SIZE_KEY));
            SIZE.store(s as u8 + 1, Ordering::Relaxed);
            s
        }
        v => (v as usize - 1).min(2),
    }
}

/// Set and remember the size step.
pub fn set_size_step(step: usize) {
    let step = step.min(2);
    SIZE.store(step as u8 + 1, Ordering::Relaxed);
    library::settings::set(SIZE_KEY, serde_json::json!(SIZE_NAMES[step]));
}

/// The step after `step` (S → M → L → S).
pub fn next_size(step: usize) -> usize {
    (step + 1) % SIZES.len()
}

/// Height of the display for the current step (not pinned: inside the scroll area, always the full height).
pub fn display_height() -> f32 {
    SIZES[size_step()]
}

/// Lowest height of the pinned display (below that it is not pinned).
pub const MIN_H: f32 = 56.0;
/// The scroll area under the pinned display keeps at least this height (the same for every pinned block).
pub const MIN_SCROLL: f32 = crate::tray_pin::MIN_SCROLL;
/// Height of the rows around the display with their spacing (head row above, auto row below: hist_block.rs). The
/// trays without the auto row (Masks, Retouch) count it too, so the pinned display has the same height in all of them.
pub const OVERHEAD: f32 = 2.0 * crate::hist_block::ROW_H + 2.0 * crate::hist_block::SPACE + 6.0;

/// The setting (`settings.json`, key [`KEY`]), shared pin mechanics (tray_pin.rs).
pub static PIN: crate::tray_pin::Pin = crate::tray_pin::Pin::new(KEY);

/// Is the display pinned (setting)?
pub fn pinned() -> bool {
    PIN.on()
}

/// Pin or release the display and remember it.
pub fn set_pinned(on: bool) {
    PIN.set(on);
}

/// Height of the pinned display of the wanted height (size step) for a tray of `available` height, or `None`: not
/// pinned (too low a window).
pub fn pinned_height(available: f32, wanted: f32) -> Option<f32> {
    let h = (available - OVERHEAD - MIN_SCROLL).min(wanted);
    (h >= MIN_H).then_some(h)
}

// ── Computation of the parade / waveform / vectorscope image ──
//
// One worker at a time on the front lane (the user waits for the display; a computation takes a few milliseconds):
// requests go into a single slot, so while a slider is dragged only the newest view is computed next and nothing piles
// up. Every finished result newer than the one shown is shown (the display follows the drag at the pace of the
// computation), and the newest request is always computed last, so the display is exact once the slider stops.

/// Number of the latest request.
static JOB: AtomicU64 = AtomicU64::new(0);
/// Bookkeeping of the results, under one lock.
static STATE: Mutex<State> = Mutex::new(State { key: None, first: 0, done: 0, ready: None, next: None, working: false });

/// What a request is computed from (photo index, kind, zoom); a result for another key is never shown in its place.
type Key = (usize, u8, u8);

struct State {
    /// key of the latest request and the number of its first request with this key
    key: Option<Key>,
    first: u64,
    /// number of the newest request whose result arrived
    done: u64,
    /// result not yet picked up: photo index and image
    ready: Option<(usize, egui::ColorImage)>,
    /// request waiting for the worker (only the newest is kept)
    next: Option<Request>,
    /// a worker is running
    working: bool,
}

struct Request {
    job: u64,
    index: usize,
    kind: u8,
    zoom: u8,
    px: ShownPixels,
    ctx: egui::Context,
}

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Image of a display kind (1 parade, 2 waveform, 3 vectorscope) of the photo as shown.
pub fn scope_image(kind: u8, px: &ShownPixels, zoom: u8) -> egui::ColorImage {
    match kind {
        1 => lr::scope_image(px, lr::Scope::Parade),
        2 => lr::scope_image(px, lr::Scope::RgbWaveform),
        _ => vectorscope::image(px, zoom),
    }
}

/// Number a new request for `key`; a change of the key drops a result of the old one that was not picked up.
fn begin(st: &mut State, key: Key) -> u64 {
    let job = JOB.fetch_add(1, Ordering::SeqCst) + 1;
    if st.key != Some(key) {
        st.key = Some(key);
        st.first = job;
        st.ready = None;
    }
    job
}

/// Hand over the result of request `job`: kept when it is newer than the last one and has the key of the latest
/// request (an older result never replaces a newer one). Returns: kept.
fn publish(st: &mut State, job: u64, index: usize, img: egui::ColorImage) -> bool {
    if job <= st.done || job < st.first {
        return false;
    }
    st.done = job;
    st.ready = Some((index, img));
    true
}

/// Compute the image of display `kind` for photo `index` off the frame; the result is picked up by [`take`]. A newer
/// request supersedes an older one that has not started yet.
pub fn request(ctx: &egui::Context, index: usize, kind: u8, px: ShownPixels) {
    let zoom = vectorscope::zoom();
    let mut st = state();
    let job = begin(&mut st, (index, kind, zoom));
    st.next = Some(Request { job, index, kind, zoom, px, ctx: ctx.clone() });
    if !st.working {
        st.working = true;
        drop(st);
        crate::ui_threads::spawn(engine::threads::Lane::Front, work);
    }
}

/// The worker: computes the waiting request until none is left.
fn work() {
    // should a computation panic, the next request starts a new worker
    struct Release;
    impl Drop for Release {
        fn drop(&mut self) {
            if std::thread::panicking() {
                state().working = false;
            }
        }
    }
    let _release = Release;
    loop {
        let r = {
            let mut st = state();
            match st.next.take() {
                Some(r) => r,
                None => {
                    st.working = false;
                    return;
                }
            }
        };
        let img = scope_image(r.kind, &r.px, r.zoom);
        if publish(&mut state(), r.job, r.index, img) {
            r.ctx.request_repaint();
        }
    }
}

/// Is a computation running whose result has not arrived yet?
pub fn pending() -> bool {
    JOB.load(Ordering::SeqCst) != state().done
}

/// The finished image for photo `index` (a result for another photo is dropped).
fn take(index: usize) -> Option<egui::ColorImage> {
    let (i, img) = state().ready.take()?;
    (i == index).then_some(img)
}

/// Frame state: the display was drawn above the scroll area (by [`App::pinned_histogram`]) with this drag of the
/// histogram, which the sliders below take over (tray_pin.rs `note_drawn`).
#[derive(Clone, Copy, Default)]
struct Drawn(Option<(lr::HistRegion, f32)>);

/// Name of the display among the pinned blocks (tray_pin.rs).
const BLOCK: &str = "histogram";

impl App {
    /// Tone curve auto of the open photo from its histogram (curve_auto.rs), as the buttons of the curve section and
    /// their shortcuts: brightness (black and white point) or per channel (`rgb`). One press = one ⌘Z.
    pub(crate) fn tone_curve_auto(&mut self, rgb: bool) {
        if self.current.as_ref().is_some_and(|c| c.out_hist.is_some()) {
            self.run_auto_task(engine::auto::AutoTask::Curve { rgb });
        }
    }

    /// Before the scroll area of the trays: the shortcut, and the pinned display above the scroll area when it is on
    /// and fits. `with_display`: the tray shows the display (Edit, Masks), `enabled`: its photo is the active one.
    pub(crate) fn pinned_histogram(&mut self, ui: &mut egui::Ui, side: crate::panel_zones::Side, with_display: bool, enabled: bool) {
        if crate::shortcuts::pressed(ui.ctx(), SHORTCUT) {
            set_pinned(!pinned());
        }
        crate::tray_pin::clear_drawn::<Drawn>(ui.ctx(), BLOCK);
        if !with_display || self.current.is_none() || !pinned() {
            return;
        }
        let Some(h) = pinned_height(ui.available_height(), display_height()) else { return };
        let drag = crate::tray_pin::above_scroll(ui, side, |ui| ui.add_enabled_ui(enabled, |ui| self.histogram_head(ui, h, true)).inner);
        crate::tray_pin::note_drawn(ui.ctx(), BLOCK, Drawn(drag));
    }

    /// The display at the top of the tray (inside the scroll area when it is not pinned). Returns the drag of the
    /// histogram (shadows / exposure / highlights).
    pub(crate) fn histogram_display(&mut self, ui: &mut egui::Ui) -> Option<(lr::HistRegion, f32)> {
        if let Some(Drawn(drag)) = crate::tray_pin::take_drawn::<Drawn>(ui.ctx(), BLOCK) {
            return drag;
        }
        self.histogram_head(ui, display_height(), true)
    }

    /// The display of the darkroom's print fach: the histogram of the print as shown (the rendering the centre shows),
    /// without pin and auto row. A drag in it changes nothing (the print is made from a developed photo).
    pub(crate) fn darkroom_histogram(&mut self, ui: &mut egui::Ui) {
        let _ = self.histogram_head(ui, display_height(), false);
    }

    /// Compute the image of the selected display again from the photo as shown (kind or zoom changed, or none yet);
    /// without one (nothing rendered yet) the next render does it.
    fn refresh_scope(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.current else { return };
        match &c.shown {
            Some(px) => request(ctx, c.index, self.dev_scope, px.clone()),
            None => self.rendered_for = None,
        }
    }

    /// Head row (kind, size, pin), display of `h` points and, in the Edit tray, the auto row (hist_block.rs).
    fn histogram_head(&mut self, ui: &mut egui::Ui, h: f32, full: bool) -> Option<(lr::HistRegion, f32)> {
        self.current.as_ref()?;
        let mut hist_drag = None;
        // histogram, RGB parade, waveform or vectorscope – chosen in the head row, all the same height so nothing
        // jumps when switching
        let mut sel = self.dev_scope.min(3);
        crate::hist_block::head_row_with(ui, &mut sel, full);
        ui.add_space(crate::hist_block::SPACE);
        let c = self.current.as_ref()?;
        let index = c.index;
        if let Some(img) = take(index) {
            if let Some(c) = &mut self.current {
                match &mut c.wave_tex {
                    Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                    None => c.wave_tex = Some(ui.ctx().load_texture("wave", img, egui::TextureOptions::LINEAR)),
                }
            }
        }
        let c = self.current.as_ref()?;
        let tex = c.wave_tex.clone();
        let small = size_step() == 0;
        let mut recompute = false;
        // the pixel under the pointer on the photo: exact mean for the box, glided marks in the display
        // (scope_pointer.rs); a repaint only while the marks move
        let probe = self.pointer_probe();
        let now = ui.input(|i| i.time);
        if self.scope_glide.step(probe.map(|(p, u)| [p.mean[0], p.mean[1], p.mean[2], u * 255.0]), now) {
            ui.ctx().request_repaint();
        }
        let pointer_mode = crate::scope_pointer::mode();
        // the clipping rings follow the pixel at once (exact, steady), only the place glides
        let clipped = probe.map_or([crate::scope_pointer::Clip::None; 3], |(p, _)| p.clips());
        let mark = self.scope_glide.mark().filter(|_| pointer_mode != crate::scope_pointer::Mode::Off).map(|m| crate::scope_pointer::Mark { clipped, ..m });
        // 1.7 (design): the display on the photo ground ([`lr::IMAGE_BG`]), rounded inside the panel
        let display = egui::Rect::from_min_size(ui.available_rect_before_wrap().min, egui::vec2(ui.available_width(), h));
        ui.painter().rect_filled(display, lr::RADIUS_INNER, lr::IMAGE_BG());
        // (pointer in the display: tone value 0–1, the SDR part of a histogram for the marks)
        let mut readout_at: (Option<f32>, Option<egui::Rect>) = (None, None);
        let mut readout_plot: Option<(egui::Rect, Vec<egui::Pos2>)> = None;
        let double = match sel {
            0 => match &c.out_hist {
                Some(hist) => {
                    // HDR on: the histogram of the HDR rendition goes on above SDR white
                    let hdr = if self.toolbar_has_hdr() { self.hdr_out.histogram(c.index) } else { None };
                    let r = lr::histogram_h(ui, hist, self.show_clipping, h, hdr);
                    if r.toggle_clipping {
                        self.show_clipping = !self.show_clipping;
                    }
                    hist_drag = r.drag;
                    readout_at = (r.hover, r.marks);
                    if let (Some(m), Some(rect), None) = (mark, r.marks, r.hover) {
                        crate::scope_pointer::paint_histogram(&ui.painter().with_clip_rect(display), rect, m, pointer_mode);
                    }
                    r.double_clicked
                }
                // not computed yet: keep its place
                None => ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::click()).1.double_clicked(),
            },
            // parade and waveform: dragging their height changes shadows, exposure or highlights like the histogram
            1 | 2 => {
                let r = lr::scope_view_drag(ui, tex.as_ref(), if sel == 1 { lr::Scope::Parade } else { lr::Scope::RgbWaveform }, h, true);
                hist_drag = r.drag;
                readout_at = (r.hover, None);
                // the readout box stays in the plot, clear of the scale labels and of the dots (hist_readout.rs)
                readout_plot = r.plot.map(|plot| (plot, mark.map(|m| crate::scope_pointer::lane_points(plot, m, sel == 1).to_vec()).unwrap_or_default()));
                if let (Some(m), Some(plot), None) = (mark, r.plot, r.hover) {
                    crate::scope_pointer::paint_lanes(&ui.painter().with_clip_rect(display), plot, m, pointer_mode, sel == 1);
                }
                r.double_clicked
            }
            _ => {
                let r = vectorscope::view(ui, tex.as_ref(), h, small, mark.map(|m| (m, pointer_mode)));
                recompute = r.zoom_changed || crate::vectorscope::take_new_image();
                r.double_clicked
            }
        };
        if double {
            set_size_step(next_size(size_step()));
        }
        if sel != self.dev_scope {
            self.dev_scope = sel;
            if let Some(c) = &mut self.current {
                c.wave_tex = None;
            }
            if let Some(f) = crate::app_file("develop-view.txt") {
                let _ = sysdirs::vfs::write(f, ["histogram", "parade", "waveform", "vectorscope"][sel as usize]);
            }
            if sel > 0 {
                self.refresh_scope(ui.ctx());
            }
        } else if sel > 0 && (recompute || (tex.is_none() && !pending() && !self.rendering)) {
            self.refresh_scope(ui.ctx());
        }
        // values under the pointer, on the photo or in the display: a box in a top corner (hist_readout.rs)
        if sel < 3 {
            self.paint_readout(ui, display, readout_at, readout_plot, probe.map(|p| p.0), sel == 1);
        }
        ui.add_space(crate::hist_block::SPACE);
        if full && self.tool_rail_active() == crate::workspace::ToolTab::Edit {
            self.auto_row(ui);
        }
        ui.add_space(6.0);
        hist_drag
    }

    /// The readout box of the display: pointer in the display → its tone value, on the photo → the pixel's R G B.
    /// The pixel under the pointer on the photo (or the test position of `GRAINEO_HIST_TEST="photo=u,v"`): mean
    /// R G B (0–255) of [`crate::scope_pointer::SPAN_PT`] screen points around it, and its column (0–1) in the photo as
    /// shown (the pixels the waveform is computed from).
    fn pointer_probe(&self) -> Option<(crate::scope_pointer::Probe, f32)> {
        use crate::hist_readout::{self as hr, TestPointer};
        match hr::test_pointer() {
            Some(TestPointer::Display(_)) => return None,
            Some(TestPointer::Photo(..)) => {}
            None => {
                self.readout?;
            }
        }
        // the place in the whole unturned image (the view holds that, not the shown crop; photo_point.rs)
        let ([u, v], span) = self.readout_src?;
        let c = self.current.as_ref()?;
        let e = self.entries.get(c.index)?;
        let (w, h, px) = crate::photo_copy::view_of(e.image, e.copy.as_deref())?;
        let mut p = crate::scope_pointer::probe(w, h, &px, u, v, span)?;
        // RAW clipping in the same neighbourhood, once the map of the photo is there (raw_clip.rs)
        p.raw_clipped = crate::raw_clip::at(&e.path, u, v, span).unwrap_or([false; 3]);
        // the column of the waveform and parade: where the place lies in the photo as shown
        let column = c.shown.as_ref().map_or(u, |s| s.column_of([u, v]));
        Some((p, column))
    }

    /// The readout box of the display: pointer in the display → its tone value, on the photo → the pixel's R G B
    /// (`pixel`: the spatial mean of [`Self::pointer_probe`], without the glide of the marks).
    fn paint_readout(&self, ui: &egui::Ui, display: egui::Rect, (hover, marks): (Option<f32>, Option<egui::Rect>), plot: Option<(egui::Rect, Vec<egui::Pos2>)>, pixel: Option<crate::scope_pointer::Probe>, parade: bool) {
        use crate::hist_readout::{self as hr, Readout, TestPointer};
        let hover = match hr::test_pointer() {
            Some(TestPointer::Display(t)) => Some(t),
            _ => hover,
        };
        let pixel = pixel.map(|p| (p.mean.map(|c| c.round().clamp(0.0, 255.0) as u8), p.clips()));
        let (r, pointer_x) = match (hover, pixel) {
            (Some(t), _) => {
                // histogram: x of the pointer, so the box makes way; parade and waveform: the pointer is above it only
                let x = marks.map(|m| m.left() + m.width() * t).or_else(|| ui.ctx().pointer_hover_pos().map(|p| p.x));
                (Readout::Tone(t), x)
            }
            (None, Some((v, c))) => (Readout::Pixel(v, c), None),
            (None, None) => return,
        };
        let (plot, points) = plot.map_or((None, Vec::new()), |(p, d)| (Some(p), d));
        hr::paint(ui, egui::Id::unique("hist-readout"), display, marks, plot, &points, r, pointer_x, crate::scope_pointer::mode(), parade);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray_pin::from_value;
    use std::sync::Arc;

    #[test]
    fn the_setting_is_off_unless_stored_as_true() {
        assert!(!from_value(&serde_json::Value::Null));
        assert!(!from_value(&serde_json::json!("ja")));
        assert!(!from_value(&serde_json::json!(false)));
        assert!(from_value(&serde_json::json!(true)));
        // what set_pinned writes is what pinned reads back
        for on in [false, true] {
            let mut file = serde_json::json!({});
            file[KEY] = serde_json::json!(on);
            assert_eq!(from_value(&file[KEY]), on);
        }
    }

    #[test]
    fn the_pinned_display_shrinks_in_low_windows_and_lets_go_when_too_low() {
        // plenty of room: full height
        let s = lr::HISTOGRAM_H;
        assert_eq!(pinned_height(900.0, s), Some(s));
        assert_eq!(pinned_height(OVERHEAD + MIN_SCROLL + s, s), Some(s));
        // lower: the display gives way, the scroll area keeps its minimum
        let h = pinned_height(OVERHEAD + MIN_SCROLL + 80.0, s).unwrap();
        assert_eq!(h, 80.0);
        assert!(h >= MIN_H);
        // too low: not pinned
        assert_eq!(pinned_height(OVERHEAD + MIN_SCROLL + MIN_H - 1.0, s), None);
        assert_eq!(pinned_height(100.0, s), None);
        // whenever pinned, the scroll area keeps at least its minimum, for every size step
        for wanted in SIZES {
            for a in (0..1400).step_by(7) {
                if let Some(h) = pinned_height(a as f32, wanted) {
                    assert!(a as f32 - h - OVERHEAD >= MIN_SCROLL - 0.01, "{a}");
                    assert!((MIN_H..=wanted).contains(&h));
                }
            }
        }
    }

    #[test]
    fn the_large_steps_shrink_in_a_low_window_but_never_below_the_small_one_without_need() {
        // a laptop window: the tray offers 520 pt; L gives way, M fits, S unchanged
        let a = 520.0;
        assert_eq!(pinned_height(a, SIZES[0]), Some(SIZES[0]));
        let l = pinned_height(a, SIZES[2]).unwrap();
        assert!(l < SIZES[2] && l >= SIZES[0], "{l}");
        assert_eq!(l, a - OVERHEAD - MIN_SCROLL);
        // the steps grow, S is the old height
        assert_eq!(SIZES[0], lr::HISTOGRAM_H);
        assert!(SIZES.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn the_size_step_is_read_back_and_cycles() {
        assert_eq!(size_from_value(&serde_json::Value::Null), 0);
        assert_eq!(size_from_value(&serde_json::json!("x")), 0);
        assert_eq!(size_from_value(&serde_json::json!(2)), 0);
        for (i, n) in SIZE_NAMES.iter().enumerate() {
            assert_eq!(size_from_value(&serde_json::json!(n)), i);
        }
        assert_eq!(next_size(0), 1);
        assert_eq!(next_size(1), 2);
        assert_eq!(next_size(2), 0);
    }

    #[test]
    fn the_largest_vectorscope_fits_the_narrow_tray() {
        // tray 330 pt wide minus margins and scroll band: the circle of L still fits
        let width = 330.0 - 2.0 * 10.0 - lr::SCROLL_BAND;
        assert!(SIZES[2] - 8.0 <= width, "{width}");
    }

    /// Rows of a parade/waveform image lit in the columns `cols` (fractions of a lane `lane` of `lanes`).
    fn lit_rows(img: &egui::ColorImage, lanes: usize, lane: usize, cols: std::ops::Range<f32>) -> Vec<usize> {
        let [w, h] = img.size;
        let lw = w / lanes;
        let (x0, x1) = (lane * lw + (cols.start * lw as f32) as usize, lane * lw + (cols.end * lw as f32) as usize);
        (0..h).filter(|&y| (x0..x1).any(|x| img.pixels[y * w + x].a() > 0)).collect()
    }

    /// Parade, waveform and vectorscope evaluate the photo as shown, like the histogram: upright (camera orientation
    /// and the user's quarter turns), straightened and cropped. The render holds the whole unturned sensor frame; the
    /// expected column brightness comes from the photo as it stands on screen. (Before 1.8.1 the scopes read the
    /// render as stored: a portrait photo showed sensor columns, a crop did not count.)
    #[test]
    fn scopes_show_the_upright_cropped_photo() {
        use develop::{geometry::Frame, Settings};
        // render of the whole frame (half the size of the photo), sensor rows: top half `top`, bottom half `bottom`
        // (or sensor columns: left `top`, right `bottom`)
        let (fw, fh, w, h) = (480usize, 320usize, 240usize, 160usize);
        let picture = |split_rows: bool, a: u8, b: u8| -> Vec<u8> {
            (0..w * h).flat_map(|i| {
                let (x, y) = (i % w, i / w);
                let first = if split_rows { y < h / 2 } else { x < w / 2 };
                [if first { a } else { b }; 3]
            }).collect()
        };
        const BRIGHT: u8 = 220;
        const DARK: u8 = 30;
        let rows = lr::SCOPE_ROWS;
        let row = |v: u8| (rows - 1) - (v as usize * rows / 256);
        // (case, sensor rows split, top/left value, bottom/right value, settings, camera quarter turns,
        //  shown left value, shown right value)
        let s0 = Settings::default();
        let crop_right = Settings { crop: [0.75, 0.5, 0.5, 1.0], ..Settings::default() };
        let tilted = Settings { crop: [0.5, 0.5, 0.7, 0.7], crop_angle: 6.0, ..Settings::default() };
        let user_turn = Settings { rotate: 1, ..Settings::default() };
        let cases: [(&str, bool, u8, u8, Settings, u8, u8, u8); 7] = [
            ("landscape, no frame", false, BRIGHT, DARK, s0.clone(), 0, BRIGHT, DARK),
            // EXIF 6 (turn clockwise): the sensor bottom becomes the left of the photo
            ("EXIF 6", true, DARK, BRIGHT, s0.clone(), 1, BRIGHT, DARK),
            // EXIF 8 (turn counter-clockwise): the sensor top becomes the left
            ("EXIF 8", true, BRIGHT, DARK, s0.clone(), 3, BRIGHT, DARK),
            ("user quarter turn", true, DARK, BRIGHT, user_turn, 0, BRIGHT, DARK),
            ("EXIF 6, crop to the right half", true, DARK, BRIGHT, crop_right.clone(), 1, DARK, DARK),
            ("landscape, crop to the right half", false, BRIGHT, DARK, crop_right, 0, DARK, DARK),
            ("EXIF 6, straightened crop", true, DARK, BRIGHT, tilted, 1, BRIGHT, DARK),
        ];
        let mut failures = Vec::new();
        for (name, split_rows, a, b, s, cam, left, right) in cases {
            let frame = Frame::from_settings(&s, fw, fh, cam);
            let px = ShownPixels::of(Arc::new(picture(split_rows, a, b)), w, h, &frame);
            for (kind, lanes) in [(2u8, 1usize), (1, 3)] {
                let img = scope_image(kind, &px, 1);
                for lane in 0..lanes {
                    for (cols, want) in [(0.02..0.3, left), (0.7..0.98, right)] {
                        let got = lit_rows(&img, lanes, lane, cols.clone());
                        if got != vec![row(want)] {
                            failures.push(format!("{name}: kind {kind} lane {lane} columns {cols:?}: lit rows {got:?}, want [{}]", row(want)));
                        }
                    }
                }
            }
        }
        // vectorscope: red on the left, blue on the right of the sensor; cropped to the left half, only red remains
        let red_blue: Vec<u8> = (0..w * h).flat_map(|i| if i % w < w / 2 { [220u8, 30, 30] } else { [30, 30, 220] }).collect();
        let lit = |img: &egui::ColorImage| img.pixels.iter().map(|c| c.a() > 0).collect::<Vec<_>>();
        let only = |c: [u8; 3]| lit(&scope_image(3, &ShownPixels::plain(4, 4, c.repeat(16)), 1));
        let crop_left = Settings { crop: [0.25, 0.5, 0.5, 1.0], ..Settings::default() };
        for (name, s, cam, want) in [("crop to the left half", crop_left.clone(), 0u8, [220u8, 30, 30]), ("EXIF 6, crop to the top half", Settings { crop: [0.5, 0.25, 1.0, 0.5], ..Settings::default() }, 1, [220, 30, 30]), ("EXIF 6, crop to the bottom half", Settings { crop: [0.5, 0.75, 1.0, 0.5], ..Settings::default() }, 1, [30, 30, 220])] {
            let px = ShownPixels::of(Arc::new(red_blue.clone()), w, h, &Frame::from_settings(&s, fw, fh, cam));
            if lit(&scope_image(3, &px, 1)) != only(want) {
                failures.push(format!("vectorscope, {name}: not only {want:?}"));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// One test for the shared result slot (the statics must not be used by two tests at once).
    #[test]
    fn an_older_result_never_replaces_a_newer_one_and_the_newest_request_is_computed() {
        let img = |v: u8| egui::ColorImage::new([1, 1], vec![egui::Color32::from_gray(v)]);
        {
            let mut st = state();
            let a = begin(&mut st, (7, 3, 1));
            let b = begin(&mut st, (7, 3, 1));
            // the newer result arrives first: the older one is dropped after it
            assert!(publish(&mut st, b, 7, img(2)));
            assert!(!publish(&mut st, a, 7, img(1)));
            assert_eq!(st.ready.as_ref().map(|r| r.1.pixels[0]), Some(crate::lr::gray(2)));
            // while a slider is dragged an older result of the same display is shown until the newest arrives …
            let c = begin(&mut st, (7, 3, 1));
            let d = begin(&mut st, (7, 3, 1));
            assert!(publish(&mut st, c, 7, img(3)));
            assert!(publish(&mut st, d, 7, img(4)));
            // … but never one of another kind, zoom or photo
            let e = begin(&mut st, (7, 1, 1));
            assert!(st.ready.is_none());
            let f = begin(&mut st, (7, 3, 1));
            assert!(!publish(&mut st, e, 7, img(5)));
            assert!(publish(&mut st, f, 7, img(6)));
            st.ready = None;
        }
        // through the worker: many requests in a row, the last one is what stays
        let ctx = egui::Context::default();
        let pictures: Vec<ShownPixels> = (0..12u8).map(|k| ShownPixels::plain(64, 64, vec![k * 20, 100, 255 - k * 20].repeat(64 * 64))).collect();
        for p in &pictures {
            request(&ctx, 9, 3, p.clone());
        }
        let t = sysdirs::clock::Instant::now();
        while pending() {
            assert!(t.elapsed() < std::time::Duration::from_secs(10), "the newest request was not computed");
            sysdirs::thread::sleep(std::time::Duration::from_millis(2));
        }
        let want = scope_image(3, &pictures[11], vectorscope::zoom());
        assert_eq!(take(9).map(|i| i.pixels), Some(want.pixels));
        // nothing is left waiting
        assert!(state().next.is_none());
    }
}
