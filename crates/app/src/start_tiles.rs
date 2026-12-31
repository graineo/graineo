//! The tiles of the empty library ("Importieren", "Aus Lightroom", …): one row when they fit side by side, otherwise
//! evenly in two rows, so a narrow window cuts none off.

use eframe::egui;

use crate::lr;

const GAP: f32 = 12.0;
const HEIGHT: f32 = 76.0;

/// Symbol, title, tooltip, key of its shortcut, what a click gives.
pub type Tile = (lr::Icon, &'static str, &'static str, &'static str, i32);

/// Tiles per row for `n` tiles of width `w`: all when they fit, otherwise half of them, at the narrowest one.
fn columns(n: usize, w: f32, room: f32) -> usize {
    let fit = ((room + GAP) / (w + GAP)).floor().max(1.0) as usize;
    if fit >= n { n.max(1) } else { fit.min(n.div_ceil(2)) }
}

/// Draws the tiles centred; the value of the one clicked.
pub fn show(ui: &mut egui::Ui, tiles: &[Tile]) -> Option<i32> {
    // all tiles as wide as the widest title needs (long titles in other languages)
    let widest = tiles.iter().map(|t| ui.painter().layout_no_wrap(t.1.to_string(), lr::semibold(12.5), lr::TEXT()).size().x).fold(0.0, f32::max);
    let room = lr::visible_width(ui);
    let w = (widest + 20.0).max(120.0);
    let columns = columns(tiles.len(), w, room);
    let mut clicked = None;
    for (row, part) in tiles.chunks(columns).enumerate() {
        if row > 0 {
            ui.add_space(GAP);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            let n = part.len() as f32;
            ui.add_space(((room - n * w - (n - 1.0) * GAP) / 2.0).max(0.0));
            for (i, tile) in part.iter().enumerate() {
                if draw(ui, tile, row * columns + i, w) {
                    clicked = Some(tile.4);
                }
            }
        });
    }
    clicked
}

fn draw(ui: &mut egui::Ui, (icon, title, tip, key, _): &Tile, index: usize, w: f32) -> bool {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(w, HEIGHT), egui::Sense::click());
    let p = ui.painter();
    // test aid (screenshots): GRAINEO_TILE_HOVER=<n> shows tile n as hovered
    let forced = engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var("GRAINEO_TILE_HOVER").ok().and_then(|v| v.parse::<usize>().ok()) == Some(index);
    let hot = r.hovered() || forced;
    // the symbol in the app's blue marks the tile as clickable, on hover a blue frame and a lighter ground
    p.rect_filled(rect, lr::RADIUS_TILE, if hot { lr::gray(0x2a) } else { lr::GROUP_FILL() });
    p.rect_stroke(rect, lr::RADIUS_TILE, egui::Stroke::new(1.0, if hot { lr::BLUE() } else { lr::FIELD_STROKE() }), egui::StrokeKind::Inside);
    let icon_rect = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.top() + 28.0), egui::vec2(22.0, 22.0));
    lr::paint_icon(p, icon_rect, *icon, lr::BLUE_TEXT());
    let g = p.layout_no_wrap(title.to_string(), lr::semibold(12.5), lr::TEXT());
    p.galley(egui::pos2(rect.center().x - g.size().x / 2.0, rect.top() + 48.0), g, lr::TEXT());
    lr::tip_key(ui, &r, tip, key);
    r.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The room beside the open left panel in a window 900 wide (510) held three of the four tiles.
    #[test]
    fn no_tile_runs_out_of_a_narrow_window() {
        let tiles: Vec<Tile> = (0..4).map(|i| (lr::Icon::FolderOpen, "Aus Capture One", "", "", i)).collect();
        for (room, rows) in [(900.0, 1), (510.0, 2), (300.0, 2), (140.0, 4)] {
            let ctx = egui::Context::default();
            lr::apply_theme(&ctx);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(room, 700.0));
            let raw = || egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            let mut draw = |ui: &mut egui::Ui| {
                show(ui, &tiles);
            };
            let _ = crate::ui_test::run(&ctx, raw(), &mut draw);
            let out = crate::ui_test::run(&ctx, raw(), &mut draw);
            let mut tops: Vec<i32> = Vec::new();
            for s in &out.shapes {
                if let egui::Shape::Rect(r) = &s.shape {
                    if (r.rect.height() - HEIGHT).abs() < 0.1 {
                        assert!(r.rect.left() >= -0.1 && r.rect.right() <= room + 0.1, "{room}: {:?}", r.rect);
                        tops.push(r.rect.top().round() as i32);
                    }
                }
            }
            tops.dedup();
            assert_eq!(tops.len(), rows, "{room}");
        }
    }
}
