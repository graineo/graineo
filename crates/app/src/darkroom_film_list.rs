//! The film list of the darkroom's home fach in the three views of the look fach (`film_look::LookView`):
//! large tiles, small tiles (both with the real preview of the open photo) and the list with the schematic
//! cartridge symbol (`look_roll`), coloured by the film's colour scheme and shaped by its format
//! (cartridge, spool, sheet, reel). One drawing path for the film groups and for the single row of the current film.

use std::collections::HashMap;

use develop::film::StockInfo;
use eframe::egui::{self, TextureHandle};

use crate::film_look::{compact_columns, LookView};
use crate::{darkroom_shelf, look_roll, lr};

/// What the user did in one block of films this frame.
#[derive(Default)]
pub(crate) struct FilmHit {
    pub pick: Option<String>,
    pub hover: Option<String>,
    pub info: Option<String>,
    /// films whose preview is on screen (previews are only asked for in the tile views)
    pub visible: Vec<String>,
}

/// Inputs of [`show`] that are the same for all blocks of one frame.
pub(crate) struct Context<'a> {
    pub view: LookView,
    pub subs: &'a HashMap<String, String>,
    pub thumbs: &'a HashMap<String, TextureHandle>,
    pub current: Option<&'a str>,
}

/// Draws `films` in the chosen view.
pub(crate) fn show(ui: &mut egui::Ui, salt: &str, films: &[&StockInfo], cx: &Context) -> FilmHit {
    let mut hit = FilmHit::default();
    let selected = films.iter().position(|f| cx.current == Some(f.id.as_str()));
    let names: Vec<String> = films.iter().map(|f| crate::darkroom::short_name(&f.name)).collect();
    if !cx.view.previews() {
        let entries: Vec<look_roll::Entry> = films
            .iter()
            .zip(&names)
            .map(|(f, name)| look_roll::Entry { name, film: Some(&f.name), available: true, mono: f.monochrome, format: Some(darkroom_shelf::format_of(f)), info: true, tip: None, mode: look_roll::RowMode::Cassette, heading: None })
            .collect();
        let r = look_roll::list_ex(ui, &entries, selected);
        hit.pick = r.clicked.map(|i| films[i].id.clone());
        hit.info = r.info.map(|i| films[i].id.clone());
        hit.hover = r.hovered.filter(|i| selected != Some(*i)).map(|i| films[i].id.clone());
        return hit;
    }
    let tiles: Vec<lr::Tile> = films
        .iter()
        .zip(&names)
        .map(|(f, name)| lr::Tile { tex: cx.thumbs.get(&f.id).cloned(), name, sub: cx.subs.get(&f.id).map_or("", String::as_str), star: None, available: true })
        .collect();
    let columns = if cx.view == LookView::Small { compact_columns(ui.available_width()) } else if ui.available_width() < 280.0 { 2 } else { 3 };
    let grid_id = format!("dk-films-{salt}");
    let r = lr::tile_grid(ui, &grid_id, &tiles, selected, columns, false);
    for (i, rect) in &r.rects {
        hit.visible.push(films[*i].id.clone());
        // info button in the corner of the preview, shown on hover and on the current film
        let cell = r.cells.iter().find(|(c, _)| c == i).map_or(*rect, |(_, c)| *c);
        if selected == Some(*i) || ui.rect_contains_pointer(cell) {
            let c = egui::pos2(rect.right() - 11.0, rect.top() + 11.0);
            let ir = ui.interact(egui::Rect::from_center_size(c, egui::Vec2::splat(20.0)), ui.scope_id().with(("dk-tile-info", salt, *i)), egui::Sense::click());
            let p = ui.painter();
            p.circle_filled(c, 10.0, egui::Color32::from_black_alpha(150));
            let tint = if ir.hovered() { egui::Color32::WHITE } else { egui::Color32::from_gray(210) };
            lr::paint_icon(p, egui::Rect::from_center_size(c, egui::Vec2::splat(13.0)), lr::Icon::Info, tint);
            lr::hover_tip(ui, &ir, crate::tr("Filminfo"));
            if ir.clicked() { hit.info = Some(films[*i].id.clone()); }
        }
    }
    if cx.view == LookView::Small {
        for (i, cell) in &r.cells {
            let tip = ui.interact(*cell, ui.scope_id().with(("dk-small-tip", salt, *i)), egui::Sense::hover());
            lr::hover_tip(ui, &tip, &names[*i]);
        }
    }
    if hit.info.is_none() {
        hit.pick = r.clicked.map(|i| films[i].id.clone());
        hit.hover = r.hovered.filter(|i| selected != Some(*i)).map(|i| films[i].id.clone());
    }
    hit
}
