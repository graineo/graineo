//! Corrected places of a merged bracket (`bracket.rs`): one brush and the bracket on the light ruler, as for the focus
//! stacks (`merge_corrections.rs`). The bracket says where a place comes from: a range of frames is merged again there,
//! a single frame is painted in. While a place is chosen its crops from every frame stand over their marks; a click
//! takes it from that frame alone. The strokes and the recipe are held by `hdr_paint.rs`, the subject a place can be
//! limited to by `merge_within.rs`.

use eframe::egui;
use egui::{Color32, Rect};
use hdr::regions::Area;
use std::rc::Rc;

use crate::bracket::{Bracket, Shot};
use crate::hdr_paint::{self, Next};
use crate::merge_area::Look;
use crate::merge_corrections::Photo;
use crate::merge_within::Of;
use crate::{lr, App};

/// A range of marks of the light ruler.
type Range = (usize, usize);

#[derive(Default)]
pub(crate) struct State {
    /// the bracket set by hand for the next strokes that merge again
    range: Option<Range>,
    /// the bracket while its handle is held
    held: Option<Range>,
}

/// Largest crop over a mark, and the smallest that still shows something.
const CROP: egui::Vec2 = egui::vec2(120.0, 84.0);
const CROP_MIN: f32 = 24.0;

fn shot(b: &Bracket, source: usize) -> Option<&Shot> {
    b.shots.iter().find(|s| s.source == Some(source))
}

/// "−2 EV", or "−2 EV – +2 EV" for several frames (places in the list of the picture).
pub(crate) fn names(b: &Bracket, frames: &[usize]) -> String {
    let mut shots: Vec<(f64, String)> = frames.iter().map(|i| shot(b, *i).map_or_else(|| (0.0, (i + 1).to_string()), |s| (s.ev.unwrap_or(0.0), s.title()))).collect();
    shots.sort_by(|a, b| a.0.total_cmp(&b.0));
    match shots.as_slice() {
        [] => String::new(),
        [one] => one.1.clone(),
        [first, .., last] => format!("{} – {}", first.1, last.1),
    }
}

/// The frames of the picture between two marks; the marks stand for `files`.
fn frames_of(b: &Bracket, files: &[i64], (from, to): Range) -> Vec<usize> {
    let of = |f: &i64| b.shots.iter().find(|s| s.file == *f && s.used).and_then(|s| s.source);
    files.get(from..=to).unwrap_or_default().iter().filter_map(of).collect()
}

/// The marks around `frames`.
fn range_of(b: &Bracket, files: &[i64], frames: &[usize]) -> Option<Range> {
    let at: Vec<usize> = (0..files.len()).filter(|i| b.shots.iter().any(|s| s.file == files[*i] && s.source.is_some_and(|k| frames.contains(&k)))).collect();
    Some((*at.first()?, *at.last()?))
}

fn limit_of(b: &Bracket, areas: &[Area], selected: Option<usize>) -> Of {
    Of { file: b.info.file, area: [0.0, 0.0, 1.0, 1.0], chosen: selected.and_then(|i| areas.get(i)).map(|a| a.within.clone()), known: areas.iter().filter_map(|a| a.within.clone()).collect() }
}

/// Width of the first of two buttons side by side in `w`: the greater part, as the first name is the longer one, but
/// no name is cut as long as both have room.
fn first_width(w: f32, first: f32, second: f32) -> f32 {
    (w * 0.62).max(first).min((w - second).max(w * 0.5)).floor()
}

impl App {
    /// A tool on or off (its button, its key); `again`: the one that merges the place again.
    pub(crate) fn bracket_place_tool(&mut self, again: bool) {
        let Some(b) = self.bracket().filter(|b| !b.open() && !b.locked()) else { return };
        let ctx = self.egui_ctx.clone();
        let t = hdr_paint::brush(&ctx);
        self.merge_area.bracket.place = State::default();
        if t.on && t.again == again {
            hdr_paint::put_brush_down(&ctx);
            return;
        }
        self.merge_area.look = Look::Result;
        // the chosen place goes on only with its own kind
        let areas = hdr_paint::held(&ctx, &b.info).1.regions;
        let selected = t.selected.filter(|i| areas.get(*i).is_some_and(|a| (a.frames().len() > 1) == again));
        hdr_paint::set_brush(&ctx, hdr_paint::Brush { on: true, again, erase: t.erase && selected.is_some(), selected, ..t });
    }

    /// Another frame was chosen. While painting the result stays, and a single frame is taken for the next stroke;
    /// `false`: the brush is not up.
    pub(crate) fn bracket_place_frame(&mut self) -> bool {
        let t = hdr_paint::brush(&self.egui_ctx);
        if t.on && !t.again {
            hdr_paint::set_brush(&self.egui_ctx, hdr_paint::Brush { selected: None, erase: false, ..t });
        }
        t.on
    }

    /// The bracket on the ruler whose marks stand for `files`: of the place chosen, else of the next stroke.
    pub(crate) fn bracket_place_range(&self, b: &Bracket, files: &[i64]) -> Option<Range> {
        let t = hdr_paint::brush(&self.egui_ctx);
        let last = files.len().checked_sub(1)?;
        if !t.on || b.open() || self.merge_area.look != Look::Result {
            return None;
        }
        let s = &self.merge_area.bracket;
        let area = t.selected.and_then(|i| hdr_paint::held(&self.egui_ctx, &b.info).1.regions.get(i).map(Area::frames));
        let range = match (s.place.held, area) {
            (Some(held), _) => held,
            (None, Some(frames)) => range_of(b, files, &frames)?,
            (None, None) if t.again => s.place.range.unwrap_or((0, last)),
            (None, None) => files.iter().position(|f| *f == s.at).map(|i| (i, i))?,
        };
        Some((range.0.min(last), range.1.min(last)))
    }

    /// A handle of the bracket was moved; `done`: let go.
    pub(crate) fn bracket_place_moved(&mut self, b: &Bracket, files: &[i64], range: Range, done: bool) {
        let place = &mut self.merge_area.bracket.place;
        place.held = (!done).then_some(range);
        let frames = frames_of(b, files, range);
        if !done || frames.is_empty() {
            return;
        }
        let ctx = self.egui_ctx.clone();
        let t = hdr_paint::brush(&ctx);
        hdr_paint::set_brush(&ctx, hdr_paint::Brush { again: frames.len() > 1, ..t });
        match t.selected {
            Some(i) => self.merge_area.bracket.clicks.area_frames = Some((i, frames)),
            None if frames.len() > 1 => place.range = Some(range),
            None => {
                place.range = None;
                if let Some(s) = shot(b, frames[0]) {
                    self.merge_area.bracket.at = s.file;
                }
            }
        }
    }

    /// Each frame: what the next stroke is made with, and what became of the search for the subject.
    pub(crate) fn bracket_place_step(&mut self, photo: &Photo, b: &Bracket, files: &[i64], range: Option<Range>) {
        if b.open() {
            return;
        }
        let ctx = photo.ui.ctx().clone();
        let t = hdr_paint::brush(&ctx);
        let selected = t.selected.filter(|_| t.on);
        let of = |ctx: &egui::Context| limit_of(b, &hdr_paint::held(ctx, &b.info).1.regions, selected);
        let limit = self.merge_within_step(&of(&ctx));
        self.bracket_place_limit(selected, limit);
        if self.merge_area.look == Look::Result {
            self.merge_within_photo(photo, &of(&ctx), t.on, |uv| uv);
        }
        let frames = range.map(|r| frames_of(b, files, r)).unwrap_or_default();
        hdr_paint::set_next(&ctx, Next { frames, within: self.merge_area.corrections.within.next(), cover: None });
    }

    fn bracket_place_limit(&mut self, selected: Option<usize>, limit: Option<Option<hdr::regions::Within>>) {
        if let Some((i, limit)) = selected.zip(limit) {
            self.merge_area.bracket.clicks.area_within = Some((i, limit));
        }
    }

    /// The crops of the chosen place from every frame, each over its mark (`xs`) and above `bottom`.
    pub(crate) fn bracket_place_crops(&mut self, photo: &Photo, b: &Rc<Bracket>, files: &[i64], xs: &[f32], bottom: f32) {
        let ctx = photo.ui.ctx().clone();
        // (not over a dialog: they lie above the photo and would cover the text of a question)
        if self.merge_area.look != Look::Result || b.open() || ctx.memory(|m| m.top_modal_layer().is_some()) {
            return;
        }
        let Some(i) = hdr_paint::selected(&ctx) else { return };
        let areas = hdr_paint::held(&ctx, &b.info).1.regions;
        let Some(area) = areas.get(i) else { return };
        let (Some(bounds), Some([pw, ph])) = (area.bounds(photo.full[0] / photo.full[1].max(1.0)), hdr_paint::frames_preview(&b.info)) else { return };
        let px = |v: f32, n: usize| ((v * n as f32) as usize).min(n.saturating_sub(1));
        let (x0, y0) = (px(bounds[0], pw), px(bounds[1], ph));
        let cut = [x0, y0, px(bounds[2], pw).saturating_sub(x0).max(1), px(bounds[3], ph).saturating_sub(y0).max(1)];
        let crops = hdr_paint::area_crops(&ctx, &b.info, cut);
        let gap = xs.windows(2).map(|x| x[1] - x[0]).fold(CROP.x + 8.0, f32::min) - 8.0;
        // (the pictures lie as on the sensor: turned like the photo they belong to)
        let at = |u: usize, v: usize| photo.on_screen([u as f32 / pw as f32, v as f32 / ph as f32]);
        let corners = turned(at(x0 + cut[2], y0) - at(x0, y0), at(x0, y0 + cut[3]) - at(x0, y0));
        let shape = if corners[0].x == corners[1].x { egui::vec2(cut[3] as f32, cut[2] as f32) } else { egui::vec2(cut[2] as f32, cut[3] as f32) };
        let size = shape * (gap / shape.x).min(CROP.y / shape.y);
        if gap < CROP_MIN || crops.is_empty() {
            return;
        }
        // (a narrow place keeps a frame of a size that can be hit)
        let tile = egui::vec2(size.x.max(CROP_MIN), size.y.max(CROP_MIN));
        let from = area.frames();
        let (mut cover, mut to) = (Rect::NOTHING, None);
        egui::Area::new(egui::Id::unique("bracket-crops")).order(egui::Order::Foreground).fixed_pos(photo.avail.min).constrain(false).show(&ctx, |ui| {
            for (file, x) in files.iter().zip(xs) {
                let Some(source) = b.shots.iter().find(|s| s.file == *file && s.used).and_then(|s| s.source) else { continue };
                let Some(tex) = crops.get(source) else { continue };
                let r = Rect::from_min_size(egui::pos2((x - tile.x / 2.0).round(), (bottom - 8.0 - tile.y).round()), tile);
                let resp = ui.interact(r, ui.id().with(("crop", source)), egui::Sense::click());
                let chosen = from.contains(&source);
                ui.painter().rect_filled(r.expand(3.0), 0.0, lr::gray(0x18));
                let place = Rect::from_center_size(r.center(), size);
                let mut mesh = egui::Mesh::with_texture(tex.id());
                for (pos, uv) in [place.left_top(), place.right_top(), place.right_bottom(), place.left_bottom()].into_iter().zip(corners) {
                    mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: Color32::WHITE });
                }
                mesh.add_triangle(0, 1, 2);
                mesh.add_triangle(0, 2, 3);
                ui.painter().add(egui::Shape::mesh(mesh));
                if chosen || resp.hovered() {
                    let line = if chosen { egui::Stroke::new(2.0, lr::BLUE()) } else { egui::Stroke::new(1.0, lr::TEXT_DIM()) };
                    ui.painter().rect_stroke(r.expand(1.0), 0.0, line, egui::StrokeKind::Outside);
                }
                lr::hover_tip(ui, &resp, &crate::trf!("Aus {a}", a = names(b, &[source])));
                if resp.clicked() && b.info.in_step {
                    to = Some(vec![source]);
                }
                cover = cover.union(r.expand(3.0));
            }
        });
        if let Some(frames) = to {
            let t = hdr_paint::brush(&ctx);
            hdr_paint::set_brush(&ctx, hdr_paint::Brush { again: false, ..t });
            self.merge_area.bracket.clicks.area_frames = Some((i, frames));
        }
        if cover.is_positive() {
            hdr_paint::cover(&ctx, cover);
        }
    }

    /// The two buttons of the brush and what a place is limited to.
    pub(crate) fn bracket_place_tools(&mut self, ui: &mut egui::Ui, b: &Bracket) {
        let ctx = ui.ctx().clone();
        let w = lr::visible_width(ui);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            // (small enough for "Neu zusammenfügen" in the narrowest panel)
            ui.spacing_mut().button_padding.x = 4.0;
            let needs = |name: &str| ui.painter().layout_no_wrap(name.into(), egui::TextStyle::Button.resolve(ui.style()), lr::TEXT()).size().x + 2.0 * ui.spacing().button_padding.x + 2.0;
            let first = first_width(w - 6.0, needs(crate::tr("Neu zusammenfügen")), needs(crate::tr("Malen")));
            for (again, name, tip, key, width) in [(true, crate::tr("Neu zusammenfügen"), "Stelle neu zusammenfügen", "ma_restack", first), (false, crate::tr("Malen"), "Aus einer Aufnahme malen", "ma_paint", w - 6.0 - first)] {
                let t = hdr_paint::brush(&ctx);
                let on = t.on && t.again == again;
                let name = egui::RichText::new(name).color(if on { lr::TEXT_STRONG() } else { lr::TEXT() });
                let r = ui.add_sized([width, 24.0], egui::Button::new(name).selected(on).truncate());
                lr::tip_key(ui, &r, tip, key);
                if r.clicked() {
                    self.bracket_place_tool(again);
                }
            }
        });
        ui.add_space(4.0);
        let selected = hdr_paint::selected(&ctx);
        let of = limit_of(b, &hdr_paint::held(&ctx, &b.info).1.regions, selected);
        let limit = self.merge_within_row(ui, &of);
        self.bracket_place_limit(selected, limit);
    }

    /// What the brush does, for the caption.
    pub(crate) fn bracket_place_caption(&self, b: &Bracket) -> Option<String> {
        if b.open() || self.merge_area.look != Look::Result {
            return None;
        }
        if self.merge_area.corrections.within.searching() {
            return Some(crate::tr(crate::analysis_progress::SUBJECT).to_string());
        }
        let t = hdr_paint::brush(&self.egui_ctx);
        // (for the place chosen its crops stand there)
        if t.selected.is_some() {
            return None;
        }
        let files: Vec<i64> = b.shots.iter().filter(|s| s.ev.is_some()).map(|s| s.file).collect();
        let frames = frames_of(b, &files, self.bracket_place_range(b, &files)?);
        (t.on && !frames.is_empty()).then(|| crate::trf!("Aus {a}", a = names(b, &frames)))
    }
}

/// Which corners of a picture stand top left, top right, bottom right and bottom left, when its rows run along `x` and
/// its columns along `y` on screen (to the nearest quarter turn, mirrored too).
fn turned(x: egui::Vec2, y: egui::Vec2) -> [egui::Pos2; 4] {
    let along = |v: f32, t: f32| if v >= 0.0 { t } else { 1.0 - t };
    [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].map(|[s, t]| if x.x.abs() >= x.y.abs() { egui::pos2(along(x.x, s), along(y.y, t)) } else { egui::pos2(along(x.y, t), along(y.x, s)) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In a narrow side panel both names stay whole and the pair keeps its width.
    #[test]
    fn two_buttons_share_a_narrow_row() {
        assert_eq!(first_width(187.0, 133.0, 51.0), 133.0);
        assert_eq!(first_width(260.0, 133.0, 51.0), 161.0);
        let first = first_width(150.0, 133.0, 51.0);
        assert!(first < 133.0 && 150.0 - first >= 51.0, "too narrow for both: the longer name is cut");
    }

    #[test]
    fn crops_turn_with_the_photo() {
        let (r, l, d, u) = (egui::vec2(5.0, 0.0), egui::vec2(-5.0, 0.0), egui::vec2(0.0, 5.0), egui::vec2(0.0, -5.0));
        let c = |x, y| turned(x, y).map(|p| [p.x as u8, p.y as u8]);
        assert_eq!(c(r, d), [[0, 0], [1, 0], [1, 1], [0, 1]]);
        assert_eq!(c(l, u), [[1, 1], [0, 1], [0, 0], [1, 0]]);
        assert_eq!(c(d, l), [[0, 1], [0, 0], [1, 0], [1, 1]], "a quarter turn clockwise: the lower left corner comes to the top");
        assert_eq!(c(u, r), [[1, 0], [1, 1], [0, 1], [0, 0]]);
    }

    fn bracket() -> Bracket {
        // (the frames of the picture stand in another order than the marks, and one shot is left out)
        let shot = |file: i64, ev: f64, source: Option<usize>| Shot { file, image: Some(file), name: file.to_string(), time: None, ev: Some(ev), used: source.is_some(), reference: ev == 0.0, source, lost: false };
        let shots = vec![shot(11, -2.0, Some(1)), shot(12, 0.0, Some(0)), shot(13, 1.0, None), shot(14, 2.0, Some(2))];
        Bracket { info: hdr_paint::Info::of_series("", &[]), shots, plan: None }
    }

    #[test]
    fn a_range_of_marks_names_the_frames_used_and_back() {
        let (b, files) = (bracket(), [11, 12, 13, 14]);
        assert_eq!(frames_of(&b, &files, (1, 3)), [0, 2], "the one left out takes no part");
        assert!(frames_of(&b, &files, (2, 2)).is_empty());
        assert_eq!(range_of(&b, &files, &[0, 2]), Some((1, 3)));
        assert_eq!(range_of(&b, &files, &[7]), None);
        assert_eq!((names(&b, &[2, 1]), names(&b, &[0])), ("−2 EV – +2 EV".to_string(), "0 EV".to_string()));
    }
}
