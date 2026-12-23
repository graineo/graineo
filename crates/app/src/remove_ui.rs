//! Removing objects ("Objekte entfernen" in the "Retouch" tool): paint over a spot, then start; an inpainting model
//! (LaMa, downloadable module) invents a fill from the surroundings. The fill is stored in the library as a patch and
//! blended in with Poisson healing when rendering (`develop::spots::Removal`). Clearly an invention, not a photograph:
//! the tooltip and the help card say so. One computation at a time, at user-initiated priority.
//!
//! Two steps (since 1.7):
//! - **Mark:** with the tool on, dragging over the photo paints the marking (red overlay), ⌥ erases, a click sets one
//!   dab; several strokes are possible, ⌘Z takes back the last stroke, `[`/`]` (or the brush keys) change the size.
//!   Nothing is computed while painting.
//! - **Start:** ↩ or "Entfernen" computes the fill for the painted marking; Esc or "Verwerfen" discards it.
//!
//! A click on a finished removal (nothing painted yet) selects it: its marking appears as the draft, can be painted
//! over and computed again ("Neu berechnen"); ⌫ restores the photo there. Removals from before 1.7 (circles) stay
//! circles until they are computed again.
//!
//! Visibility: the marks of finished removals show only while the pointer is over the photo (they fade out briefly
//! when it leaves, so the result can be judged) and follow H like the retouch spots ("automatic" ↔ "never",
//! `retouch_ui`). The draft (the marking not computed yet) always stays visible: it is the work in progress.
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use develop::spots::{Grid, Removal, Stroke};
use develop::Settings;
use egui::{Color32, Context, Pos2, Ui};

use crate::analysis_progress::{self as progress, Tool};
use crate::lr;

/// Most removals of one photo.
const REMOVALS_MAX: usize = 64;
/// Brush radius (fraction of the image width): default and range.
const RADIUS_DEFAULT: f32 = 0.01;
const RADIUS_RANGE: (f32, f32) = (0.002, 0.1);

#[derive(Clone)]
struct State {
    on: bool,
    /// brush radius as a fraction of the image width
    radius: f32,
    /// the photo the draft belongs to
    image: usize,
    /// the painted marking not computed yet (or the marking of the selected removal)
    draft: Vec<Stroke>,
    /// a stroke is being painted (the last one of the draft)
    painting: bool,
    /// the finished removal being edited (its marking is the draft)
    editing: Option<usize>,
    /// counts changes of the draft (texture of the overlay)
    version: u64,
    /// ↩ or "Entfernen": compute the draft in the next frame of the overlay
    commit: bool,
    /// opacity the marks of finished removals were drawn with in the last frame (tests)
    drawn: f32,
}

impl Default for State {
    fn default() -> Self {
        Self { on: false, radius: RADIUS_DEFAULT, image: usize::MAX, draft: Vec::new(), painting: false, editing: None, version: 0, commit: false, drawn: 0.0 }
    }
}

impl State {
    fn has_draft(&self) -> bool {
        self.draft.iter().any(|s| !s.erase)
    }
    fn discard(&mut self) {
        self.draft.clear();
        self.painting = false;
        self.editing = None;
        self.commit = false;
        self.version += 1;
    }
}

fn key() -> egui::Id {
    egui::Id::unique("remove_tool")
}

fn raw_state(ctx: &Context) -> State {
    let s = ctx.data_mut(|d| d.get_temp::<State>(key())).unwrap_or_default();
    State { radius: if s.radius > 0.0 { s.radius } else { RADIUS_DEFAULT }, ..s }
}

/// The state for photo `image`: another photo discards the draft (the tool and the brush size stay).
fn state(ctx: &Context, image: usize) -> State {
    let mut s = raw_state(ctx);
    if s.image != image {
        s.discard();
        s.image = image;
    }
    s
}

fn save(ctx: &Context, s: State) {
    ctx.data_mut(|d| d.insert_temp(key(), s));
}

/// Is the removal tool on (clicks and drags in the image belong to it)? Only while the "Retouch" tool is open.
pub fn active(ctx: &Context) -> bool {
    raw_state(ctx).on && crate::retouch_ui::panel_open(ctx)
}

/// Switch the tool off without touching the draft (another retouching tool was chosen).
pub fn switch_off(ctx: &Context) {
    let mut s = raw_state(ctx);
    if s.on {
        s.on = false;
        s.painting = false;
        save(ctx, s);
    }
}

/// Esc: first discard a painted marking (or end the editing of a removal), then switch the tool off.
pub fn finish(ctx: &Context) -> bool {
    let mut s = raw_state(ctx);
    let open = crate::retouch_ui::panel_open(ctx);
    let took = if open && (!s.draft.is_empty() || s.editing.is_some()) {
        s.discard();
        true
    } else if s.on {
        s.on = false;
        true
    } else {
        false
    };
    save(ctx, s);
    took
}

/// ⌘Z while marking: take back the last stroke of the draft (`false`: nothing painted, ⌘Z belongs to the photo).
pub fn undo_stroke(ctx: &Context) -> bool {
    let mut s = raw_state(ctx);
    if !active(ctx) || s.draft.is_empty() || s.painting {
        return false;
    }
    s.draft.pop();
    s.version += 1;
    if s.draft.is_empty() {
        s.editing = None;
    }
    save(ctx, s);
    true
}

/// Keys of the tool (before the other shortcuts of Develop): ↩ starts the computation of the marking, `[`/`]` and the
/// brush keys change the brush size. Returns whether a key was taken.
pub fn keys(ctx: &Context) -> bool {
    if !active(ctx) {
        return false;
    }
    let mut s = raw_state(ctx);
    let mut took = false;
    if s.has_draft() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
        if busy() {
            set_message(None, crate::tr("Erst möglich, wenn die laufende Berechnung fertig ist").to_string());
        } else {
            s.commit = true;
        }
        took = true;
    }
    let smaller = crate::shortcuts::pressed(ctx, "brush_smaller") || ctx.input(|i| i.key_pressed(egui::Key::OpenBracket));
    let larger = crate::shortcuts::pressed(ctx, "brush_larger") || ctx.input(|i| i.key_pressed(egui::Key::CloseBracket));
    if smaller || larger {
        let f = if larger { 1.25 } else { 1.0 / 1.25 };
        s.radius = (s.radius * f).clamp(RADIUS_RANGE.0, RADIUS_RANGE.1);
        took = true;
    }
    save(ctx, s);
    took
}

/// Path, centre of the removal, result (patch name, region, seconds).
static JOB: Mutex<Option<(PathBuf, [f32; 2], Option<Result<(String, [f32; 4], f32), String>>)>> = Mutex::new(None);
/// A quick first fill of a long marking (path, centre, patch name, region), shown while the tiled fill is computed.
static PREVIEW: Mutex<Option<(PathBuf, [f32; 2], String, [f32; 4])>> = Mutex::new(None);
/// Patch name of the preview shown now (the final fill replaces it).
static SHOWN_PREVIEW: Mutex<Option<String>> = Mutex::new(None);
/// Last message of the status line (`None` path: any photo).
static MESSAGE: Mutex<Option<(Option<PathBuf>, String)>> = Mutex::new(None);

fn set_message(path: Option<&Path>, text: String) {
    *MESSAGE.lock().unwrap_or_else(|e| e.into_inner()) = Some((path.map(Path::to_path_buf), text));
}

fn clear_message() {
    *MESSAGE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub fn available() -> bool {
    library::module::status(&library::module::LAMA).0 == library::module::Status::Installed
}

/// No removal of `s` is waiting for its fill (the history records a removal only together with its fill, so ⌘Z and
/// ⇧⌘Z bring back stored fills and never start the model again).
pub fn settled(s: &Settings) -> bool {
    let preview = SHOWN_PREVIEW.lock().unwrap_or_else(|e| e.into_inner());
    // the quick first fill of a long marking counts as waiting too: the refined fill follows
    s.removals.iter().all(|r| !r.patch.is_empty() && preview.as_ref() != Some(&r.patch))
}

fn busy() -> bool {
    JOB.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|j| j.2.is_none())
}

/// Test hook `GRAINEO_REMOVE_TEST` (only with `GRAINEO_DATA_DIR`), parts separated by `;`:
/// `x,y,r` one circle removal as before 1.7 (computed at once); `paint=x1,y1,x2,y2,r` a painted marking (draft, tool
/// on); `commit` computes it as ↩ does; `hover` draws the marks as if the pointer were over the photo (screenshots).
fn test_hook() -> Option<String> {
    engine::env::var_os("GRAINEO_DATA_DIR")?;
    engine::env::var("GRAINEO_REMOVE_TEST").ok()
}

fn test_part(name: &str) -> Option<Vec<f32>> {
    let v = test_hook()?;
    v.split(';').find_map(|p| match p.split_once('=') {
        Some((k, rest)) if k == name => Some(rest.split(',').filter_map(|x| x.trim().parse().ok()).collect()),
        None if p == name => Some(Vec::new()),
        _ => None,
    })
}

/// Section in the retouch tray. Returns the index of a removal to compute (pending, nothing running).
pub fn panel(ui: &mut Ui, removals: &mut Vec<Removal>, path: &Path, index: usize) -> Option<usize> {
    let mut s = state(ui.ctx(), index);
    // test hook (screenshots, own data folder only), once per run
    if test_hook().is_some() && available() {
        let once = egui::Id::unique("remove_test_done");
        if !ui.ctx().data_mut(|d| d.get_temp::<bool>(once).unwrap_or(false)) && removals.is_empty() {
            ui.ctx().data_mut(|d| d.insert_temp(once, true));
            let circle: Option<Vec<f32>> = test_hook().and_then(|v| {
                let v: Vec<f32> = v.split(';').next()?.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                (v.len() == 3).then_some(v)
            });
            if let Some(v) = circle {
                removals.push(Removal { center: [v[0], v[1]], radius: v[2], ..Default::default() });
                s.on = true;
            }
            if let Some(v) = test_part("paint").filter(|v| v.len() == 5) {
                s.draft = vec![Stroke { points: vec![[v[0], v[1]], [v[2], v[3]]], radius: v[4], erase: false }];
                s.version += 1;
                s.on = true;
                s.commit = test_part("commit").is_some();
            }
        }
    }
    // the tool appears only with the model present (see library::module::WITHHELD for withheld modules);
    // photos that already carry removals keep the section, so they can be cleared
    if !available() && removals.is_empty() {
        save(ui.ctx(), s);
        return None;
    }
    // the model is read once per session, ahead of time when the tool is switched on
    if s.on && available() {
        segment::inpaint::preload(&library::module::folder(&library::module::LAMA));
    }
    // a quick first fill of a long marking: show it at once, the tiled fill follows
    let preview = {
        let mut g = PREVIEW.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|p| p.0 == path) { g.take() } else { None }
    };
    if let Some((_, center, id, region)) = preview {
        if let Some(x) = removals.iter_mut().find(|x| x.center == center && x.patch.is_empty()) {
            x.patch = id.clone();
            x.region = region;
            *SHOWN_PREVIEW.lock().unwrap_or_else(|e| e.into_inner()) = Some(id);
            set_message(Some(path), crate::tr("Vorschau · wird verfeinert …").to_string());
        }
    }
    // a finished computation of this photo
    let done = {
        let mut g = JOB.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|j| j.0 == path && j.2.is_some()) { g.take() } else { None }
    };
    if let Some((_, center, Some(r))) = done {
        let shown = SHOWN_PREVIEW.lock().unwrap_or_else(|e| e.into_inner()).take();
        let pending = |x: &Removal| x.center == center && (x.patch.is_empty() || Some(&x.patch) == shown.as_ref());
        match r {
            Ok((id, region, seconds)) => {
                if let Some(x) = removals.iter_mut().find(|x| pending(x)) {
                    x.patch = id;
                    x.region = region;
                }
                set_message(Some(path), crate::trf!("Stelle entfernt · {t} s", t = format!("{seconds:.1}")));
            }
            Err(e) => {
                // a preview already shown stays (the refinement failed or was cancelled)
                removals.retain(|x| !(x.center == center && x.patch.is_empty()));
                let text = if progress::is_cancel(&e) { crate::tr(progress::CANCELLED).to_string() } else { crate::trf!("Entfernen fehlgeschlagen: {e}", e = e) };
                set_message(Some(path), text);
            }
        }
    }
    s.editing = s.editing.filter(|&i| i < removals.len());
    {
        lr::category_with(ui, "Objekte entfernen", 20.0, |ui| crate::help::info(ui, "remove_objects", "Objekte entfernen", &crate::help::REMOVE_OBJECTS));
        let running = progress::running(path, Tool::Remove);
        ui.horizontal_wrapped(|ui| {
            let ok = available();
            // while a spot is filled: spinner and "Ermittle …" in the same place (the tool can still be switched off)
            let r = progress::button(ui, "Stelle entfernen", running, ok, s.on);
            lr::hover_tip(ui, &r, if !ok { "Braucht das Modul „Objekte entfernen“ (Einstellungen → Module)" } else if running { "Wird gerade ermittelt – Fortschritt und Abbrechen in der Zeile darunter; weitere Stellen erst danach" } else { "Stelle mit dem Pinsel markieren, dann „Entfernen“: der Bereich wird mit erfundenem Inhalt aus der Umgebung gefüllt (rechnet auf dem Rechner)" });
            if r.clicked() {
                s.on = !s.on;
                if s.on {
                    crate::retouch_ui::end_tool(ui.ctx());
                } else if !running {
                    // frees the model's memory; switching on again reads it ahead of time
                    segment::inpaint::release(&library::module::folder(&library::module::LAMA));
                }
            }
            // the selected removal or all of them (same place)
            let label = if s.editing.is_some() { "Gewählte wiederherstellen" } else { "Alle wiederherstellen" };
            let r = ui.add_enabled_ui(!removals.is_empty() && !busy(), |ui| crate::lr::secondary_button(ui, None, crate::tr(label))).inner;
            lr::hover_tip(ui, &r, if busy() { "Erst möglich, wenn die laufende Berechnung fertig ist" } else if s.editing.is_some() { "Gewählte Stelle wiederherstellen (⌫)" } else { "Alle entfernten Stellen wiederherstellen" });
            if r.clicked() {
                match s.editing {
                    Some(i) => {
                        removals.remove(i);
                        s.discard();
                    }
                    None => removals.clear(),
                }
            }
        });
        let mut pct = s.radius * 100.0;
        let r = ui.scope(|ui| lr::slider_plain_f32(ui, "Pinselgröße (%)", &mut pct, RADIUS_RANGE.0 * 100.0..=RADIUS_RANGE.1 * 100.0, RADIUS_DEFAULT * 100.0, 0.1));
        let probe = ui.interact(r.response.rect, ui.scope_id().with("brush_size_tip"), egui::Sense::hover());
        lr::hover_tip(ui, &probe, &crate::trf!("Pinselgröße ({a})", a = crate::shortcuts::display("brush_wheel_size")));
        if r.inner {
            s.radius = (pct / 100.0).clamp(RADIUS_RANGE.0, RADIUS_RANGE.1);
        }
        // start or discard the marking (always in the same place; locked without a marking or while computing)
        ui.horizontal(|ui| {
            let can = s.has_draft() && !busy();
            let label = if s.editing.is_some() { "Neu berechnen" } else { "Entfernen" };
            let r = lr::main_button(ui, label, can);
            let tip = if busy() {
                "Erst möglich, wenn die laufende Berechnung fertig ist"
            } else if !s.has_draft() {
                "Erst die Stelle mit dem Pinsel markieren (⌥ radiert)"
            } else if s.editing.is_some() {
                "Markierte Stelle neu füllen (↩)"
            } else {
                "Markierte Stelle füllen (↩)"
            };
            lr::hover_tip(ui, &r, tip);
            if r.clicked() && can {
                s.commit = true;
            }
            let discardable = !s.draft.is_empty() || s.editing.is_some();
            let r = ui
                .add_enabled_ui(discardable, |ui| {
                    // the secondary button draws its own colours: dim it while there is nothing to discard
                    if !discardable {
                        ui.multiply_opacity(0.45);
                    }
                    lr::secondary_button(ui, None, "Verwerfen")
                })
                .inner;
            lr::hover_tip(ui, &r, "Markierung verwerfen (Esc)");
            if r.clicked() {
                s.discard();
            }
        });
        let line = if let Some((_, m)) = MESSAGE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|m| m.0.as_deref().is_none_or(|p| p == path)) {
            m.clone()
        } else if s.on && s.has_draft() {
            crate::tr("Markiert – ↩ entfernt, Esc verwirft").to_string()
        } else {
            crate::trf!("{n} entfernte Stellen", n = removals.len())
        };
        // while computing: step, seconds and "Abbrechen" in the same line
        progress::status_line(ui, path, &[Tool::Remove], Some(&line));
    }
    save(ui.ctx(), s);
    if busy() {
        return None;
    }
    removals.iter().position(|x| x.patch.is_empty())
}

/// Hand the draft over as a removal to compute (new, or in place of the edited one).
fn commit(s: &mut State, removals: &mut Vec<Removal>) {
    if !s.has_draft() {
        return;
    }
    let r = Removal::painted(std::mem::take(&mut s.draft));
    clear_message();
    match s.editing.filter(|&i| i < removals.len()) {
        Some(i) => removals[i] = r,
        None if removals.len() < REMOVALS_MAX => removals.push(r),
        None => set_message(None, crate::trf!("Höchstens {n} entfernte Stellen je Foto", n = REMOVALS_MAX)),
    }
    s.discard();
}

/// Point to keep in a stroke: rounded to 1/100000 (compact in the settings, far below a pixel).
fn q(p: [f32; 2]) -> [f32; 2] {
    [(p[0] * 1e5).round() / 1e5, (p[1] * 1e5).round() / 1e5]
}

/// Distance in screen points from `p` to the marking of removal `r` (0 inside a painted stroke or the circle).
fn distance_to(r: &Removal, p: Pos2, to_screen: &dyn Fn([f32; 2]) -> Pos2, ppw: f32) -> f32 {
    let mut best = f32::INFINITY;
    for st in r.as_strokes().iter().filter(|s| !s.erase) {
        let rad = st.radius * ppw;
        let pts: Vec<Pos2> = st.points.iter().map(|&x| to_screen(x)).collect();
        let d = if pts.len() == 1 {
            pts[0].distance(p)
        } else {
            pts.windows(2)
                .map(|s| {
                    let v = s[1] - s[0];
                    let t = ((p - s[0]).dot(v) / v.length_sq().max(f32::MIN_POSITIVE)).clamp(0.0, 1.0);
                    (s[0] + v * t).distance(p)
                })
                .fold(f32::INFINITY, f32::min)
        };
        best = best.min((d - rad).max(0.0));
    }
    best
}

/// The finished removal under the pointer (the last one on top).
fn removal_at(removals: &[Removal], pos: Pos2, to_screen: &dyn Fn([f32; 2]) -> Pos2, ppw: f32) -> Option<usize> {
    (0..removals.len()).rev().find(|&i| !removals[i].patch.is_empty() && distance_to(&removals[i], pos, to_screen, ppw) <= 3.0)
}

/// The painted draft as a red overlay: rasterised once per change (grid in image pixels, about screen resolution),
/// drawn as a quad through the photo's frame (rotation and crop follow).
struct DraftTexture {
    key: (usize, u64, i32, [i32; 2]),
    grid: Grid,
    texture: egui::TextureHandle,
}

fn paint_draft(ctx: &Context, painter: &egui::Painter, s: &State, full: [f32; 2], ppw: f32, to_screen: &dyn Fn([f32; 2]) -> Pos2) {
    let Some(b) = develop::spots::stroke_bounds(&s.draft, full, 1.0) else { return };
    let (x0, y0) = (b[0].floor().max(0.0), b[1].floor().max(0.0));
    let (x1, y1) = (b[2].ceil().min(full[0]), b[3].ceil().min(full[1]));
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    // texels: about one per screen pixel, at most 1024 per side
    let screen_px_per_image_px = (ppw / full[0].max(1.0)) * ctx.pixels_per_point();
    let step = (1.0 / screen_px_per_image_px.max(1e-6)).max((x1 - x0) / 1024.0).max((y1 - y0) / 1024.0).max(0.25);
    // the step in steps of 1/8 octave, so a running zoom does not rasterise every frame
    let octave = (step.log2() * 8.0).ceil();
    let step = 2f32.powf(octave / 8.0);
    let (gw, gh) = (((x1 - x0) / step).ceil().max(1.0) as usize, ((y1 - y0) / step).ceil().max(1.0) as usize);
    let tkey = (s.image, s.version, octave as i32, [x0 as i32, y0 as i32]);
    let id = egui::Id::unique("remove_draft_texture");
    let cached = ctx.data_mut(|d| d.get_temp::<std::sync::Arc<DraftTexture>>(id)).filter(|t| t.key == tkey);
    let tex = match cached {
        Some(t) => t,
        None => {
            let grid = Grid { origin: [x0, y0], step, width: gw, height: gh };
            let w = develop::spots::stroke_weights(&s.draft, full, grid, 1.0);
            let pixels: Vec<Color32> = w.iter().map(|&v| if v > 0.0 { Color32::from_rgba_unmultiplied(235, 40, 40, (v * 120.0).round() as u8) } else { Color32::TRANSPARENT }).collect();
            let image = egui::ColorImage::new([gw, gh], pixels);
            let texture = ctx.load_texture("remove-draft", image, egui::TextureOptions::LINEAR);
            let t = std::sync::Arc::new(DraftTexture { key: tkey, grid, texture });
            ctx.data_mut(|d| d.insert_temp(id, t.clone()));
            t
        }
    };
    let g = tex.grid;
    let (gx1, gy1) = (g.origin[0] + g.width as f32 * g.step, g.origin[1] + g.height as f32 * g.step);
    let n = |x: f32, y: f32| to_screen([x / full[0], y / full[1]]);
    let mut mesh = egui::Mesh::with_texture(tex.texture.id());
    for (x, y, u, v) in [(g.origin[0], g.origin[1], 0.0, 0.0), (gx1, g.origin[1], 1.0, 0.0), (gx1, gy1, 1.0, 1.0), (g.origin[0], gy1, 0.0, 1.0)] {
        mesh.vertices.push(egui::epaint::Vertex { pos: n(x, y), uv: egui::pos2(u, v), color: Color32::WHITE });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.add(egui::Shape::mesh(mesh));
}

/// The mark of a finished (or pending) removal: the circle, or the centre lines of the painted strokes with their
/// width at the ends.
fn paint_mark(painter: &egui::Painter, r: &Removal, to_screen: &dyn Fn([f32; 2]) -> Pos2, ppw: f32, alpha: f32, selected: bool) {
    let base = if r.patch.is_empty() { Color32::from_rgb(230, 180, 70) } else { Color32::from_rgb(120, 200, 230) };
    let color = if selected { crate::lr::TEXT_STRONG() } else { base }.gamma_multiply(alpha);
    let shadow = Color32::from_black_alpha(90).gamma_multiply(alpha);
    let width = if selected { 2.0 } else { 1.0 };
    if r.strokes.is_empty() {
        painter.circle_stroke(to_screen(r.center), r.radius * ppw + 1.0, egui::Stroke::new(width + 2.0, shadow));
        painter.circle_stroke(to_screen(r.center), r.radius * ppw, egui::Stroke::new(width, color));
        return;
    }
    for st in r.strokes.iter().filter(|s| !s.erase) {
        let pts: Vec<Pos2> = st.points.iter().map(|&p| to_screen(p)).collect();
        let rad = (st.radius * ppw).max(2.0);
        if pts.len() == 1 {
            painter.circle_stroke(pts[0], rad + 1.0, egui::Stroke::new(width + 2.0, shadow));
            painter.circle_stroke(pts[0], rad, egui::Stroke::new(width, color));
        } else {
            painter.add(egui::Shape::line(pts.clone(), egui::Stroke::new(width + 2.0, shadow)));
            painter.add(egui::Shape::line(pts.clone(), egui::Stroke::new(width, color)));
            let faint = egui::Stroke::new(1.0, color.gamma_multiply(0.5));
            painter.circle_stroke(pts[0], rad, faint);
            painter.circle_stroke(pts[pts.len() - 1], rad, faint);
        }
    }
}

/// Painting in the image (tool on), selecting finished removals, and their marks.
#[allow(clippy::too_many_arguments)]
pub fn overlay(ui: &Ui, resp: &egui::Response, painter: &egui::Painter, rect: egui::Rect, frame: &crate::Frame, full: [f32; 2], removals: &mut Vec<Removal>, index: usize) {
    let ctx = ui.ctx().clone();
    let mut s = state(&ctx, index);
    s.editing = s.editing.filter(|&i| i < removals.len());
    let to_screen = |p: [f32; 2]| {
        let u = frame.from_src([p[0] * full[0], p[1] * full[1]]);
        rect.min + egui::vec2(u[0], u[1]) * rect.size()
    };
    let to_image = |p: Pos2| -> [f32; 2] {
        let u = (p - rect.min) / rect.size();
        let q = frame.to_src([u.x, u.y]);
        [(q[0] / full[0]).clamp(0.0, 1.0), (q[1] / full[1]).clamp(0.0, 1.0)]
    };
    // points per unit of image width on screen
    let ppw = (to_screen([1.0, 0.5]) - to_screen([0.0, 0.5])).length();
    let hover = resp.hover_pos().filter(|p| rect.contains(*p) && ui.clip_rect().contains(*p));
    let marks = crate::retouch_ui::overlays_visible(&ctx);
    let panel = crate::retouch_ui::panel_open(&ctx);
    let tool = s.on && panel && !crate::retouch_ui::active(&ctx);
    // ↩ or "Entfernen": the draft becomes a removal (the panel starts its computation)
    if s.commit {
        s.commit = false;
        if !busy() {
            commit(&mut s, removals);
        }
    }
    let free = !crate::retouch_ui::grabs_pointer(&ctx);
    if tool && free {
        let alt = ui.input(|i| i.modifiers.alt);
        if resp.drag_started() {
            let origin = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos());
            if let Some(pos) = origin.filter(|p| rect.contains(*p)) {
                if s.draft.len() < develop::spots::STROKES_MAX {
                    s.draft.push(Stroke { points: vec![q(to_image(pos))], radius: s.radius, erase: alt });
                    s.painting = true;
                    s.version += 1;
                    clear_message();
                }
            }
        }
        if s.painting {
            if let (Some(pos), Some(st)) = (resp.interact_pointer_pos(), s.draft.last_mut()) {
                let p = q(to_image(pos));
                let last = *st.points.last().unwrap_or(&p);
                // a point every quarter radius (the dabs do not depend on the speed of the mouse)
                let d = ((p[0] - last[0]) * full[0]).hypot((p[1] - last[1]) * full[1]);
                if d >= st.radius * full[0] * 0.25 && st.points.len() < develop::spots::STROKE_POINTS_MAX {
                    st.points.push(p);
                    s.version += 1;
                }
            }
        }
        if resp.drag_stopped() {
            s.painting = false;
        }
        if resp.clicked() && !s.painting {
            if let Some(pos) = resp.interact_pointer_pos().filter(|p| rect.contains(*p) && ui.clip_rect().contains(*p)) {
                // nothing painted yet: a click on a finished removal selects it (its marking becomes the draft)
                let hit = if s.draft.is_empty() && marks { removal_at(removals, pos, &to_screen, ppw) } else { None };
                match hit {
                    Some(i) => {
                        s.editing = Some(i);
                        s.draft = removals[i].as_strokes();
                        s.version += 1;
                    }
                    None if s.draft.len() < develop::spots::STROKES_MAX => {
                        s.draft.push(Stroke { points: vec![q(to_image(pos))], radius: s.radius, erase: alt });
                        s.version += 1;
                        clear_message();
                    }
                    None => {}
                }
            }
        }
        // ⌫ while a removal is selected: restore the photo there
        if s.editing.is_some() {
            // the selected removal owns ⌫ / Del, not the photo (key_claim.rs)
            crate::key_claim::claim_delete(&ctx);
        }
        if s.editing.is_some() && !busy() && !ctx.egui_wants_keyboard_input() && ui.input(|i| (i.key_pressed(egui::Key::Backspace) || i.key_pressed(egui::Key::Delete)) && !i.modifiers.command) {
            if let Some(i) = s.editing {
                removals.remove(i);
            }
            s.discard();
        }
    } else if !s.on && panel && free && marks && !crate::retouch_ui::active(&ctx) && resp.clicked() {
        // tool off: a click on a finished removal switches the tool on and selects it
        if let Some(i) = resp.interact_pointer_pos().filter(|p| rect.contains(*p)).and_then(|pos| removal_at(removals, pos, &to_screen, ppw)) {
            s.on = true;
            s.editing = Some(i);
            s.draft = removals[i].as_strokes();
            s.version += 1;
        }
    }
    // marks of finished removals: only while the pointer is over the photo (fading out briefly when it leaves)
    let over = hover.is_some() || s.painting || test_part("hover").is_some();
    let alpha = ctx.animate_bool_with_time(egui::Id::unique("remove_marks_fade"), marks && over, 0.15);
    s.drawn = alpha;
    if alpha > 0.0 {
        for (_, r) in removals.iter().enumerate().filter(|(i, _)| s.editing != Some(*i)) {
            paint_mark(painter, r, &to_screen, ppw, alpha, false);
        }
    }
    // the draft (painted, not computed yet) always, the edited removal's own mark with it
    if !s.draft.is_empty() {
        paint_draft(&ctx, painter, &s, full, ppw, &to_screen);
        if let Some(r) = s.editing.and_then(|i| removals.get(i)) {
            paint_mark(painter, r, &to_screen, ppw, 0.6, true);
        }
    }
    // brush ring at the pointer
    if tool && free {
        if let Some(pos) = hover {
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
            // ⇧ + wheel: size (brush_wheel.rs; this brush has no hardness)
            let c = crate::brush_wheel::arm(&ctx);
            if c.size != 1.0 {
                s.radius = (s.radius * c.size).clamp(RADIUS_RANGE.0, RADIUS_RANGE.1);
            }
            let rad = (s.radius * ppw).max(2.0);
            let erase = ui.input(|i| i.modifiers.alt);
            painter.circle_stroke(pos, rad + 1.0, egui::Stroke::new(3.0, Color32::from_black_alpha(110)));
            painter.circle_stroke(pos, rad, egui::Stroke::new(1.0, if erase { Color32::from_rgb(255, 170, 170) } else { crate::lr::TEXT_STRONG() }));
            crate::brush_wheel::hint(painter, pos, rad, &crate::brush_wheel::size_pct(s.radius), None);
        }
    }
    save(&ctx, s);
}

/// Compute the fill of removal `index` in the background.
pub fn start(ctx: &Context, path: &Path, settings: &Settings, index: usize) {
    let Some(r) = settings.removals.get(index).cloned() else { return };
    {
        let mut g = JOB.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|j| j.2.is_none()) {
            return;
        }
        *g = Some((path.to_path_buf(), r.center, None));
    }
    let ticket = progress::begin(Tool::Remove, path, progress::DEVELOP);
    let (path, ctx) = (path.to_path_buf(), ctx.clone());
    let mut s = Settings { local: None, ..settings.clone() };
    s.removals.retain(|x| !x.patch.is_empty() && x.center != r.center);
    let (failed_path, center) = (path.clone(), r.center);
    let work = move || {
        pools::platform::set_priority(pools::platform::Priority::UserInitiated);
        let res = crate::subject_ui::guarded("remove object", || compute(&path, &s, &r, &ticket, &|id, region| {
            *PREVIEW.lock().unwrap_or_else(|e| e.into_inner()) = Some((path.clone(), r.center, id, region));
            ctx.request_repaint();
        }));
        if let Err(e) = &res {
            engine::log(&format!("remove object {}: {e}", path.display()));
        }
        if let Some(j) = JOB.lock().unwrap_or_else(|e| e.into_inner()).as_mut().filter(|j| j.0 == path && j.1 == r.center) {
            j.2 = Some(res);
        }
        drop(ticket);
        ctx.request_repaint();
    };
    crate::subject_ui::spawn_job("remove-object", work, |e| {
        if let Some(j) = JOB.lock().unwrap_or_else(|e| e.into_inner()).as_mut().filter(|j| j.0 == failed_path && j.1 == center) {
            j.2 = Some(Err(e));
        }
    });
}

/// The square handed to the model (`x0, y0, side` in pixels of a `w × h` image) and its mask (1 = fill).
fn model_input(r: &Removal, w: u32, h: u32) -> Result<(u32, u32, u32, Vec<f32>), String> {
    let (wf, hf) = (w as f32, h as f32);
    if w == 0 || h == 0 {
        return Err("image size".into());
    }
    // centre and extent of the area: the circle (diameter), or the painted strokes (widened as the circle's mask)
    let (cx, cy, extent) = if r.strokes.is_empty() {
        (r.center[0] * wf, r.center[1] * hf, (r.radius * wf).max(2.0) * 2.0)
    } else {
        let b = develop::spots::stroke_bounds(&r.strokes, [wf, hf], 1.15).ok_or("empty marking")?;
        ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0, (b[2] - b[0]).max(b[3] - b[1]))
    };
    // region: twice the extent around the centre (context for the model; four radii of a circle), inside the image
    let side = (extent * 2.0).max(96.0).min(wf.min(hf));
    // whole pixels, the square always inside the image (rounding at x.5 once gave one pixel too many)
    let s_px = (side.round() as u32).clamp(1, w.min(h));
    let x0 = ((cx - side / 2.0).round().max(0.0) as u32).min(w - s_px);
    let y0 = ((cy - side / 2.0).round().max(0.0) as u32).min(h - s_px);
    let mask: Vec<f32> = if r.strokes.is_empty() {
        let rad = (r.radius * wf).max(2.0);
        (0..s_px * s_px)
            .map(|i| {
                let (x, y) = ((i % s_px) as f32 + 0.5 + x0 as f32, (i / s_px) as f32 + 0.5 + y0 as f32);
                if ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() <= rad * 1.15 { 1.0 } else { 0.0 }
            })
            .collect()
    } else {
        let grid = Grid { origin: [x0 as f32, y0 as f32], step: 1.0, width: s_px as usize, height: s_px as usize };
        develop::spots::stroke_weights(&r.strokes, [wf, hf], grid, 1.15).into_iter().map(|v| if v > 0.0 { 1.0 } else { 0.0 }).collect()
    };
    if !mask.iter().any(|v| *v > 0.0) {
        return Err("empty marking".into());
    }
    Ok((x0, y0, s_px, mask))
}

/// Tile side (pixels of the image) for a long, narrow marking, or `None`: one square as before (a circle, or a marking
/// whose square of twice its extent the model still sees in enough detail). The tile holds about six widths of the
/// marking, at least 512 px (the model's size, no upscaling) and so much that at most a few tiles cover the length.
fn tile_side(r: &Removal, w: u32, h: u32) -> Option<f32> {
    if r.strokes.is_empty() {
        return None;
    }
    let (wf, hf) = (w as f32, h as f32);
    let b = develop::spots::stroke_bounds(&r.strokes, [wf, hf], 1.15)?;
    let (long, short) = ((b[2] - b[0]).max(b[3] - b[1]), (b[2] - b[0]).min(b[3] - b[1]));
    let width = r.strokes.iter().filter(|s| !s.erase).map(|s| s.radius * wf * 2.3).fold(0.0f32, f32::max);
    let single = (long * 2.0).max(96.0).min(wf.min(hf));
    // what one square would hand to the model: the marking's width in model pixels
    let single_width = width * segment::inpaint::SIDE as f32 / single;
    let tile = (width * 6.0).max(segment::inpaint::SIDE as f32).max(long / 3.0).max(short * 1.25);
    // worth it only when the tiles show the marking at least twice as large as the single square
    (single_width < 24.0 && single / tile >= 2.0).then_some(tile.min(wf.min(hf)))
}

/// The rectangle for a tiled fill (`x0, y0, w, h` in pixels): the marking plus a third of a tile around it, at least
/// one tile in each direction, inside the image; and its mask (1 = fill).
fn tiled_input(r: &Removal, w: u32, h: u32, tile: f32) -> Result<(u32, u32, u32, u32, Vec<f32>), String> {
    let (wf, hf) = (w as f32, h as f32);
    let b = develop::spots::stroke_bounds(&r.strokes, [wf, hf], 1.15).ok_or("empty marking")?;
    let span = |lo: f32, hi: f32, max: u32| {
        let (mut a, mut z) = (lo - tile / 3.0, hi + tile / 3.0);
        if z - a < tile {
            let c = (a + z) / 2.0;
            (a, z) = (c - tile / 2.0, c + tile / 2.0);
        }
        let len = (z - a).min(max as f32);
        let a = a.max(0.0).min(max as f32 - len);
        (a.round() as u32, (len.round() as u32).clamp(1, max - a.round() as u32))
    };
    let (x0, rw) = span(b[0], b[2], w);
    let (y0, rh) = span(b[1], b[3], h);
    let grid = Grid { origin: [x0 as f32, y0 as f32], step: 1.0, width: rw as usize, height: rh as usize };
    let mask: Vec<f32> = develop::spots::stroke_weights(&r.strokes, [wf, hf], grid, 1.15).into_iter().map(|v| if v > 0.0 { 1.0 } else { 0.0 }).collect();
    if !mask.iter().any(|v| *v > 0.0) {
        return Err("empty marking".into());
    }
    Ok((x0, y0, rw, rh, mask))
}

fn compute(path: &Path, s: &Settings, r: &Removal, ticket: &progress::Ticket, preview: &dyn Fn(String, [f32; 4])) -> Result<(String, [f32; 4], f32), String> {
    let started = sysdirs::clock::Instant::now();
    let dir = library::module::folder(&library::module::LAMA);
    // read the model while the photo is developed (no-op when it is loaded already)
    segment::inpaint::preload(&dir);
    let t = sysdirs::clock::Instant::now();
    let (img, _) = crate::large_preview::render_mask_space(path, s)?;
    let (w, h) = (img.width as f32, img.height as f32);
    if img.width == 0 || img.height == 0 {
        return Err("image size".into());
    }
    let rgb = image::RgbImage::from_raw(img.width as u32, img.height as u32, img.to_rgb8()).ok_or("image size")?;
    let (x0, y0, s_px, mask) = model_input(r, img.width as u32, img.height as u32)?;
    let region = image::imageops::crop_imm(&rgb, x0, y0, s_px, s_px).to_image();
    let developed = t.elapsed().as_secs_f32();
    let t = sysdirs::clock::Instant::now();
    let basis = |kind: &str| serde_json::json!({"rule": "remove", "model": "lama", "fill": kind, "file": path.file_name().map(|n| n.to_string_lossy().to_string()), "app": env!("CARGO_PKG_VERSION")});
    let out = segment::inpaint::fill_steps(&dir, &region, &mask, &mut ticket.model_step(progress::FILL))?;
    let single = t.elapsed().as_secs_f32();
    let square = [x0 as f32 / w, y0 as f32 / h, s_px as f32 / w, s_px as f32 / h];
    let Some(tile) = tile_side(r, img.width as u32, img.height as u32) else {
        let (kept, bytes) = develop::removal_memo::usage();
        engine::log(&format!("remove object {}: develop {developed:.2} s, fill {single:.2} s, healed removals kept {kept} ({} MB)", path.display(), bytes >> 20));
        let id = library::mask_raster::put_rgb(out.width(), out.height(), out.as_raw(), &basis("square"), path)?;
        return Ok((id, square, started.elapsed().as_secs_f32()));
    };
    // long marking: the square is the preview, the tiles follow the marking in more detail
    let id = library::mask_raster::put_rgb(out.width(), out.height(), out.as_raw(), &basis("preview"), path)?;
    preview(id, square);
    let preview_at = started.elapsed().as_secs_f32();
    let t = sysdirs::clock::Instant::now();
    let (tx, ty, tw, th, tmask) = tiled_input(r, img.width as u32, img.height as u32, tile)?;
    let region = image::imageops::crop_imm(&rgb, tx, ty, tw, th).to_image();
    let scale = segment::inpaint::SIDE as f32 / tile;
    let out = segment::inpaint::fill_tiled(&dir, &region, &tmask, scale, &mut ticket.model_step(progress::FILL))?;
    engine::log(&format!("remove object {}: develop {developed:.2} s, fill {single:.2} s (preview at {preview_at:.2} s), tiles {:.2} s, tile {tile:.0} px", path.display(), t.elapsed().as_secs_f32()));
    let id = library::mask_raster::put_rgb(out.width(), out.height(), out.as_raw(), &basis("tiles"), path)?;
    Ok((id, [tx as f32 / w, ty as f32 / h, tw as f32 / w, th as f32 / h], started.elapsed().as_secs_f32()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_waits_for_the_fill() {
        let done = Removal { center: [0.2, 0.5], patch: "fill".into(), ..Default::default() };
        let pending = Removal { center: [0.6, 0.5], ..Default::default() };
        assert!(settled(&Settings::default()));
        assert!(settled(&Settings { removals: vec![done.clone()], ..Default::default() }));
        assert!(!settled(&Settings { removals: vec![done.clone(), pending], ..Default::default() }));
        // the quick first fill of a long marking: the refined one follows
        *SHOWN_PREVIEW.lock().unwrap() = Some("fill".into());
        assert!(!settled(&Settings { removals: vec![done.clone()], ..Default::default() }));
        *SHOWN_PREVIEW.lock().unwrap() = None;
    }

    #[test]
    fn model_input_of_a_circle_is_as_before_1_7() {
        // the circle: square of four radii around the centre, mask up to 1.15 radii
        let r = Removal { center: [0.5, 0.5], radius: 0.05, ..Default::default() };
        let (x0, y0, side, mask) = model_input(&r, 1000, 800).unwrap();
        assert_eq!((x0, y0, side), (400, 300, 200));
        let at = |x: u32, y: u32| mask[(y * side + x) as usize];
        assert_eq!(at(100, 100), 1.0);
        assert_eq!(at(100, 100 + 56), 1.0, "50 px radius × 1.15");
        assert_eq!(at(100, 100 + 60), 0.0);
        assert_eq!(at(0, 0), 0.0);
    }

    #[test]
    fn model_input_of_painted_strokes_follows_the_marking() {
        let line = Stroke { points: vec![[0.2, 0.5], [0.4, 0.5]], radius: 0.01, erase: false };
        let r = Removal::painted(vec![line, Stroke { points: vec![[0.3, 0.5]], radius: 0.015, erase: true }]);
        let (x0, y0, side, mask) = model_input(&r, 1000, 800).unwrap();
        // painted area 200 × 20 px (+ 15 %): square of twice its width around its centre
        assert!(x0 <= 190 && x0 + side >= 410 && y0 <= 390 && y0 + side >= 410, "{x0} {y0} {side}");
        let at = |x: u32, y: u32| mask[((y - y0) * side + x - x0) as usize];
        assert_eq!(at(250, 400), 1.0, "on the line");
        assert_eq!(at(300, 400), 0.0, "erased in the middle");
        assert_eq!(at(250, 430), 0.0, "beside the line");
        // only erased: an error, no computation
        let empty = Removal { strokes: vec![Stroke { points: vec![[0.5, 0.5]], radius: 0.01, erase: true }], ..r };
        assert!(model_input(&empty, 1000, 800).is_err());
    }

    #[test]
    fn only_long_narrow_markings_are_tiled() {
        let circle = Removal { center: [0.5, 0.5], radius: 0.05, ..Default::default() };
        assert_eq!(tile_side(&circle, 6000, 4000), None, "circles stay one square (saved removals unchanged)");
        let blob = Removal::painted(vec![Stroke { points: vec![[0.4, 0.5], [0.45, 0.52]], radius: 0.01, erase: false }]);
        assert_eq!(tile_side(&blob, 6000, 4000), None, "a compact marking stays one square");
        // a beam across most of the photo, 48 px wide
        let beam = Removal::painted(vec![Stroke { points: vec![[0.1, 0.3], [0.9, 0.36]], radius: 0.004, erase: false }]);
        let tile = tile_side(&beam, 6000, 4000).expect("tiled");
        assert!((512.0..=2000.0).contains(&tile), "{tile}");
        let (x0, y0, w, h, mask) = tiled_input(&beam, 6000, 4000, tile).unwrap();
        assert!(x0 + w <= 6000 && y0 + h <= 4000 && w >= tile as u32 && h >= tile as u32 - 1, "{x0} {y0} {w} {h}");
        assert!(x0 < 600 && x0 + w > 5400, "covers the beam");
        let at = |x: u32, y: u32| mask[((y - y0) * w + x - x0) as usize];
        assert_eq!(at(3000, (0.33 * 4000.0) as u32), 1.0);
        assert_eq!(at(3000, (0.33 * 4000.0) as u32 + 200), 0.0);
    }

    /// One frame; time advances by 1/60 s per frame (fading).
    fn run(ctx: &Context, events: Vec<egui::Event>, removals: &mut Vec<Removal>) {
        let t = ctx.data_mut(|d| {
            let t = d.get_temp::<f64>(egui::Id::unique("test_time")).unwrap_or(0.0) + 1.0 / 60.0;
            d.insert_temp(egui::Id::unique("test_time"), t);
            t
        });
        let frame = crate::Frame::from_settings(&develop::Settings::default(), 200, 100, 0);
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 200.0))), events, time: Some(t), ..Default::default() };
        let _ = crate::ui_test::run(ctx, raw, |ui| {
            egui::CentralPanel::default().show_inside(ui, |ui| {
                let rect = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(200.0, 100.0));
                let resp = ui.allocate_rect(rect, egui::Sense::click_and_drag());
                overlay(ui, &resp, ui.painter(), rect, &frame, [200.0, 100.0], removals, 0);
            });
        });
    }

    fn button(p: Pos2, pressed: bool, alt: bool) -> egui::Event {
        let modifiers = if alt { egui::Modifiers::ALT } else { egui::Modifiers::NONE };
        egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers }
    }

    fn drag(ctx: &Context, from: Pos2, to: Pos2, alt: bool, removals: &mut Vec<Removal>) {
        let modifiers = if alt { egui::Modifiers::ALT } else { egui::Modifiers::NONE };
        let m = |p| egui::Event::PointerMoved(p);
        let held = |e: egui::Event| vec![egui::Event::ModifiersChanged(modifiers), e];
        run(ctx, held(m(from)), removals);
        run(ctx, held(button(from, true, alt)), removals);
        for k in 1..=10 {
            let p = from + (to - from) * (k as f32 / 10.0);
            run(ctx, held(m(p)), removals);
        }
        run(ctx, held(button(to, false, alt)), removals);
        run(ctx, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)], removals);
    }

    fn tool_on(ctx: &Context) {
        crate::retouch_ui::set_panel_open(ctx, true, false);
        let mut s = state(ctx, 0);
        s.on = true;
        save(ctx, s);
    }

    fn request_commit(ctx: &Context) {
        let mut s = state(ctx, 0);
        s.commit = true;
        save(ctx, s);
    }

    #[test]
    fn painting_marks_without_computing_and_enter_hands_it_over() {
        let ctx = Context::default();
        tool_on(&ctx);
        let mut removals = Vec::new();
        run(&ctx, Vec::new(), &mut removals);
        // a stroke from image (0.2, 0.5) to (0.6, 0.5): screen 50/60 → 130/60
        drag(&ctx, egui::pos2(50.0, 60.0), egui::pos2(130.0, 60.0), false, &mut removals);
        let s = state(&ctx, 0);
        assert!(removals.is_empty(), "nothing is computed while painting");
        assert_eq!(s.draft.len(), 1);
        assert!(s.draft[0].points.len() >= 3 && !s.draft[0].erase, "{:?}", s.draft[0]);
        // ⌥ erases: a second stroke
        drag(&ctx, egui::pos2(80.0, 60.0), egui::pos2(90.0, 60.0), true, &mut removals);
        assert!(state(&ctx, 0).draft[1].erase);
        // ⌘Z takes back the last stroke only
        assert!(undo_stroke(&ctx));
        assert_eq!(state(&ctx, 0).draft.len(), 1);
        // ↩ (taken by `keys` before the image is drawn): the marking becomes a removal waiting for its fill
        request_commit(&ctx);
        run(&ctx, Vec::new(), &mut removals);
        assert_eq!(removals.len(), 1);
        assert!(removals[0].patch.is_empty() && removals[0].strokes.len() == 1);
        assert!(state(&ctx, 0).draft.is_empty());
        assert!(!undo_stroke(&ctx), "nothing painted: ⌘Z belongs to the photo");
    }

    #[test]
    fn enter_and_brush_keys_belong_to_the_tool() {
        let ctx = Context::default();
        tool_on(&ctx);
        let mut removals = Vec::new();
        drag(&ctx, egui::pos2(50.0, 60.0), egui::pos2(90.0, 60.0), false, &mut removals);
        let key = |k: egui::Key| egui::Event::Key { key: k, physical_key: Some(k), pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        let before = state(&ctx, 0).radius;
        let raw = egui::RawInput { events: vec![key(egui::Key::Enter), key(egui::Key::CloseBracket)], ..Default::default() };
        let mut took = false;
        let _ = crate::ui_test::run(&ctx, raw, |_| took = keys(&ctx));
        assert!(took);
        let s = state(&ctx, 0);
        assert!(s.commit, "↩ starts");
        assert!((s.radius - before * 1.25).abs() < 1e-6, "] makes the brush larger");
    }

    #[test]
    fn esc_discards_first_then_ends_the_tool() {
        let ctx = Context::default();
        tool_on(&ctx);
        let mut removals = Vec::new();
        drag(&ctx, egui::pos2(50.0, 60.0), egui::pos2(90.0, 60.0), false, &mut removals);
        assert!(!state(&ctx, 0).draft.is_empty());
        assert!(finish(&ctx));
        assert!(state(&ctx, 0).draft.is_empty() && active(&ctx), "first Esc: marking gone, tool on");
        assert!(finish(&ctx));
        assert!(!active(&ctx));
        assert!(removals.is_empty());
    }

    #[test]
    fn click_on_a_finished_removal_selects_it_for_painting_again() {
        let ctx = Context::default();
        tool_on(&ctx);
        let mut removals = vec![Removal { center: [0.5, 0.5], radius: 0.05, region: [0.3, 0.3, 0.4, 0.4], patch: "sha256:x".into(), strokes: Vec::new() }];
        let at = egui::pos2(110.0, 60.0);
        run(&ctx, vec![egui::Event::PointerMoved(at)], &mut removals);
        run(&ctx, vec![button(at, true, false)], &mut removals);
        run(&ctx, vec![button(at, false, false)], &mut removals);
        let s = state(&ctx, 0);
        assert_eq!(s.editing, Some(0));
        assert_eq!(s.draft, removals[0].as_strokes(), "the circle becomes the draft");
        // painting more and computing again replaces the removal (its fill is computed anew)
        drag(&ctx, egui::pos2(110.0, 60.0), egui::pos2(150.0, 60.0), false, &mut removals);
        request_commit(&ctx);
        run(&ctx, Vec::new(), &mut removals);
        assert_eq!(removals.len(), 1);
        assert!(removals[0].patch.is_empty() && removals[0].strokes.len() == 2, "{:?}", removals[0]);
    }

    #[test]
    fn finished_marks_show_only_while_the_pointer_is_over_the_photo() {
        let ctx = Context::default();
        crate::retouch_ui::set_panel_open(&ctx, true, false);
        let mut removals = vec![Removal { center: [0.5, 0.5], radius: 0.05, region: [0.3, 0.3, 0.4, 0.4], patch: "sha256:x".into(), strokes: Vec::new() }];
        for _ in 0..30 {
            run(&ctx, vec![egui::Event::PointerMoved(egui::pos2(100.0, 50.0))], &mut removals);
        }
        assert!(state(&ctx, 0).drawn > 0.99, "pointer over the photo: shown");
        // pointer beside the photo: fading out, not at once
        run(&ctx, vec![egui::Event::PointerMoved(egui::pos2(280.0, 190.0))], &mut removals);
        let first = state(&ctx, 0).drawn;
        assert!(first > 0.0 && first < 1.0, "fades: {first}");
        for _ in 0..30 {
            run(&ctx, Vec::new(), &mut removals);
        }
        assert_eq!(state(&ctx, 0).drawn, 0.0, "pointer elsewhere: hidden");
        // H (never): hidden over the photo, too
        crate::retouch_ui::toggle_overlays(&ctx);
        for _ in 0..30 {
            run(&ctx, vec![egui::Event::PointerMoved(egui::pos2(100.0, 50.0))], &mut removals);
        }
        assert_eq!(state(&ctx, 0).drawn, 0.0);
    }
}
