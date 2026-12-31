//! Frames of a focus stack that had better stay out (`focus::Reason`): shaken, wrongly exposed, or with nothing sharp of
//! their own. The merge only names them; here they get their words and the one click that leaves out all of them, a step
//! like any other for ⌘Z. "Alle zusammenfügen" does it by itself when told to (`focus::Settings::skip_unfit`).

use eframe::egui;
use focus::{Reason, Unfit};
use std::collections::BTreeSet;

use crate::menu::i18n::DeComma as _;
use crate::merge_area::Stack;
use crate::{lr, App};

/// `settings.json`: "Alle zusammenfügen" leaves them out by itself.
const KEY: &str = "mergeSkipUnfit";

/// What is wrong with it.
pub(crate) fn text(why: &Reason) -> String {
    match why {
        Reason::Empty => crate::tr("Nirgends am schärfsten").to_string(),
        Reason::Shaken { .. } => crate::tr("Verwackelt").to_string(),
        Reason::Exposure { ev } => {
            let by = format!("{:.1}", ev.abs()).de_comma();
            if *ev > 0.0 { crate::trf!("{ev} EV zu hell", ev = by) } else { crate::trf!("{ev} EV zu dunkel", ev = by) }
        }
    }
}

/// Is it worth a mark? A frame at the end that has nothing sharp is no flaw of the series, and out by itself; brought
/// back it is one.
fn marked(u: &Unfit, out: &BTreeSet<usize>) -> bool {
    u.why != Reason::Empty || !out.contains(&u.frame)
}

/// The frames to leave out besides `out`, as long as enough of `n` stay.
fn proposed(unfit: &[Unfit], out: &BTreeSet<usize>, n: usize) -> Vec<Unfit> {
    let v: Vec<Unfit> = unfit.iter().filter(|u| u.frame < n && !out.contains(&u.frame)).copied().collect();
    if n - out.len().min(n) >= v.len() + focus::MIN_FRAMES { v } else { Vec::new() }
}

impl Stack {
    /// What is wrong with frame `i`, when it is worth a mark.
    pub(crate) fn unfit(&self, i: usize) -> Option<&Unfit> {
        self.report.unfit.iter().find(|u| u.frame == i && marked(u, self.left_out()))
    }
}

/// The heading of the frames with the proposal in it: "● 2 weglassen", left of the count. (In the row of the heading:
/// nothing moves when it comes or goes.) Returns the settings without them when it was clicked.
pub(crate) fn heading(ui: &mut egui::Ui, title: &str, count: &str, s: &Stack) -> Option<focus::Settings> {
    crate::merge_area_panels::heading(ui, title, count);
    let row = egui::Rect::from_min_size(egui::pos2(ui.min_rect().left(), ui.cursor().top() - ui.spacing().item_spacing.y - 18.0), egui::vec2(ui.available_width(), 18.0));
    let v = if s.locked() || s.open || s.info.pending { Vec::new() } else { proposed(&s.report.unfit, s.left_out(), s.n()) };
    if v.is_empty() {
        return None;
    }
    let (font, count_font) = (egui::FontId::proportional(lr::SMALL_SIZE), egui::FontId::proportional(lr::UI_SIZE));
    let wide = |t: &str, f: &egui::FontId| ui.painter().layout_no_wrap(t.to_string(), f.clone(), lr::TEXT()).size().x;
    let title_w = lr::caps(ui.painter(), crate::tr(title), lr::semibold(lr::UI_SIZE), lr::TEXT_STRONG()).size().x;
    let room = row.width() - title_w - wide(count, &count_font) - 24.0;
    // (a narrow panel: the number alone, the tooltip says the rest)
    let long = crate::trf!("{n} weglassen", n = v.len());
    let label = if wide(&long, &font) + 24.0 <= room { long } else { v.len().to_string() };
    let size = egui::vec2(wide(&label, &font) + 24.0, 20.0);
    let at = egui::Rect::from_min_size(egui::pos2(row.right() - wide(count, &count_font) - 8.0 - size.x, row.center().y - size.y / 2.0), size);
    let r = ui.interact(at, ui.id().with("leave-out-unfit"), egui::Sense::click());
    ui.painter().rect_filled(at, lr::RADIUS_INNER, if r.hovered() { lr::gray(0x3a) } else { lr::gray(0x2a) });
    ui.painter().circle_filled(at.left_center() + egui::vec2(9.0, 0.0), 3.0, lr::STATE_WARN());
    ui.painter().text(at.left_center() + egui::vec2(17.0, 0.0), egui::Align2::LEFT_CENTER, label, font, if r.hovered() { lr::TEXT_STRONG() } else { lr::TEXT() });
    let mut tip = crate::tr("Ungeeignete Aufnahmen weglassen").to_string();
    for u in v.iter().take(8) {
        tip = format!("{tip}\n{} · {}", crate::trf!("Aufnahme {n}", n = u.frame + 1), text(&u.why));
    }
    if v.len() > 8 {
        tip.push_str("\n…");
    }
    lr::hover_tip(ui, &r, &tip);
    r.clicked().then(|| {
        let out: BTreeSet<usize> = s.left_out().iter().copied().chain(v.iter().map(|u| u.frame)).collect();
        focus::Settings { left_out: Some(out.into_iter().collect()), skip_unfit: false, ..s.settings.clone() }
    })
}

/// Does "Alle zusammenfügen" leave them out?
pub(crate) fn skipped_by_itself() -> bool {
    crate::ui_memory::value(KEY).as_bool().unwrap_or(false)
}

impl App {
    /// The switch over "Alle zusammenfügen".
    pub(crate) fn merge_unfit_switch(&mut self, ui: &mut egui::Ui) {
        let on = *self.merge_area.skip_unfit.get_or_insert_with(skipped_by_itself);
        let mut now = on;
        let r = lr::switch_label(ui, &mut now, "Ungeeignete weglassen");
        lr::hover_tip(ui, &r, crate::tr("Verwackelte, falsch belichtete und leere Aufnahmen"));
        if now != on {
            self.merge_area.skip_unfit = Some(now);
            crate::ui_memory::save(KEY, now.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_in_use_is_proposed_and_enough_stay() {
        let u = |frame, why| Unfit { frame, why };
        let v = [u(0, Reason::Empty), u(3, Reason::Shaken { loss: 0.5 }), u(5, Reason::Exposure { ev: -2.0 })];
        let frames = |v: Vec<Unfit>| v.iter().map(|u| u.frame).collect::<Vec<_>>();
        assert_eq!(frames(proposed(&v, &[0].into(), 9)), [3, 5]);
        assert_eq!(frames(proposed(&v, &[0, 3, 5].into(), 9)), [] as [usize; 0]);
        assert_eq!(frames(proposed(&v, &[1, 2].into(), 6)), [] as [usize; 0], "too few would stay");
        // an empty end is out by itself and no flaw
        assert!(!marked(&v[0], &[0].into()) && marked(&v[0], &BTreeSet::new()) && marked(&v[1], &[3].into()));
    }
}
