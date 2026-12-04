//! "Farbtafel einmessen": a dialog that measures a photo of a ColorChecker Classic (24 patches) and stores the fitted
//! correction matrix in the calibration of the photo (`Settings::chart`, see `develop::color_checker`), optionally as
//! the camera default.
//!
//! A dialog and no tool of the rail (decision 1.8): the measurement is a rare, one-off step per camera and light, it
//! needs a large, undisturbed view of the chart with four corner handles and a table, and its result lives in the
//! "Kalibrierung" section (status, switch, remove), where the button that opens the dialog sits. A tool of its own
//! would add a permanent slot to the rail for something used a few times a year, and a second home for the
//! calibration.
//!
//! Flow: the scene-linear rendering of the photo without the correction (small, upright) is computed in a helper
//! thread; the user drags the corners of the grid onto the chart ("dark skin" top left; a chart lying upside down is
//! recognised); every change measures and fits at once and shows ΔE00 per patch before and after. "Übernehmen" sets
//! the correction on the photo (undoable like a slider), "Als Kamera-Standard …" also opens the camera-default dialog
//! with the "Profil" group (which holds the calibration).

use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Mutex;

use develop::color_checker::{self as cc, Fit, Quad, PATCHES};
use eframe::egui;

use crate::{lr, App};

/// Longer edge of the measured image: the patches of a chart filling a third of the frame are still 30–40 px wide.
const EDGE: usize = 1400;
/// Size of the image area in the dialog.
const VIEW: egui::Vec2 = egui::vec2(600.0, 450.0);
/// Width of the table column.
const TABLE_W: f32 = 270.0;
/// Grab radius of a corner handle.
const HANDLE: f32 = 9.0;

struct State {
    index: usize,
    image: i64,
    rx: Option<Receiver<Result<develop::Linear, String>>>,
    scene: Option<develop::Linear>,
    texture: Option<egui::TextureHandle>,
    /// Corners of the grid in image pixels: top left, top right, bottom right, bottom left
    corners: [[f32; 2]; 4],
    drag: Option<usize>,
    fit: Option<Result<Fit, &'static str>>,
    error: Option<String>,
    camera: Option<crate::camera_defaults::Camera>,
    /// test hook: apply after this many seconds
    apply_at: Option<f64>,
    opened: f64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Corners from the test hook `GRAINEO_CHART_TEST="u0,v0,u1,v1,u2,v2,u3,v3[;apply=<s>]"` (fractions of the image).
fn test_hook() -> Option<([[f32; 2]; 4], Option<f64>)> {
    crate::env::var_os("GRAINEO_DATA_DIR")?;
    let v = crate::env::var("GRAINEO_CHART_TEST").ok()?;
    let mut parts = v.split(';');
    let n: Vec<f32> = parts.next()?.split(',').filter_map(|t| t.trim().parse().ok()).collect();
    let corners = if n.len() == 8 { [[n[0], n[1]], [n[2], n[3]], [n[4], n[5]], [n[6], n[7]]] } else { [[0.2, 0.2], [0.8, 0.2], [0.8, 0.8], [0.2, 0.8]] };
    let apply = parts.find_map(|p| p.strip_prefix("apply=")).and_then(|s| s.parse().ok());
    Some((corners, apply))
}

impl App {
    /// Opens the dialog for the shown photo.
    pub(crate) fn open_chart_dialog(&mut self, ctx: &egui::Context) {
        let Some(c) = self.current.as_ref() else { return };
        let index = c.index;
        // measured without the correction (and without its bypass), on top of the calibration sliders
        let mut s = self.entries[index].settings.clone();
        s.chart = None;
        s.film.active = false;
        let previews = c.loaded.previews.clone();
        let cal = c.loaded.cal.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let s = s.effective().into_owned();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let (scene, camera) = if let Some(doc) = &previews.foreign {
                    let st = doc.small(&s, EDGE);
                    (doc.film_scene(&st, &s).0, doc.orientation)
                } else {
                    let preview = match &previews.spp {
                        Some(spp) if develop::Session::uses_spp(&s) => spp,
                        _ => &previews.developed,
                    };
                    (preview.film_scene(&cal, &s, EDGE).0, cal.orientation)
                };
                cc::upright(&scene, develop::geometry::quarters(&s, camera))
            }))
            .map_err(|_| crate::tr("Messbild konnte nicht berechnet werden").to_string());
            let _ = tx.send(result);
            repaint.request_repaint();
        });
        let camera = crate::camera_defaults::camera_of(&c.loaded);
        let hook = test_hook();
        *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(State {
            index,
            image: self.entries[index].image,
            rx: Some(rx),
            scene: None,
            texture: None,
            corners: hook.map_or([[0.0; 2]; 4], |h| h.0),
            drag: None,
            fit: None,
            error: None,
            camera,
            apply_at: hook.and_then(|h| h.1),
            opened: ctx.input(|i| i.time),
        });
        crate::log("colour chart: dialog opened");
    }

    /// Draws the dialog while it is open (call every frame).
    pub(crate) fn chart_ui(&mut self, ctx: &egui::Context) {
        // test hook: open once 4 s after the start (screenshots), own data folder only
        static HOOK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if test_hook().is_some() && self.current.is_some() && ctx.input(|i| i.time) > 4.0 && !HOOK.swap(true, std::sync::atomic::Ordering::Relaxed) {
            self.open_chart_dialog(ctx);
        }
        let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(st) = g.as_mut() else { return };
        // the photo changed underneath (filmstrip, deleted): close
        if self.entries.get(st.index).is_none_or(|e| e.image != st.image) {
            *g = None;
            return;
        }
        receive(st, ctx);
        let fit_ok = matches!(st.fit, Some(Ok(_)));
        let title = crate::tr("Farbtafel einmessen");
        let extra = st.camera.as_ref().map(|_| "Als Kamera-Standard …");
        let (answer, as_default) = crate::dialog::show_extra(
            ctx,
            "color-chart",
            &title,
            VIEW.x + TABLE_W + 16.0,
            |ui| body(ui, st),
            crate::dialog::Buttons::confirm("Übernehmen", fit_ok),
            extra,
        );
        let test_apply = st.apply_at.is_some_and(|t| fit_ok && ctx.input(|i| i.time) - st.opened > t);
        if test_apply || st.rx.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let apply = (answer == crate::dialog::Answer::Primary || as_default || test_apply) && fit_ok;
        if apply {
            let Some(Ok(fit)) = st.fit.take() else { return };
            let (index, camera) = (st.index, st.camera.clone());
            *g = None;
            drop(g);
            let s = &mut self.entries[index].settings;
            s.chart = Some(fit.correction());
            // the correction is part of the calibration: switched on with it
            s.bypass.calibration = false;
            crate::log(&format!("colour chart: applied, mean ΔE00 {:.2} → {:.2}", fit.mean_before(), fit.mean_after()));
            self.status = crate::trf!("Farbtafel übernommen: ΔE00 Ø {a} → {b}", a = format!("{:.1}", fit.mean_before()), b = format!("{:.1}", fit.mean_after())).to_string();
            if as_default {
                if let (Some(camera), Some(cur)) = (camera, self.current.as_ref()) {
                    crate::camera_defaults::open_set(&camera, &self.entries[index].settings, &cur.loaded);
                }
            }
        } else if answer == crate::dialog::Answer::Cancel {
            *g = None;
        }
    }
}

/// Takes the scene image from the helper thread and places the first grid.
fn receive(st: &mut State, ctx: &egui::Context) {
    let Some(rx) = &st.rx else { return };
    match rx.try_recv() {
        Ok(Ok(scene)) => {
            let (w, h) = (scene.width as f32, scene.height as f32);
            if st.corners == [[0.0; 2]; 4] {
                // a chart-shaped grid in the middle (the ColorChecker is about 4:3)
                let cw = (w * 0.5).min(h * 0.5 * 4.0 / 3.0);
                let ch = cw * 3.0 / 4.0;
                let (x0, y0) = ((w - cw) / 2.0, (h - ch) / 2.0);
                st.corners = [[x0, y0], [x0 + cw, y0], [x0 + cw, y0 + ch], [x0, y0 + ch]];
            } else {
                // test hook: fractions of the image
                st.corners = st.corners.map(|p| [p[0] * w, p[1] * h]);
            }
            let rgb: Vec<u8> = scene.data.iter().map(|&v| (graineo_color::srgb_encode(v.clamp(0.0, 1.0)) * 255.0).round() as u8).collect();
            let img = egui::ColorImage::from_rgb([scene.width, scene.height], &rgb);
            st.texture = Some(ctx.load_texture("color-chart", img, egui::TextureOptions::LINEAR));
            st.scene = Some(scene);
            st.rx = None;
            measure(st);
        }
        Ok(Err(e)) => {
            st.error = Some(e);
            st.rx = None;
        }
        Err(TryRecvError::Empty) => {}
        Err(TryRecvError::Disconnected) => {
            st.error = Some(crate::tr("Messbild konnte nicht berechnet werden").to_string());
            st.rx = None;
        }
    }
}

/// Samples the patches under the grid and fits the matrix.
fn measure(st: &mut State) {
    let Some(scene) = &st.scene else { return };
    st.fit = Some(match Quad::new(st.corners) {
        None => Err("grid folded"),
        Some(q) => match cc::sample(scene, &q) {
            None => Err("grid outside"),
            Some(s) => cc::fit(&s),
        },
    });
}

/// Text of a fit error for the user.
fn error_text(e: &str) -> String {
    match e {
        "grid folded" => crate::tr("Die Ecken überkreuzen sich: im Uhrzeigersinn ziehen, „Dark Skin“ oben links."),
        "grid outside" => crate::tr("Das Raster ragt über das Bild hinaus."),
        "grey patches too dark" => crate::tr("Die Graufelder sind zu dunkel: Raster auf die Tafel legen."),
        _ => crate::tr("Die Messung passt nicht zu einer ColorChecker-Tafel: Raster genau auf die 24 Felder legen."),
    }
    .to_string()
}

fn body(ui: &mut egui::Ui, st: &mut State) {
    crate::dialog::text(ui, crate::tr("Ziehe die vier Ecken des Rasters auf die äußeren Ecken der 24 Felder, „Dark Skin“ oben links. Gemessen wird die Mitte jedes Feldes."));
    ui.add_space(6.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        image_view(ui, st);
        ui.vertical(|ui| {
            ui.set_width(TABLE_W);
            table(ui, st);
        });
    });
}

/// The photo with the grid and its four handles.
fn image_view(ui: &mut egui::Ui, st: &mut State) {
    let (rect, resp) = ui.allocate_exact_size(VIEW, egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, lr::gray(0x14));
    let (Some(tex), Some(scene)) = (&st.texture, &st.scene) else {
        let text = st.error.clone().unwrap_or_else(|| crate::tr("Messbild wird berechnet …").to_string());
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(12.0), lr::TEXT_DIM());
        return;
    };
    let (w, h) = (scene.width as f32, scene.height as f32);
    let scale = (rect.width() / w).min(rect.height() / h);
    let shown = egui::Rect::from_center_size(rect.center(), egui::vec2(w * scale, h * scale));
    painter.image(tex.id(), shown, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
    let to_screen = |p: [f64; 2]| shown.min + egui::vec2(p[0] as f32 * scale, p[1] as f32 * scale);
    let to_image = |p: egui::Pos2| [((p.x - shown.min.x) / scale).clamp(0.0, w), ((p.y - shown.min.y) / scale).clamp(0.0, h)];
    // dragging a corner
    if resp.drag_started() {
        if let Some(p) = resp.interact_pointer_pos() {
            st.drag = (0..4).map(|i| (i, to_screen([st.corners[i][0] as f64, st.corners[i][1] as f64]).distance(p))).filter(|(_, d)| *d < HANDLE * 2.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i);
        }
    }
    if let (Some(i), Some(p)) = (st.drag, resp.interact_pointer_pos()) {
        if resp.dragged() {
            let q = to_image(p);
            if q != st.corners[i] {
                st.corners[i] = q;
                measure(st);
            }
        }
    }
    if resp.drag_stopped() {
        st.drag = None;
    }
    // grid: outline and the measured area of every patch, light on dark
    let line = |a: egui::Pos2, b: egui::Pos2, painter: &egui::Painter| {
        painter.line_segment([a, b], egui::Stroke::new(3.0, egui::Color32::from_black_alpha(160)));
        painter.line_segment([a, b], egui::Stroke::new(1.0, egui::Color32::from_white_alpha(230)));
    };
    let pts = st.corners.map(|c| to_screen([c[0] as f64, c[1] as f64]));
    for i in 0..4 {
        line(pts[i], pts[(i + 1) % 4], &painter);
    }
    if let Some(q) = Quad::new(st.corners) {
        for i in 0..PATCHES {
            let o = cc::patch_outline(&q, i).map(to_screen);
            let bad = matches!(&st.fit, Some(Ok(f)) if f.after[map_index(f, i)] > 3.0);
            let stroke = if bad { egui::Stroke::new(1.5, lr::STATE_WARN()) } else { egui::Stroke::new(1.0, egui::Color32::from_white_alpha(200)) };
            painter.add(egui::Shape::closed_line(o.to_vec(), egui::Stroke::new(2.5, egui::Color32::from_black_alpha(140))));
            painter.add(egui::Shape::closed_line(o.to_vec(), stroke));
        }
        // "dark skin" marker at the first patch
        let c = to_screen(q.at(cc::patch_uv(0)[0], cc::patch_uv(0)[1]));
        painter.circle_filled(c, 2.5, egui::Color32::WHITE);
    }
    let hovered = resp.hover_pos().and_then(|p| (0..4).find(|&i| pts[i].distance(p) < HANDLE * 2.0));
    for (i, p) in pts.iter().enumerate() {
        let r = egui::Rect::from_center_size(*p, egui::vec2(HANDLE, HANDLE));
        let active = st.drag == Some(i) || hovered == Some(i);
        painter.rect_filled(r.expand(1.0), 0.0, egui::Color32::from_black_alpha(200));
        painter.rect_filled(r, 0.0, if active { egui::Color32::WHITE } else { lr::gray(0xc8) });
    }
    if hovered.is_some() || st.drag.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
}

/// Reference patch measured at grid position `g` under the orientation the fit found (each orientation is its own
/// inverse: identity, half turn, two mirrors).
fn map_index(f: &Fit, g: usize) -> usize {
    cc::grid_index(f.orientation, g)
}

/// ΔE00 per patch before and after, the means, and hints.
fn table(ui: &mut egui::Ui, st: &State) {
    let Some(fit) = &st.fit else {
        crate::dialog::hint(ui, crate::tr("ΔE00 je Feld erscheint, sobald das Messbild da ist."));
        return;
    };
    let f = match fit {
        Ok(f) => f,
        Err(e) => {
            ui.label(egui::RichText::new(error_text(e)).color(lr::STATE_WARN()));
            return;
        }
    };
    let reference = cc::reference_srgb();
    let enc = |v: f64| (graineo_color::srgb_encode(v.clamp(0.0, 1.0) as f32) * 255.0).round() as u8;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(crate::tr("ΔE00 Ø")).color(lr::TEXT_DIM()));
        ui.label(egui::RichText::new(format!("{:.1} → {:.1}", f.mean_before(), f.mean_after())).color(lr::TEXT()).strong());
        ui.label(egui::RichText::new(crate::trf!("max {m}", m = format!("{:.1}", f.max_after()))).color(lr::TEXT_DIM()));
    });
    ui.add_space(4.0);
    let row_h = 15.0;
    let head = |ui: &mut egui::Ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(TABLE_W, row_h), egui::Sense::hover());
        let p = ui.painter();
        let font = egui::FontId::proportional(10.5);
        p.text(egui::pos2(r.left() + 40.0, r.center().y), egui::Align2::LEFT_CENTER, crate::tr("Feld"), font.clone(), lr::TEXT_DIM());
        p.text(egui::pos2(r.right() - 52.0, r.center().y), egui::Align2::RIGHT_CENTER, crate::tr("Vorher"), font.clone(), lr::TEXT_DIM());
        p.text(egui::pos2(r.right() - 2.0, r.center().y), egui::Align2::RIGHT_CENTER, crate::tr("Nachher"), font, lr::TEXT_DIM());
    };
    head(ui);
    for (i, name) in cc::NAMES.iter().enumerate() {
        let (r, _) = ui.allocate_exact_size(egui::vec2(TABLE_W, row_h), egui::Sense::hover());
        let p = ui.painter();
        let sw = |x: f32, rgb: [f64; 3]| {
            let c = egui::Color32::from_rgb(enc(rgb[0]), enc(rgb[1]), enc(rgb[2]));
            p.rect_filled(egui::Rect::from_min_size(egui::pos2(r.left() + x, r.top() + 2.0), egui::vec2(14.0, row_h - 4.0)), 0.0, c);
        };
        sw(0.0, reference[i]);
        let font = egui::FontId::proportional(10.5);
        p.text(egui::pos2(r.left() + 20.0, r.center().y), egui::Align2::LEFT_CENTER, format!("{}", i + 1), font.clone(), lr::TEXT_DIM());
        p.text(egui::pos2(r.left() + 40.0, r.center().y), egui::Align2::LEFT_CENTER, *name, font.clone(), lr::TEXT());
        let col = |d: f64| if d > 3.0 { lr::STATE_WARN() } else { lr::TEXT() };
        p.text(egui::pos2(r.right() - 52.0, r.center().y), egui::Align2::RIGHT_CENTER, format!("{:.1}", f.before[i]), font.clone(), col(f.before[i]));
        p.text(egui::pos2(r.right() - 2.0, r.center().y), egui::Align2::RIGHT_CENTER, format!("{:.1}", f.after[i]), font, col(f.after[i]));
    }
    ui.add_space(6.0);
    if f.grey_cast > 2.0 {
        crate::dialog::hint(ui, &crate::trf!("Die Graufelder haben einen Farbstich (Δab {c}). Weißabgleich mit der Pipette auf ein Graufeld setzen, dann erneut einmessen.", c = format!("{:.1}", f.grey_cast)));
    }
    if f.max_spread > 0.08 {
        crate::dialog::hint(ui, crate::tr("Einige Felder sind ungleichmäßig: liegt das Raster genau auf der Tafel?"));
    }
    if f.orientation != 0 {
        crate::dialog::hint(ui, crate::tr("Die Tafel liegt anders herum als das Raster; die Felder wurden passend zugeordnet."));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_index_inverts_the_orientation() {
        for o in 0..4 {
            let f = Fit { matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], before: [0.0; PATCHES], after: [0.0; PATCHES], orientation: o, grey_cast: 0.0, max_spread: 0.0 };
            let mut seen = [false; PATCHES];
            for i in 0..PATCHES {
                seen[map_index(&f, i)] = true;
            }
            assert!(seen.iter().all(|s| *s), "orientation {o}: a bijection");
        }
        let f = Fit { matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], before: [0.0; PATCHES], after: [0.0; PATCHES], orientation: 1, grey_cast: 0.0, max_spread: 0.0 };
        assert_eq!(map_index(&f, 0), PATCHES - 1, "turned: the first grid cell holds the last patch");
    }
}
