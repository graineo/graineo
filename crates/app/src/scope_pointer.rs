//! Pointer marks in the display at the top of the Edit tray (1.8): while the pointer is over the photo, the display
//! shows where the pixel under it lies – three dots (R, G, B) on the base line of the histogram, one dot per channel
//! at the pixel's column and value in the parade and the RGB waveform, one dot at the pixel's colour in the
//! vectorscope (with the skin tone line this places skin tones).
//!
//! Calm instead of jitter (user, 1.8):
//! - **spatial**: the value is the mean of a small neighbourhood of [`SPAN_PT`] screen points (at every zoom), so
//!   noise and texture do not make the marks jump;
//! - **temporal**: the marks glide with a critically damped spring ([`Glide`], smoothing time [`SMOOTH_S`]), exact
//!   for every frame rate; a small dead zone ([`DEAD`]) keeps them still against micro jitter. They appear and leave
//!   with a short fade. A repaint is only asked for while they move.
//!
//! The same calm is shared by the other marks of the pointer over the photo ([`Glide`] with its own channels and dead
//! zone): the line of the zone brightness in the tone equalizer graph (tone_eq_ui.rs) and the hue line in the colour
//! band of the mixer (color_band.rs).
//!
//! The readout box (hist_readout.rs) shows the spatial mean without the temporal glide: its numbers are exact for the
//! place under the pointer at once, the marks only need to be calm.
//!
//! The kind of mark is chosen in the "⋮" menu of the head row (hist_block.rs): dots (default), lines or off, kept in
//! `settings.json` under [`KEY`].

use std::sync::atomic::{AtomicU8, Ordering};

use eframe::egui::{self, Color32, Pos2, Rect, Stroke};

use crate::lr;

/// Key in `settings.json`: kind of the pointer marks ("dots", "lines", "off").
pub const KEY: &str = "scopePointer";
/// Side of the neighbourhood averaged under the pointer, in screen points.
pub const SPAN_PT: f32 = 5.0;
/// Smoothing time of the glide in seconds (the marks reach the target after about this time).
pub const SMOOTH_S: f32 = 0.11;
/// Dead zone on the 0–255 scale: smaller changes of the target do not move the marks.
pub const DEAD: f32 = 0.75;
/// Duration of the fade when the pointer comes onto or leaves the photo.
const FADE_S: f32 = 0.12;

/// Kind of the pointer marks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Dots,
    Lines,
    Off,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Dots, Mode::Lines, Mode::Off];

    fn word(self) -> &'static str {
        match self {
            Mode::Dots => "dots",
            Mode::Lines => "lines",
            Mode::Off => "off",
        }
    }

    /// Entry of the "⋮" menu, translated.
    pub fn label(self) -> &'static str {
        match self {
            Mode::Dots => crate::tr("Punkte (Standard)"),
            Mode::Lines => crate::tr("Linien"),
            Mode::Off => crate::tr("Aus"),
        }
    }
}

/// Kind from a value of `settings.json` (missing or unknown: dots).
pub fn mode_from_value(v: &serde_json::Value) -> Mode {
    v.as_str().and_then(|s| Mode::ALL.into_iter().find(|m| m.word() == s)).unwrap_or(Mode::Dots)
}

/// 0 = not read yet, otherwise index + 1.
static MODE: AtomicU8 = AtomicU8::new(0);

pub fn mode() -> Mode {
    match MODE.load(Ordering::Relaxed) {
        0 => {
            let m = mode_from_value(&library::settings::value(KEY));
            MODE.store(index(m) + 1, Ordering::Relaxed);
            m
        }
        v => Mode::ALL[(v as usize - 1).min(2)],
    }
}

fn index(m: Mode) -> u8 {
    Mode::ALL.iter().position(|&x| x == m).unwrap_or(0) as u8
}

pub fn set_mode(m: Mode) {
    MODE.store(index(m) + 1, Ordering::Relaxed);
    library::settings::set(KEY, serde_json::json!(m.word()));
}

/// Mean R G B (0–255) of the shown rendition around u,v (fractions); `span`: side of the neighbourhood as fractions
/// of the image (at least 3×3 pixels).
pub fn mean(width: usize, height: usize, rgb: &[u8], u: f32, v: f32, span: [f32; 2]) -> Option<[f32; 3]> {
    probe(width, height, rgb, u, v, span).map(|p| p.mean)
}

/// The neighbourhood under the pointer: mean R G B (0–255, for the marks and the numbers) and, per channel, whether
/// any pixel in it reaches the white of the display (255). Clipping is found by the maximum, not the mean: a few
/// blown pixels in the neighbourhood already count, the mean would hide them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Probe {
    pub mean: [f32; 3],
    pub clipped: [bool; 3],
    /// channels clipped in the RAW in the same neighbourhood (set by the caller from raw_clip.rs)
    pub raw_clipped: [bool; 3],
}

impl Probe {
    /// Clipping of each channel ([`classify`]).
    pub fn clips(&self) -> [Clip; 3] {
        std::array::from_fn(|k| classify(self.clipped[k], self.raw_clipped[k]))
    }
}

/// See [`Probe`]; `span` as for [`mean`].
pub fn probe(width: usize, height: usize, rgb: &[u8], u: f32, v: f32, span: [f32; 2]) -> Option<Probe> {
    if width == 0 || height == 0 || !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) || rgb.len() < width * height * 3 {
        return None;
    }
    let cx = ((u * width as f32) as usize).min(width - 1) as isize;
    let cy = ((v * height as f32) as usize).min(height - 1) as isize;
    let rx = ((span[0] * width as f32 * 0.5).round() as isize).clamp(1, 32);
    let ry = ((span[1] * height as f32 * 0.5).round() as isize).clamp(1, 32);
    let mut sum = [0u64; 3];
    let mut max = [0u8; 3];
    let mut n = 0u64;
    for y in (cy - ry).max(0)..=(cy + ry).min(height as isize - 1) {
        for x in (cx - rx).max(0)..=(cx + rx).min(width as isize - 1) {
            let i = (y as usize * width + x as usize) * 3;
            for k in 0..3 {
                sum[k] += rgb[i + k] as u64;
                max[k] = max[k].max(rgb[i + k]);
            }
            n += 1;
        }
    }
    (n > 0).then(|| Probe { mean: sum.map(|s| s as f32 / n as f32), clipped: max.map(|m| m == 255), raw_clipped: [false; 3] })
}

/// One step of a critically damped spring towards 0: offset `e` and speed `v` after `dt` seconds. Exact solution, so
/// any split of a time span into frames gives the same result.
pub fn spring(e: f32, v: f32, smooth_s: f32, dt: f32) -> (f32, f32) {
    let w = 2.0 / smooth_s.max(1e-3);
    let k = (-w * dt).exp();
    let c = v + w * e;
    ((e + c * dt) * k, (v - w * c * dt) * k)
}

/// A glided pointer value of `N` channels (the scope marks: R, G, B and the column u scaled to 0–255; the tone
/// equalizer: the zone brightness in EV; the colour band: the hue in degrees). Shared by every mark that follows
/// the pointer over the photo, so they all move the same way: critically damped spring ([`SMOOTH_S`], exact for
/// every frame rate), a dead zone against micro jitter (in the unit of the channels), appear in place without
/// sliding in, fade out ([`FADE_S`]), and ask for frames only while they move.
#[derive(Clone, Debug)]
pub struct Glide<const N: usize = 4> {
    pos: [f32; N],
    vel: [f32; N],
    target: [f32; N],
    dead: f32,
    alpha: f32,
    last: Option<f64>,
    moving: bool,
}

impl Default for Glide<4> {
    /// The scope marks: dead zone [`DEAD`] on the 0–255 scale.
    fn default() -> Self {
        Self::new(DEAD)
    }
}

impl<const N: usize> Glide<N> {
    /// `dead`: changes of the target smaller than this (in the unit of the channels) do not move the value.
    pub const fn new(dead: f32) -> Self {
        Self { pos: [0.0; N], vel: [0.0; N], target: [0.0; N], dead, alpha: 0.0, last: None, moving: false }
    }

    /// Advances to time `now` (seconds) towards `target` (`None`: pointer not on the photo). Returns whether the
    /// value still moves or fades (then a repaint is needed).
    pub fn step(&mut self, target: Option<[f32; N]>, now: f64) -> bool {
        // after a still phase no frames came: count one frame, not the pause
        let dt = match self.last {
            Some(t) if self.moving => ((now - t) as f32).clamp(0.0, 0.1),
            _ => 1.0 / 60.0,
        };
        self.last = Some(now);
        match target {
            Some(t) => {
                if self.alpha <= 0.0 {
                    // appears where the pointer is, without sliding in from an old place
                    self.pos = t;
                    self.vel = [0.0; N];
                    self.target = t;
                } else if (0..N).any(|k| (t[k] - self.target[k]).abs() > self.dead) {
                    self.target = t;
                }
                self.alpha = (self.alpha + dt / FADE_S).min(1.0);
            }
            None => self.alpha = (self.alpha - dt / FADE_S).max(0.0),
        }
        // "arrived" in proportion to the dead zone (0.02 and 0.05 on the 0–255 scale of the scopes)
        let (near, slow) = (self.dead * 0.027, self.dead * 0.067);
        let mut settled = true;
        for k in 0..N {
            let (e, v) = spring(self.pos[k] - self.target[k], self.vel[k], SMOOTH_S, dt);
            if e.abs() < near && v.abs() < slow {
                self.pos[k] = self.target[k];
                self.vel[k] = 0.0;
            } else {
                self.pos[k] = self.target[k] + e;
                self.vel[k] = v;
                settled = false;
            }
        }
        let fading = self.alpha > 0.0 && self.alpha < 1.0 || (self.alpha > 0.0 && target.is_none());
        self.moving = !settled && self.alpha > 0.0 || fading;
        self.moving
    }

    /// The glided value and its visibility (0–1), `None` while hidden.
    pub fn value(&self) -> Option<([f32; N], f32)> {
        (self.alpha > 0.0).then_some((self.pos, self.alpha))
    }

    /// The target the value glides to (for unwrapping a circular channel such as a hue before [`Self::step`]).
    pub fn target(&self) -> Option<[f32; N]> {
        (self.alpha > 0.0).then_some(self.target)
    }
}

impl Glide<4> {
    /// The marks to draw, `None` while hidden.
    pub fn mark(&self) -> Option<Mark> {
        self.value().map(|(p, alpha)| Mark { rgb: [p[0], p[1], p[2]], u: (p[3] / 255.0).clamp(0.0, 1.0), alpha, clipped: [Clip::None; 3] })
    }
}

/// Unwraps a circular value (period `period`, e.g. a hue in degrees) to the turn nearest `near`, so a glide
/// across 0/360 takes the short way.
pub fn unwrap_near(v: f32, near: f32, period: f32) -> f32 {
    v + ((near - v) / period).round() * period
}

/// Glided place of the pixel: R G B 0–255, column u 0–1, visibility 0–1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub rgb: [f32; 3],
    pub u: f32,
    pub alpha: f32,
    /// clipping of each channel at the pointer (exact, not glided; set by the caller with [`classify`]): a steady
    /// white ring for the display, a red one for the RAW (no blinking)
    pub clipped: [Clip; 3],
}

fn dot(p: &egui::Painter, at: Pos2, fill: Color32, alpha: f32) {
    // a ring of the display ground keeps the dot apart from the traces under it
    p.circle_filled(at, 4.2, lr::SCOPE_BG().gamma_multiply(alpha));
    p.circle_filled(at, 3.0, fill.gamma_multiply(alpha));
}

/// How a channel is clipped at the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Clip {
    #[default]
    None,
    /// blown out in the display (255), the RAW still holds detail: recoverable
    Display,
    /// the sensor overflowed (before the highlight reconstruction): lost, whatever the display shows
    Raw,
}

/// Clipping of one channel from the display (maximum of the neighbourhood at 255) and the RAW (any clipped sensor
/// value in the neighbourhood). The RAW wins: a clipped sensor value stays lost also where the display is darker.
pub fn classify(display: bool, raw: bool) -> Clip {
    if raw {
        Clip::Raw
    } else if display {
        Clip::Display
    } else {
        Clip::None
    }
}

impl Clip {
    /// Colour of the ring around the dot, `None` without clipping.
    pub fn ring(self) -> Option<Color32> {
        match self {
            Clip::None => None,
            Clip::Display => Some(lr::SCOPE_CLIP_DISPLAY()),
            Clip::Raw => Some(lr::SCOPE_CLIP_RAW()),
        }
    }
}

/// Outer radius of a channel dot with its clipping ring and halo (points).
const DOT_OUTER: f32 = 7.5;

/// `at` moved inside the painter's clip rect by `r` (a mark at 0 % or 100 % sits on the edge of the display: whole
/// instead of cut in half).
fn inside(p: &egui::Painter, at: Pos2, r: f32) -> Pos2 {
    let c = p.clip_rect();
    if c.width() <= 2.0 * r || c.height() <= 2.0 * r || !c.is_finite() {
        return at;
    }
    egui::pos2(at.x.clamp(c.left() + r, c.right() - r), at.y.clamp(c.top() + r, c.bottom() - r))
}

/// A channel dot, with a steady ring (white: display, red: RAW) on a dark halo when that channel is clipped.
fn channel_dot(p: &egui::Painter, at: Pos2, fill: Color32, alpha: f32, clip: Clip) {
    let at = inside(p, at, if clip.ring().is_some() { DOT_OUTER } else { 4.2 });
    if let Some(c) = clip.ring() {
        p.circle_stroke(at, 6.0, Stroke::new(3.0, lr::SCOPE_CLIP_HALO().gamma_multiply(alpha)));
        p.circle_stroke(at, 6.0, Stroke::new(1.5, c.gamma_multiply(alpha)));
    }
    dot(p, at, fill, alpha);
}

/// A line with a dark halo (1 pt on each side), so it stays visible on any ground of the display.
fn haloed(p: &egui::Painter, ends: [Pos2; 2], width: f32, color: Color32, alpha: f32) {
    let r = width / 2.0 + 1.0;
    // a vertical or horizontal line on the edge: moved in by its half width (with halo), not cut lengthwise
    let ends = if ends[0].x == ends[1].x {
        let x = inside(p, ends[0], r).x;
        [egui::pos2(x, ends[0].y), egui::pos2(x, ends[1].y)]
    } else if ends[0].y == ends[1].y {
        let y = inside(p, ends[0], r).y;
        [egui::pos2(ends[0].x, y), egui::pos2(ends[1].x, y)]
    } else {
        ends
    };
    p.line_segment(ends, Stroke::new(width + 2.0, Color32::from_black_alpha(170).gamma_multiply(alpha)));
    p.line_segment(ends, Stroke::new(width, color.gamma_multiply(alpha)));
}

/// Histogram: `marks` is its SDR part (x = value 0–255).
pub fn paint_histogram(p: &egui::Painter, marks: Rect, m: Mark, mode: Mode) {
    let colors = lr::HIST_CHANNELS();
    let x = |k: usize| marks.left() + marks.width() * (m.rgb[k] / 255.0).clamp(0.0, 1.0);
    match mode {
        Mode::Off => {}
        Mode::Lines => {
            for k in 0..3 {
                haloed(p, [egui::pos2(x(k), marks.top()), egui::pos2(x(k), marks.bottom())], 1.0, colors[k], m.alpha);
            }
        }
        Mode::Dots => {
            // on the base line; R, G and B a little apart in height, so equal values (grey) stay three dots
            for k in 0..3 {
                channel_dot(p, egui::pos2(x(k), marks.bottom() - 5.0 - 6.0 * k as f32), colors[k], m.alpha, m.clipped[k]);
            }
        }
    }
}

/// Parade (`parade`: three lanes side by side) or RGB waveform: `plot` is the area of the traces (y = value, bottom
/// black).
pub fn paint_lanes(p: &egui::Painter, plot: Rect, m: Mark, mode: Mode, parade: bool) {
    let colors = lr::HIST_CHANNELS();
    let lane_w = if parade { plot.width() / 3.0 } else { plot.width() };
    let x = |k: usize| plot.left() + lane_w * (if parade { k as f32 } else { 0.0 } + m.u);
    let y = |k: usize| plot.bottom() - plot.height() * (m.rgb[k] / 255.0).clamp(0.0, 1.0);
    let pts = lane_points(plot, m, parade);
    match mode {
        Mode::Off => {}
        Mode::Lines => {
            // a light column and coloured ticks, each with a dark halo: visible on bright and colourful traces
            for k in 0..if parade { 3 } else { 1 } {
                haloed(p, [egui::pos2(x(k), plot.top()), egui::pos2(x(k), plot.bottom())], 1.0, Color32::from_gray(235), 0.8 * m.alpha);
            }
            for k in 0..3 {
                haloed(p, [egui::pos2(x(k) - 9.0, y(k)), egui::pos2(x(k) + 9.0, y(k))], 2.0, colors[k], m.alpha);
            }
        }
        Mode::Dots => {
            for k in 0..3 {
                channel_dot(p, pts[k], colors[k], m.alpha, m.clipped[k]);
            }
        }
    }
}

/// Where the three dots of [`paint_lanes`] sit (R, G, B). In the RGB waveform all three share one column: R, G and B
/// a little apart sideways (as in the histogram in height), so equal values (grey, near white) stay three dots and
/// not only the last one drawn.
pub fn lane_points(plot: Rect, m: Mark, parade: bool) -> [Pos2; 3] {
    let lane_w = if parade { plot.width() / 3.0 } else { plot.width() };
    std::array::from_fn(|k| {
        let x = plot.left() + lane_w * (if parade { k as f32 } else { 0.0 } + m.u) + if parade { 0.0 } else { WAVE_APART * (k as f32 - 1.0) };
        egui::pos2(x, plot.bottom() - plot.height() * (m.rgb[k] / 255.0).clamp(0.0, 1.0))
    })
}

/// Sideways distance of the R, G and B dots in the RGB waveform (points).
const WAVE_APART: f32 = 6.0;

/// Vectorscope: `at` maps Cb/Cr to the display, `centre` and `radius` are its circle.
pub fn paint_vectorscope(p: &egui::Painter, at: impl Fn(f32, f32) -> Pos2, centre: Pos2, radius: f32, m: Mark, mode: Mode) {
    let (cb, cr) = crate::vectorscope::cb_cr(m.rgb.map(|c| (c / 255.0).clamp(0.0, 1.0)));
    let mut q = at(cb, cr);
    // outside the zoomed circle: on its rim, in the right direction
    let d = q - centre;
    if d.length() > radius {
        q = centre + d.normalized() * radius;
    }
    let [r, g, b] = m.rgb.map(|c| c.round().clamp(0.0, 255.0) as u8);
    match mode {
        Mode::Off => {}
        Mode::Lines => {
            p.line_segment([centre, q], Stroke::new(1.0, lr::TEXT_DIM().gamma_multiply(0.6 * m.alpha)));
            p.circle_stroke(q, 3.5, Stroke::new(1.0, lr::TEXT_STRONG().gamma_multiply(m.alpha)));
        }
        Mode::Dots => {
            dot(p, q, Color32::from_rgb(r, g, b), m.alpha);
            p.circle_stroke(q, 4.2, Stroke::new(1.0, lr::TEXT_STRONG().gamma_multiply(0.8 * m.alpha)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mode_is_read_back() {
        assert_eq!(mode_from_value(&serde_json::Value::Null), Mode::Dots);
        assert_eq!(mode_from_value(&serde_json::json!("x")), Mode::Dots);
        for m in Mode::ALL {
            assert_eq!(mode_from_value(&serde_json::json!(m.word())), m);
        }
    }

    #[test]
    fn the_spring_settles_and_does_not_overshoot() {
        let (mut e, mut v) = (100.0f32, 0.0f32);
        let mut t = 0.0;
        while t < 0.6 {
            (e, v) = spring(e, v, SMOOTH_S, 1.0 / 120.0);
            assert!(e >= -1e-3, "overshoot {e}");
            t += 1.0 / 120.0;
        }
        assert!(e.abs() < 0.1, "{e}");
        // after the smoothing time well on its way, but not there at once
        let (e1, _) = spring(100.0, 0.0, SMOOTH_S, SMOOTH_S);
        assert!(e1 > 10.0 && e1 < 60.0, "{e1}");
    }

    #[test]
    fn the_spring_does_not_depend_on_the_frame_rate() {
        for fps in [30.0f32, 60.0, 120.0, 144.0] {
            let (mut e, mut v) = (100.0f32, 0.0f32);
            let n = (0.2 * fps).round() as usize;
            for _ in 0..n {
                (e, v) = spring(e, v, SMOOTH_S, 1.0 / fps);
            }
            let (want, _) = spring(100.0, 0.0, SMOOTH_S, n as f32 / fps);
            assert!((e - want).abs() < 0.01, "{fps}: {e} vs {want}");
        }
    }

    #[test]
    fn the_glide_appears_in_place_settles_and_goes_quiet() {
        let mut g = Glide::default();
        let mut now = 0.0;
        assert!(g.step(Some([10.0, 20.0, 30.0, 40.0]), now));
        assert_eq!(g.mark().unwrap().rgb, [10.0, 20.0, 30.0]);
        // a jump glides; after a moment it sits exactly and asks for no more frames
        let mut frames = 0;
        while g.step(Some([200.0, 20.0, 30.0, 40.0]), now) {
            now += 1.0 / 60.0;
            frames += 1;
            assert!(frames < 120);
        }
        assert_eq!(g.mark().unwrap().rgb[0], 200.0);
        assert!(frames > 3, "{frames}");
        // micro jitter inside the dead zone does not move it
        assert!(!g.step(Some([200.5, 19.6, 30.3, 40.2]), now));
        assert_eq!(g.mark().unwrap().rgb, [200.0, 20.0, 30.0]);
        // leaving fades out, then hidden
        let mut frames = 0;
        while g.step(None, now) {
            now += 1.0 / 60.0;
            frames += 1;
            assert!(frames < 60);
        }
        assert!(g.mark().is_none());
    }

    #[test]
    fn a_one_channel_glide_uses_its_own_dead_zone() {
        // the tone equalizer glides EV with a dead zone of a few hundredths
        let mut g: Glide<1> = Glide::new(0.025);
        let mut now = 0.0;
        g.step(Some([-4.0]), now);
        assert_eq!(g.value().unwrap().0, [-4.0]);
        // fades in, then asks for no more frames while the value stands still
        let mut frames = 0;
        while g.step(Some([-4.0]), now) {
            now += 1.0 / 60.0;
            frames += 1;
            assert!(frames < 30);
        }
        assert!(!g.step(Some([-3.99]), now), "inside the dead zone");
        assert_eq!(g.value().unwrap().0, [-4.0]);
        // a step of a zone glides: half way after a few frames, there and quiet after a while
        let mut frames = 0;
        while g.step(Some([-3.0]), now) {
            now += 1.0 / 60.0;
            frames += 1;
            if frames == 4 {
                let v = g.value().unwrap().0[0];
                assert!(v > -4.0 && v < -3.0, "{v}");
            }
            assert!(frames < 120);
        }
        assert_eq!(g.value().unwrap().0, [-3.0]);
        assert!(frames > 3);
    }

    #[test]
    fn a_hue_takes_the_short_way() {
        assert_eq!(unwrap_near(2.0, 358.0, 360.0), 362.0);
        assert_eq!(unwrap_near(358.0, 2.0, 360.0), -2.0);
        assert_eq!(unwrap_near(180.0, 170.0, 360.0), 180.0);
    }

    #[test]
    fn clipping_is_found_by_the_maximum() {
        // 3×1: one blown red pixel beside two dark ones; the mean is far below white, the red channel still counts
        let rgb = [10u8, 10, 10, 255, 40, 40, 10, 10, 10];
        let p = probe(3, 1, &rgb, 0.5, 0.5, [0.0; 2]).unwrap();
        assert!(p.mean[0] < 100.0);
        assert_eq!(p.clipped, [true, false, false]);
        let p = probe(3, 1, &[254u8; 9], 0.5, 0.5, [0.0; 2]).unwrap();
        assert_eq!(p.clipped, [false; 3], "254 is not yet the white of the display");
    }

    #[test]
    fn the_raw_wins_over_the_display() {
        assert_eq!(classify(false, false), Clip::None);
        assert_eq!(classify(true, false), Clip::Display);
        assert_eq!(classify(true, true), Clip::Raw);
        assert_eq!(classify(false, true), Clip::Raw, "clipped in the RAW, darkened in the display: still lost");
    }

    #[test]
    fn the_mean_covers_the_neighbourhood() {
        // 4×1 image: 0, 100, 200, 255 in all channels
        let rgb: Vec<u8> = [0u8, 100, 200, 255].iter().flat_map(|&v| [v, v, v]).collect();
        let m = mean(4, 1, &rgb, 0.3, 0.5, [0.0, 0.0]).unwrap();
        assert_eq!(m[0], 100.0); // 3×1 around column 1
        assert!(mean(4, 1, &rgb, 1.5, 0.5, [0.0; 2]).is_none());
        assert!(mean(0, 0, &[], 0.5, 0.5, [0.0; 2]).is_none());
    }

    #[test]
    fn dots_at_the_edge_stay_whole() {
        let ctx = egui::Context::default();
        let clip = Rect::from_min_max(egui::pos2(10.0, 10.0), egui::pos2(210.0, 110.0));
        let p = egui::Painter::new(ctx, egui::LayerId::background(), clip);
        // 100 % at the top right corner: the dot with its ring lies inside
        let q = inside(&p, egui::pos2(210.0, 10.0), DOT_OUTER);
        assert_eq!(q, egui::pos2(210.0 - DOT_OUTER, 10.0 + DOT_OUTER));
        // in the middle nothing moves
        assert_eq!(inside(&p, egui::pos2(100.0, 50.0), DOT_OUTER), egui::pos2(100.0, 50.0));
    }
}
