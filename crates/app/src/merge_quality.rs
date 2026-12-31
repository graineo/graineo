//! "Qualität": what a stack is like as a series, in four short values (`focus::Series`), and the places of the ruler they
//! speak of. Good values stay quiet; one that is not names itself in orange, and its tooltip says what helps the next
//! time. The rows ([`Row`]) know nothing of focus: exposures of a bracket can be told in the same card.

use eframe::egui;
use focus::{Join, Series};

use crate::menu::i18n::DeComma as _;
use crate::merge_area::Stack;
use crate::{focus_panel, lr};

const ROW_H: f32 = 20.0;

/// One value.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row {
    pub name: &'static str,
    pub value: String,
    /// `None`: not known yet
    pub fine: Option<bool>,
    pub tip: String,
}

/// Two neighbours of the ruler with something wrong between them; `missing`: a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Between {
    pub before: usize,
    pub after: usize,
    pub missing: bool,
}

pub(crate) fn between(s: &Series) -> Vec<Between> {
    s.pairs.iter().filter(|p| matches!(p.join, Join::Thin | Join::Gap)).map(|p| Between { before: p.before, after: p.after, missing: p.join == Join::Gap }).collect()
}

/// The highest value of a list with its frame.
fn most(v: &[f32]) -> Option<(usize, f32)> {
    v.iter().copied().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
}

fn next_time(found: String, advice: &str) -> String {
    format!("{found}\n{}", crate::tr(advice))
}

/// Overlap, movement, calm, light.
pub(crate) fn rows(s: &Series, n: usize) -> [Row; 4] {
    let known = !s.pairs.is_empty();
    let row = |name: &'static str, fine: bool, value: String, tip: String| {
        if !known {
            return Row { name, value: "–".into(), fine: None, tip: String::new() };
        }
        Row { name, value: if fine { crate::tr("gut").to_string() } else { value }, fine: Some(fine), tip }
    };
    let number = |v: f32| format!("{v:.1}").de_comma();
    let bad = between(s);
    let gaps = bad.iter().filter(|b| b.missing).count();
    let pair = |b: &Between| format!("{}–{}", b.before + 1, b.after + 1);
    let overlap = match (gaps, &bad[..]) {
        (1, _) => crate::trf!("Lücke {a}", a = pair(bad.iter().find(|b| b.missing).unwrap_or(&bad[0]))),
        (g, _) if g > 1 => crate::trf!("{n} Lücken", n = g),
        (_, [one]) => crate::trf!("dünn {a}", a = pair(one)),
        (_, more) => crate::trf!("{n} dünne Stellen", n = more.len()),
    };
    let left = s.weakest().map_or(100.0, |p| p.overlap * 100.0).round();
    let share = (s.movement * 100.0).round();
    let (shaky, by) = most(&s.wobble).unwrap_or((0, 0.0));
    let steps: Vec<f32> = s.light.windows(2).map(|p| p[1] - p[0]).collect();
    let (after, ev) = most(&steps).unwrap_or((0, 0.0));
    let overlap_tip = crate::trf!("Zwischen zwei Aufnahmen bleiben mindestens {p} % der Schärfe", p = left);
    let movement_tip = crate::trf!("Bewegung in {p} % des Bildes", p = share);
    let border = (s.border * 100.0).round();
    let (calm, calm_tip) = match s.shaken {
        Some(i) => (crate::trf!("Aufnahme {n}", n = i + 1), crate::trf!("Aufnahme {n} ist verwackelt", n = i + 1)),
        None if !s.fine.calm => (crate::trf!("Rand {p} %", p = border), crate::trf!("Durch das Wandern der Kamera fallen {p} % des Bildes am Rand weg", p = border)),
        None => {
            let off = crate::trf!("Aufnahme {n} liegt {px} Pixel neben dem Weg der anderen", n = (shaky + 1).min(n), px = by.round());
            (String::new(), if by >= 1.0 { format!("{off}\n{}", crate::tr("Beim Ausrichten ausgeglichen")) } else { off })
        }
    };
    let light_tip = crate::trf!("Zwischen Aufnahme {a} und {b} ändert sich die Helligkeit um {ev} EV", a = after + 1, b = after + 2, ev = number(ev.abs()));
    let f = &s.fine;
    let tip = |fine: bool, found: String, advice: &str| if fine { found } else { next_time(found, advice) };
    [
        row("Überlappung", f.overlap, overlap, tip(f.overlap, overlap_tip, "Nächstes Mal: kleinere Fokusschritte oder weiter abblenden")),
        row("Bewegung", f.movement, format!("{share} %"), tip(f.movement, movement_tip, "Nächstes Mal: Motiv vor Wind schützen, Aufnahmen schneller hintereinander")),
        row("Ruhe", f.calm, calm, tip(f.calm, calm_tip, "Nächstes Mal: festes Stativ und Fernauslöser oder Selbstauslöser")),
        row("Licht", f.light, format!("{} EV", number(ev.abs())), tip(f.light, light_tip, "Nächstes Mal: gleichmäßiges Licht, Belichtung von Hand einstellen")),
    ]
}

/// The card, always of the same height. A click on the overlap shows the gaps in the picture where there are any
/// (returned: switched on or off).
pub(crate) fn card(ui: &mut egui::Ui, s: &Stack) -> Option<bool> {
    let gaps = s.report.warnings.iter().any(|w| matches!(w, focus::Warning::Gap { .. }));
    let mut switched = None;
    crate::merge_area_panels::heading(ui, "Qualität", "");
    ui.add_space(4.0);
    ui.spacing_mut().item_spacing.y = 0.0;
    for (k, r) in rows(&s.report.series, s.n()).into_iter().enumerate() {
        let on = (k == 0 && gaps).then(focus_panel::gaps_shown);
        if line(ui, &r, on, crate::tr("Klick zeigt die Lücken im Bild")) {
            switched = on.map(|on| !on);
        }
    }
    switched
}

/// One line of the card. `on`: a click shows its places in the picture, and whether they are shown now; `click` says so
/// in the tooltip (translated). Returns: clicked.
pub(crate) fn line(ui: &mut egui::Ui, r: &Row, on: Option<bool>, click: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), if on.is_some() { egui::Sense::click() } else { egui::Sense::hover() });
    if on == Some(true) || on.is_some() && resp.hovered() {
        ui.painter().rect_filled(rect.expand2(egui::vec2(4.0, 0.0)), lr::RADIUS_INNER, lr::gray(if on == Some(true) { 0x34 } else { 0x26 }));
    }
    let font = egui::FontId::proportional(lr::UI_SIZE);
    let p = ui.painter();
    p.text(rect.left_center(), egui::Align2::LEFT_CENTER, crate::tr(r.name), font.clone(), lr::TEXT_DIM());
    let mark = egui::Rect::from_center_size(rect.right_center() - egui::vec2(6.0, 0.0), egui::vec2(12.0, 12.0));
    match r.fine {
        Some(true) => lr::paint_icon(p, mark, lr::Icon::Check, lr::TEXT_DIM()),
        Some(false) => drop(p.circle_filled(mark.center(), 3.0, lr::STATE_WARN())),
        None => {}
    }
    p.text(rect.right_center() - egui::vec2(18.0, 0.0), egui::Align2::RIGHT_CENTER, &r.value, font, if r.fine == Some(false) { lr::STATE_WARN() } else { lr::TEXT_DIM() });
    if !r.tip.is_empty() {
        let tip = if on.is_some() { format!("{}\n{click}", r.tip) } else { r.tip.clone() };
        lr::hover_tip(ui, &resp, &tip);
    }
    on.is_some() && resp.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use focus::{Fine, Pair};

    fn series(joins: &[Join]) -> Series {
        let pairs = joins.iter().enumerate().map(|(i, join)| Pair { before: i, after: i + 1, overlap: if *join == Join::Enough { 0.95 } else { 0.7 }, join: *join }).collect();
        Series { pairs, wobble: vec![0.4; joins.len() + 1], light: vec![0.0; joins.len() + 1], ..Default::default() }
    }

    #[test]
    fn a_clean_series_has_nothing_to_say() {
        let s = series(&[Join::Enough; 5]);
        assert!(between(&s).is_empty());
        assert!(rows(&s, 6).iter().all(|r| r.fine == Some(true) && !r.tip.contains('\n')));
        assert!(rows(&Series::default(), 6).iter().all(|r| r.fine.is_none() && r.value == "–"));
    }

    #[test]
    fn every_flaw_names_its_place_and_what_helps() {
        let mut s = series(&[Join::Enough, Join::Gap, Join::Thin, Join::Unknown]);
        assert_eq!(between(&s), [Between { before: 1, after: 2, missing: true }, Between { before: 2, after: 3, missing: false }]);
        (s.movement, s.border, s.light[4]) = (0.06, 0.08, -0.4);
        s.fine = Fine { overlap: false, movement: false, calm: false, light: false };
        let r = rows(&s, 5);
        assert!(r.iter().all(|r| r.fine == Some(false) && r.tip.lines().count() == 2));
        assert!(r[0].value.contains("2–3") && r[1].value == "6 %" && r[2].value.contains("8 %") && r[3].value.contains("EV"), "{r:?}");
        assert!(r[2].tip.contains('8') && r[3].tip.contains('5'), "{r:?}");
        s.shaken = Some(2);
        assert!(rows(&s, 5)[2].value.contains('3') && rows(&s, 5)[2].tip.lines().count() == 2);
        // taken back by the alignment: said, not blamed
        (s.shaken, s.fine.calm, s.wobble[3]) = (None, true, 16.0);
        let r = &rows(&s, 5)[2];
        assert!(r.fine == Some(true) && r.tip.contains("16") && r.tip.lines().count() == 2, "{r:?}");
    }
}
