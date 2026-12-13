//! Detail graph (1.8): one curve over detail sizes (coarse → fine) that shows clarity, texture and sharpening as
//! points of "enhance" above the zero line and the noise reduction as "smooth" below it, over the noise of the photo
//! per detail size. The graph stands in the section "Details" (until 1.7 "Schärfen"): the points of that section
//! (clarity, texture, sharpening) are coupled to its sliders, dragging a point changes the slider value and the other
//! way round. The smoothing points belong to the section "Rauschen"; since 1.8 they are dragged here too (hollow
//! rings), writing the same fields as that section's sliders, unless the section is off or the slider locked. A view switch shows brightness or colour noise.
//!
//! The graph is an other view of existing values, it adds no computation of its own: what it shows of the noise is an
//! estimate for the display (ISO and, for other cameras, the shape of the measured noise profile per wavelet layer).

use crate::lr;
use develop::Settings;
use egui::{Color32, Pos2, Rect, Sense, Stroke};

/// Height of the value range ±100 per size step S/M/L in points (without the room for the points at its ends and the
/// rows below). M is the size up to 1.8; L doubles it so the areas and the point names stand apart and dragging is finer.
const PLOT_H: [f32; 3] = [86.0, 150.0, 300.0];
/// Room above and below the value range inside the plot: a point at ±100 (and its halo) stays whole inside the plot,
/// never on the zone names below or the row above.
const V_PAD: f32 = 10.0;
/// Room above the plot.
const TOP: f32 = 2.0;
/// Rows below the plot (zone names, in L a second staggered row of them, the axis title "grob → fein"): gap above the
/// first row and between the rows.
const ROW_GAP: f32 = 3.0;
/// Pick radius of a point: 26 pt across, far larger than the drawn point.
const PICK: f32 = 13.0;
/// Least horizontal distance between two points of a view on screen (the one rule that keeps every pair apart, see
/// [`Places::spread`]): their pick areas never overlap and the drawn points (with their halos) stand side by side,
/// whatever their values, so a press always takes the point under it.
const POINT_GAP: f32 = 2.0 * PICK + 2.0;
/// A press this close to a curve takes the point that shapes the curve there, if it lies within one zone.
const CURVE_PICK: f32 = 6.0;
const CURVE_REACH: f32 = 0.2;
/// Radius of the halo under a hovered or held point.
const HALO: f32 = 10.0;
/// Room every point keeps free of names (half side), and the distance of a name's middle from its point.
const POINT_CLEAR: f32 = 6.0;
const LABEL_OFFSET: f32 = 15.0;
/// Least horizontal room between two names side by side (so „Foveon-Struktur“ and „Luminanz“ never read as one).
const LABEL_GAP: f32 = 6.0;
/// Gap between the zero line and the turned axis words.
const WORD_GAP: f32 = 5.0;
/// Key in `settings.json`: size step of the graph ("s", "m", "l"; missing = "m").
pub const SIZE_KEY: &str = "detailGraphSize";
const SIZE_NAMES: [&str; 3] = ["s", "m", "l"];
/// 0 = not read yet, otherwise step + 1 (read once from the settings, then kept here).
static SIZE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Size step from a value of `settings.json` (missing or unknown: M).
pub fn size_from_value(v: &serde_json::Value) -> usize {
    v.as_str().and_then(|s| SIZE_NAMES.iter().position(|n| *n == s)).unwrap_or(1)
}

/// The chosen size step (0 = S, 1 = M, 2 = L).
pub fn size_step() -> usize {
    use std::sync::atomic::Ordering;
    if let Some(step) = test_aid().and_then(|t| t.size) {
        return step;
    }
    match SIZE.load(Ordering::Relaxed) {
        0 => {
            let s = size_from_value(&library::settings::value(SIZE_KEY));
            SIZE.store(s as u8 + 1, Ordering::Relaxed);
            s
        }
        n => (n as usize - 1).min(2),
    }
}

/// Choose and remember the size step.
pub fn set_size_step(step: usize) {
    let step = step.min(2);
    SIZE.store(step as u8 + 1, std::sync::atomic::Ordering::Relaxed);
    library::settings::set(SIZE_KEY, serde_json::json!(SIZE_NAMES[step]));
}

/// Keys in `settings.json`: horizontal axis ("exact" = detail size in pixels, log scale; "overview" = five equal
/// zones) and vertical axis ("compressed" = signed square root; "linear"). Missing: exact and compressed (user
/// 02.12.2026).
pub const AXIS_X_KEY: &str = "detailGraphAxisX";
pub const AXIS_Y_KEY: &str = "detailGraphAxisY";
/// 0 = not read yet, 1 = off, 2 = on (exact / compressed).
static AXIS_X: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static AXIS_Y: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

#[cfg(test)]
thread_local! {
    /// Unit tests: the axes of this thread (exact, compressed); default the overview and linear.
    static TEST_AXES: std::cell::Cell<(bool, bool)> = const { std::cell::Cell::new((false, false)) };
}

fn axis_mode(cell: &std::sync::atomic::AtomicU8, key: &str, on: &str, test: Option<bool>) -> bool {
    use std::sync::atomic::Ordering;
    #[cfg(test)]
    {
        let _ = (cell, test);
        let (x, y) = TEST_AXES.with(|a| a.get());
        return if key == AXIS_X_KEY { x } else { y };
    }
    #[allow(unreachable_code)]
    if let Some(t) = test {
        return t;
    }
    match cell.load(Ordering::Relaxed) {
        0 => {
            let v = library::settings::value(key).as_str().is_none_or(|v| v == on);
            cell.store(if v { 2 } else { 1 }, Ordering::Relaxed);
            v
        }
        n => n == 2,
    }
}

fn set_axis_mode(cell: &std::sync::atomic::AtomicU8, key: &str, value: bool, on: &str, off: &str) {
    cell.store(if value { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
    library::settings::set(key, serde_json::json!(if value { on } else { off }));
}

/// Horizontal axis in pixels (log scale) instead of five equal zones?
pub fn exact_x() -> bool {
    axis_mode(&AXIS_X, AXIS_X_KEY, "exact", test_aid().and_then(|t| t.exact))
}

/// Vertical axis compressed (signed square root: small values stretched, large ones squeezed)?
pub fn compressed_y() -> bool {
    axis_mode(&AXIS_Y, AXIS_Y_KEY, "compressed", test_aid().and_then(|t| t.compressed))
}

/// The menu ⋮ of the section "Details" (user 02.12.2026): the size S/M/L (no row of its own over the view switch; a
/// double click on the graph beside a point switches to the next size), then the two axes.
pub fn menu(ui: &mut egui::Ui) {
    let enabled = ui.is_enabled();
    let curve = show_curve();
    if lr::menu_item_icon(ui, if curve { lr::Icon::Check } else { lr::Icon::Circle }, crate::tr("Kurve zeigen"), enabled) {
        set_show_curve(!curve);
    }
    if !curve {
        // without the curve its size, axes and the extra sliders have no meaning
        return;
    }
    ui.separator();
    if let Some(i) = lr::size_menu(ui, size_step(), enabled) {
        set_size_step(i);
    }
    let choice = |ui: &mut egui::Ui, title: &str, now: bool, a: &str, b: &str| -> Option<bool> {
        ui.separator();
        ui.label(egui::RichText::new(crate::tr(title)).size(lr::UI_SIZE - 1.0).color(lr::TEXT_DIM()));
        let mut pick = None;
        for (on, label) in [(false, a), (true, b)] {
            let icon = if on == now { lr::Icon::CheckCircle } else { lr::Icon::Circle };
            if lr::menu_item_icon(ui, icon, crate::tr(label), enabled) {
                pick = Some(on);
            }
        }
        pick
    };
    if let Some(v) = choice(ui, "Waagrecht", exact_x(), "Übersichtlich", "Genau (Pixel)") {
        set_axis_mode(&AXIS_X, AXIS_X_KEY, v, "exact", "overview");
    }
    if let Some(v) = choice(ui, "Senkrecht", compressed_y(), "Linear", "Gestaucht") {
        set_axis_mode(&AXIS_Y, AXIS_Y_KEY, v, "compressed", "linear");
    }
    ui.separator();
    let on = show_sliders();
    if lr::menu_item_icon(ui, if on { lr::Icon::Check } else { lr::Icon::Circle }, crate::tr("Regler zusätzlich zeigen"), enabled) {
        set_show_sliders(!on);
    }
}

/// What the graph knows about the photo.
#[derive(Debug, Clone, Copy, Default)]
pub struct Photo {
    /// Sigma Foveon: smoothing points "Foveon-Struktur", "Foveon-Feindetail" (detail bands) and the Sigma noise sliders.
    pub sigma: bool,
    /// The texture slider is offered (other cameras).
    pub texture: bool,
    /// Capture ISO, if known.
    pub iso: Option<f32>,
    /// Noise σ per wavelet layer (fine → coarse) of the green channel, from the noise profile of other cameras.
    pub layers: Option<[f32; 6]>,
    /// The section "Rauschen" is switched off: its points are dimmed and cannot be dragged.
    pub noise_off: bool,
    /// The luminance/colour noise sliders are locked there (Sigma: Foveon detail off, Quattro/Classic below ISO 400;
    /// other cameras: no noise reduction possible).
    pub nr_locked: bool,
    /// The Foveon band sliders are locked (monochrome).
    pub bands_locked: bool,
    /// Long edge of the full image in pixels (0: unknown, 6000 assumed): the size of what clarity acts on follows it.
    pub long_edge: f32,
}

/// Ends of the horizontal axis "Genau (Pixel)": detail sizes from 0.5 px (fine, right) to 512 px (coarse, left).
const PX_FINE: f32 = 0.5;
const PX_COARSE: f32 = 512.0;
/// Ticks of that axis (pixels).
const PX_TICKS: [f32; 7] = [1.0, 2.0, 5.0, 10.0, 50.0, 200.0, 500.0];
/// Borders of the zones on that axis (pixels, coarse → fine): Form | Struktur | Textur | Feindetail | Rauschen.
const PX_ZONES: [f32; 4] = [48.0, 12.0, 4.0, 1.5];

/// Place (0 coarse … 1 fine) of a detail size of `r` pixels on the axis "Genau (Pixel)".
fn px_u(r: f32) -> f32 {
    (1.0 - (r.max(PX_FINE) / PX_FINE).ln() / (PX_COARSE / PX_FINE).ln()).clamp(0.0, 1.0)
}

/// Texture as a sharpening radius (pixels): the reach of texture over the reach of sharpening at 1 px.
fn texture_radius(long_edge: f32) -> f32 {
    develop::local_contrast::texture_reach(long_edge) / develop::detail_sharpen::reach(1.0)
}

/// Where the points and the measured noise levels stand on the horizontal axis (0 coarse … 1 fine).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Places {
    clarity: f32,
    texture: f32,
    sharpen: f32,
    structure: f32,
    fine: f32,
    luma: f32,
    chroma: f32,
    /// the noise levels of the profile (fine → coarse)
    layers: [f32; 6],
}

impl Places {
    /// The places of the mode chosen ([`exact_x`]).
    fn of(s: &Settings, p: &Photo) -> Self {
        Self::with(s, p, exact_x())
    }

    /// The places of the points of `view` on a plot `width` points wide: [`Self::of`], then
    /// [`spread`](Self::spread) so no two points (and their pick areas) overlap at any value.
    fn on_plot(s: &Settings, p: &Photo, view: View, width: f32) -> Self {
        let raw = Self::of(s, p);
        let keys: Vec<Key> = points_at(s, p, view, &raw).iter().map(|q| q.key).collect();
        raw.spread(&keys, POINT_GAP / width.max(1.0))
    }

    /// Place of point `k`.
    fn get(&mut self, k: Key) -> &mut f32 {
        match k {
            Key::Clarity => &mut self.clarity,
            Key::Texture => &mut self.texture,
            Key::Sharpen => &mut self.sharpen,
            Key::Structure => &mut self.structure,
            Key::Fine => &mut self.fine,
            Key::Luma => &mut self.luma,
            Key::Chroma => &mut self.chroma,
        }
    }

    /// Moves the points `keys` apart so that neighbours stand at least `gap` (0 … 1 of the axis) apart, keeping their
    /// order (by place; at the same place by [`Key`], so sharpening stands left of the luminance noise reduction) and
    /// inside the axis, each as near to its own place as possible (least squares). Every point of a view can reach
    /// the height of every other (all lie on the zero line at 0), so the distance holds for every pair, not only for
    /// points of the same curve. The curves are built from these places, so they still run through the points.
    fn spread(mut self, keys: &[Key], gap: f32) -> Self {
        let mut ks: Vec<(Key, f32)> = keys.iter().map(|&k| (k, *self.get(k))).collect();
        ks.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        let raw: Vec<f32> = ks.iter().map(|q| q.1).collect();
        for ((k, _), u) in ks.iter().zip(spread_apart(&raw, gap)) {
            *self.get(*k) = u;
        }
        self
    }

    /// `exact`: at the sizes the processing really works at, in pixels of the full image (taken from the processing
    /// itself, see the `band_sizes`/`level_sizes` functions); otherwise the fixed places of the overview.
    fn with(s: &Settings, p: &Photo, exact: bool) -> Self {
        if !exact {
            return Places {
                clarity: 0.16,
                texture: 0.48,
                sharpen: sharpen_u(s.sharpen_radius),
                structure: 0.4,
                fine: 0.72,
                luma: 0.95,
                chroma: 0.3,
                layers: std::array::from_fn(|i| 0.96 - i as f32 / 6.0),
            };
        }
        let long = if p.long_edge > 0.0 { p.long_edge } else { 6000.0 };
        let clarity = develop::local_contrast::band_sizes(long).0;
        // texture on the scale of the sharpening radius: the radius whose sharpening reaches as coarse as texture
        // does (both measured the same way; the mean σ of the pyramid levels put it a third to half too fine, right of
        // the sharpening, though it reaches coarser)
        let texture = texture_radius(long);
        let sharpen = develop::detail_sharpen::Params::from_settings(s, 1.0).radius;
        let (fine, structure) = develop::foveon_texture::band_sizes();
        let nr = raw::noise::NoiseReduction { luminance: s.raw.nr_luma, luminance_detail: s.raw.nr_luma_detail, color: s.raw.nr_color, color_detail: s.raw.nr_color_detail };
        let (luma, chroma) = if p.sigma {
            // Sigma's luminance noise reduction acts on the residual below the first band step (half the fine band's
            // middle); its colour smoothing over the colour levels, shown at their middle
            (fine / 2.0, raw::noise::level_sizes(&raw::noise::NoiseReduction::default(), None).1)
        } else {
            raw::noise::level_sizes(&nr, p.layers)
        };
        Places {
            clarity: px_u(clarity),
            texture: px_u(texture),
            sharpen: px_u(sharpen),
            structure: px_u(structure),
            fine: px_u(fine),
            luma: px_u(luma),
            chroma: px_u(chroma),
            layers: std::array::from_fn(|i| px_u((i as f32 + 0.5).exp2())),
        }
    }
}

/// Which noise the graph shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    Luminance,
    Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Clarity,
    Texture,
    Sharpen,
    Luma,
    Fine,
    Structure,
    Chroma,
}

struct Point {
    key: Key,
    u: f32,
    v: f32,
    name: &'static str,
}

const ZONES: [&str; 5] = ["Form", "Struktur", "Textur", "Feindetail", "Rauschen"];

/// Smooth curve through the knots (u ascending): cosine blend between neighbours, so every knot lies on the curve
/// and the slope is zero there (no overshoot between the points).
fn through(k: &[(f32, f32)], u: f32) -> f32 {
    let mut k: Vec<(f32, f32)> = k.to_vec();
    k.sort_by(|a, b| a.0.total_cmp(&b.0));
    if u <= k[0].0 {
        return k[0].1;
    }
    for w in k.windows(2) {
        let ((u0, v0), (u1, v1)) = (w[0], w[1]);
        if u <= u1 {
            let f = if u1 > u0 { (u - u0) / (u1 - u0) } else { 1.0 };
            let f = 0.5 - 0.5 * (f * std::f32::consts::PI).cos();
            return v0 + (v1 - v0) * f;
        }
    }
    k[k.len() - 1].1
}

fn gauss(u: f32, c: f32, w: f32) -> f32 {
    (-(u - c).powi(2) / (2.0 * w * w)).exp()
}

/// Places `u` (ascending, 0 … 1) moved apart to at least `gap` between neighbours, inside 0 … 1, with the least
/// squared shift: with y_i = x_i − i·gap the distances become y ascending, an isotonic regression of u_i − i·gap
/// (pooling adjacent violators), clamped to the room the axis leaves. A gap the axis cannot hold for all points
/// shrinks to an even spacing.
fn spread_apart(u: &[f32], gap: f32) -> Vec<f32> {
    let n = u.len();
    if n < 2 {
        return u.to_vec();
    }
    let gap = gap.min(1.0 / (n - 1) as f32);
    // blocks of pooled values: (sum, count)
    let mut blocks: Vec<(f32, usize)> = Vec::with_capacity(n);
    for (i, &x) in u.iter().enumerate() {
        blocks.push((x - i as f32 * gap, 1));
        while blocks.len() > 1 {
            let (s1, c1) = blocks[blocks.len() - 1];
            let (s0, c0) = blocks[blocks.len() - 2];
            if s0 / c0 as f32 <= s1 / c1 as f32 {
                break;
            }
            blocks.pop();
            *blocks.last_mut().unwrap() = (s0 + s1, c0 + c1);
        }
    }
    let hi = 1.0 - (n - 1) as f32 * gap;
    blocks.iter().flat_map(|&(sum, c)| std::iter::repeat_n((sum / c as f32).clamp(0.0, hi.max(0.0)), c)).enumerate().map(|(i, y)| y + i as f32 * gap).collect()
}

/// Horizontal place of the sharpening point: a larger radius moves it towards coarser detail.
fn sharpen_u(radius: f32) -> f32 {
    (0.86 - (radius - 1.0) * 0.12).clamp(0.6, 0.92)
}

#[cfg(test)]
fn points(s: &Settings, p: &Photo, view: View, width: f32) -> Vec<Point> {
    points_at(s, p, view, &Places::on_plot(s, p, view, width))
}

/// The points at the places `pl` (computed once per frame with [`Places::on_plot`]).
fn points_at(s: &Settings, p: &Photo, view: View, pl: &Places) -> Vec<Point> {
    let pl = *pl;
    // Sigma photos with the extended noise reduction: its two sliders have their own scale (strength of the shrinkage,
    // the noise comes from the calibration) and sit right below; Sigma's luminance and colour steps act not at all
    // then, so their points are left out instead of moving a value without effect
    let extended = p.sigma && s.raw.foveon_noise.is_some();
    if view == View::Color {
        if extended {
            return Vec::new();
        }
        let v = if p.sigma { sigma_nr(s.nr_chroma) } else { s.raw.nr_color };
        return vec![Point { key: Key::Chroma, u: pl.chroma, v: -v, name: "Farbe" }];
    }
    let mut out = vec![Point { key: Key::Clarity, u: pl.clarity, v: s.clarity * 100.0, name: "Klarheit" }];
    if p.texture {
        out.push(Point { key: Key::Texture, u: pl.texture, v: s.raw.texture * 100.0, name: "Struktur" });
    }
    out.push(Point { key: Key::Sharpen, u: pl.sharpen, v: s.sharpen * 50.0, name: "Schärfen" });
    if p.sigma {
        if s.denoise {
            out.push(Point { key: Key::Structure, u: pl.structure, v: -(100.0 - s.detail_structure * 50.0).clamp(0.0, 100.0), name: crate::detail_ui::STRUCTURE_KEY });
            out.push(Point { key: Key::Fine, u: pl.fine, v: -(100.0 - s.detail_fine * 50.0).clamp(0.0, 100.0), name: crate::detail_ui::FINE_KEY });
        }
        if !extended {
            out.push(Point { key: Key::Luma, u: pl.luma, v: -sigma_nr(s.nr_luma), name: "Luminanz" });
        }
    } else {
        out.push(Point { key: Key::Luma, u: pl.luma, v: -s.raw.nr_luma, name: "Luminanz" });
    }
    out
}

fn lower(k: Key) -> bool {
    matches!(k, Key::Luma | Key::Fine | Key::Structure | Key::Chroma)
}

/// Why a smoothing point (section "Rauschen") cannot be dragged here, if so: the section is off, or its slider is
/// locked there. Points of the section "Details" itself are never blocked.
fn blocked(k: Key, p: &Photo) -> Option<()> {
    let locked = match k {
        Key::Luma | Key::Chroma => p.nr_locked,
        Key::Fine | Key::Structure => p.bands_locked,
        _ => return None,
    };
    (p.noise_off || locked).then_some(())
}

/// Can the point be dragged? The own points always; the smoothing points act on the same fields as the sliders of
/// the section "Rauschen" (1.8), unless that section is off or the slider locked.
fn draggable(k: Key, p: &Photo) -> bool {
    blocked(k, p).is_none()
}

/// Displayed name of a point (the Foveon bands have their own labels).
fn label(pt: &Point) -> String {
    match pt.key {
        Key::Fine => crate::detail_ui::fine_label().to_string(),
        Key::Structure => crate::detail_ui::structure_label().to_string(),
        _ => crate::tr(pt.name).to_string(),
    }
}

/// Name of a point in its tooltip: the noise points say what they reduce.
fn tip_name(pt: &Point) -> String {
    match pt.key {
        Key::Luma => crate::tr("Rauschminderung (Luminanz)").to_string(),
        Key::Chroma => crate::tr("Rauschminderung (Farbe)").to_string(),
        _ => label(pt),
    }
}

/// Graph units of one step of Sigma's noise sliders: the Foveon noise reduction exists only at the five steps of the
/// camera's calibration (0, 0.25 … 1), there are no values in between (`develop::denoise`, base cache key in quarters).
const SIGMA_NR_STEP: f32 = 25.0;

/// Strength of a Sigma noise slider in graph units (0 … 100); "Off" ([`develop::NR_OFF`], below the range) shows as
/// 0, never as a point above the zero line.
fn sigma_nr(v: f64) -> f32 {
    v.clamp(0.0, 1.0) as f32 * 100.0
}

/// Writes the value `v` (graph units, −100 … 100) of point `k` into the settings.
fn set(s: &mut Settings, p: &Photo, k: Key, v: f32) {
    let up = v.clamp(-100.0, 100.0);
    let down = (-v).clamp(0.0, 100.0);
    let quarter = |x: f32| (x / SIGMA_NR_STEP).round() * SIGMA_NR_STEP / 100.0;
    match k {
        Key::Clarity => s.clarity = (up.round() / 100.0).clamp(-1.0, 1.0),
        Key::Texture => s.raw.texture = (up.round() / 100.0).clamp(-1.0, 1.0),
        Key::Sharpen => s.sharpen = (up.clamp(0.0, 100.0).round() / 50.0).clamp(0.0, 2.0),
        Key::Luma if p.sigma => s.nr_luma = f64::from(quarter(down)),
        Key::Luma => s.raw.nr_luma = down.round(),
        Key::Fine => s.detail_fine = (((100.0 - down) / 50.0) * 20.0).round() / 20.0,
        Key::Structure => s.detail_structure = (((100.0 - down) / 50.0) * 20.0).round() / 20.0,
        Key::Chroma if p.sigma => s.nr_chroma = f64::from(quarter(down)),
        Key::Chroma => s.raw.nr_color = down.round(),
    }
}

/// Default value of point `k` (double-click).
fn reset(s: &mut Settings, k: Key) {
    let d = Settings::default();
    match k {
        Key::Clarity => s.clarity = d.clarity,
        Key::Texture => s.raw.texture = d.raw.texture,
        Key::Sharpen => s.sharpen = d.sharpen,
        Key::Luma => {
            s.nr_luma = d.nr_luma;
            s.raw.nr_luma = d.raw.nr_luma;
        }
        Key::Fine => s.detail_fine = d.detail_fine,
        Key::Structure => s.detail_structure = d.detail_structure,
        Key::Chroma => {
            s.nr_chroma = d.nr_chroma;
            s.raw.nr_color = d.raw.nr_color;
        }
    }
}

/// Graph units of the noise at full strength for the capture ISO (100 → 10, 800 → 28, 3200 → 57, capped at 80).
fn noise_amplitude(iso: Option<f32>) -> f32 {
    (10.0 * (iso.unwrap_or(200.0).max(50.0) / 100.0).sqrt()).clamp(6.0, 80.0)
}

/// Shape of the luminance noise over the detail size u (0 … 1, fine at 1): from the measured layers when known.
fn noise_shape(p: &Photo, pl: &Places, u: f32) -> f32 {
    if let Some(l) = p.layers {
        let max = l.iter().copied().fold(0.0f32, f32::max);
        if max > 0.0 {
            // the layers stand at their places (finest right), in between interpolated: x = layer index
            let at = &pl.layers;
            let x = if u >= at[0] {
                0.0
            } else {
                (0..5).find(|&i| u >= at[i + 1]).map_or(5.0, |i| i as f32 + (at[i] - u) / (at[i] - at[i + 1]).max(1e-6))
            };
            let (i, f) = (x.floor() as usize, x.fract());
            let a = l[i] / max;
            let b = l[(i + 1).min(5)] / max;
            return (a + (b - a) * f) * u.powf(0.6);
        }
    }
    u.powf(2.4)
}

struct Model<'a> {
    s: &'a Settings,
    p: &'a Photo,
    amp: f32,
    /// the places, computed once per frame (not for every sample of the curves)
    pl: Places,
}

impl<'a> Model<'a> {
    /// The model of `view` on a plot `width` points wide (the places of its points, [`Places::on_plot`]).
    fn new(s: &'a Settings, p: &'a Photo, amp: f32, view: View, width: f32) -> Self {
        Model { s, p, amp, pl: Places::on_plot(s, p, view, width) }
    }

    fn places(&self) -> Places {
        self.pl
    }

    /// Upper curve "enhance": a smooth curve through the points clarity, texture and sharpening (they lie on it).
    fn raw_gain(&self, u: f32) -> f32 {
        let s = self.s;
        let pl = self.places();
        let mut k = vec![(0.0, s.clarity * 100.0 * 0.6), (pl.clarity, s.clarity * 100.0)];
        if self.p.texture {
            k.push((pl.texture, s.raw.texture * 100.0));
        } else {
            k.push(((pl.clarity + pl.sharpen) / 2.0, 0.5 * (s.clarity * 100.0 + s.sharpen * 50.0) * 0.4));
        }
        let su = pl.sharpen;
        k.push((su, s.sharpen * 50.0));
        // beyond the sharpening point the curve falls off towards the finest end
        let fall = 0.55 + (sharpen_u(s.sharpen_radius) - 0.6) * 1.2;
        k.push((1.0, s.sharpen * 50.0 * fall));
        through(&k, u).clamp(-100.0, 100.0)
    }

    /// Lower curve "smooth" (0 … 100, drawn downwards) through the noise points.
    fn smooth(&self, u: f32) -> f32 {
        let s = self.s;
        let pl = self.places();
        let k: Vec<(f32, f32)> = if self.p.sigma {
            let luma = sigma_nr(s.nr_luma);
            if s.denoise {
                let st = (100.0 - s.detail_structure * 50.0).clamp(0.0, 100.0);
                let fi = (100.0 - s.detail_fine * 50.0).clamp(0.0, 100.0);
                // through every point: the bands act down to the fine band's middle, the luminance noise reduction
                // on the residual finer than that (where its point stands), so the finest end follows it alone
                vec![(0.0, 0.0), (pl.clarity, st * 0.15), (pl.structure, st), (pl.fine, fi), (pl.luma, luma), (1.0, luma)]
            } else {
                vec![(0.0, 0.0), ((pl.luma - 0.35).max(0.0), 0.0), (pl.luma, luma), (1.0, luma)]
            }
        } else {
            let l = s.raw.nr_luma;
            vec![(0.0, 0.0), ((pl.luma - 0.4).max(0.0), l * 0.08), (pl.luma, l), (1.0, l)]
        };
        through(&k, u).clamp(0.0, 100.0)
    }

    fn csmooth(&self, u: f32) -> f32 {
        let v = if self.p.sigma { sigma_nr(self.s.nr_chroma) } else { self.s.raw.nr_color };
        let c = self.places().chroma;
        through(&[(0.0, v * 0.55), (c, v), ((c + 0.45).min(0.99), v * 0.25), (1.0, 0.0)], u).clamp(0.0, 100.0)
    }

    fn noise0(&self, u: f32) -> f32 {
        self.amp * noise_shape(self.p, &self.places(), u)
    }

    fn noise(&self, u: f32) -> f32 {
        self.noise0(u) * (1.0 - self.smooth(u) * 0.0085)
    }

    fn cnoise0(&self, u: f32) -> f32 {
        self.amp * 0.9 * gauss(u, self.places().chroma + 0.04, 0.17)
    }

    fn cnoise(&self, u: f32) -> f32 {
        self.cnoise0(u) * (1.0 - self.csmooth(u) * 0.0088)
    }

    /// Effective enhancement: with the noise threshold on, the part within the noise is not sharpened.
    fn gain(&self, u: f32) -> f32 {
        let g = self.raw_gain(u);
        let t = self.s.sharpen_noise;
        if t <= 0.0 || g <= 0.0 {
            return g;
        }
        let n = self.noise(u) * t * (1.0 - self.s.sharpen_mask / 1.6);
        g * (1.0 - n / (n + g.max(1.0) * 0.35 + 6.0))
    }
}

/// Draws the view switch, the graph and the "noise threshold" switch. Returns `true` when a value changed.
pub fn show(ui: &mut egui::Ui, s: &mut Settings, p: &Photo) -> bool {
    let id = ui.id().with("detail-graph");
    let mut view: View = ui.ctx().data(|d| d.get_temp(id.with("view"))).unwrap_or_default();
    // test aid: its view stands in the switch too
    if let Some(v) = test_aid().and_then(|t| t.view) {
        view = v;
    }
    let options = [(View::Luminance, "Helligkeit"), (View::Color, "Farbe")];
    let tips = ["Helligkeitsrauschen, Verstärken und Glätten", "Farbrauschen und Farb-Glättung"];
    // label and switch side by side, or the label above when even that is too narrow
    let changed_view = lr::labeled_segmented(ui, "Ansicht", &mut view, &options, lr::SegRow { tips: &tips, fill: true, ..lr::SegRow::DEFAULT });
    if changed_view {
        ui.ctx().data_mut(|d| d.insert_temp(id.with("view"), view));
    }
    plot(ui, s, p, view, id, size_step())
}

/// Rows below the sharpening sliders: method ("Klassisch | Ohne Halos") and the noise threshold (0 = off, 100 % = the
/// photo's own noise per detail size, see `develop::detail_sharpen`).
/// Where the pass is kept in which the graph last had the keyboard focus (0: not): the arrows, Tab and Esc then belong
/// to it, not to the global shortcuts (photo steps, rating).
fn focus_pass_id() -> egui::Id {
    egui::Id::new("detail-graph-focus-pass")
}

/// Tab presses handed over by the app's input hook while the graph has the keyboard focus (+1 Tab, −1 ⇧Tab).
static TAB: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// A Tab (`shift`: ⇧Tab) for the graph: the app takes Tab out of the raw input (egui would move its focus to the next
/// control, and Enter would then press that one) and hands it over here; the graph moves to the next point.
pub fn hand_tab(shift: bool) {
    TAB.fetch_add(if shift { -1 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}

/// Does the graph have the keyboard focus (in this or the last pass)? Ask before `input_mut` closures.
pub fn keyboard_focus(ctx: &egui::Context) -> bool {
    let f: u64 = ctx.data(|d| d.get_temp(focus_pass_id())).unwrap_or(0);
    f != 0 && ctx.cumulative_pass_nr().saturating_sub(f) <= 1
}

/// Smallest change of point `k` that changes its setting (graph units): Sigma's noise sliders work in quarter steps,
/// the Foveon bands in steps of 0.05.
fn key_step(k: Key, p: &Photo) -> f32 {
    match k {
        Key::Luma | Key::Chroma if p.sigma => SIGMA_NR_STEP,
        Key::Fine | Key::Structure => 2.5,
        _ => 1.0,
    }
}

/// The values (graph units) a point snaps to, when it moves in coarse steps only: Sigma's five noise steps.
fn detents(k: Key, p: &Photo) -> Vec<f32> {
    match k {
        Key::Luma | Key::Chroma if p.sigma => (0..=4).map(|i| -(i as f32) * SIGMA_NR_STEP).collect(),
        _ => Vec::new(),
    }
}

/// Key in `settings.json`: show the curve at all (user 10.12.2026; off = the classic sliders only). Missing at the
/// first start of 1.9.1: set once by [`settle_curve_default`] (on for installations from before, off for new ones).
pub const CURVE_KEY: &str = "detailGraphCurve";
static CURVE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// The default an installation gets for [`CURVE_KEY`]: earlier ones keep the curve, a new one starts without it.
pub fn curve_default(settings: &serde_json::Value) -> bool {
    settings.as_object().is_some_and(|o| !o.is_empty())
}

/// Write [`CURVE_KEY`] once when it is missing (start, before anything else writes `settings.json`).
pub fn settle_curve_default() {
    let all = library::settings::read();
    if all.get(CURVE_KEY).is_none() {
        library::settings::set(CURVE_KEY, serde_json::json!(curve_default(&all)));
    }
}

/// Is the detail curve shown?
pub fn show_curve() -> bool {
    use std::sync::atomic::Ordering;
    match CURVE.load(Ordering::Relaxed) {
        0 => {
            let v = library::settings::value(CURVE_KEY).as_bool().unwrap_or(false);
            CURVE.store(if v { 2 } else { 1 }, Ordering::Relaxed);
            v
        }
        n => n == 2,
    }
}

fn set_show_curve(on: bool) {
    CURVE.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
    library::settings::set(CURVE_KEY, serde_json::json!(on));
}

/// Key in `settings.json`: also show the sliders of clarity, texture and the sharpening amount under the graph (the
/// graph is the control, user 02.12.2026; default off).
pub const SLIDERS_KEY: &str = "detailGraphSliders";
static SLIDERS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Are the sliders of the graph's own points shown under it too?
pub fn show_sliders() -> bool {
    use std::sync::atomic::Ordering;
    match SLIDERS.load(Ordering::Relaxed) {
        0 => {
            let v = library::settings::value(SLIDERS_KEY).as_bool().unwrap_or(false);
            SLIDERS.store(if v { 2 } else { 1 }, Ordering::Relaxed);
            v
        }
        n => n == 2,
    }
}

fn set_show_sliders(on: bool) {
    SLIDERS.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
    library::settings::set(SLIDERS_KEY, serde_json::json!(on));
}

/// Hints of the sharpening options (also the keys of their help cards, [`crate::help::for_slider`]).
pub const RADIUS_HINT: &str = "Klein = feine Details (Foveon-typisch), groß = gröbere Kanten";
pub const MASK_HINT: &str = "Schärft nur Kanten, glatte Flächen (Himmel, Haut) bleiben ruhig";
pub const NOISE_HINT: &str = "Schärft nur Details über dem Rauschen des Fotos. Auto (100) = gemessenes Rauschen, 0 = aus, höher = strenger";

/// The extras of the sharpening under the graph in a fold "Schärfe-Optionen" (closed by default, kept): radius and
/// masking (while sharpening is on), method and noise threshold (also for the lens deblur); closed, a summary such as
/// "r 1,0 · Klassisch · Auto".
pub fn sharpen_fold(ui: &mut egui::Ui, s: &mut Settings) {
    use develop::detail_sharpen::Method;
    let d = Settings::default();
    let method = if s.sharpen_method == Method::HaloFree { crate::tr("Ohne Halos") } else { crate::tr("Klassisch") };
    let noise = (s.sharpen_noise * 100.0).round();
    let threshold = if noise == 0.0 {
        crate::tr("aus").to_string()
    } else if (noise - develop::detail_sharpen::NOISE_AUTO * 100.0).abs() < 0.5 {
        crate::tr("Auto").to_string()
    } else {
        format!("{noise}")
    };
    use crate::menu::i18n::DeComma;
    let summary = format!("r {} · {} · {}", format!("{:.1}", s.sharpen_radius).de_comma(), method, threshold);
    let changed = s.sharpen_radius != d.sharpen_radius || s.sharpen_mask != d.sharpen_mask || s.sharpen_method != d.sharpen_method || s.sharpen_noise != d.sharpen_noise;
    lr::fold_summary(ui, "sharpen-options", "Schärfe-Optionen", &summary, changed, |ui| {
        ui.add_enabled_ui(s.sharpen > 0.0, |ui| {
            // ⌥ while dragging: radius the photo in luminance, masking the edge mask ([`crate::slider_reveal`])
            use develop::reveal::Reveal;
            crate::slider_reveal::row(ui, Reveal::Luminance, s, |ui, s| {
                let mut r = s.sharpen_radius as f64;
                if lr::slider_hint(ui, "Radius", &mut r, 0.5..=3.0, 1.0, 0.05, RADIUS_HINT) {
                    s.sharpen_radius = r as f32;
                }
            });
            crate::slider_reveal::row(ui, Reveal::SharpenMask, s, |ui, s| {
                let mut m = s.sharpen_mask as f64;
                if lr::slider_hint(ui, "Maskieren", &mut m, 0.0..=1.0, 0.0, 0.01, MASK_HINT) {
                    s.sharpen_mask = m as f32;
                }
            });
        });
        // method and noise threshold (develop::detail_sharpen); the threshold also guards the lens deblur
        ui.add_enabled_ui(s.sharpen > 0.0 || s.lens_deblur > 0.0, |ui| sharpen_rows(ui, s));
    });
}

pub fn sharpen_rows(ui: &mut egui::Ui, s: &mut Settings) {
    use develop::detail_sharpen::{Method, NOISE_MAX};
    lr::labeled_segmented(
        ui,
        "Verfahren",
        &mut s.sharpen_method,
        &[(Method::Classic, "Klassisch"), (Method::HaloFree, "Ohne Halos")],
        lr::SegRow {
            tips: &["Unscharfe Maske: kräftig, kann an harten Kanten helle und dunkle Säume bilden", "Schärft in kleinen Schritten und bleibt im Tonwertbereich der Nachbarn: keine Säume"],
            fill: true,
            ..lr::SegRow::DEFAULT
        },
    );
    let mut v = (f64::from(s.sharpen_noise) * 100.0).round();
    let auto = f64::from(develop::detail_sharpen::NOISE_AUTO) * 100.0;
    // ⌥ while dragging: the details above the threshold in white ([`crate::slider_reveal`])
    let row = ui.scope(|ui| {
        crate::slider_reveal::row(ui, develop::reveal::Reveal::NoiseThreshold, s, |ui, _| lr::slider_hint(ui, "Rauschschwelle", &mut v, 0.0..=f64::from(NOISE_MAX) * 100.0, auto, 5.0, NOISE_HINT))
    });
    if row.inner {
        s.sharpen_noise = (v / 100.0) as f32;
    }
    // mark "Auto" at 100 % under the track
    let r = row.response.rect;
    let r = egui::Rect::from_min_size(r.min, egui::vec2(r.width(), 34.0));
    let (x0, x1) = (r.left() + 1.0, r.right() - 1.0);
    let x = x0 + (x1 - x0) * (auto / (f64::from(NOISE_MAX) * 100.0)) as f32;
    let col = if ui.is_enabled() { lr::TEXT_DIM() } else { lr::DIMMED() };
    let p = ui.painter();
    p.vline(x, egui::Rangef::new(r.bottom() - 3.0, r.bottom() + 1.0), egui::Stroke::new(1.0, col));
    let small = egui::FontId::proportional(lr::SMALL_SIZE - 1.0);
    p.text(egui::pos2(x, r.bottom() + 1.0), egui::Align2::CENTER_TOP, crate::tr("Auto"), small, col);
    ui.add_space(10.0);
}

/// Ink of a locked point and its name: the dim text colour at about half strength.
fn locked_ink(dim: Color32) -> Color32 {
    Color32::from_rgba_unmultiplied(dim.r(), dim.g(), dim.b(), 120)
}

/// Small boxes along a drawn curve (every few points), for [`place_label`]: a name placed there would cover it.
fn curve_marks(line: &[Pos2]) -> Vec<Rect> {
    line.windows(2).flat_map(|w| {
        let n = ((w[1] - w[0]).length() / 3.0).ceil().max(1.0) as usize;
        (0..n).map(move |i| Rect::from_center_size(w[0].lerp(w[1], i as f32 / n as f32), egui::Vec2::splat(1.5)))
    }).collect()
}

/// Where the name of a point at `c` goes: above or below it (`up` first), stepped away from what is already placed,
/// kept inside the plot `g`. `hard`: what a name must never cover (the points, names placed before); `soft`: what it
/// avoids where there is room (the curves). The place nearest to the point that is free of both wins (above/below with
/// the preferred side first, then beside it), so a name stays by its point; else the nearest free of `hard` that
/// covers the least of `soft`; only if none is free of `hard`, the least covered.
fn place_label(c: Pos2, size: egui::Vec2, up: bool, g: Rect, hard: &[Rect], soft: &[Rect]) -> Rect {
    let cx = c.x.clamp(g.left() + size.x / 2.0 + 1.0, g.right() - size.x / 2.0 - 1.0);
    let inside = |r: Rect| r.translate(egui::vec2(0.0, (g.top() + 1.0 - r.top()).max(0.0) + (g.bottom() - 1.0 - r.bottom()).min(0.0)));
    let area = |of: &[Rect], r: Rect| of.iter().map(|q| q.expand(1.5).intersect(r)).filter(|i| i.is_positive()).map(|i| i.area()).sum::<f32>();
    let cover = |r: Rect| (area(hard, r), area(soft, r));
    // nearest first: right above or below (the preferred side first), then beside the point at its height (left,
    // right), then further out above and below
    let mut places = vec![(cx, c.y + if up { -LABEL_OFFSET } else { LABEL_OFFSET }), (cx, c.y + if up { LABEL_OFFSET } else { -LABEL_OFFSET })];
    let side_x = size.x / 2.0 + POINT_CLEAR + 4.0;
    for x in [c.x - side_x, c.x + side_x] {
        if x - size.x / 2.0 >= g.left() + 1.0 && x + size.x / 2.0 <= g.right() - 1.0 {
            places.push((x, c.y));
        }
    }
    // in steps finer than a name's height, so a free row between two names is found
    for step in 1..16 {
        for side in [up, !up] {
            let dir = if side { -1.0 } else { 1.0 };
            places.push((cx, c.y + dir * (LABEL_OFFSET + 5.0 * step as f32)));
        }
    }
    let mut best: Option<((f32, f32), Rect)> = None;
    for (x, y) in places {
        let r = inside(Rect::from_center_size(Pos2::new(x, y), size));
        let k = cover(r);
        if k == (0.0, 0.0) {
            return r;
        }
        if best.is_none_or(|(b, _)| k.0 < b.0 || (k.0 == b.0 && k.1 < b.1)) {
            best = Some((k, r));
        }
    }
    best.map_or_else(|| Rect::from_center_size(c, size), |(_, r)| r)
}

/// Geometry of the plot: the frame `g` (curves, points and their names stay inside it) and, inside it, the value
/// range ±100 `va` with room for a whole point (hovered too) at either end.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Geo {
    g: Rect,
    va: Rect,
    /// vertical axis compressed ([`compressed_y`])
    compressed: bool,
}

/// Height (−1 … 1) of value `v` (−100 … 100) on the vertical axis: linear, or compressed as a signed square root, so
/// small values near 0 (the noise, where sharpening meets it) get room and large ones are squeezed.
fn axis_t(v: f32, compressed: bool) -> f32 {
    let t = (v / 100.0).clamp(-1.0, 1.0);
    if compressed { t.signum() * t.abs().sqrt() } else { t }
}

/// The value of height `t` (inverse of [`axis_t`]).
fn axis_v(t: f32, compressed: bool) -> f32 {
    let t = t.clamp(-1.0, 1.0);
    100.0 * if compressed { t.signum() * t * t } else { t }
}

impl Geo {
    /// The plot in the allocated `rect`, `left` points for the axis on its left.
    fn new(rect: Rect, left: f32, step: usize) -> Self {
        let g = Rect::from_min_max(Pos2::new(rect.left() + left, rect.top() + TOP), Pos2::new(rect.right() - 4.0, rect.top() + TOP + PLOT_H[step.min(2)] + 2.0 * V_PAD));
        Geo { g, va: g.shrink2(egui::vec2(0.0, V_PAD)), compressed: compressed_y() }
    }

    fn x(&self, u: f32) -> f32 {
        self.g.left() + u * self.g.width()
    }

    fn y(&self, v: f32) -> f32 {
        self.va.top() + (1.0 - axis_t(v, self.compressed)) / 2.0 * self.va.height()
    }

    /// The value at height `py` (unclamped beyond ±100 are clamped by the settings).
    fn to_v(&self, py: f32) -> f32 {
        axis_v(1.0 - (py - self.va.top()) / self.va.height() * 2.0, self.compressed)
    }

    fn at(&self, pt: &Point) -> Pos2 {
        Pos2::new(self.x(pt.u), self.y(pt.v))
    }
}

/// What the pointer at `pos` takes hold of: the nearest point within [`PICK`] (any point: a blocked one still answers
/// with its tooltip), else, with `curves`, the movable point that shapes the curve under the pointer. A curve is a far
/// larger target than a point, and between two points the nearer one weighs most on the curve there (the curve blends
/// its neighbouring points), so moving that point moves the curve under the pointer. Only within one zone of the
/// point ([`CURVE_REACH`]): farther away the curve has a shape of its own (the ramps at the ends) and taking a distant
/// point would surprise.
fn target(geo: &Geo, pts: &[Point], m: &Model, view: View, pos: Pos2, curves: bool) -> Option<Key> {
    let near = pts.iter().map(|q| (q.key, (geo.at(q) - pos).length())).filter(|(_, d)| *d <= PICK).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(k, _)| k);
    if near.is_some() || !curves || !geo.g.contains(pos) {
        return near;
    }
    let u = ((pos.x - geo.g.left()) / geo.g.width()).clamp(0.0, 1.0);
    let hit = |v: f32| (geo.y(v) - pos.y).abs() <= CURVE_PICK;
    let on_upper = view == View::Luminance && (hit(m.gain(u)) || hit(m.raw_gain(u)));
    let on_lower = hit(if view == View::Color { -m.csmooth(u) } else { -m.smooth(u) });
    pts.iter()
        .filter(|q| if lower(q.key) { on_lower } else { on_upper })
        .filter(|q| draggable(q.key, m.p) && (q.u - u).abs() <= CURVE_REACH)
        .min_by(|a, b| (a.u - u).abs().total_cmp(&(b.u - u).abs()))
        .map(|q| q.key)
}

/// Value of a point as its name shows it while it is hovered or dragged: the upper points signed, the smoothing
/// points as the strength of the noise reduction.
fn value_text(pt: &Point) -> String {
    let v = pt.v.round();
    if lower(pt.key) {
        format!("{}", v.abs())
    } else if v > 0.0 {
        format!("+{v}")
    } else if v < 0.0 {
        format!("−{}", v.abs())
    } else {
        "0".to_string()
    }
}

/// The axis on the left of the plot: a hairline from +100 to −100 with small ticks, the words "Verstärken" above and
/// "Glätten" below the zero line (turned by 90°, reading upwards, set off from the zero line), and the ends: "+"/"−"
/// in S and M, the scale +100 … −100 in L. Every text stays left of the plot, so no curve, point or name covers it.
fn axis(painter: &egui::Painter, geo: &Geo, rect: Rect, view: View, step: usize, word_col: f32, small: &egui::FontId) {
    let layer = painter.layer_id();
    let (dim, rule) = (lr::TEXT_DIM(), lr::RULE());
    let large = step >= 2;
    let g = geo.g;
    painter.vline(g.left(), egui::Rangef::new(geo.y(100.0), geo.y(-100.0)), Stroke::new(1.0, rule));
    let ticks: &[f32] = if large { &[100.0, 50.0, 0.0, -50.0, -100.0] } else { &[100.0, 0.0, -100.0] };
    for &v in ticks {
        painter.hline(egui::Rangef::new(g.left() - 3.0, g.left()), geo.y(v), Stroke::new(1.0, rule));
    }
    let text = |pos: Pos2, t: String, col: Color32| {
        let r = painter.text(pos, egui::Align2::RIGHT_CENTER, t, small.clone(), col);
        crate::ui_overlap::text(layer, r);
    };
    if large {
        for &v in ticks {
            let t = if v > 0.0 { format!("+{v}") } else { format!("{v}").replace('-', "−") };
            text(Pos2::new(g.left() - 5.0, geo.y(v)), t, dim);
        }
    } else {
        text(Pos2::new(g.left() - 5.0, geo.y(100.0)), "+".into(), dim);
        text(Pos2::new(g.left() - 5.0, geo.y(-100.0)), "−".into(), lr::SMOOTH_CURVE());
    }
    if word_col <= 0.0 {
        return;
    }
    // the words, turned a quarter to the left (reading upwards) in the column at the left edge; one that does not fit
    // its half of the axis (a long translation in M) is left out, the signs or the scale still say which way is which
    let upper = if view == View::Color { crate::tr("Rauschen") } else { crate::tr("Verstärken") };
    for (word, up, col) in [(upper, true, dim), (crate::tr("Glätten"), false, lr::SMOOTH_CURVE())] {
        let galley = painter.layout_no_wrap(word.to_string(), small.clone(), col);
        let (w, h) = (galley.size().x, galley.size().y);
        let room = geo.y(-100.0) - geo.y(0.0) + V_PAD - WORD_GAP - 1.0;
        if w > room {
            continue;
        }
        let x = rect.left() + 1.0;
        let zero = geo.y(0.0);
        // turned by −90°: the text runs upwards from `pos` (its upper left corner before turning)
        let pos = if up { Pos2::new(x, zero - WORD_GAP) } else { Pos2::new(x, zero + WORD_GAP + w) };
        crate::ui_overlap::text(layer, Rect::from_min_max(Pos2::new(x, pos.y - w), Pos2::new(x + h, pos.y)));
        painter.add(egui::epaint::TextShape::new(pos, galley, col).with_angle(-std::f32::consts::FRAC_PI_2));
    }
}

fn plot(ui: &mut egui::Ui, s: &mut Settings, p: &Photo, view: View, id: egui::Id, step: usize) -> bool {
    let (small_g, large) = (step == 0, step >= 2);
    let small = egui::FontId::proportional(lr::SMALL_SIZE - 1.0);
    // the axis on the left: a column for the turned words (M, L), then the signs (S, M) or the scale (L)
    let measure_font = |t: &str, f: &egui::FontId| ui.painter().layout_no_wrap(t.to_string(), f.clone(), lr::TEXT_DIM()).size();
    let measure = |t: &str| measure_font(t, &small);
    let word_col = if small_g { 0.0 } else { measure("Ag").y };
    let marks = if large { measure("−100").x.max(measure("+100").x) } else { measure("+").x.max(measure("−").x) };
    let left = word_col + if small_g { 1.0 } else { 4.0 } + marks + 6.0;
    // below the plot: the zone names (L: a second staggered row) and the axis title "grob → fein"
    // the rows' heights come from their fonts, so no row ever reaches into the next
    let zone_font = if large { egui::FontId::proportional(lr::SMALL_SIZE) } else { small.clone() };
    let (zone_h, title_h) = (measure_font("Ag", &zone_font).y, measure("Ag").y);
    let stagger_h = if large { zone_h + ROW_GAP } else { 0.0 };
    let bottom = ROW_GAP + zone_h + stagger_h + ROW_GAP + title_h + 1.0;
    let w = ui.available_width().max(120.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, TOP + PLOT_H[step.min(2)] + 2.0 * V_PAD + bottom), Sense::click_and_drag());
    let geo = Geo::new(rect, left, step);
    #[cfg(test)]
    ui.ctx().data_mut(|d| d.insert_temp(id.with("geo"), geo));
    let g = geo.g;
    let (x, y) = (|u: f32| geo.x(u), |v: f32| geo.y(v));
    let mut changed = false;
    let drag_id = id.with("drag");
    // the dragged point and its distance from the pointer in points on screen: the point stays under the pointer (a
    // press off its middle, or on the curve, keeps its offset); on the compressed axis that is fine near 0 and coarse
    // further out. ⇧ moves it a quarter as far as the pointer
    let mut dragging: Option<(Key, f32)> = ui.ctx().data(|d| d.get_temp::<Option<(Key, f32)>>(drag_id)).flatten();
    let enabled = ui.is_enabled();
    let aid = test_aid();
    if let Some(t) = aid {
        if test_due() {
            for &(k, v) in &t.values {
                set(s, p, k, v);
                changed = true;
            }
        }
    }

    // interaction first (values change before drawing)
    let amp = noise_amplitude(p.iso);
    let pl = Places::on_plot(s, p, view, g.width());
    let pts = points_at(s, p, view, &pl);
    let hovered = {
        let m = Model { s: &*s, p, amp, pl };
        resp.hover_pos().and_then(|pos| target(&geo, &pts, &m, view, pos, enabled))
    };
    if enabled {
        if resp.drag_started() {
            // the point under the place of the press (the drag starts a few points later)
            let origin = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos());
            let m = Model { s: &*s, p, amp, pl };
            dragging = origin.and_then(|pos| target(&geo, &pts, &m, view, pos, true).filter(|k| draggable(*k, p)).map(|k| (k, geo.y(pts.iter().find(|q| q.key == k).map_or(0.0, |q| q.v)) - pos.y)));
        }
        if let (Some((k, offset)), Some(pos)) = (dragging.as_mut(), resp.interact_pointer_pos()) {
            if resp.dragged() {
                if ui.input(|i| i.modifiers.shift) {
                    *offset -= 0.75 * resp.drag_delta().y;
                }
                let before = s.clone();
                set(s, p, *k, geo.to_v(pos.y + *offset));
                changed |= *s != before;
            }
        }
        if resp.drag_stopped() {
            dragging = None;
        }
        if resp.double_clicked() {
            // only a point itself is reset, never the one a press on the curve would take
            let m = Model { s: &*s, p, amp, pl };
            if let Some(k) = resp.interact_pointer_pos().and_then(|pos| target(&geo, &pts, &m, view, pos, false)).filter(|k| draggable(*k, p)) {
                reset(s, k);
                changed = true;
            } else if resp.interact_pointer_pos().and_then(|pos| target(&geo, &pts, &m, view, pos, false)).is_none() {
                // beside every point: the next size, as on the displays of the histogram block
                set_size_step(crate::histogram_pin::next_size(size_step()));
            }
        }
    }
    ui.ctx().data_mut(|d| d.insert_temp(drag_id, dragging));
    let dragged = dragging.map(|(k, _)| k);

    // keyboard: a click on a point selects it and gives the graph the focus (a click beside the points, or elsewhere,
    // ends it); ↑/→ raise, ↓/← lower the selected point by one step (⇧ ten, ⌥ a tenth, as on the sliders), Tab goes
    // to the next point, Enter opens a field for the exact value, Esc ends the selection
    let sel_id = id.with("selected");
    let edit_id = id.with("edit");
    let mut selected: Option<Key> = ui.ctx().data(|d| d.get_temp::<Option<Key>>(sel_id)).flatten();
    let mut editing: Option<String> = ui.ctx().data(|d| d.get_temp::<String>(edit_id));
    let movable: Vec<Key> = {
        let mut v: Vec<&Point> = pts.iter().filter(|q| draggable(q.key, p)).collect();
        v.sort_by(|a, b| a.u.total_cmp(&b.u));
        v.into_iter().map(|q| q.key).collect()
    };
    // a click of the pointer (egui also reports Enter or Space on a focused widget as a click)
    let pointer_click = resp.clicked() && ui.input(|i| i.pointer.any_click());
    if enabled {
        let pick = |pos: Pos2| {
            let m = Model { s: &*s, p, amp, pl };
            target(&geo, &pts, &m, view, pos, false).filter(|k| draggable(*k, p))
        };
        if pointer_click || resp.drag_started() {
            let at = if resp.drag_started() { dragged } else { resp.interact_pointer_pos().and_then(pick) };
            selected = at;
        }
    }
    // the graph's own keyboard focus (not egui's: its Tab handling would move the focus on): taken by a click on a
    // point, ended by a press anywhere off the graph, by another control taking egui's focus, or by Esc
    let active_id = id.with("active");
    let mut active: bool = ui.ctx().data(|d| d.get_temp(active_id)).unwrap_or(false);
    if pointer_click || resp.drag_started() {
        active = selected.is_some();
    }
    let field_id = edit_id.with("field");
    if ui.input(|i| i.pointer.any_pressed()) && !resp.contains_pointer() && !resp.is_pointer_button_down_on() {
        active = false;
    }
    if ui.memory(|m| m.focused().is_some_and(|f| f != field_id && f != resp.id)) {
        active = false;
    }
    let focused = active && enabled;
    let pass = if focused { ui.ctx().cumulative_pass_nr().max(1) } else { 0 };
    ui.ctx().data_mut(|d| d.insert_temp(focus_pass_id(), pass));
    if !focused && editing.is_none() {
        selected = None;
    }
    selected = selected.filter(|k| movable.contains(k));
    // a frame laid out twice (a discarded pass) carries the same keys: they count once
    let now = ui.input(|i| i.time);
    let fresh = ui.ctx().data(|d| d.get_temp::<f64>(id.with("keys-at"))) != Some(now);
    if focused && editing.is_none() && enabled && fresh {
        ui.ctx().data_mut(|d| d.insert_temp(id.with("keys-at"), now));
        let (mut steps, mut tab, mut esc, mut enter) = (0.0f32, 0i32, false, false);
        ui.input_mut(|i| {
            // ⇧ and ⌥ first: a plain pattern would take them too (egui matches Shift and Alt only when asked for)
            for (m, k) in [(egui::Modifiers::SHIFT, 10.0), (egui::Modifiers::ALT, 0.1), (egui::Modifiers::NONE, 1.0)] {
                for (key, sign) in [(egui::Key::ArrowUp, 1.0), (egui::Key::ArrowRight, 1.0), (egui::Key::ArrowDown, -1.0), (egui::Key::ArrowLeft, -1.0)] {
                    while i.consume_key(m, key) {
                        steps += sign * k;
                    }
                }
            }
            while i.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab) {
                tab -= 1;
            }
            while i.consume_key(egui::Modifiers::NONE, egui::Key::Tab) {
                tab += 1;
            }
            // Tab as the app hands it over (it takes Tab out of the events before egui's own focus moves on)
            tab += TAB.swap(0, std::sync::atomic::Ordering::Relaxed);
            esc = i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
            enter = i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
        });
        if esc {
            selected = None;
        } else {
            if tab != 0 && !movable.is_empty() {
                let now = selected.and_then(|k| movable.iter().position(|m| *m == k)).map_or(if tab > 0 { -1 } else { 0 }, |i| i as i32);
                selected = Some(movable[(now + tab).rem_euclid(movable.len() as i32) as usize]);
            }
            if let Some(k) = selected {
                let v = pts.iter().find(|q| q.key == k).map_or(0.0, |q| q.v);
                if steps != 0.0 {
                    let before = s.clone();
                    // Sigma's coarse steps: one key = one step of the setting
                    let unit = key_step(k, p);
                    let d = if unit > 1.0 { steps.signum() * unit * steps.abs().round().max(1.0) } else { steps };
                    set(s, p, k, v + d);
                    changed |= *s != before;
                }
                if enter {
                    editing = Some(value_text(&Point { key: k, u: 0.0, v, name: "" }));
                }
            }
        }
    }
    // a movable point under the pointer or held: the vertical resize pointer says it moves up and down only (as the
    // regions of the histogram do); the panning hand stays reserved for the enlarged photo
    if enabled && (hovered.is_some_and(|k| draggable(k, p)) || dragged.is_some()) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }

    // the places are computed once per frame; again only when a value changed above (they follow the radius …)
    let m = if changed { Model::new(s, p, amp, view, g.width()) } else { Model { s, p, amp, pl } };
    let pts = points_at(s, p, view, &m.pl);
    if aid.is_some() {
        test_log(&geo, &pts);
    }
    let painter = ui.painter_at(rect);
    let dim = lr::TEXT_DIM();
    axis(&painter, &geo, rect, view, step, word_col, &small);
    // one continuous axis below the plot: thin ticks between the zones, quiet names
    painter.hline(g.x_range(), g.bottom(), Stroke::new(1.0, lr::RULE()));
    // the zone borders (coarse → fine): five equal zones, or on the axis in pixels at their detail sizes
    let exact = exact_x();
    let borders: Vec<f32> = if exact { PX_ZONES.iter().map(|&r| px_u(r)).collect() } else { (1..5).map(|i| i as f32 / 5.0).collect() };
    let edges: Vec<f32> = std::iter::once(0.0).chain(borders.iter().copied()).chain(std::iter::once(1.0)).collect();
    if large {
        if !exact {
            // finer axis: four small ticks inside every zone
            for i in 1..25 {
                if i % 5 != 0 {
                    painter.vline(x(i as f32 / 25.0), egui::Rangef::new(g.bottom(), g.bottom() + 2.0), Stroke::new(1.0, lr::RULE()));
                }
            }
        }
        // faint zone borders through the plot
        for &u in &borders {
            let a = x(u);
            painter.add(egui::Shape::dashed_line(&[Pos2::new(a, g.top()), Pos2::new(a, g.bottom())], Stroke::new(1.0, lr::gray_alpha(0x60, 70)), 1.0, 5.0));
        }
    }
    // L: names that do not fit their zone side by side go to two staggered rows
    let crowded = ZONES.iter().enumerate().any(|(i, z)| painter.layout_no_wrap(crate::tr(z).to_string(), zone_font.clone(), dim).size().x > x(edges[i + 1]) - x(edges[i]) - 4.0);
    // L staggers crowded names on two rows; S and M (one row) then name every other zone only
    let stagger = large && crowded;
    for (i, z) in ZONES.iter().enumerate() {
        let (a, b) = (x(edges[i]), x(edges[i + 1]));
        if i > 0 {
            painter.vline(a, egui::Rangef::new(g.bottom() - 3.0, g.bottom() + 3.0), Stroke::new(1.0, lr::RULE()));
        }
        if crowded && !large && i % 2 == 1 {
            continue;
        }
        let dy = if stagger && i % 2 == 1 { stagger_h } else { 0.0 };
        // a name never runs past the plot's ends
        let tw = painter.layout_no_wrap(crate::tr(z).to_string(), zone_font.clone(), dim).size().x;
        let cx = ((a + b) / 2.0).clamp(g.left() + tw / 2.0, g.right() - tw / 2.0);
        let r = painter.text(Pos2::new(cx, g.bottom() + ROW_GAP + dy), egui::Align2::CENTER_TOP, crate::tr(z), zone_font.clone(), dim);
        crate::ui_overlap::text(painter.layer_id(), r);
    }
    let title_y = g.bottom() + ROW_GAP + zone_h + stagger_h + ROW_GAP;
    if exact {
        // the axis in pixels: small ticks at their sizes, the numbers in the row below the names (one that would touch
        // its neighbour is left out), "px" after the finest
        let mut last_right = f32::NEG_INFINITY;
        for (i, &r) in PX_TICKS.iter().rev().enumerate() {
            let a = x(px_u(r));
            painter.vline(a, egui::Rangef::new(g.bottom(), g.bottom() + 2.0), Stroke::new(1.0, lr::RULE()));
            let t = if i + 1 == PX_TICKS.len() { format!("{} px", r) } else { format!("{}", r) };
            let gal = painter.layout_no_wrap(t, small.clone(), dim);
            let left = (a - gal.size().x / 2.0).clamp(g.left(), g.right() - gal.size().x);
            if left < last_right + 6.0 {
                continue;
            }
            last_right = left + gal.size().x;
            let rr = Rect::from_min_size(Pos2::new(left, title_y), gal.size());
            painter.galley(rr.min, gal, dim);
            crate::ui_overlap::text(painter.layer_id(), rr);
        }
    } else {
        // the axis title in its own row below the zone names
        let r = painter.text(Pos2::new(g.right() - 1.0, title_y), egui::Align2::RIGHT_TOP, crate::tr("grob → fein"), small.clone(), dim);
        crate::ui_overlap::text(painter.layer_id(), r);
    }
    let grid: &[f32] = if large { &[-100.0, -50.0, 50.0, 100.0] } else { &[-50.0, 50.0] };
    for &v in grid {
        painter.add(egui::Shape::dashed_line(&[Pos2::new(g.left(), y(v)), Pos2::new(g.right(), y(v))], Stroke::new(1.0, lr::RULE()), 2.0, 4.0));
    }
    painter.hline(g.x_range(), y(0.0), Stroke::new(1.0, dim));

    const N: usize = 96;
    let line = |f: &dyn Fn(f32) -> f32| (0..=N).map(|i| i as f32 / N as f32).map(|u| Pos2::new(x(u), y(f(u)))).collect::<Vec<_>>();
    let area = |f: &dyn Fn(f32) -> f32, col: Color32| {
        // S shows curves and points only
        if small_g {
            return;
        }
        // vertical strips: a filled area between the zero line and the curve (convex shapes only)
        for i in 0..N {
            let (u0, u1) = (i as f32 / N as f32, (i + 1) as f32 / N as f32);
            let pts = vec![Pos2::new(x(u0), y(0.0)), Pos2::new(x(u0), y(f(u0))), Pos2::new(x(u1), y(f(u1))), Pos2::new(x(u1), y(0.0))];
            painter.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
        }
    };
    let noise_col = lr::gray_alpha(0x96, 105);
    let (nf, n0): (&dyn Fn(f32) -> f32, &dyn Fn(f32) -> f32) = if view == View::Color { (&|u| m.cnoise(u), &|u| m.cnoise0(u)) } else { (&|u| m.noise(u), &|u| m.noise0(u)) };
    area(nf, noise_col);
    // expected noise before smoothing: dashed outline; after smoothing: the solid edge of the area
    painter.add(egui::Shape::dashed_line(&line(n0), Stroke::new(1.0, dim), 2.0, 3.0));
    painter.add(egui::Shape::line(line(nf), Stroke::new(1.0, lr::gray_alpha(0x96, 150))));
    if view == View::Luminance && s.sharpen_noise > 0.0 {
        // the noise threshold: sharpening below this line is held back
        let k = s.sharpen_noise;
        painter.add(egui::Shape::dashed_line(&line(&|u| m.noise(u) * k), Stroke::new(1.2, lr::CAUTION()), 4.0, 3.0));
    }
    let sm: &dyn Fn(f32) -> f32 = if view == View::Color { &|u| -m.csmooth(u) } else { &|u| -m.smooth(u) };
    let sc = lr::SMOOTH_CURVE();
    area(sm, Color32::from_rgba_unmultiplied(sc.r(), sc.g(), sc.b(), 56));
    painter.add(egui::Shape::line(line(sm), Stroke::new(1.6, sc)));
    let mut over = 0.0;
    if view == View::Luminance {
        // where enhancement and noise meet, the noise is amplified too: marked
        let warn = lr::CAUTION();
        for i in 0..N {
            let u = (i as f32 + 0.5) / N as f32;
            let (gn, n) = (m.gain(u), m.noise(u) * (1.0 - s.sharpen_mask / 1.6));
            if gn > 2.0 && n > 4.0 {
                let top = gn.min(n);
                over += top;
                if small_g {
                    continue;
                }
                painter.rect_filled(Rect::from_min_max(Pos2::new(x(i as f32 / N as f32), y(top)), Pos2::new(x((i + 1) as f32 / N as f32) + 0.5, y(0.0))), 0.0, Color32::from_rgba_unmultiplied(warn.r(), warn.g(), warn.b(), 70));
            }
        }
        if s.sharpen_noise > 0.0 {
            painter.add(egui::Shape::dashed_line(&line(&|u| m.raw_gain(u)), Stroke::new(1.0, dim), 3.0, 3.0));
        }
        // area between zero line and the enhance curve: raise in one tone, lower in another
        let (tc, lc) = (lr::TEXT(), lr::BLUE_TEXT());
        area(&|u| m.gain(u).max(0.0), Color32::from_rgba_unmultiplied(tc.r(), tc.g(), tc.b(), 34));
        area(&|u| m.gain(u).min(0.0), Color32::from_rgba_unmultiplied(lc.r(), lc.g(), lc.b(), 46));
        painter.add(egui::Shape::line(line(&|u| m.gain(u)), Stroke::new(1.8, lr::TEXT())));
    }
    // points, then their names: a name never covers a point (its own or another)
    let mut placed: Vec<Rect> = pts.iter().map(|q| Rect::from_center_size(geo.at(q), egui::Vec2::splat(2.0 * POINT_CLEAR))).collect();
    let mut curve_boxes: Vec<Rect> = Vec::new();
    // nor, where there is room, a curve or a dashed line (QA 1.8.0-test.4: "Schärfen" in L, "Klarheit +67" in S lay on
    // them): their course counts as covered too
    let mut curves: Vec<&dyn Fn(f32) -> f32> = vec![n0, nf, sm];
    let gain = |u: f32| m.gain(u);
    let raw_gain = |u: f32| m.raw_gain(u);
    let threshold = |u: f32| m.noise(u) * s.sharpen_noise;
    if view == View::Luminance {
        curves.push(&gain);
        if s.sharpen_noise > 0.0 {
            curves.push(&raw_gain);
            curves.push(&threshold);
        }
    }
    curve_boxes.extend(curves.iter().flat_map(|f| curve_marks(&line(*f))));
    for pt in &pts {
        let lo = lower(pt.key);
        let c = geo.at(pt);
        let can = enabled && draggable(pt.key, p);
        let held = can && dragged == Some(pt.key);
        let hot = can && !held && dragged.is_none() && hovered == Some(pt.key);
        // a locked point (section "Rauschen" off, its slider locked): faint, clearly unlike a movable one
        let col = if can { if lo { sc } else { lr::TEXT() } } else { locked_ink(dim) };
        // feedback: a soft halo under the pointer, stronger and with a filled point while it is held
        if hot || held {
            painter.circle_filled(c, HALO, lr::overlay(if held { 44 } else { 26 }));
            painter.circle_stroke(c, HALO, Stroke::new(1.0, lr::overlay(if held { 90 } else { 60 })));
        }
        let rad = if hot || held { 5.5 } else { 4.5 };
        if lo {
            // points of the section "Rauschen": hollow ring (no fill, the curve shows through), same size and hit area
            if held {
                painter.circle_filled(c, rad, Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 110));
            }
            painter.circle_stroke(c, rad, Stroke::new(if hot || held { 2.2 } else if can { 1.6 } else { 1.0 }, col));
            if can && (hot || held || selected == Some(pt.key)) {
                for v in detents(pt.key, p) {
                    // the steps the point snaps to: short ticks left of it, the current one longer and in its colour
                    let on = (v - pt.v).abs() < 0.5;
                    let x1 = c.x - HALO - 2.0;
                    painter.hline(egui::Rangef::new(x1 - if on { 7.0 } else { 5.0 }, x1), y(v), Stroke::new(1.0, if on { col } else { dim }));
                }
            }
        } else {
            painter.circle(c, rad, if held { col } else { lr::PANEL() }, Stroke::new(if hot { 2.0 } else { 1.4 }, col));
        }
    }
    // the active name (hovered or held, wider with its value) is placed last: the other names keep their places
    let is_active = |pt: &Point| enabled && draggable(pt.key, p) && (dragged == Some(pt.key) || (dragged.is_none() && hovered == Some(pt.key)));
    let mut order: Vec<&Point> = pts.iter().collect();
    order.sort_by_key(|pt| is_active(pt));
    for pt in order {
        let lo = lower(pt.key);
        let can = enabled && draggable(pt.key, p);
        let active = is_active(pt);
        if small_g && !active {
            // S: curve and points only; the name of the point under the pointer or held still shows
            continue;
        }
        // the name brightens and carries the value while the point is hovered or held
        let (text, ink) = if active {
            (format!("{} {}", label(pt), value_text(pt)), if lo { sc.lerp_to_gamma(lr::TEXT_STRONG(), 0.45) } else { lr::TEXT_STRONG() })
        } else {
            (label(pt), if !can { locked_ink(dim) } else if lo { sc } else { lr::SUBHEAD_LABEL() })
        };
        let galley = painter.layout_no_wrap(text, small.clone(), ink);
        let up = if lo { pt.v < -70.0 } else { pt.v <= 60.0 };
        let r = place_label(geo.at(pt), galley.size(), up, g, &placed, &curve_boxes);
        placed.push(r.expand2(egui::vec2(LABEL_GAP, 0.0)));
        crate::ui_overlap::text(painter.layer_id(), r);
        // a quiet backing in the panel's ground keeps the name legible where a curve or an area runs through it
        let ground = lr::PANEL();
        painter.rect_filled(r.expand2(egui::vec2(2.0, 0.0)), 2.0, Color32::from_rgba_unmultiplied(ground.r(), ground.g(), ground.b(), 200));
        painter.galley(r.min, galley, Color32::PLACEHOLDER);
    }
    // the selected point (keyboard): a ring in the focus colour, and the field for the exact value at its side
    if let Some(pt) = selected.and_then(|k| pts.iter().find(|q| q.key == k)) {
        let c = geo.at(pt);
        if focused || editing.is_some() {
            painter.circle_stroke(c, HALO + 1.5, Stroke::new(1.5, lr::FIELD_FOCUS()));
        }
        if let Some(text) = editing.as_mut() {
            let w = 64.0;
            let x0 = if c.x + HALO + 4.0 + w <= g.right() { c.x + HALO + 4.0 } else { c.x - HALO - 4.0 - w };
            let field = Rect::from_min_size(Pos2::new(x0, (c.y - 10.0).clamp(g.top(), g.bottom() - 20.0)), egui::vec2(w, 20.0));
            // in a child: `ui.put` moved the cursor of the section to just below the field, everything below the
            // graph (axis captions, sliders) jumped up over it while the field was open
            let te = field_ui(ui, field).add(egui::TextEdit::singleline(text).desired_width(w - 4.0).align(egui::Align2::RIGHT_CENTER).id(edit_id.with("field")));
            if !te.has_focus() && !te.lost_focus() {
                te.request_focus();
            }
            let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
            if te.lost_focus() || enter || esc {
                if !esc {
                    if let Ok(x) = text.trim().replace('−', "-").replace(',', ".").parse::<f32>() {
                        // the smoothing points show and take their strength (positive)
                        let v = if lower(pt.key) { -x.abs() } else { x };
                        let before = s.clone();
                        set(s, p, pt.key, v);
                        changed |= *s != before;
                    }
                }
                editing = None;
                ui.memory_mut(|m| m.surrender_focus(field_id));
            }
        }
    } else {
        editing = None;
    }
    let keep = (focused || editing.is_some()) && selected.is_some();
    ui.ctx().data_mut(|d| {
        d.insert_temp(active_id, keep);
        d.insert_temp(sel_id, selected);
        match editing {
            Some(t) => {
                d.insert_temp(edit_id, t);
            }
            None => {
                d.remove::<String>(edit_id);
            }
        }
    });

    // tooltip of a smoothing point: what it reduces and where it is set too (or why it is locked); the warning
    // when sharpening meets the noise
    if let Some(k) = hovered.or(dragged) {
        if let Some(pt) = pts.iter().find(|q| q.key == k && lower(q.key)) {
            let name = tip_name(pt);
            let tip = match blocked(k, p) {
                Some(_) if p.noise_off => crate::trf!("{a} · Abschnitt Rauschen ist ausgeschaltet", a = name),
                Some(_) => crate::trf!("{a} · im Abschnitt Rauschen gesperrt", a = name),
                None => crate::trf!("{a} · auch im Abschnitt Rauschen", a = name),
            };
            lr::hover_tip(ui, &resp, &tip);
        }
    } else if over > 40.0 {
        let t = if s.sharpen_noise > 0.0 { "Rauschschwelle dämpft das Schärfen im Rauschen" } else { "Verstärkt auch das Rauschen (markiert)" };
        lr::hover_tip(ui, &resp, t);
    }
    changed
}

// ---------------------------------------------------------------------------------------------------------------
// test aid (own data folder only): GRAINEO_DETAIL_GRAPH_TEST="clarity=100;sharpen=100;luma=100;chroma=100;view=color;size=l;x=exact;y=linear;at=<s>"

/// What the test aid sets: point values (graph units, as a drag sets them), the view and the size step.
#[derive(Debug, Default, PartialEq)]
struct TestAid {
    values: Vec<(Key, f32)>,
    view: Option<View>,
    size: Option<usize>,
    /// axes: `x=exact|overview`, `y=compressed|linear`
    exact: Option<bool>,
    compressed: Option<bool>,
    at: f32,
}

fn key_of(name: &str) -> Option<Key> {
    Some(match name {
        "clarity" => Key::Clarity,
        "texture" => Key::Texture,
        "sharpen" => Key::Sharpen,
        "luma" => Key::Luma,
        "fine" => Key::Fine,
        "structure" => Key::Structure,
        "chroma" => Key::Chroma,
        _ => return None,
    })
}

fn parse_test(v: &str) -> TestAid {
    let mut t = TestAid { at: 3.0, ..Default::default() };
    for part in v.split(';') {
        let Some((k, v)) = part.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "view" => t.view = Some(if v == "color" { View::Color } else { View::Luminance }),
            "size" => t.size = SIZE_NAMES.iter().position(|n| *n == v),
            "x" => t.exact = Some(v == "exact"),
            "y" => t.compressed = Some(v == "compressed"),
            "at" => t.at = v.parse().unwrap_or(3.0),
            _ => {
                // the smoothing points go down: "luma=100" is the strongest noise reduction
                if let (Some(key), Ok(x)) = (key_of(k), v.parse::<f32>()) {
                    t.values.push((key, if lower(key) { -x.abs() } else { x }));
                }
            }
        }
    }
    t
}

/// A child ui on `rect` for the value field over the graph: it does not move the cursor of `ui`.
fn field_ui(ui: &mut egui::Ui, rect: Rect) -> egui::Ui {
    ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)))
}

fn test_aid() -> Option<&'static TestAid> {
    static AID: std::sync::OnceLock<Option<TestAid>> = std::sync::OnceLock::new();
    AID.get_or_init(|| {
        engine::env::var_os("GRAINEO_DATA_DIR")?;
        engine::env::var("GRAINEO_DETAIL_GRAPH_TEST").ok().map(|v| parse_test(&v))
    })
    .as_ref()
}

/// Are the values of the test aid due now (once, `at` seconds after the graph was first drawn)?
fn test_due() -> bool {
    static FIRST: std::sync::OnceLock<sysdirs::clock::Instant> = std::sync::OnceLock::new();
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let Some(t) = test_aid() else { return false };
    if DONE.load(std::sync::atomic::Ordering::Relaxed) || FIRST.get_or_init(sysdirs::clock::Instant::now).elapsed().as_secs_f32() < t.at {
        return false;
    }
    DONE.store(true, std::sync::atomic::Ordering::Relaxed);
    true
}

/// Logs the places of the points on screen when they change (stderr), for drags with GRAINEO_INPUT.
fn test_log(geo: &Geo, pts: &[Point]) {
    static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    let line = pts.iter().map(|q| format!("{:?} {:.0} {:.0} v {:.0}", q.key, geo.x(q.u), geo.y(q.v), q.v)).collect::<Vec<_>>().join(" | ");
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last != line {
        eprintln!("detail-graph points: {line}");
        *last = line;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plot width for tests without a drawn plot (about the width of the graph in the panel).
    const TEST_WIDTH: f32 = 260.0;

    #[test]
    fn the_curve_stays_for_earlier_installations_only() {
        assert!(!curve_default(&serde_json::json!({})));
        assert!(!curve_default(&serde_json::Value::Null));
        assert!(curve_default(&serde_json::json!({"interfaceLanguage": "de"})));
    }

    #[test]
    fn points_round_trip_through_the_settings() {
        let mut s = Settings::default();
        let p = Photo { texture: true, ..Default::default() };
        set(&mut s, &p, Key::Clarity, 37.0);
        set(&mut s, &p, Key::Texture, -20.0);
        set(&mut s, &p, Key::Sharpen, 60.0);
        set(&mut s, &p, Key::Luma, -40.0);
        set(&mut s, &p, Key::Chroma, -55.0);
        assert_eq!((s.clarity, s.raw.texture, s.sharpen, s.raw.nr_luma, s.raw.nr_color), (0.37, -0.2, 1.2, 40.0, 55.0));
        let v = |k: Key| points(&s, &p, if k == Key::Chroma { View::Color } else { View::Luminance }, TEST_WIDTH).into_iter().find(|q| q.key == k).unwrap().v;
        assert_eq!((v(Key::Clarity).round(), v(Key::Sharpen).round(), v(Key::Luma), v(Key::Chroma)), (37.0, 60.0, -40.0, -55.0));
        // upper points never go below their range, lower ones never above zero
        set(&mut s, &p, Key::Sharpen, -30.0);
        set(&mut s, &p, Key::Luma, 30.0);
        assert_eq!((s.sharpen, s.raw.nr_luma), (0.0, 0.0));
    }

    #[test]
    fn sigma_points_use_the_band_and_quarter_steps() {
        let mut s = Settings::default();
        let p = Photo { sigma: true, ..Default::default() };
        let names: Vec<Key> = points(&s, &p, View::Luminance, TEST_WIDTH).iter().map(|q| q.key).collect();
        assert_eq!(names, [Key::Clarity, Key::Sharpen, Key::Structure, Key::Fine, Key::Luma]);
        // default detail 1.0 sits at −50, Sigma's noise reduction 0.5 at −50
        let fine = points(&s, &p, View::Luminance, TEST_WIDTH).into_iter().find(|q| q.key == Key::Fine).unwrap();
        assert_eq!(fine.v, -50.0);
        set(&mut s, &p, Key::Luma, -62.0);
        assert_eq!(s.nr_luma, 0.5);
        set(&mut s, &p, Key::Fine, -20.0);
        assert_eq!(s.detail_fine, 1.6);
        reset(&mut s, Key::Fine);
        assert_eq!(s.detail_fine, Settings::default().detail_fine);
    }

    /// The smoothing points are dragged too (1.8) and write the very fields of the "Rauschen" sliders; with that
    /// section off (or the slider locked there) they are shown only.
    #[test]
    fn noise_points_drag_the_noise_fields() {
        let s = Settings::default();
        for p in [Photo { sigma: true, ..Default::default() }, Photo { texture: true, ..Default::default() }] {
            assert!(points(&s, &p, View::Luminance, TEST_WIDTH).iter().chain(points(&s, &p, View::Color, TEST_WIDTH).iter()).all(|q| draggable(q.key, &p)));
            let off = Photo { noise_off: true, ..p };
            let movable: Vec<Key> = points(&s, &off, View::Luminance, TEST_WIDTH).iter().map(|q| q.key).filter(|k| draggable(*k, &off)).collect();
            let expect: &[Key] = if p.sigma { &[Key::Clarity, Key::Sharpen] } else { &[Key::Clarity, Key::Texture, Key::Sharpen] };
            assert_eq!(movable, expect);
            assert!(points(&s, &off, View::Color, TEST_WIDTH).iter().all(|q| !draggable(q.key, &off)));
        }
        // same fields as the sliders: other cameras raw.nr_luma / raw.nr_color, Sigma nr_luma / nr_chroma
        let mut s = Settings::default();
        let raw = Photo { texture: true, ..Default::default() };
        set(&mut s, &raw, Key::Luma, -30.0);
        set(&mut s, &raw, Key::Chroma, -70.0);
        assert_eq!((s.raw.nr_luma, s.raw.nr_color, s.nr_luma, s.nr_chroma), (30.0, 70.0, Settings::default().nr_luma, Settings::default().nr_chroma));
        let sigma = Photo { sigma: true, ..Default::default() };
        set(&mut s, &sigma, Key::Chroma, -100.0);
        assert_eq!(s.nr_chroma, 1.0);
        reset(&mut s, Key::Chroma);
        assert_eq!((s.nr_chroma, s.raw.nr_color), (Settings::default().nr_chroma, Settings::default().raw.nr_color));
        // Sigma locks: noise sliders (Quattro/Classic low ISO) and bands (monochrome) separately
        let locked = Photo { nr_locked: true, ..sigma };
        assert!(!draggable(Key::Luma, &locked) && !draggable(Key::Chroma, &locked) && draggable(Key::Fine, &locked));
        let mono = Photo { bands_locked: true, ..sigma };
        assert!(draggable(Key::Luma, &mono) && !draggable(Key::Fine, &mono) && !draggable(Key::Structure, &mono));
    }

    #[test]
    fn threshold_lowers_the_gain_in_the_noise() {
        let s0 = Settings { sharpen: 1.5, sharpen_noise: 0.0, ..Default::default() };
        let s1 = Settings { sharpen_noise: 1.0, ..s0.clone() };
        let p = Photo { iso: Some(3200.0), ..Default::default() };
        let (m0, m1) = (Model::new(&s0, &p, noise_amplitude(p.iso), View::Luminance, TEST_WIDTH), Model::new(&s1, &p, noise_amplitude(p.iso), View::Luminance, TEST_WIDTH));
        assert!(m1.gain(0.9) < m0.gain(0.9) * 0.8);
        assert!((m1.gain(0.1) - m0.gain(0.1)).abs() <= m0.gain(0.1).abs() * 0.01 + 1e-6, "coarse detail has hardly any noise to spare");
        assert!(noise_amplitude(Some(100.0)) < noise_amplitude(Some(3200.0)));
    }

    #[test]
    fn stored_size_is_read() {
        assert_eq!(size_from_value(&serde_json::json!("s")), 0);
        assert_eq!(size_from_value(&serde_json::json!("l")), 2);
        assert_eq!(size_from_value(&serde_json::Value::Null), 1, "missing: M, the size up to 1.8");
        assert_eq!(size_from_value(&serde_json::json!("xl")), 1);
        assert!(PLOT_H[2] >= PLOT_H[1] * 1.9 && PLOT_H[0] < PLOT_H[1]);
    }

    #[test]
    fn point_names_avoid_the_captions() {
        let g = Rect::from_min_max(Pos2::new(0.0, 4.0), Pos2::new(300.0, 154.0));
        // "grob → fein" at the bottom right, a lower point right above it
        let caption = Rect::from_min_max(Pos2::new(240.0, 141.0), Pos2::new(298.0, 152.0));
        let r = place_label(Pos2::new(270.0, 130.0), egui::vec2(90.0, 10.0), false, g, &[caption], &[]);
        assert!(!r.expand(1.0).intersects(caption), "{r:?}");
        assert!(g.expand(2.0).contains_rect(r));
    }

    /// Runs the graph (M) for one frame with these input events; returns the plot's geometry.
    fn frame(ctx: &egui::Context, s: &mut Settings, p: &Photo, view: View, events: Vec<egui::Event>, t: f64) -> Geo {
        let id = egui::Id::new("graph-test");
        let input = egui::RawInput { events, time: Some(t), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(420.0, 600.0))), ..Default::default() };
        let _ = ctx.run_ui(input, |ui| {
            plot(ui, s, p, view, id, 1);
        });
        ctx.data(|d| d.get_temp::<Geo>(id.with("geo"))).expect("geometry")
    }

    /// A real drag (press, moves, release) from `from` by `dy` points.
    fn drag(ctx: &egui::Context, s: &mut Settings, p: &Photo, view: View, from: Pos2, dy: f32) {
        let mut t = 1.0;
        let mut send = |s: &mut Settings, events: Vec<egui::Event>| {
            t += 0.05;
            frame(ctx, s, p, view, events, t);
        };
        let button = |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        send(s, vec![egui::Event::PointerMoved(from)]);
        send(s, vec![button(from, true)]);
        let mut at = from;
        for i in 1..=10 {
            at = from + egui::vec2(0.0, dy * i as f32 / 10.0);
            send(s, vec![egui::Event::PointerMoved(at)]);
        }
        send(s, vec![button(at, false)]);
        send(s, vec![]);
    }

    fn place(geo: &Geo, s: &Settings, p: &Photo, view: View, k: Key) -> Pos2 {
        geo.at(points(s, p, view, geo.g.width()).iter().find(|q| q.key == k).unwrap())
    }

    /// The hollow rings of the section "Rauschen" drag like the own points (1.8: the user took them for display only),
    /// in both views and also when the press is off the point's middle (inside its larger hit area); the point moves
    /// with the pointer, it never jumps to it.
    #[test]
    fn points_and_rings_really_drag() {
        let ctx = egui::Context::default();
        let p = Photo { texture: true, iso: Some(800.0), ..Default::default() };
        let mut s = Settings { sharpen: 0.4, ..Default::default() };
        s.raw.nr_luma = 20.0;
        s.raw.nr_color = 30.0;
        let geo = frame(&ctx, &mut s, &p, View::Luminance, vec![], 0.5);
        let units = 200.0 / geo.va.height();
        // the luminance ring: 30 points down = more smoothing; pressed 8 points beside its middle
        let at = place(&geo, &s, &p, View::Luminance, Key::Luma) + egui::vec2(8.0, -5.0);
        drag(&ctx, &mut s, &p, View::Luminance, at, 30.0);
        assert!((s.raw.nr_luma - (20.0 + 30.0 * units)).abs() <= 1.0, "nr_luma {}", s.raw.nr_luma);
        // clarity up by 24 points
        let at = place(&geo, &s, &p, View::Luminance, Key::Clarity);
        drag(&ctx, &mut s, &p, View::Luminance, at, -24.0);
        assert!((s.clarity * 100.0 - 24.0 * units).abs() <= 1.0, "clarity {}", s.clarity);
        // the colour view: its ring drags the colour noise reduction
        let geo = frame(&ctx, &mut s, &p, View::Color, vec![], 5.0);
        let at = place(&geo, &s, &p, View::Color, Key::Chroma);
        drag(&ctx, &mut s, &p, View::Color, at, 15.0);
        assert!((s.raw.nr_color - (30.0 + 15.0 * units)).abs() <= 1.0, "nr_color {}", s.raw.nr_color);
        // with the section "Rauschen" off the ring stays put
        let off = Photo { noise_off: true, ..p };
        let before = s.raw.nr_luma;
        let at = place(&geo, &s, &off, View::Luminance, Key::Luma);
        drag(&ctx, &mut s, &off, View::Luminance, at, 30.0);
        assert_eq!(s.raw.nr_luma, before);
    }

    /// Value of point `k` and of its curve at the point's place (graph units, smoothing negative).
    fn point_and_curve(s: &Settings, p: &Photo, k: Key) -> (f32, f32) {
        let view = if k == Key::Chroma { View::Color } else { View::Luminance };
        let pt = points(s, p, view, TEST_WIDTH).into_iter().find(|q| q.key == k).unwrap();
        let m = Model::new(s, p, noise_amplitude(p.iso), view, TEST_WIDTH);
        let curve = if lower(k) { -if k == Key::Chroma { m.csmooth(pt.u) } else { m.smooth(pt.u) } } else { m.raw_gain(pt.u) };
        (pt.v, curve)
    }

    /// Every smoothing point lies on its curve, whatever the other points do (user 05.12.2026: the Sigma luminance
    /// point went on to 0 while the curve stopped at half the fine band's smoothing), for Sigma and other cameras.
    #[test]
    fn the_smoothing_curve_runs_through_its_points() {
        let sigma = Photo { sigma: true, ..Default::default() };
        let raw = Photo { texture: true, ..Default::default() };
        for denoise in [true, false] {
            for fine in [0.0, 0.5, 1.0, 2.0] {
                for nr in [develop::NR_OFF, 0.0, 0.25, 0.5, 0.75, 1.0] {
                    let mut s = Settings { denoise, detail_fine: fine, nr_luma: nr, nr_chroma: nr, ..Default::default() };
                    s.raw.nr_luma = (nr.max(0.0) * 100.0) as f32;
                    s.raw.nr_color = s.raw.nr_luma;
                    for (p, k) in [(&sigma, Key::Luma), (&sigma, Key::Chroma), (&raw, Key::Luma), (&raw, Key::Chroma)] {
                        let (v, c) = point_and_curve(&s, p, k);
                        assert!((v - c).abs() < 0.01, "{k:?} sigma {} denoise {denoise} fine {fine} nr {nr}: point {v}, curve {c}", p.sigma);
                        // a smoothing point never stands above the zero line ("Off" shows as 0)
                        assert!(v <= 0.0, "{k:?} nr {nr}: {v}");
                    }
                }
            }
        }
    }

    /// No two points of a view overlap, at any value (user 05.12.2026: „Schärfen“ and „Luminanz“ at 0 lay on top of
    /// each other, a press took either): for Sigma (with and without the Foveon bands), other cameras with and without
    /// texture, both views and axes, narrow to wide plots and every point at its minimum, 0 and maximum, the pick
    /// areas of every pair stay apart, every point stays inside the plot and lies on its curve.
    #[test]
    fn no_two_points_overlap_at_any_value() {
        let photos = [
            Photo { sigma: true, ..Default::default() },
            Photo { texture: true, long_edge: 6000.0, ..Default::default() },
            Photo { long_edge: 3000.0, ..Default::default() },
        ];
        // graph units per point: minimum, 0, maximum (smoothing points: none … full)
        let ends = |k: Key| -> [f32; 3] { if lower(k) { [-100.0, -50.0, 0.0] } else if k == Key::Sharpen { [0.0, 50.0, 100.0] } else { [-100.0, 0.0, 100.0] } };
        let mut cases = 0;
        for exact in [false, true] {
            TEST_AXES.with(|a| a.set((exact, false)));
            for p in &photos {
                for denoise in [true, false] {
                    for radius in [0.5, 1.0, 3.0] {
                        for detail in [0.0, 100.0] {
                            let mut base = Settings { denoise, sharpen_radius: radius, ..Default::default() };
                            base.raw.nr_luma_detail = detail;
                            base.raw.nr_color_detail = detail;
                            for view in [View::Luminance, View::Color] {
                                let keys: Vec<Key> = points(&base, p, view, TEST_WIDTH).iter().map(|q| q.key).collect();
                                // every combination of the ends of every point
                                for combo in 0..3usize.pow(keys.len() as u32) {
                                    let mut s = base.clone();
                                    let mut c = combo;
                                    for &k in &keys {
                                        set(&mut s, p, k, ends(k)[c % 3]);
                                        c /= 3;
                                    }
                                    for width in [150.0, TEST_WIDTH, 420.0] {
                                        let geo = Geo::new(Rect::from_min_size(Pos2::ZERO, egui::vec2(width + 34.0, 400.0)), 30.0, 1);
                                        let w = geo.g.width();
                                        let pts = points(&s, p, view, w);
                                        let m = Model::new(&s, p, noise_amplitude(p.iso), view, w);
                                        for (i, a) in pts.iter().enumerate() {
                                            assert!((0.0..=1.0).contains(&a.u), "{:?} outside: {}", a.key, a.u);
                                            let curve = match a.key {
                                                Key::Chroma => -m.csmooth(a.u),
                                                k if lower(k) => -m.smooth(a.u),
                                                _ => m.raw_gain(a.u),
                                            };
                                            assert!((a.v - curve).abs() < 0.01, "{:?} off its curve: point {} curve {} (sigma {} exact {exact} width {w})", a.key, a.v, curve, p.sigma);
                                            for b in &pts[i + 1..] {
                                                let d = (geo.at(a) - geo.at(b)).length();
                                                assert!(d >= 2.0 * PICK, "{:?} and {:?} {d} apart (sigma {} exact {exact} radius {radius} width {w})", a.key, b.key, p.sigma);
                                            }
                                        }
                                        cases += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        TEST_AXES.with(|a| a.set((false, false)));
        assert!(cases > 1000, "{cases}");
    }

    /// The spreading keeps the order and the places that are far enough apart, moves crowded ones symmetrically and
    /// stays inside the axis.
    #[test]
    fn spreading_moves_only_crowded_points() {
        assert_eq!(spread_apart(&[0.1, 0.5, 0.9], 0.1), [0.1, 0.5, 0.9]);
        let v = spread_apart(&[0.2, 0.5, 0.5], 0.1);
        assert!((v[0] - 0.2).abs() < 1e-6 && (v[1] - 0.45).abs() < 1e-6 && (v[2] - 0.55).abs() < 1e-6, "{v:?}");
        let v = spread_apart(&[0.9, 0.98, 1.0], 0.1);
        assert!((v[2] - 1.0).abs() < 1e-6 && (v[1] - 0.9).abs() < 1e-6 && (v[0] - 0.8).abs() < 1e-6, "{v:?}");
        // more points than room: even spacing over the whole axis
        let v = spread_apart(&[0.5; 5], 0.5);
        assert!(v.windows(2).all(|w| (w[1] - w[0] - 0.25).abs() < 1e-6) && v[0].abs() < 1e-6, "{v:?}");
    }

    /// Dragging the Sigma luminance point up past 0 (user 05.12.2026): it snaps through the quarter steps and stays at
    /// 0 at the border while the pointer goes on; point, value and curve agree in every frame.
    #[test]
    fn sigma_noise_point_holds_at_the_border() {
        let ctx = egui::Context::default();
        let p = Photo { sigma: true, iso: Some(100.0), ..Default::default() };
        let mut s = Settings { nr_luma: 0.5, detail_fine: 1.0, ..Default::default() };
        let geo = frame(&ctx, &mut s, &p, View::Luminance, vec![], 0.5);
        let from = place(&geo, &s, &p, View::Luminance, Key::Luma);
        let button = |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        let mut t = 1.0;
        let mut send = |s: &mut Settings, e: Vec<egui::Event>| {
            t += 0.05;
            frame(&ctx, s, &p, View::Luminance, e, t)
        };
        send(&mut s, vec![egui::Event::PointerMoved(from)]);
        send(&mut s, vec![button(from, true)]);
        // up to the very top of the plot (far beyond 0), in small moves
        let top = geo.g.top() - 20.0;
        let mut seen = Vec::new();
        for i in 1..=40 {
            let at = Pos2::new(from.x, from.y + (top - from.y) * i as f32 / 40.0);
            let g = send(&mut s, vec![egui::Event::PointerMoved(at)]);
            let (v, c) = point_and_curve(&s, &p, Key::Luma);
            assert!((v - c).abs() < 0.01, "frame {i}: point {v}, curve {c}");
            assert_eq!(v, -(s.nr_luma as f32) * 100.0);
            // the ring is drawn at its value, never at the pointer beyond the border
            assert!((place(&g, &s, &p, View::Luminance, Key::Luma).y - g.y(v)).abs() < 0.01);
            if seen.last() != Some(&s.nr_luma) {
                seen.push(s.nr_luma);
            }
        }
        send(&mut s, vec![button(Pos2::new(from.x, top), false)]);
        assert_eq!(seen, [0.5, 0.25, 0.0], "only the quarter steps, ending at 0");
        assert_eq!(s.nr_luma, 0.0);
    }

    #[test]
    fn sigma_noise_detents_are_the_five_steps() {
        let p = Photo { sigma: true, ..Default::default() };
        assert_eq!(detents(Key::Luma, &p), [0.0, -25.0, -50.0, -75.0, -100.0]);
        assert_eq!(detents(Key::Chroma, &p), detents(Key::Luma, &p));
        assert!(detents(Key::Luma, &Photo::default()).is_empty() && detents(Key::Fine, &p).is_empty());
    }

    /// A press on the curve between two points takes the nearer one (within one zone) and moves it by the drag.
    #[test]
    fn a_press_on_the_curve_takes_the_nearer_point() {
        let ctx = egui::Context::default();
        let p = Photo { texture: true, iso: Some(100.0), ..Default::default() };
        let mut s = Settings { clarity: 0.3, sharpen: 0.0, sharpen_noise: 0.0, ..Default::default() };
        s.raw.texture = 0.3;
        let geo = frame(&ctx, &mut s, &p, View::Luminance, vec![], 0.5);
        let m = Model::new(&s, &p, noise_amplitude(p.iso), View::Luminance, geo.g.width());
        // u = 0.24: on the curve, nearer clarity (0.16) than texture (0.48)
        let u = 0.24;
        let at = Pos2::new(geo.x(u), geo.y(m.gain(u)));
        assert_eq!(target(&geo, &points(&s, &p, View::Luminance, geo.g.width()), &m, View::Luminance, at, true), Some(Key::Clarity));
        assert_eq!(target(&geo, &points(&s, &p, View::Luminance, geo.g.width()), &m, View::Luminance, at, false), None, "a double-click needs the point itself");
        // far off the curve: nothing
        assert_eq!(target(&geo, &points(&s, &p, View::Luminance, geo.g.width()), &m, View::Luminance, at + egui::vec2(0.0, -30.0), true), None);
        let before = s.raw.texture;
        drag(&ctx, &mut s, &p, View::Luminance, at, -15.0);
        assert!(s.clarity > 0.3 + 0.1, "clarity {}", s.clarity);
        assert_eq!(s.raw.texture, before);
    }

    /// Points at the ends of the range and their halos stay inside the plot; the axis texts lie left of it.
    #[test]
    fn points_at_the_ends_stay_inside_the_plot() {
        for step in 0..3 {
            let geo = Geo::new(Rect::from_min_size(Pos2::ZERO, egui::vec2(300.0, 500.0)), 30.0, step);
            assert!(geo.y(100.0) - HALO >= geo.g.top() && geo.y(-100.0) + HALO <= geo.g.bottom());
            assert!((geo.to_v(geo.y(37.0)) - 37.0).abs() < 1e-3);
        }
        // a name of a point at the top goes below it, never onto the point
        let g = Rect::from_min_max(Pos2::new(30.0, 2.0), Pos2::new(300.0, 172.0));
        let c = Pos2::new(80.0, 12.0);
        let point = Rect::from_center_size(c, egui::Vec2::splat(2.0 * POINT_CLEAR));
        let r = place_label(c, egui::vec2(60.0, 12.0), true, g, &[point], &[]);
        assert!(!r.intersects(point) && g.contains_rect(r), "{r:?}");
    }

    /// A name keeps off a curve running where it would go, when there is room elsewhere (QA 1.8.0-test.4: „Schärfen“
    /// lay on the dashed line in L).
    #[test]
    fn a_name_keeps_off_a_curve() {
        let g = Rect::from_min_max(Pos2::new(30.0, 2.0), Pos2::new(300.0, 172.0));
        let c = Pos2::new(150.0, 90.0);
        let point = Rect::from_center_size(c, egui::Vec2::splat(2.0 * POINT_CLEAR));
        let size = egui::vec2(60.0, 12.0);
        // a line right where the name would go first (above the point)
        let free = place_label(c, size, true, g, &[point], &[]);
        let y = free.center().y;
        let line = curve_marks(&[Pos2::new(g.left(), y), Pos2::new(g.right(), y)]);
        let r = place_label(c, size, true, g, &[point], &line);
        assert!(line.iter().chain([&point]).all(|q| !q.intersects(r)), "{r:?} on the line at {y}");
    }

    /// Where curves run everywhere, a name still never lands on another name or a point (QA 05.12.2026: Sigma with
    /// every smoothing point at full strength and clarity −100, „Klarheit“ lay on „Foveon-Feindetail“).
    #[test]
    fn names_never_cover_names_even_among_curves() {
        let g = Rect::from_min_max(Pos2::new(30.0, 2.0), Pos2::new(300.0, 172.0));
        let size = egui::vec2(80.0, 12.0);
        let c = Pos2::new(150.0, 150.0);
        let point = Rect::from_center_size(c, egui::Vec2::splat(2.0 * POINT_CLEAR));
        let curves: Vec<Rect> = (0..12).flat_map(|i| curve_marks(&[Pos2::new(g.left(), 10.0 + 14.0 * i as f32), Pos2::new(g.right(), 10.0 + 14.0 * i as f32)])).collect();
        let first = place_label(c, size, true, g, &[point], &curves);
        let second = place_label(c + egui::vec2(20.0, 0.0), size, true, g, &[point, first], &curves);
        assert!(!second.intersects(first.expand(1.0)) && !second.intersects(point), "{first:?} {second:?}");
    }

    /// Click and double-click on the curve beside a point (no drag): nothing changes; a double-click on the point
    /// itself resets it (QA 1.8.0-test.4).
    #[test]
    fn clicks_on_the_curve_change_nothing() {
        let ctx = egui::Context::default();
        let p = Photo { texture: true, iso: Some(100.0), ..Default::default() };
        let mut s = Settings { clarity: 0.3, sharpen: 0.0, sharpen_noise: 0.0, ..Default::default() };
        s.raw.texture = 0.3;
        let geo = frame(&ctx, &mut s, &p, View::Luminance, vec![], 0.5);
        let m = Model::new(&s, &p, noise_amplitude(p.iso), View::Luminance, geo.g.width());
        let u = 0.24;
        let at = Pos2::new(geo.x(u), geo.y(m.gain(u)));
        let button = |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        let before = s.clone();
        let mut t = 1.0;
        for events in [vec![egui::Event::PointerMoved(at)], vec![button(at, true)], vec![button(at, false)], vec![button(at, true)], vec![button(at, false)], vec![]] {
            t += 0.05;
            frame(&ctx, &mut s, &p, View::Luminance, events, t);
        }
        assert_eq!(s, before, "click and double-click on the curve");
        let pt = place(&geo, &s, &p, View::Luminance, Key::Clarity);
        t += 1.0;
        for events in [vec![egui::Event::PointerMoved(pt)], vec![button(pt, true)], vec![button(pt, false)], vec![button(pt, true)], vec![button(pt, false)], vec![]] {
            t += 0.05;
            frame(&ctx, &mut s, &p, View::Luminance, events, t);
        }
        assert_eq!(s.clarity, 0.0, "a double-click on the point resets it");
    }

    #[test]
    fn test_aid_parses() {
        let t = parse_test("clarity=100;luma=80;view=color;size=l");
        assert_eq!(t.values, vec![(Key::Clarity, 100.0), (Key::Luma, -80.0)]);
        assert_eq!((t.view, t.size, t.at), (Some(View::Color), Some(2), 3.0));
    }

    /// "Genau (Pixel)": every point stands at the size the processing works at, taken from the processing itself.
    #[test]
    fn exact_axis_puts_the_points_at_their_real_sizes() {
        TEST_AXES.with(|a| a.set((true, false)));
        let s = Settings { sharpen: 0.5, sharpen_radius: 2.2, ..Default::default() };
        let raw = Photo { texture: true, long_edge: 6000.0, ..Default::default() };
        // the places themselves, before they are spread apart on a plot
        let u = |p: &Photo, k: Key, view: View| points_at(&s, p, view, &Places::of(&s, p)).into_iter().find(|q| q.key == k).unwrap().u;
        let clarity = develop::local_contrast::band_sizes(6000.0).0;
        assert!((u(&raw, Key::Clarity, View::Luminance) - px_u(clarity)).abs() < 1e-5);
        assert!((u(&raw, Key::Texture, View::Luminance) - px_u(texture_radius(6000.0))).abs() < 1e-5);
        // texture (process 3, medium detail) reaches coarser than sharpening at 1 px (measured with gratings: half of
        // its boost down to periods of 22 px at 3000, 45 px at 6000 px long edge; sharpening at 1 px: 7.4 px)
        let one = Settings { sharpen: 0.5, sharpen_radius: 1.0, ..Default::default() };
        let at = |k: Key| points_at(&one, &raw, View::Luminance, &Places::of(&one, &raw)).into_iter().find(|q| q.key == k).unwrap().u;
        assert!(at(Key::Texture) < at(Key::Sharpen), "texture right of the sharpening at 1 px");
        assert!((5.5..6.6).contains(&texture_radius(6000.0)), "{}", texture_radius(6000.0));
        // the sharpening works at the rounded radius (2 px here), not at the slider value
        assert!((u(&raw, Key::Sharpen, View::Luminance) - px_u(2.0)).abs() < 1e-5);
        let nr = raw::noise::NoiseReduction { luminance: s.raw.nr_luma, luminance_detail: s.raw.nr_luma_detail, color: s.raw.nr_color, color_detail: s.raw.nr_color_detail };
        let (luma, chroma) = raw::noise::level_sizes(&nr, None);
        assert!((u(&raw, Key::Luma, View::Luminance) - px_u(luma)).abs() < 1e-5);
        assert!((u(&raw, Key::Chroma, View::Color) - px_u(chroma)).abs() < 1e-5);
        let sigma = Photo { sigma: true, long_edge: 6000.0, ..Default::default() };
        let (fine, structure) = develop::foveon_texture::band_sizes();
        assert!((u(&sigma, Key::Fine, View::Luminance) - px_u(fine)).abs() < 1e-5);
        assert!((u(&sigma, Key::Structure, View::Luminance) - px_u(structure)).abs() < 1e-5);
        // coarse left, fine right; a larger image moves clarity further left (its bands grow with the image)
        assert!(u(&raw, Key::Clarity, View::Luminance) < u(&raw, Key::Texture, View::Luminance));
        let big = Photo { long_edge: 12000.0, ..raw };
        assert!(u(&big, Key::Clarity, View::Luminance) < u(&raw, Key::Clarity, View::Luminance));
        // the scale: 1 px right of 10 px right of 100 px, equal steps per decade
        let (a, b, c) = (px_u(100.0), px_u(10.0), px_u(1.0));
        assert!(a < b && b < c && ((b - a) - (c - b)).abs() < 1e-5);
        TEST_AXES.with(|a| a.set((false, false)));
    }

    /// The compressed axis: small values get more room than large ones, the scale stands at its real places, and a
    /// dragged point stays under the pointer (the value follows the axis).
    #[test]
    fn compressed_axis_stretches_small_values_and_the_point_follows_the_pointer() {
        TEST_AXES.with(|a| a.set((false, true)));
        for v in [-100.0, -37.0, -1.0, 0.0, 4.0, 50.0, 100.0] {
            assert!((axis_v(axis_t(v, true), true) - v).abs() < 1e-3, "{v}");
        }
        let ctx = egui::Context::default();
        let p = Photo { texture: true, iso: Some(800.0), ..Default::default() };
        let mut s = Settings { clarity: 0.0, ..Default::default() };
        let geo = frame(&ctx, &mut s, &p, View::Luminance, vec![], 0.5);
        assert!(geo.compressed);
        // 10 units take far more height than between 90 and 100
        assert!(geo.y(0.0) - geo.y(10.0) > 3.0 * (geo.y(90.0) - geo.y(100.0)));
        let at = place(&geo, &s, &p, View::Luminance, Key::Clarity);
        drag(&ctx, &mut s, &p, View::Luminance, at, -20.0);
        let now = place(&geo, &s, &p, View::Luminance, Key::Clarity);
        assert!((now.y - (at.y - 20.0)).abs() <= 1.5, "point at {} pointer at {}", now.y, at.y - 20.0);
        assert!(s.clarity > 0.0 && s.clarity < 0.2, "fine near 0: clarity {}", s.clarity);
        TEST_AXES.with(|a| a.set((false, false)));
    }

    /// The keyboard with real events: a click selects a point, ↑ raises it, Tab goes to the next point, Enter opens the
    /// field, a typed number and Enter set it, Esc ends the selection; a click beside the points ends it too.
    #[test]
    fn points_take_the_keyboard_after_a_click() {
        let ctx = egui::Context::default();
        let p = Photo { texture: true, iso: Some(800.0), ..Default::default() };
        let mut s = Settings { clarity: 0.1, sharpen: 0.4, ..Default::default() };
        let key = |k: egui::Key, modifiers: egui::Modifiers| egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers };
        let none = egui::Modifiers::NONE;
        let mut t = 0.5;
        let mut run = |s: &mut Settings, ev: Vec<egui::Event>| {
            t += 0.05;
            frame(&ctx, s, &p, View::Luminance, ev, t)
        };
        let geo = run(&mut s, vec![]);
        let at = place(&geo, &s, &p, View::Luminance, Key::Clarity);
        let button = |pressed: bool| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: none };
        run(&mut s, vec![egui::Event::PointerMoved(at), button(true)]);
        run(&mut s, vec![button(false)]);
        run(&mut s, vec![]);
        assert!(keyboard_focus(&ctx), "the click gives the graph the focus");
        // Tab then belongs to the graph, not to the panels (the app's input hook leaves it in the events)
        assert!(!crate::panels_take_tab(&ctx), "Tab would hide the panels");
        assert!((s.clarity - 0.1).abs() < 1e-4, "a click changes nothing: clarity {}", s.clarity);
        // ↑: one step (clarity 10 → 11), ⇧↑: ten
        run(&mut s, vec![key(egui::Key::ArrowUp, none)]);
        assert!((s.clarity - 0.11).abs() < 1e-4, "clarity {}", s.clarity);
        run(&mut s, vec![key(egui::Key::ArrowUp, egui::Modifiers::SHIFT)]);
        assert!((s.clarity - 0.21).abs() < 1e-4, "clarity {}", s.clarity);
        // Tab: the next point to the right (texture), ↓ lowers it
        hand_tab(false);
        run(&mut s, vec![]);
        run(&mut s, vec![key(egui::Key::ArrowDown, none)]);
        assert!((s.raw.texture + 0.01).abs() < 1e-4, "texture {}", s.raw.texture);
        assert!((s.clarity - 0.21).abs() < 1e-4);
        // Enter, type 40, Enter: the exact value
        run(&mut s, vec![key(egui::Key::Enter, none)]);
        run(&mut s, vec![]);
        run(&mut s, vec![]);
        run(&mut s, vec![key(egui::Key::End, none), key(egui::Key::Backspace, none), key(egui::Key::Backspace, none), key(egui::Key::Backspace, none), egui::Event::Text("40".into())]);
        run(&mut s, vec![key(egui::Key::Enter, none)]);
        run(&mut s, vec![]);
        assert!((s.raw.texture - 0.4).abs() < 1e-4, "texture {}", s.raw.texture);
        // Esc ends the selection and the focus
        run(&mut s, vec![key(egui::Key::Escape, none)]);
        run(&mut s, vec![]);
        run(&mut s, vec![]);
        assert!(!keyboard_focus(&ctx));
        assert!(crate::panels_take_tab(&ctx), "after Esc Tab switches the panels again");
        let before = s.clone();
        run(&mut s, vec![key(egui::Key::ArrowUp, none)]);
        assert_eq!(s, before, "without the focus the arrows change nothing");
    }

    /// The value field (Enter on a point) sits over the graph without moving the cursor of the section: what
    /// follows the graph stays where it was (it jumped up over the axis captions).
    #[test]
    fn value_field_keeps_the_cursor() {
        let ctx = egui::Context::default();
        let mut below = [0.0f32; 2];
        for (n, with_field) in [false, true].into_iter().enumerate() {
            let _ = crate::ui_test::run(&ctx, egui::RawInput::default(), |ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(200.0, 120.0), egui::Sense::hover());
                if with_field {
                    let mut text = String::from("50");
                    super::field_ui(ui, Rect::from_min_size(rect.center(), egui::vec2(64.0, 20.0))).add(egui::TextEdit::singleline(&mut text));
                }
                below[n] = ui.cursor().top();
            });
        }
        assert_eq!(below[0], below[1]);
    }

}
