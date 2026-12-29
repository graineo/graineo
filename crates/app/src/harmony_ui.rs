//! Section "Farbharmonie" in Edit, right after the colour mixer and the skin tones, before colour grading: the order of
//! the calculation (colour mixer → harmony → skin tones → colour grading) and of the colour sections of the tray.
//! Calculation in `develop::harmony`.
//!
//! A template selector (complementary, analogous, triad, split complementary, square), a hue wheel with the template's
//! sectors, the photo's colours as dots (angle = hue, distance from the centre = chroma, size = share) and a line from
//! each dot to where the harmony pulls its hue. Dragging on the wheel turns the template, a double-click sets the
//! rotation back to 0. Below: the rotation with "Automatisch" (the rotation that bends the photo least), the sliders
//! strength and width and the switch "Haut schützen" (on by default).
//!
//! The dots come from the rendered preview (8-bit, subsampled) while the wheel is on screen. When that rendering
//! already contains a harmony, the hues are taken back through its (monotonic) hue curve, so the dots show the
//! colours before the harmony and do not move along when the template turns.

use crate::sections::Section;
use std::sync::Mutex;
use std::time::Duration;
use sysdirs::clock::Instant;

use develop::harmony::{self, Harmony, HueCurve, Kind};
use develop::Settings;
use eframe::egui::{self, Color32, Stroke};

use crate::lr;

/// Section title (also the key of its help card and of the copy group).
pub const TITLE: &str = "Farbharmonie";

/// Hue bins of the dots.
const BINS: usize = 72;
/// Pixels sampled from the preview for the dots.
const SAMPLES: usize = 40_000;
/// Oklab chroma at the rim of the wheel.
const RIM_CHROMA: f32 = 0.22;

struct State {
    /// photo index, hue histogram, harmony the rendering contained (to take the hues back)
    hist: Option<(usize, Vec<(f32, f32)>, Option<Harmony>)>,
    drawn: Option<Instant>,
    /// photo for which one more rendering was asked (once per photo)
    requested: Option<usize>,
    /// photo index and share of its pixels in shadows, midtones, highlights (thirds of the luma; colour grading)
    tones: Option<(usize, [f32; 3])>,
}

static STATE: Mutex<State> = Mutex::new(State { hist: None, drawn: None, requested: None, tones: None });

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A rendered preview of photo `index` arrived: collect the hue histogram while the wheel is on screen (cheap: about
/// 40 000 sampled pixels).
pub fn observe(index: usize, s: &Settings, rgb: &[u8]) {
    if !state().drawn.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
        return;
    }
    let used = harmony::active(s).then_some(s.harmony);
    let hist = harmony::hue_histogram(rgb, BINS, SAMPLES);
    let tones = tone_shares(rgb, SAMPLES);
    let mut st = state();
    st.hist = Some((index, hist, used));
    st.tones = Some((index, tones));
}

/// Should the open photo be rendered once more to collect the dots (wheel shown, none for this photo yet)? Answers
/// `true` only once per photo.
pub fn needs_render(index: usize) -> bool {
    let mut st = state();
    let shown = st.drawn.is_some_and(|t| t.elapsed() < Duration::from_secs(2));
    if !shown || st.hist.as_ref().is_some_and(|(i, _, _)| *i == index) || st.requested == Some(index) {
        return false;
    }
    st.requested = Some(index);
    true
}

/// Does the wheel need one more frame to ask for the rendering of photo `index` (no histogram and not yet asked)?
fn repaint_wanted(st: &State, index: usize) -> bool {
    !st.hist.as_ref().is_some_and(|(i, _, _)| *i == index) && st.requested != Some(index)
}

/// The photo's colours as (hue before the harmony, chroma, share), if collected for `index`.
fn dots(index: usize) -> Vec<(f32, f32, f32)> {
    let st = state();
    let Some((i, hist, used)) = st.hist.as_ref() else {
        return Vec::new();
    };
    if *i != index {
        return Vec::new();
    }
    let back = used.as_ref().map(HueCurve::new);
    hist.iter()
        .enumerate()
        .filter(|(_, (share, _))| *share > 0.002)
        .map(|(b, &(share, chroma))| {
            let hue = (b as f32 + 0.5) * 360.0 / BINS as f32;
            (back.as_ref().map_or(hue, |c| c.invert(hue)), chroma, share)
        })
        .collect()
}

/// The photo's colours for another wheel (the circle view of colour grading): marks the dots as wanted (so the next
/// preview collects them) and returns them as hue histogram bins ([`harmony::hue_histogram`] layout, Oklab hues), empty
/// until a preview arrived. Asks for one more frame while none is there yet, like the harmony wheel.
pub fn photo_bins(ctx: &egui::Context, index: usize) -> Vec<(f32, f32)> {
    state().drawn = Some(Instant::now());
    let d = dots(index);
    if d.is_empty() && repaint_wanted(&state(), index) {
        ctx.request_repaint();
    }
    bins_of(&d)
}

/// Share of the (subsampled) pixels in shadows, midtones and highlights: luma (Rec. 709 on the encoded values) in
/// thirds.
fn tone_shares(rgb8: &[u8], max_samples: usize) -> [f32; 3] {
    let n = rgb8.len() / 3;
    let step = (n / max_samples.max(1)).max(1);
    let mut c = [0f32; 3];
    for i in (0..n).step_by(step) {
        let l = (0.2126 * rgb8[i * 3] as f32 + 0.7152 * rgb8[i * 3 + 1] as f32 + 0.0722 * rgb8[i * 3 + 2] as f32) / 255.0;
        c[((l * 3.0) as usize).min(2)] += 1.0;
    }
    let sum = c.iter().sum::<f32>().max(1.0);
    c.map(|v| v / sum)
}

/// Tonal shares of photo `index` (see [`tone_shares`]), once a preview was observed for it.
pub fn photo_tones(index: usize) -> Option<[f32; 3]> {
    state().tones.filter(|(i, _)| *i == index).map(|(_, t)| t)
}

/// Dots (hue, chroma, share) back into histogram bins.
fn bins_of(d: &[(f32, f32, f32)]) -> Vec<(f32, f32)> {
    if d.is_empty() {
        return Vec::new();
    }
    let mut bins = vec![(0f32, 0f32); BINS];
    for &(hue, chroma, share) in d {
        let b = ((hue.rem_euclid(360.0) / 360.0 * BINS as f32) as usize).min(BINS - 1);
        let w = bins[b].0 + share;
        bins[b].1 = (bins[b].1 * bins[b].0 + chroma * share) / w.max(1e-9);
        bins[b].0 = w;
    }
    bins
}

fn label(kind: Kind) -> (&'static str, &'static str) {
    match kind {
        Kind::Complementary => ("Kompl.", "Komplementär: zwei gegenüberliegende Farbtöne"),
        Kind::Analogous => ("Analog", "Analog: drei benachbarte Farbtöne"),
        Kind::Triad => ("Dreikl.", "Dreiklang: drei Farbtöne im gleichen Abstand"),
        Kind::SplitComplementary => ("Split", "Split-Komplementär: ein Farbton und die beiden Nachbarn seines Gegenübers"),
        Kind::Square | Kind::None => ("Viereck", "Viereck: vier Farbtöne im gleichen Abstand"),
    }
}

/// Display colour of an Oklab hue on the wheel (fixed lightness and chroma, clipped to sRGB).
fn hue_color(h: f32, chroma: f32) -> Color32 {
    let c = harmony::from_lch(0.72, chroma, h).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    Color32::from_rgb(c[0], c[1], c[2])
}

/// Screen direction of an Oklab hue: as on the vectorscope (`harmony_axis`), 0° to the right, counter-clockwise.
fn dir(h: f32) -> egui::Vec2 {
    let r = crate::harmony_axis::to_screen(h).to_radians();
    egui::vec2(r.cos(), -r.sin())
}

/// The section. `index`: the open photo; `off`: the section's switch (`Bypass::harmony`).
pub fn section(ui: &mut egui::Ui, s: &mut Settings, index: usize, off: &mut bool) {
    // test aid (screenshots): `GRAINEO_HARMONY_OPEN=1` opens the section, `=triad` etc. also chooses a template once, `=complementary@55` with a rotation
    let test = engine::env::var_os("GRAINEO_HARMONY_OPEN").filter(|_| engine::env::var_os("GRAINEO_DATA_DIR").is_some()).map(|v| v.to_string_lossy().into_owned());
    if let Some(kind) = test.as_deref().and_then(test_kind) {
        if s.harmony.kind == Kind::None && !TEST_SET.swap(true, std::sync::atomic::Ordering::Relaxed) {
            s.harmony.kind = kind;
            s.harmony.rotation = test.as_deref().and_then(|v| v.split_once('@')).and_then(|(_, r)| r.parse().ok()).unwrap_or(0.0);
        }
    }
    let changed = !s.harmony.is_default();
    let reset = Section::new(TITLE).default_open(test.is_some()).changed(changed).switch(off).show(ui, |ui| body(ui, &mut s.harmony, index)).reset;
    if reset {
        s.harmony = Harmony::default();
    }
}

static TEST_SET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn test_kind(v: &str) -> Option<Kind> {
    Some(match v.split('@').next().unwrap_or(v) {
        "complementary" => Kind::Complementary,
        "analogous" => Kind::Analogous,
        "triad" => Kind::Triad,
        "split" => Kind::SplitComplementary,
        "square" => Kind::Square,
        _ => return None,
    })
}

fn body(ui: &mut egui::Ui, h: &mut Harmony, index: usize) {
    state().drawn = Some(Instant::now());
    // template: nothing selected while off; a click on the selected one switches it off
    let mut kind = h.kind;
    let options: Vec<(Kind, &str)> = Kind::ALL.iter().map(|&k| (k, label(k).0)).collect();
    let tips: Vec<&str> = Kind::ALL.iter().map(|&k| label(k).1).collect();
    if lr::segmented_full_with_tips(ui, &mut kind, &options, &tips) {
        h.kind = kind;
    }
    ui.add_space(4.0);
    wheel(ui, h, index);
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        lr::field_label(ui, &crate::trf!("Drehung {a}°", a = h.rotation.round().rem_euclid(360.0) as i32));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            lr::locked(ui, crate::lock_reason::harmony(h).as_deref(), |ui| {
                let r = lr::secondary_button(ui, None, crate::tr("Automatisch"));
                lr::hover_tip(ui, &r, crate::tr("Drehung, die das Foto am wenigsten verbiegt"));
                if r.clicked() {
                    let hist = state().hist.as_ref().filter(|(i, _, _)| *i == index).map(|_| ());
                    let d = dots(index);
                    if hist.is_some() && !d.is_empty() {
                        // the hues before the harmony, as histogram bins
                        let bins = bins_of(&d);
                        h.rotation = harmony::auto_rotation(h.kind, &bins);
                    }
                }
            });
        });
    });
    lr::locked(ui, crate::lock_reason::harmony(h).as_deref(), |ui| {
        let mut v = (h.strength * 100.0) as f64;
        // the same sliders as the register's (slider_registry.rs "color_harmony.*"), drawn here on the harmony alone
        if crate::slider_registry::at_origin(ui, "color_harmony.strength", |ui| lr::slider_hint(ui, "Stärke", &mut v, 0.0..=100.0, (harmony::STRENGTH_DEFAULT * 100.0) as f64, 1.0, crate::tr("Wie stark die Farbtöne zur Sektormitte gezogen werden"))) {
            h.strength = v as f32 / 100.0;
        }
        let mut w = h.width as f64;
        if crate::slider_registry::at_origin(ui, "color_harmony.width", |ui| lr::slider_hint(ui, "Breite", &mut w, harmony::WIDTH_MIN as f64..=harmony::WIDTH_MAX as f64, harmony::WIDTH_DEFAULT as f64, 1.0, crate::tr("Wie breit jeder Sektor bei voller Stärke bleibt, in Grad"))) {
            h.width = w as f32;
        }
        let mut p = h.protect_skin;
        let r = lr::switch_label(ui, &mut p, "Haut schützen");
        lr::hover_tip(ui, &r, crate::tr("Hauttöne behalten ihren Farbton"));
        h.protect_skin = p;
    });
}

fn wheel(ui: &mut egui::Ui, h: &mut Harmony, index: usize) {
    let size = ui.available_width().min(220.0);
    let (outer, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), size), egui::Sense::hover());
    let rect = egui::Rect::from_center_size(outer.center(), egui::vec2(size, size));
    let resp = ui.interact(rect, egui::Id::unique("harmony-wheel"), egui::Sense::click_and_drag());
    let center = rect.center();
    let r_out = size * 0.5 - 2.0;
    let ring = 10.0;
    let r_in = r_out - ring;
    // turn: the angle the pointer travelled around the centre
    if resp.dragged() && h.kind != Kind::None {
        if let Some(p) = resp.interact_pointer_pos() {
            let d = resp.drag_delta();
            let a0 = { let v = p - d - center; crate::harmony_axis::from_screen((-v.y).atan2(v.x).to_degrees()) };
            let a1 = { let v = p - center; crate::harmony_axis::from_screen((-v.y).atan2(v.x).to_degrees()) };
            h.rotation = (h.rotation + harmony::delta(a1, a0)).rem_euclid(360.0);
        }
    }
    if resp.double_clicked() {
        h.rotation = 0.0;
    }
    lr::hover_tip(ui, &resp, crate::tr("Ziehen dreht die Sektoren, Doppelklick setzt die Drehung zurück"));
    let painter = ui.painter_at(outer);
    // hue ring
    let steps = 120;
    for i in 0..steps {
        let a = i as f32 * 360.0 / steps as f32;
        let b = (i + 1) as f32 * 360.0 / steps as f32;
        let pts = vec![center + dir(a) * r_in, center + dir(a) * r_out, center + dir(b) * r_out, center + dir(b) * r_in];
        painter.add(egui::Shape::convex_polygon(pts, hue_color((a + b) * 0.5, 0.12), Stroke::NONE));
    }
    painter.circle_stroke(center, r_in, Stroke::new(1.0, lr::RULE()));
    // sectors: node ± width/2 as a wedge, the node as a line to the ring
    if h.kind != Kind::None {
        let dim = !h.active();
        for n in h.kind.nodes() {
            let c = n + h.rotation;
            let half = h.width * 0.5;
            let mut pts = vec![center];
            for k in 0..=16 {
                pts.push(center + dir(c - half + k as f32 * h.width / 16.0) * r_in);
            }
            let fill = lr::gray_alpha(0xd0, if dim { 14 } else { 26 });
            painter.add(egui::Shape::convex_polygon(pts, fill, Stroke::NONE));
            painter.line_segment([center, center + dir(c) * r_out], Stroke::new(1.5, lr::TEXT()));
            painter.circle_filled(center + dir(c) * (r_in + ring * 0.5), 3.5, hue_color(c, 0.14));
            painter.circle_stroke(center + dir(c) * (r_in + ring * 0.5), 3.5, Stroke::new(1.0, lr::TEXT()));
        }
    }
    // the photo's colours and where they are pulled
    let curve = h.active().then(|| HueCurve::new(h));
    let r_dot = |chroma: f32| (chroma / RIM_CHROMA).clamp(0.0, 1.0).sqrt() * (r_in - 6.0);
    let d = dots(index);
    for &(hue, chroma, _) in &d {
        if let Some(c) = &curve {
            let to = hue + c.at(hue);
            if harmony::delta(to, hue).abs() > 1.0 {
                let r = r_dot(chroma);
                let n = 8;
                let pts: Vec<egui::Pos2> = (0..=n).map(|k| center + dir(hue + harmony::delta(to, hue) * k as f32 / n as f32) * r).collect();
                painter.add(egui::Shape::line(pts, Stroke::new(1.0, lr::TEXT_DIM())));
            }
        }
    }
    for &(hue, chroma, share) in &d {
        let p = center + dir(hue) * r_dot(chroma);
        let radius = (share.sqrt() * 14.0).clamp(1.5, 7.0);
        painter.circle_filled(p, radius, hue_color(hue, chroma.min(0.15)));
        painter.circle_stroke(p, radius, Stroke::new(0.75, lr::gray_alpha(0x10, 160)));
    }
    // no dots yet: one more frame so that the app asks for the rendering (`needs_render`); the preview that arrives
    // repaints by itself. A photo without colours (grey) or one already asked for never polls.
    if d.is_empty() && repaint_wanted(&state(), index) {
        ui.ctx().request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without dots the wheel polls no more: one frame until the rendering is asked, none after or with a histogram.
    #[test]
    fn no_polling_without_dots() {
        let mut st = State { hist: None, drawn: None, requested: None, tones: None };
        assert!(repaint_wanted(&st, 2));
        st.requested = Some(2);
        assert!(!repaint_wanted(&st, 2));
        st.hist = Some((3, Vec::new(), None));
        assert!(!repaint_wanted(&st, 3), "a grey photo (histogram, no dots) never polls");
        assert!(repaint_wanted(&st, 4));
    }
}
