//! Rows of a history list (import runs, exports) and the quiet state line under a main button (design "Verlauf",
//! 15.12.2026): one run = one 24 pt row in a fixed grid, date · name · count (right-aligned) · one status mark [· ⏏].
//! Nothing wraps and nothing else is said in the row: the details are the tooltip. An opened row stands in a frame
//! ([`history_open`]); "n geändert · n offen ⋯" is one line ([`state_line`]).

use super::*;

/// Height of a history row.
pub const HISTORY_ROW_H: f32 = 24.0;
/// Width of the date column ("14:02", "gestern", "09.12.").
const DATE_W: f32 = 54.0;
/// Narrowest count column (three digits).
const COUNT_W: f32 = 28.0;
/// Column of the status mark and of the ⏏ button.
const MARK_W: f32 = 12.0;
const EJECT_W: f32 = 16.0;
const COLUMN_GAP: f32 = 6.0;
const PAD_LEFT: f32 = 6.0;
const PAD_RIGHT: f32 = 4.0;
/// Size of the status symbols.
const MARK_SIZE: f32 = 10.0;

/// The one status mark of a row. No mark = nothing to say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// everything is safe: a quiet green ✓
    Ok,
    /// something is missing (yellow !)
    Warn,
    /// failed (red !)
    Error,
}

/// A history row's content.
pub struct HistoryRow<'a> {
    /// date column, from [`short_when`]
    pub when: &'a str,
    /// source or template name; cut with "…" at the right
    pub name: &'a str,
    /// count, already formatted
    pub count: &'a str,
    pub mark: Option<Mark>,
    /// the ⏏ column: `None` = the row has none (exports), `Some(false)` = the column stays empty, `Some(true)` = ⏏
    pub eject: Option<bool>,
    /// tooltip of ⏏ (an error of the last eject; empty = "Karte auswerfen")
    pub eject_tip: &'a str,
    /// the selected row
    pub active: bool,
    /// the tooltip of the row: everything the row does not say
    pub tip: &'a str,
}

/// What a click on a history row did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HistoryClick {
    pub row: bool,
    pub eject: bool,
}

/// The ✓ of a row: [`STATE_OK`] at 85 % (quieter than the warnings; checked in `contrast_tests` as a secondary mark).
pub(super) fn mark_ok_color() -> Color32 {
    STATE_OK().gamma_multiply(0.85)
}

/// One history row over the available width; `id` keeps it apart from its siblings.
pub fn history_row(ui: &mut egui::Ui, row: &HistoryRow, id: impl std::hash::Hash + std::fmt::Debug) -> HistoryClick {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, HISTORY_ROW_H), egui::Sense::hover());
    let eject_w = row.eject.map_or(0.0, |_| EJECT_W + COLUMN_GAP);
    let main = egui::Rect::from_min_max(rect.min, egui::pos2(rect.right() - eject_w, rect.bottom()));
    let base = ui.scope_id().with(("history-row", id));
    let resp = ui.interact(main, base, egui::Sense::click());
    let font = egui::FontId::monospace(UI_SIZE);
    let painter = ui.painter();
    if row.active {
        painter.rect_filled(rect, RADIUS_INNER, ICON_BTN_ON());
        painter.rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(2.0, rect.height())), 0.0, TEXT_STRONG());
    } else if resp.hovered() {
        painter.rect_filled(rect, RADIUS_INNER, HOVER_FILL());
    }
    let strong = row.active || resp.hovered();
    let name_color = if strong { TEXT_STRONG() } else { TEXT() };
    let dim = if row.active { TEXT_STRONG() } else { TEXT_DIM() };
    let cy = rect.center().y;
    // from the right: [⏏] mark count; the date from the left; the name between
    let mut right = rect.right() - PAD_RIGHT - eject_w;
    let mark_rect = egui::Rect::from_center_size(egui::pos2(right - MARK_W / 2.0, cy), egui::vec2(MARK_W, MARK_W));
    if let Some(mark) = row.mark {
        let (icon, color) = match mark {
            Mark::Ok => (LineIcon::Check, mark_ok_color()),
            Mark::Warn => (LineIcon::Alert, STATE_WARN()),
            Mark::Error => (LineIcon::Alert, STATE_ERROR()),
        };
        line_icon(painter, egui::Rect::from_center_size(mark_rect.center(), egui::vec2(MARK_SIZE, MARK_SIZE)), icon, color);
    }
    right -= MARK_W + COLUMN_GAP;
    let count = painter.layout_no_wrap(row.count.to_string(), font.clone(), dim);
    let count_w = count.size().x.max(COUNT_W);
    painter.galley(egui::pos2(right - count.size().x, cy - count.size().y / 2.0), count, dim);
    right -= count_w + COLUMN_GAP;
    let date_full = painter.layout_no_wrap(row.when.to_string(), font.clone(), dim);
    let date_left = rect.left() + PAD_LEFT;
    let date_w = date_full.size().x.max(DATE_W).min((right - date_left - COLUMN_GAP - 30.0).max(0.0));
    let date = elided_line(painter, row.when, font.clone(), dim, date_w);
    let date_clip = egui::Rect::from_min_max(egui::pos2(date_left, rect.top()), egui::pos2(date_left + date_w, rect.bottom()));
    painter.with_clip_rect(date_clip.intersect(ui.clip_rect())).galley(egui::pos2(date_left, cy - date.size().y / 2.0), date, dim);
    let name_left = date_left + date_w + COLUMN_GAP;
    let name = elided_line(painter, row.name, font, name_color, (right - name_left).max(0.0));
    let name_clip = egui::Rect::from_min_max(egui::pos2(name_left.min(right), rect.top()), egui::pos2(right.max(name_left), rect.bottom()));
    painter.with_clip_rect(name_clip.intersect(ui.clip_rect())).galley(egui::pos2(name_left, cy - name.size().y / 2.0), name, name_color);
    hover_tip(ui, &resp, row.tip);
    let mut click = HistoryClick { row: resp.clicked(), eject: false };
    if row.eject == Some(true) {
        let er = egui::Rect::from_min_size(egui::pos2(rect.right() - PAD_RIGHT - EJECT_W, rect.top()), egui::vec2(EJECT_W, HISTORY_ROW_H));
        let e = ui.interact(er, base.with("eject"), egui::Sense::click());
        let color = if e.hovered() { TEXT_STRONG() } else { TEXT_DIM() };
        line_icon(ui.painter(), egui::Rect::from_center_size(er.center(), egui::vec2(MARK_SIZE + 2.0, MARK_SIZE + 2.0)), LineIcon::Eject, color);
        hover_tip(ui, &e, if row.eject_tip.is_empty() { crate::tr("Karte auswerfen") } else { row.eject_tip });
        click.eject = e.clicked();
    }
    click
}

/// A source row of the import tray: symbol · name · what it holds ("38 neu", right-aligned) [· ⏏], 24 pt high in the
/// same grid as the history. `eject`: the card has ⏏.
pub fn source_row(ui: &mut egui::Ui, icon: LineIcon, name: &str, count: &str, eject: bool, active: bool, tip: &str, id: impl std::hash::Hash + std::fmt::Debug) -> HistoryClick {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, HISTORY_ROW_H), egui::Sense::hover());
    let eject_w = if eject { EJECT_W + COLUMN_GAP } else { 0.0 };
    let main = egui::Rect::from_min_max(rect.min, egui::pos2(rect.right() - eject_w, rect.bottom()));
    let base = ui.scope_id().with(("source-row", id));
    let resp = ui.interact(main, base, egui::Sense::click());
    let font = egui::FontId::monospace(UI_SIZE);
    let painter = ui.painter();
    if active {
        painter.rect_filled(rect, RADIUS_INNER, ICON_BTN_ON());
        painter.rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(2.0, rect.height())), 0.0, TEXT_STRONG());
    } else if resp.hovered() {
        painter.rect_filled(rect, RADIUS_INNER, HOVER_FILL());
    }
    let strong = active || resp.hovered();
    let cy = rect.center().y;
    let (name_color, dim) = (if strong { TEXT_STRONG() } else { TEXT() }, if active { TEXT_STRONG() } else { TEXT_DIM() });
    line_icon(painter, egui::Rect::from_center_size(egui::pos2(rect.left() + PAD_LEFT + 7.0, cy), egui::vec2(13.0, 13.0)), icon, dim);
    let mut right = rect.right() - PAD_RIGHT - eject_w;
    let count_g = painter.layout_no_wrap(count.to_string(), font.clone(), dim);
    painter.galley(egui::pos2(right - count_g.size().x, cy - count_g.size().y / 2.0), count_g.clone(), dim);
    right -= count_g.size().x + COLUMN_GAP;
    let name_left = rect.left() + PAD_LEFT + 14.0 + COLUMN_GAP;
    let name = elided_line(painter, name, font, name_color, (right - name_left).max(10.0));
    painter.galley(egui::pos2(name_left, cy - name.size().y / 2.0), name, name_color);
    hover_tip(ui, &resp, tip);
    let mut click = HistoryClick { row: resp.clicked(), eject: false };
    if eject {
        let er = egui::Rect::from_min_size(egui::pos2(rect.right() - PAD_RIGHT - EJECT_W, rect.top()), egui::vec2(EJECT_W, HISTORY_ROW_H));
        let e = ui.interact(er, base.with("eject"), egui::Sense::click());
        let color = if e.hovered() { TEXT_STRONG() } else { TEXT_DIM() };
        line_icon(ui.painter(), egui::Rect::from_center_size(er.center(), egui::vec2(MARK_SIZE + 2.0, MARK_SIZE + 2.0)), LineIcon::Eject, color);
        hover_tip(ui, &e, crate::tr("Karte auswerfen"));
        click.eject = e.clicked();
    }
    click
}

/// An opened history row: a frame around the row (`row`) and what belongs to it (`body`, 8 pt in from the frame).
pub fn history_open<R>(ui: &mut egui::Ui, row: impl FnOnce(&mut egui::Ui), body: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let frame = egui::Frame::new().fill(CARD_FILL()).stroke(Stroke::new(1.0, CARD_FRAME())).corner_radius(5.0).inner_margin(egui::Margin { left: 0, right: 0, top: 0, bottom: 8 });
    frame
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            row(ui);
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(8, 0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    body(ui)
                })
                .inner
        })
        .inner
}

/// One part of a [`state_line`]: a count that can be clicked, its word, and the tooltip (the long form).
pub struct StatePart<'a> {
    pub count: &'a str,
    /// the word after the number ("geändert", "offen"), already translated
    pub word: &'a str,
    pub tip: &'a str,
    /// the part's photos are shown in the library now
    pub on: bool,
}

/// The quiet line under a main button: "1 geändert · 1 offen" (numbers in text colour with a dotted underline,
/// clickable) and "⋯" at the right edge, whose menu `menu` fills. Returns the index of the clicked part.
pub fn state_line(ui: &mut egui::Ui, parts: &[StatePart], menu: impl FnOnce(&mut egui::Ui)) -> Option<usize> {
    const H: f32 = 22.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), H), egui::Sense::hover());
    let font = egui::FontId::monospace(SMALL_SIZE);
    let faint = gray(0x74);
    let mut clicked = None;
    let mut x = rect.left() + 4.0;
    let cy = rect.center().y;
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            let sep = ui.painter().layout_no_wrap("·".into(), font.clone(), faint);
            let w = sep.size().x;
            ui.painter().galley(egui::pos2(x + 6.0, cy - sep.size().y / 2.0), sep, faint);
            x += w + 12.0;
        }
        let (num_color, word_color) = if p.on { (TEXT_STRONG(), TEXT()) } else { (TEXT(), TEXT_DIM()) };
        let num = ui.painter().layout_no_wrap(p.count.to_string(), font.clone(), num_color);
        let word = ui.painter().layout_no_wrap(format!(" {}", p.word), font.clone(), word_color);
        let (nw, ww, nh) = (num.size().x, word.size().x, num.size().y);
        let r = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(nw + ww, H)).intersect(rect);
        let resp = ui.interact(r, ui.scope_id().with(("state-part", i)), egui::Sense::click());
        let painter = ui.painter();
        painter.galley(egui::pos2(x, cy - nh / 2.0), num, num_color);
        dotted(painter, egui::pos2(x, cy + nh / 2.0), nw, faint);
        painter.galley(egui::pos2(x + nw, cy - nh / 2.0), word, word_color);
        hover_tip(ui, &resp, p.tip);
        if resp.clicked() {
            clicked = Some(i);
        }
        x += nw + ww;
    }
    let dots = egui::Rect::from_center_size(egui::pos2(rect.right() - 8.0, cy), egui::vec2(16.0, H));
    let resp = ui.interact(dots, ui.scope_id().with("state-menu"), egui::Sense::click());
    let color = if resp.hovered() { TEXT_STRONG() } else { TEXT_DIM() };
    paint_icon(ui.painter(), egui::Rect::from_center_size(dots.center(), egui::vec2(13.0, 13.0)), Icon::DotsThree, color);
    egui::Popup::menu(&resp).show(menu);
    clicked
}

/// A dotted line of `width` from `from` (the underline of a clickable number).
fn dotted(painter: &egui::Painter, from: egui::Pos2, width: f32, color: Color32) {
    let mut x = from.x;
    while x < from.x + width {
        painter.circle_filled(egui::pos2(x + 0.5, from.y), 0.5, color);
        x += 2.0;
    }
}

/// The date of a history row: ("14:02" today, "gestern" yesterday, "09.12." older; the long form with weekday, date and
/// time for the tooltip, "Mittwoch, 14.12.2026, 09:41"). `started`/`now` in seconds since 1970; shared by the import
/// and the export history so both say the same.
pub fn short_when(started: i64, now: i64) -> (String, String) {
    let t = library::platform::local_time(started);
    let day = |x: &library::platform::LocalTime| (x.year, x.month, x.tag);
    let today = day(&library::platform::local_time(now));
    let yesterday = day(&library::platform::local_time(now - 86_400));
    let clock = format!("{:02}:{:02}", t.hour, t.minute);
    let short = if day(&t) == today {
        clock.clone()
    } else if day(&t) == yesterday {
        crate::tr("gestern").to_string()
    } else {
        format!("{:02}.{:02}.", t.tag, t.month)
    };
    let long = format!("{}, {:02}.{:02}.{}, {clock}", crate::library_filter::weekday_name(weekday(t.year, t.month, t.tag)), t.tag, t.month, t.year);
    (short, long)
}

/// Weekday of a civil date, 1 Monday … 7 Sunday.
fn weekday(year: i32, month: u32, day: u32) -> u8 {
    // days since 1970-01-01 (Hinnant's civil algorithm); 1970-01-01 was a Thursday
    let y = if month <= 2 { year - 1 } else { year } as i64;
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    ((days + 3).rem_euclid(7) + 1) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weekdays_of_known_dates() {
        assert_eq!(weekday(2026, 12, 14), 1, "Monday");
        assert_eq!(weekday(1970, 1, 1), 4, "Thursday");
        assert_eq!(weekday(2024, 2, 29), 4);
    }

    #[test]
    fn the_date_comes_in_three_short_forms() {
        let now = 1_797_000_000;
        assert_eq!(short_when(now, now).0.len(), 5);
        assert_eq!(short_when(now - 30 * 3600, now).0, crate::tr("gestern"));
        assert!(short_when(now - 5 * 86_400, now).0.ends_with('.'));
        assert!(short_when(now, now).1.contains(", "));
    }
}
