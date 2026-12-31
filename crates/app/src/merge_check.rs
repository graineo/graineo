//! The part "Prüfen" of the merge area (`merge_area.rs`): the places of a stack the merge itself is not sure of
//! (`focus::doubts`), one after the other at 100 %. "Passt" marks a place as looked at, "Neu stapeln" corrects it with
//! the bracket the merge names (`merge_corrections.rs`): all of it where those frames have all of it in focus, else the
//! brush is taken up with the bracket set, to paint where it helps (the edge of what covers the rest, a thing that
//! moved before a deep ground).

use eframe::egui;
use egui::Rect;
use focus::doubts::{Doubt, Why};

use crate::merge_area::{Look, Stack};
use crate::merge_corrections::{Lay, Photo};
use crate::{detail_plan, focus_panel, lr, App};

const ROW_H: f32 = 48.0;
const PICTURE: egui::Vec2 = egui::vec2(60.0, 40.0);

/// How the photo lay in the viewer last: the small pictures of the list show the same photo by it.
struct Seen {
    frame: crate::Frame,
    size: egui::Vec2,
    full: [f32; 2],
}

#[derive(Default)]
pub(crate) struct State {
    /// the place at hand (its centre)
    chosen: Option<[f32; 2]>,
    /// to be shown at 100 % as soon as the photo is drawn
    go: bool,
    seen: Option<Seen>,
}

fn name(why: Why) -> &'static str {
    match why {
        Why::Moved => crate::tr("Bewegung"),
        Why::Covered => crate::tr("Überlagert"),
    }
}

/// Is `p` in the place `d`?
fn holds(d: &Doubt, p: [f32; 2], lay: Lay) -> bool {
    let [w, h] = lay.size();
    ((p[0] - d.at[0]) * w).hypot((p[1] - d.at[1]) * h) <= d.radius * lay.short()
}

fn passed(s: &Stack, d: &Doubt, lay: Lay) -> bool {
    s.settings.checked.iter().any(|p| holds(d, *p, lay))
}

/// A correction in effect covers part of the place.
fn corrected(s: &Stack, d: &Doubt, lay: Lay) -> bool {
    const EDGE: f32 = 256.0;
    let [w, h] = lay.size().map(|v| (v * EDGE / lay.size()[0].max(lay.size()[1])).round().max(1.0) as usize);
    let r = d.radius * w.min(h) as f32;
    let (x, y) = (d.at[0] * w as f32, d.at[1] * h as f32);
    let (x0, y0) = ((x - r).max(0.0) as usize, (y - r).max(0.0) as usize);
    let at = raw::Region { x: x0, y: y0, w: ((x + r) as usize + 1).min(w).saturating_sub(x0), h: ((y + r) as usize + 1).min(h).saturating_sub(y0) };
    at.w > 0 && at.h > 0 && s.settings.corrections.iter().filter(|c| !c.off).any(|c| c.weights(w, h, at).is_ok_and(|v| v.iter().filter(|k| **k >= 0.5).count() * 20 >= v.len()))
}

/// The next place not done after `from` (round the list; `None`: all are done).
fn next(done: &[bool], from: Option<usize>) -> Option<usize> {
    let n = done.len();
    let first = from.map_or(0, |i| i + 1);
    (0..n).map(|k| (first + k) % n).find(|i| !done[*i])
}

impl App {
    /// The places with whether they are done.
    fn merge_places(&self, s: &Stack) -> Vec<(Doubt, bool)> {
        let Some(lay) = Lay::of(&s.report) else { return Vec::new() };
        s.report.doubts.iter().map(|d| (*d, passed(s, d, lay) || corrected(s, d, lay))).collect()
    }

    fn merge_check_go(&mut self, at: Option<[f32; 2]>) {
        let m = &mut self.merge_area;
        (m.check.chosen, m.check.go) = (at, at.is_some());
        m.look = Look::Result;
        m.corrections.put_down();
    }

    /// `i` is done: to the next one that is not, else back to the whole photo.
    fn merge_check_next(&mut self, places: &[(Doubt, bool)], i: usize) {
        let done: Vec<bool> = places.iter().enumerate().map(|(k, p)| p.1 || k == i).collect();
        let to = next(&done, Some(i));
        self.merge_check_go(to.map(|k| places[k].0.at));
        if to.is_none() {
            self.zoom = 1.0;
            self.pan = egui::Vec2::ZERO;
            self.view_moved(detail_plan::ZoomWay::Key, self.now());
        }
    }

    /// The part of the right fach.
    pub(crate) fn merge_check_part(&mut self, ui: &mut egui::Ui, s: &Stack) {
        let places = self.merge_places(s);
        if places.is_empty() {
            focus_panel::small(ui, crate::tr("Keine").to_string());
            return;
        }
        let chosen = self.merge_area.check.chosen.and_then(|at| places.iter().position(|p| p.0.at == at));
        for (i, (d, done)) in places.iter().enumerate() {
            if self.merge_check_row(ui, i, d, *done, chosen == Some(i), s) {
                self.merge_check_go(Some(d.at));
            }
        }
        ui.add_space(6.0);
        let w = lr::visible_width(ui);
        let mut did = None;
        ui.add_enabled_ui(chosen.is_some() && !s.locked(), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for (k, text) in [crate::tr("Passt"), crate::tr("Neu stapeln")].into_iter().enumerate() {
                    if ui.add(egui::Button::new(egui::RichText::new(text).color(lr::TEXT())).min_size(egui::vec2(((w - 6.0) / 2.0).floor(), 24.0))).clicked() {
                        did = Some(k);
                    }
                }
            });
        });
        let (Some(i), Some(k)) = (chosen, did) else { return };
        let (d, done) = places[i];
        if k == 0 {
            if !done {
                let mut settings = s.settings.clone();
                settings.checked.push(d.at);
                self.merge_area_change(settings);
            }
            self.merge_check_next(&places, i);
        } else if d.whole {
            self.merge_restack_place(s, d.at, d.radius, (d.frames[0], d.frames[1]));
            self.merge_check_next(&places, i);
        } else {
            self.merge_restack_with((d.frames[0], d.frames[1]));
        }
    }

    fn merge_check_row(&self, ui: &mut egui::Ui, i: usize, d: &Doubt, done: bool, chosen: bool, s: &Stack) -> bool {
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(lr::visible_width(ui), ROW_H), egui::Sense::click());
        let p = ui.painter();
        if chosen || resp.hovered() {
            p.rect_filled(rect, 0.0, if chosen { lr::gray(0x2e) } else { lr::gray(0x22) });
        }
        if chosen {
            p.rect_filled(Rect::from_min_size(rect.min, egui::vec2(2.0, rect.height())), 0.0, lr::BLUE());
        }
        let picture = Rect::from_min_size(egui::pos2(rect.left() + 8.0, rect.center().y - PICTURE.y / 2.0), PICTURE);
        p.rect_filled(picture, 0.0, lr::gray(0x0c));
        self.merge_check_picture(p, picture, d, s);
        let color = if done { lr::TEXT_DIM() } else { lr::TEXT() };
        let text = format!("{} · {}", i + 1, name(d.why));
        let font = egui::FontId::proportional(lr::UI_SIZE);
        let x = picture.right() + 10.0;
        let text = lr::middle_ellipsis_font(p, &text, &font, rect.right() - 30.0 - x);
        p.text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, text, font, color);
        if done {
            lr::paint_icon(p, Rect::from_center_size(egui::pos2(rect.right() - 14.0, rect.center().y), egui::vec2(14.0, 14.0)), lr::Icon::Check, lr::TEXT_DIM());
        }
        resp.clicked()
    }

    /// The place out of the photo in the viewer, as it lies there.
    fn merge_check_picture(&self, p: &egui::Painter, to: Rect, d: &Doubt, s: &Stack) {
        let (Some(lay), Some(seen)) = (Lay::of(&s.report), &self.merge_area.check.seen) else { return };
        let Some(tex) = self.current.as_ref().and_then(|c| c.texture.as_ref()) else { return };
        let at = lay.to_area(d.at);
        let at = [at[0] * seen.full[0], at[1] * seen.full[1]];
        let on = |x: f32, y: f32| {
            let u = seen.frame.from_src([x, y]);
            egui::vec2(u[0], u[1]) * seen.size
        };
        // the place and a little around it fill the height
        let r = 1.2 * d.radius * lay.short() * seen.full[0] / lay.shown();
        let now = (on(at[0] + r, at[1]) - on(at[0] - r, at[1])).length().max(1e-3);
        let f = to.height() / now;
        let rect = Rect::from_min_size(to.center() - on(at[0], at[1]) * f, seen.size * f);
        crate::paint_src_quad(&p.with_clip_rect(p.clip_rect().intersect(to)), photo_minify::averaged(tex.id()), [0.0, 0.0, seen.full[0], seen.full[1]], &seen.frame, rect, egui::Color32::WHITE);
    }

    /// Over the photo: go to the place chosen, and a ring around it.
    pub(crate) fn merge_check_photo(&mut self, p: &Photo, s: &Stack) {
        self.merge_area.check.seen = Some(Seen { frame: *p.frame, size: p.rect.size(), full: p.full });
        let Some(lay) = Lay::of(&s.report) else { return };
        let Some(d) = self.merge_area.check.chosen.and_then(|at| s.report.doubts.iter().find(|d| d.at == at)).copied() else { return };
        let at = lay.to_area(d.at);
        if std::mem::take(&mut self.merge_area.check.go) {
            let u = p.frame.from_src([at[0] * p.full[0], at[1] * p.full[1]]);
            self.navigation.zoom.cancel();
            self.zoom = self.one_to_one.max(1.0);
            self.pan = egui::vec2((0.5 - u[0]) * self.fit_size.x, (0.5 - u[1]) * self.fit_size.y) * self.zoom;
            self.view_moved(detail_plan::ZoomWay::Key, self.now());
            p.ui.ctx().request_repaint();
        } else if self.merge_area.look == Look::Result && !self.merge_area.corrections.painting() {
            let r = d.radius * lay.short() / lay.shown();
            let here = p.on_screen(at);
            let ring = (p.on_screen([at[0] + r, at[1]]) - here).length();
            let painter = p.painter.with_clip_rect(p.rect.intersect(p.avail));
            painter.circle_stroke(here, ring, egui::Stroke::new(3.0, egui::Color32::from_black_alpha(90)));
            painter.circle_stroke(here, ring, egui::Stroke::new(1.0, egui::Color32::from_white_alpha(170)));
        }
    }

    pub(crate) fn merge_check_trace(&self, s: &Stack) -> String {
        let places = self.merge_places(s);
        let at = self.merge_area.check.chosen.and_then(|at| places.iter().position(|p| p.0.at == at)).map(|i| i + 1);
        format!("check={}/{} place={at:?}", places.iter().filter(|p| p.1).count(), places.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_goes_round_to_the_next_place_left() {
        assert_eq!(next(&[true, false, false], Some(1)), Some(2));
        assert_eq!(next(&[false, true, true], Some(2)), Some(0));
        assert_eq!(next(&[true, true], Some(0)), None);
        assert_eq!(next(&[], None), None);
    }
}
