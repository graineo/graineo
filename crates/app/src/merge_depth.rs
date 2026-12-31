//! The view "Tiefe" of the merge area: the depth of a focus stack as a picture that covers the photo, each surface in
//! one steady colour, dark where nothing is sharp. The engine makes the map for looking at from the stored one
//! (`rawdev::focus_merged::calm_depth`), once per result and in the background; what names the frame of a place or cuts
//! the sheets of the room reads the stored one (`focus_panel::with_depth`).

use eframe::egui;
use egui::Color32;
use sysdirs::clock::Instant;

use crate::focus_panel;

/// Opacity of the depth and of the dark places: the photo is felt underneath, its structure does not speckle the depth.
const DEPTH: f32 = 0.92;
const DARK: f32 = 0.86;

#[derive(Default)]
pub(crate) struct DepthView {
    /// the result it was asked for
    key: String,
    asked: Option<Instant>,
    picture: Option<egui::TextureHandle>,
}

/// The colour of a place: its depth, and how much of it is shown.
fn colour(at: f32, shown: f32) -> Color32 {
    let shown = shown.clamp(0.0, 1.0);
    let [r, g, b] = focus_panel::ramp(at).map(|v| (v as f32 * shown).round() as u8);
    Color32::from_rgba_unmultiplied(r, g, b, ((DARK + (DEPTH - DARK) * shown) * 255.0).round() as u8)
}

impl DepthView {
    /// Once per frame while the view is on: the picture of the result `key`, asked for as soon as its map is stored.
    pub fn step(&mut self, ctx: &egui::Context, worker: &engine::jobs::Worker<crate::photo_display::Received>, key: &str) -> Option<egui::TextureId> {
        if self.key != key {
            *self = DepthView { key: key.to_string(), ..Default::default() };
        }
        if self.asked.is_none() && focus_panel::has_depth(key) {
            self.asked = Some(Instant::now());
            worker.send(engine::jobs::Job::StackDepth { key: key.to_string() });
            ctx.request_repaint();
        }
        self.picture.as_ref().map(|t| t.id())
    }

    /// Is the picture on its way?
    pub fn waits(&self, key: &str) -> bool {
        self.key == key && self.picture.is_none()
    }

    /// Answer of `Job::StackDepth`.
    pub fn arrived(&mut self, ctx: &egui::Context, key: &str, map: Option<(Vec<[f32; 3]>, usize, usize)>) {
        if self.key != key {
            return;
        }
        // (without one the stored map is shown as it is: better speckled than none)
        let map = map.or_else(|| focus_panel::with_depth(key, |px, w, h| (px.to_vec(), w, h)));
        let Some((px, w, h)) = map else { return };
        let image = egui::ColorImage { size: [w, h], source_size: egui::vec2(w as f32, h as f32), pixels: px.iter().map(|p| colour(p[0], p[1])).collect() };
        self.picture = Some(ctx.load_texture("stack-depth", image, egui::TextureOptions::LINEAR));
        if crate::merge_area::tracing() {
            eprintln!("merge-area: depth to look at after {:.0} ms", self.asked.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0));
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_without_sharpness_is_dark_and_the_others_have_the_colour_of_their_frame() {
        for at in [0.0, 0.5, 1.0] {
            let [r, g, b, a] = colour(at, 0.0).to_array();
            assert_eq!([r, g, b], [0; 3]);
            assert!(a > 200);
            let [r, g, b, _] = colour(at, 1.0).to_srgba_unmultiplied();
            assert!([r, g, b].iter().zip(focus_panel::ramp(at)).all(|(a, b)| a.abs_diff(b) <= 2));
        }
    }
}
