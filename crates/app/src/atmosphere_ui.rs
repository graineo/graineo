//! The section "Atmosphäre" of the Edit tray (1.11 prototype): fog that grows with the distance ([`develop::atmosphere`]).
//! Amount, density, start, colour and the switch "Tiefe" (off: a veil of equal density). The distance comes from the
//! depth estimate of the module "Tiefe" (or a depth map stored in the photo), computed once per photo in the
//! background ([`crate::depth_ui::disparity_raster`]) and stored as a raster in the library; the section names it in
//! the settings. A missing module is asked for like in the masks ([`crate::module_ask`]).
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use develop::atmosphere::Atmosphere;
use develop::Settings;
use egui::Color32;

use crate::lr;

const MODULE_OWNER: &str = "atmosphere";

/// Colours of the fog: name (tooltip), albedo in linear Rec. 2020 (the stored form).
const COLORS: &[(&str, [f32; 3])] = &[
    ("Nebel", [0.82, 0.87, 0.92]),
    ("Kühl", [0.70, 0.82, 0.95]),
    ("Warm", [0.95, 0.85, 0.70]),
    ("Grau", [0.60, 0.62, 0.64]),
    ("Dunkel", [0.25, 0.26, 0.30]),
];

/// The colour as shown on the screen (sRGB encoded).
fn swatch(c: [f32; 3]) -> Color32 {
    let m = develop::fog::SRGB_FROM_REC2020;
    let v: [f32; 3] = std::array::from_fn(|r| graineo_color::srgb_encode((m[r][0] * c[0] + m[r][1] * c[1] + m[r][2] * c[2]).clamp(0.0, 1.0)));
    Color32::from_rgb((v[0] * 255.0).round() as u8, (v[1] * 255.0).round() as u8, (v[2] * 255.0).round() as u8)
}

struct Job {
    path: PathBuf,
    result: Option<Result<String, String>>,
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);
/// Photos whose computation was tried and failed in this session (no endless retry): path and message.
static FAILED: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());

fn running(path: &Path) -> bool {
    JOB.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|j| j.path == path && j.result.is_none())
}

fn failure(path: &Path) -> Option<String> {
    FAILED.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(p, _)| p == path).map(|(_, m)| m.clone())
}

/// Modules the depth needs for this photo (none when the photo may carry a depth map of its own).
fn lacking(path: &Path) -> Vec<&'static library::module::Definition> {
    crate::depth_ui::missing(crate::depth_ui::What::Depth, crate::depth_ui::STANDARD, path)
}

fn start(ctx: &egui::Context, path: &Path, settings: &Settings) {
    {
        let mut g = JOB.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|j| j.result.is_none()) {
            return;
        }
        *g = Some(Job { path: path.to_path_buf(), result: None });
    }
    FAILED.lock().unwrap_or_else(|e| e.into_inner()).retain(|(p, _)| p != path);
    let (path, settings, ctx) = (path.to_path_buf(), Settings { local: None, ..settings.clone() }, ctx.clone());
    let failed_path = path.clone();
    let work = move || {
        pools::platform::set_priority(pools::platform::Priority::UserInitiated);
        let r = crate::subject_ui::guarded("atmosphere depth", || crate::depth_ui::disparity_raster(&path, &settings).map(|(id, _)| id));
        if let Err(e) = &r {
            engine::log(&format!("atmosphere depth {}: {e}", path.display()));
        }
        if let Some(j) = JOB.lock().unwrap_or_else(|e| e.into_inner()).as_mut().filter(|j| j.path == path) {
            j.result = Some(r);
        }
        ctx.request_repaint();
    };
    crate::subject_ui::spawn_job("atmosphere-depth", work, |e| {
        if let Some(j) = JOB.lock().unwrap_or_else(|e| e.into_inner()).as_mut().filter(|j| j.path == failed_path) {
            j.result = Some(Err(e));
        }
    });
}

/// Take a finished computation of this photo into the settings; start one when the fog waits for the depth. Returns
/// whether the settings changed. Called every frame the section is drawn.
pub fn poll(ctx: &egui::Context, s: &mut Settings, path: &Path) -> bool {
    let finished = {
        let mut g = JOB.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|j| j.path == path && j.result.is_some()) { g.take() } else { None }
    };
    let mut changed = false;
    if let Some(Job { result: Some(r), .. }) = finished {
        match r {
            Ok(id) => {
                s.atmosphere.depth_map = id;
                changed = true;
            }
            Err(e) => FAILED.lock().unwrap_or_else(|e| e.into_inner()).push((path.to_path_buf(), e)),
        }
    }
    if s.atmosphere.waits_for_depth() && !running(path) && failure(path).is_none() {
        if lacking(path).is_empty() {
            start(ctx, path, s);
        } else {
            match crate::module_ask::show(ctx, MODULE_OWNER) {
                crate::module_ask::Event::Ready => start(ctx, path, s),
                crate::module_ask::Event::Cancelled | crate::module_ask::Event::None => {}
            }
        }
    }
    changed
}

/// Does the section differ from its default? (Section mark.)
pub fn changed(s: &Settings) -> bool {
    !s.atmosphere.is_default()
}

fn pct(ui: &mut egui::Ui, label: &str, v: &mut f32, default: f32, hint: &str) -> bool {
    let mut x = f64::from(*v) * 100.0;
    let c = lr::slider_hint(ui, label, &mut x, 0.0..=100.0, f64::from(default) * 100.0, 1.0, hint);
    if c {
        *v = (x / 100.0) as f32;
    }
    c
}

/// Sigma Classic (the chain's own output step) does not take the fog yet.
fn without_fog(path: &Path) -> bool {
    develop::quattro::is_classic_cached(path)
}

/// The body of the section: amount, density, start, colour, light glow, depth; the rare ones under "Mehr …".
pub fn body(ui: &mut egui::Ui, s: &mut Settings, path: &Path) {
    let d = Atmosphere::default();
    let classic = without_fog(path);
    let a = &mut s.atmosphere;
    // a disabled control reports no hover: the tip sits on a surface over the whole (locked) block
    let block = ui.scope(|ui| body_controls(ui, a, &d, classic)).response.rect;
    if classic {
        let r = ui.interact(block, ui.id().with("atmosphere-classic"), egui::Sense::hover());
        lr::hover_tip(ui, &r, "Wirkt bei Sigma Classic nicht");
    }
    status(ui, s, path);
}

/// The controls of [`body`]; locked on Sigma Classic.
fn body_controls(ui: &mut egui::Ui, a: &mut Atmosphere, d: &Atmosphere, classic: bool) {
    ui.add_enabled_ui(!classic, |ui| {
        pct(ui, "Menge", &mut a.amount, d.amount, "Konzentration des Nebels");
        ui.add_enabled_ui(a.amount > 0.0, |ui| {
            pct(ui, "Dichte", &mut a.density, d.density, "Wie dicht der Nebel ist");
            ui.add_enabled_ui(a.depth, |ui| {
                pct(ui, "Start", &mut a.start, d.start, "Ab welcher Entfernung der Nebel beginnt");
            });
            let items: Vec<(Color32, &str)> = COLORS.iter().map(|(n, c)| (swatch(*c), crate::tr(n))).collect();
            let selected = COLORS.iter().position(|(_, c)| *c == a.color);
            lr::field_label(ui, crate::tr("Farbe"));
            if let Some(i) = lr::color_chips(ui, "atmosphere-color", &items, selected) {
                a.color = COLORS[i].1;
            }
            pct(ui, "Lampen leuchten", &mut a.glow, d.glow, "Lampen des Fotos leuchten im Nebel");
            // off: a veil of equal density (needs no map); on again, a stored map acts at once
            lr::switch_label(ui, &mut a.depth, "Tiefe");
            if lr::more_toggle(ui, "atmosphere-more") {
                pct(ui, "Einsetzen", &mut a.onset, d.onset, "Wie weich der Nebel beginnt");
                pct(ui, "Variation", &mut a.variation, d.variation, "Wie stark die Dichte der Nebelbänke schwankt");
                pct(ui, "Bankgröße", &mut a.bank_size, d.bank_size, "Größe der Nebelbänke");
                pct(ui, "Bodennebel", &mut a.ground, d.ground, "Dichter weit unten im Bild und in der Ferne");
            }
        });
    });
}

/// One line under the controls while the depth is computed, missing its module, or failed.
fn status(ui: &mut egui::Ui, s: &Settings, path: &Path) {
    if !s.atmosphere.waits_for_depth() {
        return;
    }
    if running(path) {
        ui.label(egui::RichText::new(crate::tr("Tiefe wird berechnet …")).small().color(lr::TEXT_DIM()));
    } else if let Some(e) = failure(path) {
        ui.label(egui::RichText::new(e).small().color(lr::STATE_WARN()));
    } else {
        let lacking = lacking(path);
        if !lacking.is_empty() {
            let r = lr::secondary_button_full(ui, None, &crate::tr("Modul laden"));
            lr::hover_tip(ui, &r, &crate::module_ask::tip(&lacking));
            if r.clicked() {
                crate::module_ask::ask(MODULE_OWNER, "Atmosphäre", lacking);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_colours_are_distinct() {
        for (i, (_, a)) in COLORS.iter().enumerate() {
            assert!(COLORS.iter().skip(i + 1).all(|(_, b)| a != b));
        }
        assert!(COLORS.iter().all(|(_, c)| c.iter().all(|v| (0.0..=1.0).contains(v))));
        assert!(COLORS.iter().any(|(_, c)| *c == Atmosphere::default().color), "the default colour is one of the chips");
    }
}
