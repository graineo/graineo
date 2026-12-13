//! The rows around the display at the top of the Edit tray (1.7, design "Histogramm-Block"):
//!
//! - **head row** above the display, always shown: the kind of display on the left (histogram, waveform, RGB parade,
//!   vectorscope), the menu "⋮" (size S/M/L, pointer marks) and "Oben festhalten" (pin) on the right. Plain symbol cells without a frame, the active
//!   one lightly filled. It replaces the "⋯" menu that appeared on the display while hovering it, so nothing lies over
//!   the display any more (it stays a display and the drag area of the exposure).
//! - **auto row** under the display (Edit tray only): "AUTO" and four buttons in the order of the work – white
//!   balance, tone, tone curve, perspective. Each acts once exactly like the auto button of its section (the same
//!   function is called), is one step of its own for ⌘Z ([`crate::history::Hint::auto_of`]) and says in the status
//!   what it set. A button that cannot act is locked and its tooltip says why. It replaces the "Auto" button that
//!   appeared on the display while hovering it.
//!
//! The shooting data line that stood under the display is gone: time, aperture, ISO and focal length are in the info
//! bar in the photo (I) and in the Info tray. The values under the pointer, which took that line's place while the
//! pointer was on the photo, now appear at the bottom edge of the display in that case only.

use eframe::egui;
use egui::{pos2, vec2, Color32, Rect, Sense};

use crate::{history, lr, App};

/// Height of the head row and of the auto row.
pub const ROW_H: f32 = 26.0;
/// Width of a symbol cell.
const CELL: f32 = 26.0;
/// Gap between cells.
const GAP: f32 = 2.0;
/// Gap between the buttons of the auto row: a blocked button (photo loading, not possible for this photo) only shows
/// its word and counts as a text beside a control, so the row keeps the gap of a text and a control.
const AUTO_GAP: f32 = crate::lr::ITEM_GAP;
/// Space between a row and the display.
pub const SPACE: f32 = 4.0;
/// Corner radius of a cell.
const RADIUS: f32 = 5.0;

/// The kinds of display in the order of the head row: (value of `App::dev_scope`, symbol, name).
const KINDS: [(u8, Glyph, &str); 4] = [
    (0, Glyph::Histogram, "Histogramm"),
    (2, Glyph::Waveform, "Waveform"),
    (1, Glyph::Parade, "RGB-Parade"),
    (3, Glyph::Vectorscope, "Vektorskop"),
];

/// Small line symbols of the two rows (drawn, after the design's sketch; Phosphor has no matching set).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Glyph {
    Histogram,
    Waveform,
    Parade,
    Vectorscope,
    Thermometer,
    HalfCircle,
    Curve,
    Trapezoid,
}

use engine::auto::{white_balance_auto, Auto, AutoOutcome, AutoTask};

/// What the interface shows of an automatic setting: word, title, history area, shortcut, symbol.
pub(crate) trait AutoUi {
    /// Short word on the button (German key of the translation).
    fn word(self) -> &'static str;
    /// What the button does, as in its section (tooltip and status).
    fn title(self) -> &'static str;
    /// Name of the area in the history ("Auto: Weißabgleich").
    fn area(self) -> &'static str;
    /// Id of its shortcut in [`crate::shortcuts`] (empty: none).
    fn shortcut(self) -> &'static str;
    fn glyph(self) -> Glyph;
}

impl AutoUi for Auto {
    /// Short word on the button (German key of the translation).
    fn word(self) -> &'static str {
        match self {
            Auto::WhiteBalance => "WB",
            Auto::Tone => "Ton",
            Auto::Curve => "Kurve",
            Auto::Perspective => "Persp.",
        }
    }

    /// What the button does, as in its section (tooltip and status).
    fn title(self) -> &'static str {
        match self {
            Auto::WhiteBalance => "Weißabgleich: Automatisch",
            Auto::Tone => "Tonwerte: Automatisch",
            Auto::Curve => "Gradationskurve: Auto (Helligkeit)",
            Auto::Perspective => "Perspektive: Automatisch",
        }
    }

    /// Name of the area in the history ("Auto: Weißabgleich").
    fn area(self) -> &'static str {
        match self {
            Auto::WhiteBalance => "Weißabgleich",
            Auto::Tone => "Tonwerte",
            Auto::Curve => "Gradationskurve",
            Auto::Perspective => "Perspektive",
        }
    }

    /// Id of its shortcut in [`crate::shortcuts`] (empty: none).
    fn shortcut(self) -> &'static str {
        match self {
            Auto::WhiteBalance => "wb_auto",
            Auto::Tone => "auto_tone",
            Auto::Curve => "curve_auto_brightness",
            Auto::Perspective => "",
        }
    }

    fn glyph(self) -> Glyph {
        match self {
            Auto::WhiteBalance => Glyph::Thermometer,
            Auto::Tone => Glyph::HalfCircle,
            Auto::Curve => Glyph::Curve,
            Auto::Perspective => Glyph::Trapezoid,
        }
    }
}

/// Widths of the auto buttons: with their words when the row has room for them, otherwise symbols only (a narrow
/// tray). `words`: widths of the four words; `room`: width right of the label.
fn auto_widths(words: [f32; 4], room: f32) -> ([f32; 4], bool) {
    let wide = words.map(|w| 7.0 + 15.0 + 5.0 + w + 7.0);
    if wide.iter().sum::<f32>() + AUTO_GAP * 3.0 <= room {
        (wide, true)
    } else {
        ([CELL; 4], false)
    }
}

/// Paint the symbol of the automatic setting `a` (as in the auto row) into the square `r`: the compact "Auto" buttons of
/// section headers use the same symbols.
pub fn paint_auto(p: &egui::Painter, r: Rect, a: Auto, c: Color32) {
    paint_glyph(p, r, a.glyph(), c);
}

/// Paint symbol `g` into `r` (a square), lines of the colour `c`.
fn paint_glyph(p: &egui::Painter, r: Rect, g: Glyph, c: Color32) {
    // the sketch's symbols live in a 16 × 16 box
    let k = r.width() / 16.0;
    let at = |x: f32, y: f32| pos2(r.left() + x * k, r.top() + y * k);
    let stroke = egui::Stroke::new(1.2, c);
    let bezier = |pts: [egui::Pos2; 4]| egui::Shape::CubicBezier(egui::epaint::CubicBezierShape::from_points_stroke(pts, false, Color32::TRANSPARENT, stroke));
    match g {
        Glyph::Histogram => {
            p.add(bezier([at(2.0, 13.0), at(4.0, 12.0), at(5.0, 7.0), at(7.0, 7.0)]));
            p.add(bezier([at(7.0, 7.0), at(9.0, 7.0), at(9.0, 11.0), at(11.0, 10.0)]));
            p.add(bezier([at(11.0, 10.0), at(13.0, 9.0), at(13.0, 4.0), at(14.0, 3.0)]));
            p.line_segment([at(2.0, 14.0), at(14.0, 14.0)], egui::Stroke::new(1.0, c.gamma_multiply(0.6)));
        }
        Glyph::Waveform => {
            for y in [4.0, 8.0, 12.0] {
                let mut x = 2.0;
                while x <= 14.0 {
                    p.circle_filled(at(x, y), 0.7 * k.max(0.8), c);
                    x += 2.4;
                }
            }
        }
        Glyph::Parade => {
            for x in [2.0, 6.25, 10.5] {
                p.rect_stroke(Rect::from_min_max(at(x, 3.0), at(x + 3.5, 13.0)), 0.0, stroke, egui::StrokeKind::Middle);
            }
        }
        Glyph::Vectorscope => {
            p.circle_stroke(at(8.0, 8.0), 5.5 * k, stroke);
            p.line_segment([at(8.0, 2.5), at(8.0, 13.5)], stroke);
            p.line_segment([at(2.5, 8.0), at(13.5, 8.0)], stroke);
        }
        Glyph::Thermometer => {
            // stem with a round top, bulb, mercury
            p.line_segment([at(6.5, 3.5), at(6.5, 9.6)], stroke);
            p.line_segment([at(9.5, 3.5), at(9.5, 9.6)], stroke);
            let top: Vec<egui::Pos2> = (0..=8).map(|i| {
                let a = std::f32::consts::PI * i as f32 / 8.0;
                at(8.0 - 1.5 * a.cos(), 3.5 - 1.5 * a.sin())
            }).collect();
            p.add(egui::Shape::line(top, stroke));
            p.circle_stroke(at(8.0, 11.6), 2.6 * k, stroke);
            p.line_segment([at(8.0, 7.0), at(8.0, 11.0)], stroke);
        }
        Glyph::HalfCircle => {
            p.circle_stroke(at(8.0, 8.0), 5.5 * k, stroke);
            let half: Vec<egui::Pos2> = (0..=16).map(|i| {
                let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / 16.0;
                at(8.0 + 5.5 * a.cos(), 8.0 + 5.5 * a.sin())
            }).collect();
            p.add(egui::Shape::convex_polygon(half, c, egui::Stroke::NONE));
        }
        Glyph::Curve => {
            p.line_segment([at(2.5, 13.5), at(13.5, 13.5)], stroke);
            p.line_segment([at(2.5, 13.5), at(2.5, 2.5)], stroke);
            p.add(bezier([at(3.0, 13.0), at(6.0, 12.5), at(7.0, 10.0), at(8.5, 7.5)]));
            p.add(bezier([at(8.5, 7.5), at(10.0, 5.0), at(11.5, 3.5), at(13.5, 3.0)]));
        }
        Glyph::Trapezoid => {
            p.add(egui::Shape::closed_line(vec![at(4.0, 3.5), at(12.0, 3.5), at(13.5, 12.5), at(2.5, 12.5)], stroke));
        }
    }
}

/// Test hook (only with `GRAINEO_DATA_DIR`): `GRAINEO_HIST_TIP=<cell>` (`kind0`…`kind3`, `more`, `menu`, `pin`,
/// `auto0`…`auto3`) shows that cell's tooltip and hover fill as if the pointer were on it (screenshots without mouse
/// control).
fn test_hover(cell: &str) -> bool {
    static WANTED: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    WANTED.get_or_init(|| engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var("GRAINEO_HIST_TIP").ok())).as_deref() == Some(cell)
}

/// The tooltip of [`test_hover`].
fn test_tip(ui: &egui::Ui, resp: &egui::Response, cell: &str, text: &str) {
    if test_hover(cell) {
        egui::Tooltip::always_open(ui.ctx().clone(), resp.layer_id, resp.id, resp.rect)
            .show(|ui| ui.label(egui::RichText::new(crate::tr(text)).size(lr::UI_SIZE - 0.5).color(lr::TEXT())));
    }
}

/// Fill of a cell: lightly filled when active, the hover fill under the pointer (or `test`: as if it were), otherwise
/// none (no frame). Also the pin cell of other blocks (tray_pin.rs).
pub(crate) fn paint_cell(ui: &egui::Ui, r: Rect, resp: &egui::Response, on: bool, enabled: bool, test: bool) {
    let fill = if on {
        lr::ICON_BTN_ON()
    } else if enabled && (resp.hovered() || resp.is_pointer_button_down_on() || test) {
        lr::HOVER_FILL()
    } else {
        return;
    };
    ui.painter().rect_filled(r, RADIUS, fill);
}

/// Colour of a symbol or word in a cell.
pub(crate) fn ink(resp: &egui::Response, on: bool, enabled: bool) -> Color32 {
    if !enabled {
        lr::DIMMED()
    } else if on || resp.hovered() {
        lr::TEXT_STRONG()
    } else {
        lr::TEXT()
    }
}

/// Place of kind `k` (value of `App::dev_scope`) in the head row.
fn x_index(k: u8) -> usize {
    KINDS.iter().position(|(v, ..)| *v == k).unwrap_or(0)
}

/// The head row: kinds on the left (`sel` = `App::dev_scope`), size and pin on the right.
pub fn head_row(ui: &mut egui::Ui, sel: &mut u8) {
    let enabled = ui.is_enabled();
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    let id = ui.scope_id().with("hist-head");
    let mut x = row.left();
    for (k, g, name) in KINDS {
        let r = Rect::from_min_size(pos2(x, row.top()), vec2(CELL, ROW_H));
        let resp = ui.interact(r, id.with(("kind", k)), Sense::click());
        let on = *sel == k;
        paint_cell(ui, r, &resp, on, enabled, test_hover(&format!("kind{}", x_index(k))));
        paint_glyph(ui.painter(), Rect::from_center_size(r.center(), vec2(15.0, 15.0)), g, ink(&resp, on, enabled));
        lr::hover_tip(ui, &resp, crate::tr(name));
        test_tip(ui, &resp, &format!("kind{}", x_index(k)), name);
        if resp.clicked() && enabled {
            *sel = k;
        }
        x += CELL + GAP;
    }
    // right: the "⋮" menu (size, pointer marks; as wide as the menu buttons of the section headers), then the pin at
    // the right edge
    let pin = Rect::from_min_size(pos2(row.right() - CELL, row.top()), vec2(CELL, ROW_H));
    let more = Rect::from_center_size(pos2(pin.left() - GAP - lr::DRAWN_ICON_BUTTON.x / 2.0, row.center().y), lr::DRAWN_ICON_BUTTON);
    more_menu(ui, more, id, enabled, *sel == 3);
    // the pin of every pinnable block (tray_pin.rs)
    crate::tray_pin::button(ui, pin, id.with("pin"), &crate::histogram_pin::PIN, &lr::with_shortcut("Oben festhalten", crate::histogram_pin::SHORTCUT), test_hover("pin"));
}

/// Test hook (own data folder only): `GRAINEO_HIST_TIP=menu` shows the "⋮" menu of the head row open.
fn more_menu(ui: &mut egui::Ui, r: Rect, id: egui::Id, enabled: bool, vectorscope: bool) {
    let resp = ui.interact(r, id.with("more"), Sense::click());
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    lr::head_button_paint(ui.painter(), r, lr::Icon::DotsThreeVertical, enabled && (resp.hovered() || open || test_hover("more")));
    lr::hover_tip(ui, &resp, crate::tr("Weitere Optionen der Anzeige"));
    test_tip(ui, &resp, "more", "Weitere Optionen der Anzeige");
    let mut popup = egui::Popup::menu(&resp).align(egui::RectAlign::BOTTOM_END);
    if test_hover("menu") {
        popup = popup.open(true);
    }
    use crate::scope_pointer::{self as sp, Mode};
    let now = sp::mode();
    popup.show(|ui| {
        ui.set_min_width(230.0);
        if let Some(i) = lr::size_menu(ui, crate::histogram_pin::size_step(), enabled) {
            crate::histogram_pin::set_size_step(i);
        }
        ui.separator();
        let title = egui::RichText::new(crate::tr("Zeiger im Diagramm")).size(lr::UI_SIZE - 1.0).color(lr::TEXT_DIM());
        ui.label(title);
        for m in Mode::ALL {
            // a choice of one: the chosen kind with a checked circle, the others with an empty one
            let icon = if m == now { lr::Icon::CheckCircle } else { lr::Icon::Circle };
            if lr::menu_item_icon(ui, icon, m.label(), enabled) {
                sp::set_mode(m);
            }
        }
        if vectorscope {
            // radial scale of the vectorscope: compressed (square root, as the colour grading circle) or linear
            ui.separator();
            ui.label(egui::RichText::new(crate::tr("Skala")).size(lr::UI_SIZE - 1.0).color(lr::TEXT_DIM()));
            let compressed = crate::vectorscope::compressed();
            for (on, label) in [(true, crate::tr("Gestaucht (Standard)")), (false, crate::tr("Linear"))] {
                let icon = if on == compressed { lr::Icon::CheckCircle } else { lr::Icon::Circle };
                if lr::menu_item_icon(ui, icon, label, enabled) && on != compressed {
                    crate::vectorscope::set_compressed(on);
                    crate::vectorscope::request_new_image();
                }
            }
        }
    });
}

impl App {
    /// Why `a` cannot act on the open photo now (German, translated where shown), or `None`: it can.
    pub(crate) fn auto_blocked(&self, a: Auto) -> Option<&'static str> {
        let Some(c) = self.current.as_ref() else { return Some("Kein Foto geöffnet") };
        if self.loading.is_some() || self.active_entry() != Some(c.index) {
            return Some("Das Foto lädt noch");
        }
        if self.auto_multi.busy() {
            return Some("Läuft gerade für die Auswahl");
        }
        if self.auto_pending.is_some_and(|(d, _)| d == c.loaded.doc()) {
            return Some("Wird gerade berechnet");
        }
        match a {
            Auto::WhiteBalance if c.loaded.facts.is_none() && !c.loaded.cal.wb_presets.iter().any(|p| p == "Auto") => {
                Some("Diese Kamera hat keinen automatischen Weißabgleich")
            }
            Auto::Curve if c.out_hist.is_none() => Some("Das Histogramm wird noch berechnet"),
            Auto::Perspective if c.loaded.previews.developed_size[0] == 0 => Some("Die Vorschau wird noch berechnet"),
            _ => None,
        }
    }

    /// Run the automatic setting `a` on the open photo (button of the auto row or its shortcut): the same function as
    /// the auto button of its section, one ⌘Z step named after its area, a short message in the status.
    pub(crate) fn run_auto(&mut self, a: Auto, now: f64) {
        if self.auto_blocked(a).is_some() {
            return;
        }
        // several photos selected: each gets its own result (auto_multi.rs)
        let others = self.auto_selection();
        if !others.is_empty() {
            self.run_auto_selection(a, others, now);
            return;
        }
        self.run_auto_task(AutoTask::Row(a));
    }

    /// Send the automatic `task` for the open photo to the engine (answer: [`Self::auto_done`]). Nothing (`false`) while
    /// the photo loads or an automatic setting of it is still being computed.
    pub(crate) fn run_auto_task(&mut self, task: AutoTask) -> bool {
        let Some(c) = self.current.as_ref() else { return false };
        if self.loading.is_some() || self.active_entry() != Some(c.index) || self.auto_pending.is_some_and(|(d, _)| d == c.loaded.doc()) {
            return false;
        }
        let index = c.index;
        let settings = self.entries[index].settings.clone();
        self.auto_pending = Some((c.loaded.doc(), task));
        self.worker.send(engine::jobs::Job::Auto { index, id: c.loaded.doc(), task, full_size: c.loaded.full_size, out_hist: c.out_hist.clone(), settings });
        true
    }

    /// Answer of [`engine::jobs::Job::Auto`]: the new settings of the open photo, one ⌘Z step named after its area, a
    /// short message in the status. Dropped when the photo changed or its settings were edited meanwhile.
    pub(crate) fn auto_done(&mut self, index: usize, task: AutoTask, before: develop::Settings, outcome: Result<AutoOutcome, engine::text::Text>, now: f64) {
        let doc = self.current.as_ref().filter(|c| c.index == index).map(|c| c.loaded.doc());
        if self.auto_pending.is_some_and(|(d, p)| Some(d) == doc && p == task) {
            self.auto_pending = None;
        }
        // the open photo of a selection run: its result goes with the others (auto_multi.rs)
        if matches!(task, AutoTask::Selection(_)) {
            self.auto_selection_open_done(index, &before, outcome);
            return;
        }
        let fits = self.current.as_ref().is_some_and(|c| c.index == index) && self.entries.get(index).is_some_and(|e| history::value(&e.settings) == history::value(&before));
        let Ok(o) = outcome else { return };
        if !fits {
            return;
        }
        let a = match task {
            AutoTask::Row(a) => a,
            // the auto buttons of the sections: as they acted directly before (no message, no named step)
            AutoTask::Tone => {
                history::hint(index, history::Hint::auto());
                self.entries[index].settings = o.settings;
                return;
            }
            AutoTask::Curve { rgb } => {
                if !rgb && o.acted {
                    self.curve_channel = 0;
                }
                self.entries[index].settings = o.settings;
                return;
            }
            AutoTask::Selection(_) => return,
            AutoTask::Upright(_) => {
                self.straighten = false;
                if o.acted {
                    self.persp_grid_until = now + 1.2;
                }
                if let Some((t, _)) = o.note {
                    self.upright_msg = Some((crate::show_text(&t), now));
                }
                self.entries[index].settings = o.settings;
                return;
            }
        };
        if o.acted {
            match a {
                Auto::WhiteBalance => self.wb_picker = false,
                Auto::Curve => self.curve_channel = 0,
                Auto::Perspective => self.persp_grid_until = now + 1.2,
                Auto::Tone => {}
            }
        }
        if a == Auto::Perspective {
            self.straighten = false;
            if let Some((t, _)) = &o.note {
                self.upright_msg = Some((crate::show_text(t), now));
            }
        }
        self.entries[index].settings = o.settings;
        let note = o.note.map(|(t, set)| (crate::show_text(&t), set));
        let after = &self.entries[index].settings;
        let changed = history::value(&before) != history::value(after);
        let title = crate::tr(a.title());
        let text = if changed {
            history::hint(index, history::Hint::auto_of(a.area()));
            match (&note, a) {
                (Some((t, _)), _) => format!("{title} · {t}"),
                // the chips would only repeat the title ("Weißabgleich Automatisch") or list curve points
                (None, Auto::Curve | Auto::WhiteBalance) => title.to_string(),
                _ => {
                    let chips = history::chips(&before, after);
                    if chips.is_empty() { title.to_string() } else { format!("{title} · {}", chips.into_iter().take(4).collect::<Vec<_>>().join(" · ")) }
                }
            }
        } else {
            history::drop_hint(index);
            match &note {
                // nothing found to straighten: the reason
                Some((t, false)) => format!("{title} · {t}"),
                _ => crate::trf!("{t} · keine Änderung", t = title),
            }
        };
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() {
            eprintln!("hist auto {a:?}: {text}");
        }
        self.notes.done(text, now);
    }

    /// Tooltip of the automatic setting `a` as the auto row shows it: title and shortcut, the number of photos when
    /// several are selected, or why it cannot act now. Also for its compact button in a section header.
    pub(crate) fn auto_tip(&self, a: Auto) -> String {
        self.auto_tip_for(a, self.auto_blocked(a))
    }

    fn auto_tip_for(&self, a: Auto, blocked: Option<&str>) -> String {
        // several photos selected: the buttons act on all of them, the tooltip says how many
        let photos = match self.auto_selection().len() {
            0 => 1,
            n => n + 1,
        };
        match blocked {
            None if photos > 1 => crate::trf!("{t} – für {n} Fotos, jedes mit eigenem Ergebnis", t = lr::with_shortcut(a.title(), a.shortcut()), n = photos),
            None => crate::trf!("{t} · ⇧-Klick: alle vier", t = lr::with_shortcut(a.title(), a.shortcut())),
            Some(why) => format!("{} – {}", crate::tr(a.title()), crate::tr(why)),
        }
    }

    /// The auto row under the display (Edit tray).
    pub(crate) fn auto_row(&mut self, ui: &mut egui::Ui) {
        let enabled = ui.is_enabled();
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
        let id = ui.scope_id().with("hist-auto");
        // "AUTO" on the left, small spaced capitals like a field label
        let label = lr::caps(ui.painter(), "Auto", egui::FontId::proportional(10.0), lr::gray(0xa4));
        ui.painter().galley(pos2(row.left(), row.center().y - label.size().y / 2.0), label.clone(), lr::gray(0xa4));
        let left = row.left() + label.size().x + 10.0;
        let font = egui::FontId::proportional(10.5);
        let galleys = Auto::ALL.map(|a| ui.painter().layout_no_wrap(crate::tr(a.word()).to_string(), font.clone(), lr::TEXT()));
        let (widths, words) = auto_widths([0, 1, 2, 3].map(|i| galleys[i].size().x), row.right() - left);
        let now = ui.input(|i| i.time);
        let mut x = left;
        let mut run = None;
        // ⇧-click: every automatic setting of the row at once (issue #12)
        let mut all = false;
        for (i, a) in Auto::ALL.into_iter().enumerate() {
            let r = Rect::from_min_size(pos2(x, row.top()), vec2(widths[i], ROW_H));
            x += widths[i] + AUTO_GAP;
            let blocked = if enabled { self.auto_blocked(a) } else { Some("Das Foto lädt noch") };
            let on = blocked.is_none();
            let resp = ui.interact(r, id.with(i), if on { Sense::click() } else { Sense::hover() });
            paint_cell(ui, r, &resp, false, on, test_hover(&format!("auto{i}")));
            let c = ink(&resp, false, on);
            if words {
                paint_glyph(ui.painter(), Rect::from_center_size(pos2(r.left() + 7.0 + 7.5, r.center().y), vec2(15.0, 15.0)), a.glyph(), c);
                let g = ui.painter().layout_no_wrap(crate::tr(a.word()).to_string(), font.clone(), c);
                ui.painter().galley(pos2(r.left() + 7.0 + 15.0 + 5.0, r.center().y - g.size().y / 2.0), g, c);
            } else {
                paint_glyph(ui.painter(), Rect::from_center_size(r.center(), vec2(15.0, 15.0)), a.glyph(), c);
            }
            let tip = self.auto_tip_for(a, blocked);
            lr::hover_tip(ui, &resp, &tip);
            test_tip(ui, &resp, &format!("auto{i}"), &tip);
            if resp.clicked() && on {
                run = Some(a);
                all = ui.input(|i| i.modifiers.shift);
            }
        }
        // test hook (only with GRAINEO_DATA_DIR): GRAINEO_HIST_AUTO="<button 0…3>@<s>;…" presses the buttons as a click
        // would, each once, s seconds after the start
        static PLAN: std::sync::Mutex<Option<Vec<(usize, f64)>>> = std::sync::Mutex::new(None);
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() {
            let mut plan = PLAN.lock().unwrap_or_else(|e| e.into_inner());
            let plan = plan.get_or_insert_with(|| {
                engine::env::var("GRAINEO_HIST_AUTO").unwrap_or_default().split(';').filter_map(|p| {
                    let (i, t) = p.split_once('@')?;
                    // "all" = ⇧-click
                    let i = if i.trim() == "all" { 9 } else { i.trim().parse().ok()? };
                    Some((i, t.trim().parse().ok()?))
                }).collect()
            });
            if let Some(k) = plan.iter().position(|(_, t)| now >= *t) {
                let (i, _) = plan.remove(k);
                if i == 9 {
                    run = Some(Auto::WhiteBalance);
                    all = true;
                } else if let Some(a) = Auto::ALL.get(i) {
                    run = run.or(Some(*a));
                }
            }
            if !plan.is_empty() {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
        if let Some(a) = run {
            if all {
                self.run_all_autos(now);
            } else {
                self.run_auto(a, now);
            }
        }
    }

    /// ⇧-click on the auto row: all its automatic settings that can act, in the order of the row (each one step for
    /// ⌘Z); with several photos selected each photo gets its own result as with "Auto anwenden ▸".
    pub(crate) fn run_all_autos(&mut self, now: f64) {
        let autos: Vec<Auto> = Auto::ALL.into_iter().filter(|a| self.auto_blocked(*a).is_none()).collect();
        if engine::env::var_os("GRAINEO_DATA_DIR").is_some() {
            eprintln!("hist auto all: {autos:?}");
        }
        if !self.auto_selection().is_empty() {
            self.run_auto_library(autos, now);
            return;
        }
        for a in autos {
            self.run_auto(a, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_balance_auto_as_the_list_of_the_section() {
        let mut s = develop::Settings::default();
        assert!(white_balance_auto(&mut s, true, &[]));
        assert_eq!(s.raw.wb_mode, "auto");
        // Sigma: the camera's preset "Auto", the picker's multipliers dropped
        let mut s = develop::Settings { wb_mult: [1.1, 1.0, 0.9], ..Default::default() };
        let presets = ["Sunlight".to_string(), "Auto".to_string()];
        assert!(white_balance_auto(&mut s, false, &presets));
        assert_eq!(s.white_balance.as_deref(), Some("Auto"));
        assert_eq!(s.wb_mult, [1.0; 3]);
        // no automatic preset: nothing changes
        let mut s = develop::Settings::default();
        assert!(!white_balance_auto(&mut s, false, &presets[..1]));
        assert_eq!(s, develop::Settings::default());
    }

    #[test]
    fn narrow_trays_keep_the_symbols_and_never_overlap() {
        // words of about the width of IBM Plex Mono 10.5 pt
        let words = [2.0, 3.0, 5.0, 6.0].map(|n| n * 6.3);
        // tray widths 264 … 420 pt minus margins, scroll band and the label
        for tray in (264..=420).step_by(4) {
            let room = tray as f32 - 2.0 * 10.0 - lr::SCROLL_BAND - 40.0;
            let (w, with_words) = auto_widths(words, room);
            let total = w.iter().sum::<f32>() + AUTO_GAP * 3.0;
            assert!(total <= room, "{tray}: {total} > {room}");
            assert!(w.iter().all(|w| *w >= CELL), "{tray}");
            if tray >= 340 {
                assert!(with_words, "{tray}");
            }
        }
    }

    #[test]
    fn the_head_row_fits_the_narrowest_tray() {
        let room = 264.0 - 2.0 * 10.0 - lr::SCROLL_BAND;
        let kinds = 4.0 * CELL + 3.0 * GAP;
        let right = lr::DRAWN_ICON_BUTTON.x + GAP + CELL;
        assert!(kinds + right + 8.0 <= room, "{room}");
    }

    #[test]
    fn the_shortcuts_of_the_row_exist_and_white_balance_has_shift_cmd_u() {
        for a in Auto::ALL {
            if !a.shortcut().is_empty() {
                assert!(!crate::shortcuts::display(a.shortcut()).is_empty(), "{:?}", a);
            }
        }
        #[cfg(target_os = "macos")]
        assert_eq!(crate::shortcuts::display("wb_auto"), "⇧⌘U");
        #[cfg(target_os = "macos")]
        assert_eq!(crate::shortcuts::display("auto_tone"), "⌘U");
    }
}
