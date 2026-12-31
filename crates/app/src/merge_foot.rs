//! The foot of the right fach of the merge area, the same for stacks and brackets: how far the merge is, its cancel
//! button, "Verwerfen" and the one main button. It only draws and says what was clicked.

use eframe::egui;
use egui::Rect;

use crate::hdr_paint::Info;
use crate::lr;

pub(crate) struct Foot {
    /// not merged yet; with the reason why it cannot be
    open: bool,
    refused: Option<String>,
    /// can its computation be held?
    holdable: bool,
    discardable: bool,
    locked: bool,
    line: String,
    shown: String,
    running: Option<i64>,
    behind: bool,
    progress: f32,
    has_job: bool,
}

/// What was clicked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Clicked {
    pub cancel: Option<i64>,
    pub again: bool,
    pub edit: bool,
    pub start: bool,
    pub discard: bool,
}

impl Foot {
    pub fn of(info: &Info, open: bool, refused: Option<String>, holdable: bool, discardable: bool) -> Foot {
        let locked = !info.missing.is_empty();
        let (line, running) = if open { (String::new(), None) } else { crate::hdr_paint::status_line(info) };
        let behind = (info.stale || info.failed.is_some()) && running.is_none();
        // (what the viewer loads when zooming says nothing about the merge)
        let line = if open {
            refused.clone().unwrap_or_else(|| crate::tr("Nicht zusammengefügt").to_string())
        } else if running.is_none() && !behind && !info.pending && !info.busy && !locked {
            crate::tr("Aktuell").to_string()
        } else {
            line
        };
        // cancelled: the button beside it says what to do, the whole sentence is in the tooltip
        let cancelled = behind && (info.stale || info.pending) && info.stored_key.as_ref().is_none_or(|k| crate::hdr_ui::failed_reason(info.file, k).is_none());
        let shown = match info.job {
            _ if cancelled => crate::tr("Nicht aktuell").to_string(),
            // (what the whole sentence says is in the tooltip)
            Some((rawdev::merged::Phase::Full, _, overall)) if running.is_some() && !info.pending && !crate::merge_jobs::held(info.file) => crate::trf!("Volle Auflösung {p} %", p = (overall * 100.0).floor() as u32),
            _ => line.clone(),
        };
        Foot { open, refused, holdable, discardable, locked, line, shown, running, behind, progress: info.job.map_or(0.0, |j| j.2), has_job: info.job.is_some() }
    }

    pub fn show(&self, ui: &mut egui::Ui, did: &mut Clicked) {
        // always there, so nothing moves when a merge starts or ends
        let (track, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 3.0), egui::Sense::hover());
        ui.painter().rect_filled(track, 0.0, lr::gray(0x2a));
        if self.running.is_some() {
            ui.painter().rect_filled(Rect::from_min_size(track.min, egui::vec2(track.width() * self.progress.clamp(0.0, 1.0), 3.0)), 0.0, lr::TEXT());
        }
        ui.add_space(4.0);
        let (row, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
        let font = egui::FontId::proportional(lr::SMALL_SIZE);
        // a merge that computes can be held; one that waits for its turn only be cancelled
        let holdable = self.running.filter(|_| self.has_job && self.holdable);
        let room = row.width() - if holdable.is_some() { 54.0 } else if self.running.is_some() || self.behind { 30.0 } else { 0.0 };
        let short = lr::middle_ellipsis_font(ui.painter(), &self.shown, &font, room);
        if short != self.line {
            lr::hover_tip(ui, &resp, &self.line);
        }
        ui.painter().text(row.left_center(), egui::Align2::LEFT_CENTER, short, font, if self.behind { lr::STATE_WARN() } else { lr::TEXT_DIM() });
        let button = Rect::from_min_size(egui::pos2(row.right() - 24.0, row.top()), egui::vec2(24.0, 24.0));
        // Each button has an id of its own: numbered in order, the buttons change ids when "Abbrechen" goes away, and a
        // click on it as the merge ended would fall on "Entwickeln".
        let id = ui.scope_id().with("merge-foot");
        let mut at_right = |icon, tip: &str| {
            let r = ui.scope_builder(egui::UiBuilder::new().max_rect(button).id(id.with(tip)), |ui| lr::ghost_icon_button(ui, icon, 24.0, 14.0, false, true)).inner;
            lr::hover_tip(ui, &r, crate::tr(tip));
            r.clicked()
        };
        if self.running.is_some() {
            did.cancel = self.running.filter(|_| at_right(lr::Icon::X, "Abbrechen"));
            if let Some(file) = holdable {
                crate::merge_build::hold_button(ui, button.translate(egui::vec2(-24.0, 0.0)), file);
            }
        } else if self.behind && !self.locked {
            did.again = at_right(lr::Icon::RotCw, "Neu berechnen");
        }
        ui.add_space(4.0);
        // (in one row: the button in place of the two keeps the height; a narrow panel has them one above the other)
        let font = egui::TextStyle::Button.resolve(ui.style());
        let wide = |text: &str| ui.painter().layout_no_wrap(crate::tr(text).to_string(), font.clone(), lr::TEXT()).size().x;
        let main = if self.open { "Zusammenfügen" } else { "Entwickeln" };
        let beside = wide("Verwerfen") + 20.0 + 6.0 + wide(main) + 24.0 <= ui.available_width();
        if self.discardable && !beside {
            did.discard = lr::secondary_button_full(ui, None, "Verwerfen").clicked();
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if self.discardable && beside {
                did.discard = ui.scope_builder(egui::UiBuilder::new().id(id.with("Verwerfen")), |ui| lr::secondary_button(ui, None, "Verwerfen").clicked()).inner;
            }
            ui.scope_builder(egui::UiBuilder::new().id(id.with(main)), |ui| {
                let w = ui.available_width();
                if self.open {
                    let can = self.refused.is_none();
                    let b = ui.add_enabled_ui(can, |ui| lr::main_button_min(ui, main, can, w)).inner;
                    if let Some(why) = &self.refused {
                        lr::hover_tip(ui, &b, why);
                    }
                    did.start = b.clicked();
                } else {
                    let b = lr::main_button_min(ui, main, true, w);
                    lr::hover_tip(ui, &b, crate::tr("Fertiges Bild entwickeln"));
                    did.edit = b.clicked();
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Abbrechen" pressed, and the merge ends before the button is let go: nothing else takes the click.
    #[test]
    fn a_cancel_that_comes_too_late_is_no_click_on_edit() {
        let ctx = egui::Context::default();
        let foot = |running: Option<i64>| Foot {
            open: false,
            refused: None,
            holdable: false,
            discardable: false,
            locked: false,
            line: String::new(),
            shown: String::new(),
            running,
            behind: false,
            progress: 0.5,
            has_job: running.is_some(),
        };
        let mut t = 0.0;
        let mut frame = |running, events| {
            t += 0.05;
            let input = egui::RawInput { events, time: Some(t), screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200.0, 200.0))), ..Default::default() };
            let mut did = Clicked::default();
            let _ = ctx.run_ui(input, |ui| foot(running).show(ui, &mut did));
            did
        };
        // (the button at the right end of the status row)
        let at = |x: f32| egui::pos2(x, 26.0);
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        // where it is: a whole click cancels
        let mut hit = None;
        for x in [180.0, 185.0, 190.0] {
            frame(Some(7), vec![egui::Event::PointerMoved(at(x))]);
            frame(Some(7), vec![button(at(x), true)]);
            if frame(Some(7), vec![button(at(x), false)]).cancel == Some(7) {
                hit = Some(at(x));
            }
        }
        let p = hit.expect("the cancel button");
        frame(Some(7), vec![egui::Event::PointerMoved(p)]);
        frame(Some(7), vec![button(p, true)]);
        assert_eq!(frame(None, vec![button(p, false)]), Clicked::default());
        // pressed and let go within one frame, the merge over in the same one (how fast clicks and tests come)
        frame(Some(7), vec![]);
        assert_eq!(frame(None, vec![button(p, true), button(p, false)]), Clicked::default());
        assert_eq!(frame(None, vec![]), Clicked::default());
    }
}
