//! Tool "Wide-angle correction" in crop mode (geometry): eases the stretching of objects near the edges of
//! ultra-wide shots. The mapping itself is [`develop::wide_angle`]; this module finds the field of view of the photo
//! (35 mm equivalent focal length from the file) and draws the settings.

use std::path::PathBuf;

use develop::wide_angle::{Direction, WideAngle};

use crate::lr;

/// Hint of the strength slider (also picks its help card).
pub const STRENGTH_HINT: &str = "Weitwinkel: Randdehnung ausgleichen (0 = unverändert)";
/// Hint of the per-side sliders (also picks their help card).
pub const SIDE_HINT: &str = "Rand: zusätzlich zum Rand hin stauchen, Mitte bleibt";

/// State of the tool (not saved).
#[derive(Default)]
pub struct WideUi {
    /// Settings when crop mode was opened (Cancel restores them)
    pub saved: Option<WideAngle>,
    /// 35 mm equivalent focal length read from the file, per path
    focal: Option<(PathBuf, Option<f32>)>,
    /// Text of the focal length field while typing
    entry: Option<String>,
}

// The 35 mm focal length of a Sigma file is computed in the engine (`rawdev::foveon_focal`).
#[cfg(test)]
use rawdev::foveon_focal::{sigma_crop, sigma_focal35};

impl WideUi {
    /// Field of view of the loaded photo as a 35 mm equivalent focal length (read with the photo, see
    /// [`engine::docs::Loaded::focal35`]; the UI thread reads no file).
    pub fn focal_of(&mut self, loaded: &engine::docs::Loaded) -> Option<f32> {
        if self.focal.as_ref().is_none_or(|(p, _)| *p != loaded.path) {
            self.focal = Some((loaded.path.clone(), loaded.focal35));
            self.entry = None;
        }
        loaded.focal35
    }
}

/// What the panel changed.
pub struct Change {
    pub wide: WideAngle,
    /// fit the crop again (geometry changed)
    pub refit: bool,
}

/// Settings of the tool. `exif`: focal length from the file; `size`: upright image (for the field of view shown).
/// `whole`: crop after a change ("largest rectangle" or "whole", shared with the Lines tool).
pub fn panel(ui: &mut egui::Ui, st: &mut WideUi, w: &WideAngle, exif: Option<f32>, size: (f32, f32), whole: &mut bool) -> Option<Change> {
    let mut n = w.clone();
    let mut refit = false;
    // the field of view: stored one first (it may have been typed), else the one from the file
    let focal = Some(w.focal35).filter(|f| *f > 0.0).or(exif);
    let mut moved = false;
    // the correction itself: switch, field of view, direction, strength and the crop after it
    if lr::subheading(ui, crate::tr("Korrektur")) {
        (n.amount, n.direction) = (0.0, Direction::default());
        refit = true;
    }
    let mut on = n.on;
    let r = lr::switch_label(ui, &mut on, "Weitwinkel-Ausgleich");
    lr::hover_tip(ui, &r, crate::tr("Ausgleich ein- oder ausschalten; die Werte bleiben"));
    if r.clicked() {
        n.on = on;
        if n.on && n.focal35 <= 0.0 {
            n.focal35 = focal.unwrap_or(0.0);
        }
        refit = true;
    }
    // focal length (35 mm equivalent): from the file, or typed when the file has none
    ui.horizontal(|ui| {
        crate::crop_panel_ui::row_label(ui, crate::tr("Brennweite"));
        let shown = focal.map_or(String::new(), |f| format!("{f:.0}"));
        let text = st.entry.get_or_insert_with(|| shown.clone());
        let resp = lr::edit_field(ui, egui::TextEdit::singleline(text).desired_width(44.0).hint_text("–"));
        lr::hover_tip(ui, &resp, crate::tr("Brennweite in mm, auf Kleinbild umgerechnet (aus der Datei)"));
        ui.label(egui::RichText::new(crate::tr("mm KB")).small().color(lr::TEXT_DIM()));
        if let Some(f) = focal {
            let fov = develop::wide_angle::horizontal_fov(f, size.0, size.1);
            ui.label(egui::RichText::new(format!("· {fov:.0}°")).small().color(lr::TEXT_DIM()));
        }
        if resp.lost_focus() || (resp.changed() && !resp.has_focus()) {
            match text.trim().replace(',', ".").parse::<f32>() {
                Ok(v) if (2.0..=2000.0).contains(&v) => {
                    if (v - n.focal35).abs() > 1e-3 {
                        n.focal35 = v;
                        refit = true;
                    }
                }
                _ => st.entry = None,
            }
        }
    });
    let known = focal.is_some();
    if !known {
        // explain the lock (no slider without a field of view)
        ui.label(egui::RichText::new(crate::tr("Bildwinkel unbekannt: Brennweite (KB) eingeben")).small().color(lr::TEXT_DIM()));
    }
    ui.add_enabled_ui(known, |ui| {
        let opts = [(Direction::Horizontal, "Waagerecht"), (Direction::Vertical, "Senkrecht"), (Direction::Both, "Beides")];
        moved |= crate::crop_panel_ui::labeled_menu(ui, "Richtung", "wide-direction", &mut n.direction, &opts);
        let mut amount = n.amount as f64 * 100.0;
        if lr::slider_hint(ui, "Stärke", &mut amount, 0.0..=100.0, 0.0, 1.0, STRENGTH_HINT) {
            n.amount = (amount / 100.0) as f32;
            moved = true;
        }
        let opts = [(false, "Größtes Rechteck"), (true, "Ganz")];
        if lr::labeled_segmented(ui, "Zuschnitt", whole, &opts, lr::SegRow { fill: true, ..lr::SegRow::DEFAULT }) {
            refit = true;
        }
        // per side: compress further towards that edge
        if lr::subheading(ui, crate::tr("Ränder")) {
            (n.left, n.right, n.top, n.bottom) = (0.0, 0.0, 0.0, 0.0);
            moved = true;
        }
        for (label, v) in [("Links", &mut n.left), ("Rechts", &mut n.right), ("Oben", &mut n.top), ("Unten", &mut n.bottom)] {
            let mut x = *v as f64 * 100.0;
            if lr::slider_hint(ui, label, &mut x, 0.0..=100.0, 0.0, 1.0, SIDE_HINT) {
                *v = (x / 100.0) as f32;
                moved = true;
            }
        }
    });
    if moved {
        // moving a value switches the correction on and fixes the field of view it was made with
        n.on = true;
        if n.focal35 <= 0.0 {
            n.focal35 = focal.unwrap_or(0.0);
        }
        refit = true;
    }
    (refit || n != *w).then_some(Change { wide: n, refit })
}

/// Test hook `GRAINEO_WIDE_ANGLE="amount,direction(h|v|b),left,right,top,bottom[,focal35]"` (values 0 … 1; without a focal
/// length the one from the file).
pub fn from_test_env(v: &str, exif: Option<f32>) -> WideAngle {
    let t: Vec<&str> = v.split(',').map(str::trim).collect();
    let num = |i: usize| t.get(i).and_then(|x| x.parse::<f32>().ok()).unwrap_or(0.0);
    let direction = match t.get(1).copied() {
        Some("v") => Direction::Vertical,
        Some("b") => Direction::Both,
        _ => Direction::Horizontal,
    };
    let focal35 = t.get(6).and_then(|x| x.parse::<f32>().ok()).or(exif).unwrap_or(0.0);
    WideAngle { on: true, amount: num(0), direction, left: num(2), right: num(3), top: num(4), bottom: num(5), focal35 }
}

#[cfg(test)]
mod tests {
    /// Audit 1.7 (B): Sigma cameras without `FLEQ35MM` (sd Quattro, sd Quattro H) get a crop factor.
    #[test]
    fn sigma_crop_factors() {
        assert_eq!(super::sigma_crop("SIGMA sd Quattro H"), 1.35);
        assert_eq!(super::sigma_crop("SIGMA sd Quattro"), 1.5);
        assert_eq!(super::sigma_crop("SIGMA SD1 Merrill"), 1.5);
        // a real file when given (`GRAINEO_TEST_FOVEON_LENS`, an sd Quattro): a field of view from the EXIF focal length
        if let Some(p) = std::env::var_os("GRAINEO_TEST_FOVEON_LENS") {
            let f = x3f::X3fFile::open(std::path::Path::new(&p)).ok().and_then(|x| x.properties().ok()).and_then(|props| super::sigma_focal35(&props, std::path::Path::new(&p)));
            assert!(f.is_some_and(|f| f > 10.0), "{f:?}");
        }
    }
    use super::*;

    /// Masks and retouching live in sensor coordinates: with the correction on they map through the crop and back to
    /// the same spot, so they move with the image.
    #[test]
    fn masks_follow_the_correction() {
        let mut s = develop::Settings::default();
        s.wide_angle = WideAngle { on: true, amount: 0.8, direction: Direction::Both, right: 0.7, bottom: 0.4, focal35: 12.0, ..Default::default() };
        develop::geometry::fit_crop(&mut s, 7952, 5304, 0, false);
        let f = crate::Frame::from_settings(&s, 7952, 5304, 0);
        assert!(f.wide.is_some());
        for p in [[400.0, 300.0], [7800.0, 5200.0], [3976.0, 2652.0], [6000.0, 900.0]] {
            let u = f.from_src(p);
            let b = f.to_src(u);
            assert!((b[0] - p[0]).abs() < 0.05 && (b[1] - p[1]).abs() < 0.05, "{p:?} → {u:?} → {b:?}");
        }
        // a point at the edge moves towards the centre in the view (it is compressed), the centre stays
        let c = f.from_src([3976.0, 2652.0]);
        let e = f.from_src([7900.0, 2652.0]);
        let e0 = crate::Frame::from_settings(&develop::Settings { wide_angle: WideAngle::default(), ..s.clone() }, 7952, 5304, 0).from_src([7900.0, 2652.0]);
        assert!((c[0] - 0.5).abs() < 0.01 && e[0] < e0[0], "{c:?} {e:?} {e0:?}");
    }
}
