//! One row of the activity list (1.9.3): a short name on the left, the count in the secondary colour on the right
//! ("475 / 551"), a state word only when the work does not run ("Wartet", "Pausiert"), small symbol buttons at the end,
//! and below a thin progress bar when the share is known. The reason of a state (what it waits for) is the row's
//! tooltip, one sentence. Every kind of work in the list uses this form (`activity.rs`, `import_status.rs`).

use eframe::egui;

use crate::lr;

/// What a row's work is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum State {
    #[default]
    Running,
    /// waits for other work, a drive, power …
    Waiting,
    /// held by the user (its own button or the pause of all background work)
    Paused,
}

/// The structured content of a row.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Row {
    /// 1–3 words: "Vorschauen", "Gesichter", "Export"
    pub name: String,
    /// "475 / 551", "3 000", "45 %"
    pub count: Option<String>,
    /// share done, for the bar (none: no bar)
    pub fraction: Option<f32>,
    pub state: State,
    /// the tooltip: only what the row does not show itself (why it waits, which file, where to), one sentence
    pub tip: Option<String>,
    /// time still to go ("noch etwa 41 min"), shown small beside the count while the work runs
    pub rest: Option<String>,
}

impl Row {
    pub fn new(name: impl Into<String>) -> Row {
        Row { name: name.into(), ..Row::default() }
    }

    /// "done / total" with its bar.
    pub fn of(mut self, done: usize, total: usize) -> Row {
        if total > 0 {
            let n = crate::library_ui::thousands;
            self.count = Some(format!("{} / {}", n(done.min(total)), n(total)));
            self.fraction = Some(done.min(total) as f32 / total as f32);
        }
        self
    }

    /// Only what is left ("3 000"), no bar.
    pub fn left(mut self, n: usize) -> Row {
        self.count = Some(crate::library_ui::thousands(n));
        self
    }

    pub fn percent(mut self, f: f32) -> Row {
        let f = f.clamp(0.0, 1.0);
        self.count = Some(format!("{} %", (f * 100.0).floor() as u32));
        self.fraction = Some(f);
        self
    }

    pub fn waiting(mut self, why: impl Into<String>) -> Row {
        self.state = State::Waiting;
        self.tip = Some(why.into());
        self
    }

    pub fn paused(mut self) -> Row {
        self.state = State::Paused;
        self
    }

    pub fn tip(mut self, t: impl Into<String>) -> Row {
        self.tip = Some(t.into());
        self
    }

    /// Time still to go, as the duration text ("41 min").
    pub fn rest(mut self, duration: Option<String>) -> Row {
        self.rest = duration.map(|d| crate::trf!("noch etwa {t}", t = d));
        self
    }

    /// The short line for the title bar's tooltip: name, and the time still to go when known.
    pub fn brief(&self) -> String {
        match &self.rest {
            Some(r) if self.state == State::Running => format!("{} · {r}", self.name),
            _ => self.name.clone(),
        }
    }

    /// A row from a plain status text (work that does not describe itself): the name is the part before ":" or " · ",
    /// the count the progress inside the text ([`crate::activity::progress_of`]), the full text the tooltip.
    pub fn from_text(text: &str) -> Row {
        let cut = [": ", " · "].iter().filter_map(|s| text.find(s)).min().unwrap_or(text.len());
        let name = text[..cut].trim().to_string();
        let mut row = Row::new(name.clone());
        // "3/5" in one word (the export's status)
        let pair = text.split_whitespace().find_map(|w| {
            let (a, b) = w.split_once('/')?;
            Some((a.parse::<usize>().ok()?, b.trim_end_matches([',', ':']).parse::<usize>().ok()?))
        });
        if let Some((a, b)) = pair {
            row = row.of(a, b);
        } else if let Some(p) = crate::activity::progress_of(text) {
            if let Some((a, b)) = p.split_once('/') {
                let num = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>().parse::<usize>().ok();
                if let (Some(a), Some(b)) = (num(a), num(b)) {
                    row = row.of(a, b);
                } else {
                    row.count = Some(p);
                }
            } else if let Some(v) = p.strip_suffix(" %").and_then(|v| v.parse::<f32>().ok()) {
                row = row.percent(v / 100.0);
            } else {
                row.count = Some(p);
            }
        }
        // the tooltip keeps only what the row does not show: no name, no count, no time to go (that is `rest`)
        let parts: Vec<&str> = text[cut..].split(" · ").flat_map(|p| p.split(": ")).map(str::trim).filter(|p| !p.is_empty()).collect();
        let mut extra = Vec::new();
        for p in parts {
            if is_rest(p) {
                row.rest = Some(p.to_string());
            } else if crate::activity::progress_of(p).is_none() {
                extra.push(p);
            }
        }
        if !extra.is_empty() {
            row.tip = Some(extra.join(" · "));
        }
        row
    }
}

/// Is this part of a status text the time still to go ("noch etwa 41 min", in the shown language)?
fn is_rest(part: &str) -> bool {
    let t = crate::trf!("noch etwa {t}", t = "\u{1}");
    let (pre, post) = t.split_once('\u{1}').unwrap_or((&t, ""));
    let (pre, post) = (pre.trim(), post.trim());
    !(pre.is_empty() && post.is_empty()) && part.starts_with(pre) && part.ends_with(post) && part.len() > pre.len() + post.len()
}

/// Format ungrouped numbers from plain status messages like the structured row counts.
fn format_count(count: &str) -> String {
    let mut out = String::new();
    let mut digits = String::new();
    let flush = |out: &mut String, digits: &mut String| {
        if digits.len() >= 4 {
            if let Ok(n) = digits.parse::<usize>() { out.push_str(&crate::library_ui::thousands(n)); }
            else { out.push_str(digits); }
        } else { out.push_str(digits); }
        digits.clear();
    };
    for c in count.chars() {
        if c.is_ascii_digit() { digits.push(c); }
        else { flush(&mut out, &mut digits); out.push(c); }
    }
    flush(&mut out, &mut digits);
    out
}

/// Height of the progress bar (points).
const BAR: f32 = 2.0;

/// Draw a row with its symbol buttons (icon, tooltip) at the end; returns the index of a clicked button. A hairline
/// in [`lr::RULE`] separates it from the next row.
pub fn show(ui: &mut egui::Ui, row: &Row, buttons: &[(lr::Icon, &str)]) -> Option<usize> {
    show_with_menu(ui, row, buttons, None)
}

/// [`show`] with a "⋮" at the end when `menu` names an entry; that entry is the index after the last button.
pub fn show_with_menu(ui: &mut egui::Ui, row: &Row, buttons: &[(lr::Icon, &str)], menu: Option<&str>) -> Option<usize> {
    let mut clicked = None;
    let dim = row.state != State::Running;
    let top = ui.cursor().top();
    let left = ui.cursor().left();
    let right = left + ui.available_width();
    ui.add_space(3.0);
    let name_color = if dim { lr::TEXT_DIM() } else { lr::TEXT() };
    // Reserve the name's full measured width first; the controls move below it when necessary.
    let font = egui::TextStyle::Body.resolve(ui.style());
    let name_width = ui.painter().layout_no_wrap(row.name.clone(), font, name_color).size().x;
    let left_width = (name_width + 8.0 + ui.spacing().item_spacing.x).min(ui.available_width());
    lr::split_row(ui, 20.0, left_width, |ui| {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 12.0), egui::Sense::hover());
            ui.painter().circle_filled(r.center(), 2.0, lr::TEXT_DIM());
            ui.add(egui::Label::new(egui::RichText::new(&row.name).color(name_color)).wrap());
        });
    }, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if let Some(entry) = menu {
                let more = lr::ghost_icon_button(ui, lr::Icon::DotsThreeVertical, 20.0, 13.0, false, true);
                lr::hover_tip(ui, &more, crate::tr("Weitere Aktionen"));
                egui::Popup::menu(&more).align(egui::RectAlign::BOTTOM_END).show(|ui| {
                    if lr::menu_item(ui, entry, "", true) {
                        clicked = Some(buttons.len());
                    }
                });
            }
            for (i, (icon, tip)) in buttons.iter().enumerate().rev() {
                if lr::icon_button_sized(ui, *icon, false, tip, egui::vec2(22.0, 20.0), 13.0) {
                    clicked = Some(i);
                }
            }
            if !buttons.is_empty() {
                ui.add_space(lr::ITEM_GAP - 2.0);
            }
            ui.spacing_mut().item_spacing.x = lr::ITEM_GAP;
            let word = match row.state {
                State::Running => None,
                State::Waiting => Some(crate::tr("Wartet")),
                State::Paused => Some(crate::tr("Pausiert")),
            };
            if let Some(w) = word {
                ui.label(egui::RichText::new(w).small().color(lr::TEXT_DIM()));
            }
            if let Some(c) = &row.count {
                ui.label(egui::RichText::new(format_count(c)).small().color(lr::TEXT_DIM()));
            }
            // the time still to go, only while running and only when it fits beside the name
            if let Some(r) = row.rest.as_deref().filter(|_| row.state == State::Running) {
                let g = ui.painter().layout_no_wrap(r.to_string(), egui::TextStyle::Small.resolve(ui.style()), lr::TEXT_DIM());
                if g.size().x + 60.0 < ui.available_width() {
                    ui.label(egui::RichText::new(r).small().color(lr::TEXT_DIM()));
                }
            }
    });
    if let Some(f) = row.fraction {
        ui.add_space(3.0);
        let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), BAR), egui::Sense::hover());
        let p = ui.painter();
        p.rect_filled(r, 0.0, lr::RULE());
        let done = egui::Rect::from_min_size(r.min, egui::vec2(r.width() * f.clamp(0.0, 1.0), BAR));
        p.rect_filled(done, 0.0, if dim { lr::TEXT_DIM().gamma_multiply(0.6) } else { lr::TEXT_DIM() });
    }
    ui.add_space(4.0);
    let bottom = ui.cursor().top();
    // "Gesichter: wartet auf Vorschauen" under "Gesichter": the name is not said twice
    let reason = row.tip.as_deref().map(|t| t.strip_prefix(&format!("{}: ", row.name)).unwrap_or(t)).filter(|t| !t.is_empty());
    let tip = reason.map_or_else(|| row.name.clone(), |t| format!("{} · {t}", row.name));
    // The full name and reason remain available even when a very narrow rail wraps the row.
    let area = egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2((right - 24.0 * (buttons.len() + menu.is_some() as usize) as f32).max(left), bottom));
    let r = ui.interact(area, ui.id().with(("activity-row", &row.name, top as i32)), egui::Sense::hover());
    crate::ui_overlap::cover(ui.layer_id(), r.id);
    lr::hover_tip(ui, &r, &tip);
    // the bar's track already parts a row with a bar from the next
    if row.fraction.is_none() {
        let x = ui.min_rect().x_range();
        ui.painter().hline(x, bottom - 0.5, egui::Stroke::new(1.0, lr::RULE()));
    }
    ui.add_space(1.0);
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_row_keeps_name_and_count_separate() {
        for width in [200.0, 260.0] {
            let ctx = egui::Context::default();
            let mut out = None;
            for _ in 0..4 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 400.0))), ..Default::default() };
                out = Some(crate::ui_test::run(&ctx, input, |ui| {
                    ui.set_width(width);
                    show(ui, &Row::new("Copies hors ligne").of(94691, 107569).paused(), &[(lr::Icon::Pause, "Pause"), (lr::Icon::X, "Cancel")]);
                }));
            }
            let out = out.unwrap();
            let text: Vec<_> = out.shapes.iter().filter_map(|s| match &s.shape { egui::Shape::Text(t) => Some(t), _ => None }).collect();
            let name = text.iter().find(|t| t.galley.text() == "Copies hors ligne").unwrap();
            let count = text.iter().find(|t| t.galley.text().contains("94\u{202f}691 / 107\u{202f}569")).unwrap();
            if (name.pos.y - count.pos.y).abs() < 15.0 {
                assert!(name.pos.x + name.galley.size().x + 4.0 <= count.pos.x);
            }
        }
    }

    #[test]
    fn rows_from_plain_texts() {
        assert_eq!(format_count("94691 / 107569"), "94\u{202f}691 / 107\u{202f}569");
        assert_eq!(format_count("94\u{202f}691"), "94\u{202f}691");
        let r = Row::from_text("Export: 3/5 DP1M0001.X3F");
        assert_eq!(r.name, "Export");
        assert_eq!(r.count.as_deref(), Some("3 / 5"));
        assert!((r.fraction.unwrap() - 0.6).abs() < 1e-6);
        let r = Row::from_text("Begleitdateien: noch 37");
        assert_eq!((r.name.as_str(), r.count.as_deref(), r.fraction), ("Begleitdateien", Some("37"), None));
        let r = Row::from_text("Sicherung der Bibliothek");
        assert_eq!((r.name.as_str(), r.count.as_deref(), r.tip.as_deref()), ("Sicherung der Bibliothek", None, None));
    }

    #[test]
    fn tooltips_never_repeat_the_row() {
        // name, count and time to go are in the row; the tooltip keeps only the rest, or nothing
        let r = Row::from_text("Import · 3 von 10 · noch etwa 2 min");
        assert_eq!((r.name.as_str(), r.count.as_deref(), r.rest.as_deref(), r.tip.as_deref()), ("Import", Some("3 / 10"), Some("noch etwa 2 min"), None));
        assert_eq!(r.brief(), "Import · noch etwa 2 min");
        let r = Row::from_text("Gesichter: wartet auf Vorschauen");
        assert_eq!(r.tip.as_deref(), Some("wartet auf Vorschauen"));
        let r = Row::new("Bewertung").of(487, 551).rest(Some("41 min".into()));
        assert_eq!((r.brief().as_str(), r.tip.as_deref()), ("Bewertung · noch etwa 41 min", None));
        assert_eq!(r.paused().brief(), "Bewertung");
    }
}
