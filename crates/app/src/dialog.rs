//! One dialog component for all dialogs of the app (same structure as the settings window).
//!
//! Structure from top to bottom (fixed width, 20 px margin, clear spacing):
//! 1. **Title** – short, bold, as a statement or question with the key figure ("Delete 184 rejected photos?")
//! 2. **Text** – one or two sentences on the consequence; key figure/amount as a grey chip ([`chip`])
//! 3. **Options** (only when needed) – framed group, per row a toggle + short label and
//!    below it ONE grey explanation line (with live number); whatever does not apply is disabled with a reason
//! 4. Separator, below it the **buttons** right-aligned, same height: "Cancel" on the left, the main
//!    action on the right. Destructive action outlined in red and named after the action ("Move to Trash").
//!    ↩ = the default button ([`Enter`]): the main action, or the safe "Cancel"/"Close" when the main action is
//!    destructive or there is none; never a button that stops running work. Esc always cancels; hints small and grey.
//!
//! The dialog dims the background and is modal. Variants: confirmation, destructive
//! confirmation, input/selection, progress ([`progress`]), result ([`outcome`]).

use eframe::egui;
use egui::Color32;

use crate::lr;
use crate::menu::i18n::{self,Text};

pub const WIDTH: f32 = 440.0;
pub(crate) const MARGIN: f32 = 20.0;
const BUTTON_H: f32 = 26.0;
#[allow(non_snake_case)]
fn RED() -> Color32 {
    crate::lr::STATE_ERROR()
}

/// Style of the main action.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Normal,
    /// destructive (red), ↩ does not trigger it
    Destructive,
}

/// Which button ↩ triggers (GitHub 32: every dialog can be answered with one key).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Enter {
    /// the most likely answer: an active normal main action; otherwise the safe cancel/close button (a destructive main
    /// action never takes ↩, the dialog's way out does); nothing while a normal main action is disabled
    Auto,
    /// no default: the only button stops running work, which a stray ↩ must never do
    Off,
}

/// Buttons bottom right. `primary = None`: only one button (e.g. "Close" as `cancel`).
pub struct Buttons<'a> {
    pub cancel: &'a str,
    pub primary: Option<(&'a str, Style, bool)>,
    pub enter: Enter,
}

impl<'a> Buttons<'a> {
    pub fn confirm(primary: &'a str, active: bool) -> Self {
        Buttons { cancel: i18n::text(Text::Cancel), primary: Some((primary, Style::Normal, active)), enter: Enter::Auto }
    }
    pub fn destructive(primary: &'a str, active: bool) -> Self {
        Buttons { cancel: i18n::text(Text::Cancel), primary: Some((primary, Style::Destructive, active)), enter: Enter::Auto }
    }
    pub fn close() -> Self {
        Buttons { cancel: i18n::text(Text::Close), primary: None, enter: Enter::Auto }
    }
    /// Only one button that stops running work ("Abbrechen", "Anhalten"): no ↩ default.
    pub fn stop(cancel: &'a str) -> Self {
        Buttons { cancel, primary: None, enter: Enter::Off }
    }

    /// The answer ↩ gives (`None`: ↩ does nothing).
    pub fn default_answer(&self) -> Option<Answer> {
        if self.enter == Enter::Off {
            return None;
        }
        match self.primary {
            Some((_, Style::Normal, true)) => Some(Answer::Primary),
            // a disabled main action: ↩ must not silently cancel instead
            Some((_, Style::Normal, false)) => None,
            // destructive: the safe way out is the default, as long as the action could be taken (while it runs or
            // is locked the cancel button may stop something)
            Some((_, Style::Destructive, active)) => (active && !self.cancel.is_empty()).then_some(Answer::Cancel),
            None => (!self.cancel.is_empty()).then_some(Answer::Cancel),
        }
    }
}

/// Did the user press ↩ for the topmost modal dialog this frame? Shared by every modal window so the rule is the same
/// everywhere: only the topmost modal, not while a popup (combo box) is open, and not while a text field keeps the
/// keyboard (a multi-line field takes ↩ as a new line; a single-line field has already given up the focus when ↩ ends
/// its input, so ↩ there confirms the dialog). Consumes the key, so nothing below the dialog sees it.
pub fn enter_pressed<T>(ctx: &egui::Context, modal: &egui::ModalResponse<T>) -> bool {
    if !modal.is_top_modal || modal.any_popup_open || ctx.egui_wants_keyboard_input() {
        return false;
    }
    ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
}

/// Does this frame's Esc close the topmost modal dialog? Shared by every modal window, like [`enter_pressed`]: a menu,
/// combo box or help card open inside takes Esc first and the dialog stays (one Esc, one layer). A text field does not:
/// Esc cancels the dialog also while typing. Consumes the key, so nothing below the dialog sees it.
pub fn esc_pressed<T>(ctx: &egui::Context, modal: &egui::ModalResponse<T>) -> bool {
    if !modal.is_top_modal || modal.any_popup_open || crate::escape_guard::layer_took(ctx) {
        return false;
    }
    ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
}

/// Closed by a click beside the window or from inside (without the keys, see [`esc_pressed`]).
fn clicked_away<T>(modal: &egui::ModalResponse<T>) -> bool {
    modal.backdrop_response.clicked() || modal.response.should_close()
}

/// What the user did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    Open,
    Primary,
    Cancel,
}

/// Show the dialog. `content` draws text, chips, options (with the helpers below).
pub fn show(ctx: &egui::Context, id: &str, title: &str, width: f32, content: impl FnOnce(&mut egui::Ui), buttons: Buttons) -> Answer {
    show_extra(ctx, id, title, width, content, buttons, None).0
}

/// Like [`show`] with one more plain button left of the others (e.g. "Looks ansehen" beside "Fertig" in a result);
/// returns whether that one was clicked. An empty `cancel` text leaves the cancel button out (Esc still answers
/// [`Answer::Cancel`]).
pub fn show_extra(ctx: &egui::Context, id: &str, title: &str, width: f32, content: impl FnOnce(&mut egui::Ui), buttons: Buttons, extra: Option<&str>) -> (Answer, bool) {
    show_inner(ctx, id, title, width, content, buttons, extra, Closing::Anywhere)
}

/// How a dialog may be closed besides its buttons.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Closing {
    /// a click beside the window or Esc answers [`Answer::Cancel`]
    Anywhere,
    /// only Esc (a click beside the window does nothing): windows with long work or a result to read
    EscOnly,
    /// only the buttons (no Esc, no click beside): a long run that a stray key or click must never stop
    ButtonsOnly,
}

/// Like [`show`]; `closing` says whether a click beside the window or Esc answer [`Answer::Cancel`].
pub fn show_closing(ctx: &egui::Context, id: &str, title: &str, width: f32, content: impl FnOnce(&mut egui::Ui), buttons: Buttons, closing: Closing) -> Answer {
    show_inner(ctx, id, title, width, content, buttons, None, closing).0
}

#[allow(clippy::too_many_arguments)]
fn show_inner(ctx: &egui::Context, id: &str, title: &str, width: f32, content: impl FnOnce(&mut egui::Ui), buttons: Buttons, extra: Option<&str>, closing: Closing) -> (Answer, bool) {
    let mut extra_clicked = false;
    let max_h = max_dialog_height(ctx);
    let frame = crate::lr::window_frame(MARGIN);
    let mut answer = Answer::Open;
    let width = fit_width(ctx, width);
    let r = egui::Modal::new(egui::Id::unique(("dialog", id))).frame(frame).backdrop_color(Color32::from_black_alpha(150)).show(ctx, |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 6.0;
        let top = ui.cursor().top();
        ui.add(egui::Label::new(egui::RichText::new(crate::tr(title)).font(lr::semibold(15.0)).color(crate::lr::gray(0xee))).wrap());
        ui.add_space(6.0);
        // never higher than the window (GitHub 14: "Copy settings" in a small window cut off title and buttons): the
        // content scrolls, title and button row stay visible
        let below = 10.0 + 1.0 + 6.0 + BUTTON_H + 4.0 * ui.spacing().item_spacing.y;
        let body_h = (max_h - (ui.cursor().top() - top) - below).max(60.0);
        egui::ScrollArea::vertical().id_salt(("dialog-body", id)).max_height(body_h).auto_shrink([false, true]).show(ui, |ui| {
            lr::bounded(ui, content);
        });
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);
        // the extra button sits left of the row's buttons; when the translated texts do not fit side by side it gets a row of
        // its own above them (it never touches the "Esc" hint)
        let stacked = extra.is_some_and(|t| !extra_fits(ui, &buttons, t, width));
        if let (true, Some(t)) = (stacked, extra) {
            extra_clicked = ui.add(extra_button(t)).clicked();
        }
        answer = button_row(ui, &buttons);
        if let (false, Some(t)) = (stacked, extra) {
            // left of the row's buttons (drawn after them in the right-to-left row)
            let row = ui.min_rect();
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_max(egui::pos2(row.left(), row.bottom() - BUTTON_H), row.max)).layout(egui::Layout::left_to_right(egui::Align::Center)));
            extra_clicked = child.add(extra_button(t)).clicked();
        }
    });
    // Keys only for the topmost dialog (a confirmation dialog above another one takes them alone)
    if !r.is_top_modal {
        return (answer, extra_clicked);
    }
    // Esc always cancels (an open menu inside closes first); ↩ gives the default answer (`Buttons::default_answer`, not
    // while typing multi-line)
    let close = match closing {
        Closing::Anywhere => clicked_away(&r) || esc_pressed(ctx, &r),
        Closing::EscOnly => esc_pressed(ctx, &r),
        Closing::ButtonsOnly => false,
    };
    if answer == Answer::Open && close {
        answer = Answer::Cancel;
    }
    if answer == Answer::Open {
        if let Some(a) = buttons.default_answer().filter(|_| enter_pressed(ctx, &r)) {
            answer = a;
        }
    }
    (answer, extra_clicked)
}

/// Part of a [`show_scrolling`] dialog the content closure draws.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    /// the content (scrolls when the window is too low)
    Body,
    /// fixed lines above the buttons (always visible)
    Footer,
    /// controls at the right end of the title row (e.g. a template choice that applies to the whole dialog)
    Header,
}

/// Space between a dialog and the window edge.
pub(crate) const SCREEN_GAP: f32 = 24.0;

/// Highest a dialog's inner area may be: the window less a gap on both sides.
fn max_dialog_height(ctx: &egui::Context) -> f32 {
    (ctx.content_rect().height() - 2.0 * SCREEN_GAP - 2.0 * MARGIN).max(160.0)
}

/// Width of a dialog's content: as asked, never wider than the window (a large UI size, a small screen; the dialog's
/// rows then wrap or shorten instead of reaching past the window's edges).
pub fn fit_width(ctx: &egui::Context, width: f32) -> f32 {
    width.min((ctx.content_rect().width() - 2.0 * SCREEN_GAP - 2.0 * MARGIN).max(240.0))
}

/// Like [`show`] for long dialogs: the body scrolls when the window is too low, the footer (`footer_h` high) and the
/// buttons always stay at the bottom; the dialog is never higher than the window. ↩ triggers the main action only
/// when no text field had the keyboard (in a text field ↩ just confirms the field).
pub fn show_scrolling(ctx: &egui::Context, id: &str, title: &str, width: f32, footer_h: f32, content: impl FnMut(&mut egui::Ui, Part), buttons: Buttons) -> Answer {
    show_scrolling_closing(ctx, id, title, width, footer_h, content, buttons, Closing::Anywhere)
}

/// Like [`show_scrolling`]; `closing` says what answers [`Answer::Cancel`]. With [`Closing::EscOnly`] an open menu or a
/// text field takes Esc first (one Esc, one layer), and a click beside the window does nothing.
#[allow(clippy::too_many_arguments)]
pub fn show_scrolling_closing(ctx: &egui::Context, id: &str, title: &str, width: f32, footer_h: f32, mut content: impl FnMut(&mut egui::Ui, Part), buttons: Buttons, closing: Closing) -> Answer {
    let typing = ctx.egui_wants_keyboard_input();
    let max_h = max_dialog_height(ctx);
    let frame = crate::lr::window_frame(MARGIN);
    let mut answer = Answer::Open;
    let width = fit_width(ctx, width);
    let r = egui::Modal::new(egui::Id::unique(("dialog", id))).frame(frame).backdrop_color(Color32::from_black_alpha(150)).show(ctx, |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 6.0;
        let top = ui.cursor().top();
        ui.horizontal(|ui| {
            ui.add(egui::Label::new(egui::RichText::new(crate::tr(title)).font(lr::semibold(15.0)).color(crate::lr::gray(0xee))).truncate());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| content(ui, Part::Header));
        });
        ui.add_space(4.0);
        // below the body: space, separator, space, footer, space, buttons (with the item spacing between them)
        let spacing = ui.spacing().item_spacing.y;
        let below = 8.0 + 1.0 + 4.0 + footer_h + 4.0 + BUTTON_H + 6.0 * spacing;
        let body_h = (max_h - (ui.cursor().top() - top) - below).max(60.0);
        egui::ScrollArea::vertical().id_salt(("dialog-body", id)).max_height(body_h).auto_shrink([false, true]).show(ui, |ui| {
            lr::bounded(ui, |ui| content(ui, Part::Body));
        });
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);
        ui.allocate_ui_with_layout(egui::vec2(width, footer_h), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_size(egui::vec2(width, footer_h));
            content(ui, Part::Footer);
        });
        ui.add_space(4.0);
        answer = button_row(ui, &buttons);
    });
    if !r.is_top_modal {
        return answer;
    }
    let close = match closing {
        Closing::Anywhere => clicked_away(&r) || esc_pressed(ctx, &r),
        Closing::EscOnly => !crate::escape_guard::widget_took(ctx) && esc_pressed(ctx, &r),
        Closing::ButtonsOnly => false,
    };
    if answer == Answer::Open && close {
        answer = Answer::Cancel;
    }
    if answer == Answer::Open && !typing {
        if let Some(a) = buttons.default_answer().filter(|_| enter_pressed(ctx, &r)) {
            answer = a;
        }
    }
    answer
}

fn extra_button(t: &str) -> egui::Button<'static> {
    egui::Button::new(crate::tr(t)).min_size(egui::vec2(90.0, BUTTON_H)).corner_radius(0.0).fill(Color32::TRANSPARENT).stroke(egui::Stroke::new(1.0, crate::lr::FIELD_STROKE()))
}

/// Width of a one-line text at the given size (for the room estimate of the button row).
fn text_width(ui: &egui::Ui, t: &str, small: bool) -> f32 {
    let font = if small { egui::TextStyle::Small } else { egui::TextStyle::Button }.resolve(ui.style());
    ui.painter().layout_no_wrap(t.to_string(), font, Color32::WHITE).size().x
}

/// Whether the extra button fits beside the button row (both estimated from their texts, plus a gap of 16 pt).
fn extra_fits(ui: &egui::Ui, k: &Buttons, extra: &str, width: f32) -> bool {
    const PAD: f32 = 20.0;
    const GAP: f32 = 8.0;
    let default = k.default_answer();
    let mut used = 0.0;
    if let Some((text, _, _)) = k.primary {
        used += (text_width(ui, &crate::tr(text), false) + PAD).max(110.0) + GAP;
        if default == Some(Answer::Primary) {
            used += text_width(ui, "↩", true) + GAP;
        }
    }
    if !k.cancel.is_empty() {
        used += (text_width(ui, &crate::tr(k.cancel), false) + PAD).max(90.0) + GAP;
        let keys = if default == Some(Answer::Cancel) { format!("{} ↩", crate::tr("Esc")) } else { crate::tr("Esc").to_string() };
        used += text_width(ui, &keys, true) + GAP;
    }
    let extra_w = (text_width(ui, &crate::tr(extra), false) + PAD).max(90.0);
    used + extra_w + 16.0 <= width
}

fn button_row(ui: &mut egui::Ui, k: &Buttons) -> Answer {
    let mut a = Answer::Open;
    let default = k.default_answer();
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), BUTTON_H), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if let Some((text, style, active)) = k.primary {
            // Main action: gold with dark text; destructive action outlined in red
            let clicked = match style {
                Style::Normal => lr::main_button_min(ui, text, active, 110.0).clicked(),
                Style::Destructive => {
                    let b = egui::Button::new(egui::RichText::new(crate::tr(text)).strong().color(crate::lr::TEXT_STRONG())).min_size(egui::vec2(110.0, BUTTON_H)).corner_radius(0.0).fill(crate::lr::DANGER_FILL()).stroke(egui::Stroke::new(1.0, RED()));
                    ui.add_enabled(active, b).clicked()
                }
            };
            if clicked {
                a = Answer::Primary;
            }
            if default == Some(Answer::Primary) {
                ui.label(egui::RichText::new("↩").small().color(lr::TEXT_DIM()));
            }
        }
        if k.cancel.is_empty() {
            return;
        }
        // the default cancel button (↩) has a brighter frame: the safe answer is marked like the main action's ↩
        let cancel_default = default == Some(Answer::Cancel);
        let stroke = if cancel_default { egui::Stroke::new(1.0, lr::TEXT_DIM()) } else { egui::Stroke::new(1.0, crate::lr::FIELD_STROKE()) };
        if ui.add(egui::Button::new(crate::tr(k.cancel)).min_size(egui::vec2(90.0, BUTTON_H)).corner_radius(0.0).fill(Color32::TRANSPARENT).stroke(stroke)).clicked() {
            a = Answer::Cancel;
        }
        let keys = if cancel_default { format!("{} ↩", crate::tr("Esc")) } else { crate::tr("Esc").to_string() };
        ui.label(egui::RichText::new(keys).small().color(lr::TEXT_DIM()));
    });
    a
}

/// Short text (one or two sentences).
pub fn text(ui: &mut egui::Ui, t: &str) {
    ui.add(egui::Label::new(egui::RichText::new(crate::menu::i18n::tr_msg(t)).color(lr::TEXT())).wrap());
}

/// Grey hint line (small).
pub fn hint(ui: &mut egui::Ui, t: &str) {
    ui.add(egui::Label::new(egui::RichText::new(crate::menu::i18n::tr_msg(t)).small().color(lr::TEXT_DIM())).wrap());
}

/// "Is being determined …": calm turning spinner and the text beside it (redraws a few times a second, only while shown).
pub fn pending(ui: &mut egui::Ui, t: &str) {
    ui.horizontal(|ui| {
        crate::activity::calm_spinner(ui, 12.0, lr::TEXT_DIM());
        ui.add(egui::Label::new(egui::RichText::new(crate::menu::i18n::tr_msg(t)).small().color(lr::TEXT_DIM())).wrap());
    });
}

/// Yellow warning line (small), e.g. not enough space.
pub fn warning(ui: &mut egui::Ui, t: &str) {
    ui.add(egui::Label::new(egui::RichText::new(crate::menu::i18n::tr_msg(t)).small().color(crate::lr::STATE_WARN())).wrap());
}

/// Grey chip with key figures, e.g. "184 photos · 2.3 GB".
pub fn chip(ui: &mut egui::Ui, t: &str) {
    // air above (not below the text before it): a chip as the last element must not add space before the divider
    ui.add_space(8.0);
    egui::Frame::new().fill(crate::lr::gray(0x2a)).corner_radius(0.0).inner_margin(egui::Margin::symmetric(9, 3)).show(ui, |ui| {
        ui.label(egui::RichText::new(crate::tr(t)).small().color(crate::lr::gray(0xc8)));
    });
}

/// Framed option group.
pub fn options<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.add_space(10.0);
    egui::Frame::new()
        .fill(crate::lr::gray(0x19))
        .stroke(egui::Stroke::new(1.0, crate::lr::gray(0x30)))
        .corner_radius(0.0)
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            add(ui)
        })
        .inner
}

/// One option: toggle + label, below it ONE grey line (always the same height – no jumping).
/// `locked`: reason why the option does not apply (then greyed out, reason instead of explanation).
pub fn option(ui: &mut egui::Ui, on: &mut bool, label: &str, explanation: &str, locked: Option<&str>) -> bool {
    let mut changed = false;
    // disabled: show as off (the stored value stays untouched)
    let mut off = false;
    let on: &mut bool = if locked.is_some() { &mut off } else { on };
    ui.add_enabled_ui(locked.is_none(), |ui| {
        ui.horizontal(|ui| {
            changed = toggle(ui, on);
            if ui.add(egui::Label::new(egui::RichText::new(crate::tr(label)).color(lr::TEXT())).selectable(false).sense(egui::Sense::click())).clicked() {
                *on = !*on;
                changed = true;
            }
        });
        ui.horizontal(|ui| {
            ui.add_space(44.0);
            ui.add(egui::Label::new(egui::RichText::new(crate::tr(locked.unwrap_or(explanation))).small().color(lr::TEXT_DIM())).truncate());
        });
    });
    changed
}

/// Toggle as in the settings.
pub fn toggle(ui: &mut egui::Ui, on: &mut bool) -> bool {
    crate::lr::switch(ui, on)
}

/// Input field (one line) with label above; has focus when opened.
pub fn input(ui: &mut egui::Ui, label: &str, value: &mut String) -> egui::Response {
    ui.label(egui::RichText::new(crate::tr(label)).small().color(lr::TEXT_DIM()));
    let r = crate::lr::edit_field(ui, egui::TextEdit::singleline(value).desired_width(ui.available_width()));
    // the field takes the keyboard when the dialog appears, not again after ↩ ended its input (the dialog's default
    // button needs a free keyboard to answer that ↩)
    let now = ui.ctx().cumulative_pass_nr();
    let appeared = ui.data_mut(|d| d.get_temp::<u64>(r.id).is_none_or(|last| now.saturating_sub(last) > 3));
    ui.data_mut(|d| d.insert_temp(r.id, now));
    if appeared && !r.has_focus() && ui.memory(|m| m.focused().is_none()) {
        r.request_focus();
    }
    r
}

/// Progress: bar, below it the current item (one line, shortened; none when empty) – fixed height.
pub fn progress(ui: &mut egui::Ui, fraction: Option<f32>, current: &str) {
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(egui::vec2(w, 6.0), egui::Sense::hover());
    ui.painter().rect_filled(r, 0.0, crate::lr::gray(0x33));
    match fraction {
        Some(a) => {
            let f = egui::Rect::from_min_size(r.min, egui::vec2(w * a.clamp(0.0, 1.0), r.height()));
            ui.painter().rect_filled(f, 0.0, crate::lr::BLUE());
        }
        None => {
            // indeterminate: moving segment
            let t = ui.input(|i| i.time) as f32;
            let x = r.left() + (t * 0.6).fract() * (w + 80.0) - 80.0;
            let f = egui::Rect::from_x_y_ranges(x.max(r.left())..=(x + 80.0).min(r.right()), r.y_range());
            ui.painter().rect_filled(f, 0.0, crate::lr::BLUE());
            // 25 frames a second are enough for the moving segment (hours of moving to the NAS must not heat the Mac)
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
        }
    }
    // An empty caption leaves no blank line below the bar.
    if current.is_empty() {
        return;
    }
    ui.allocate_ui(egui::vec2(w, 16.0), |ui| {
        ui.add(egui::Label::new(egui::RichText::new(crate::menu::i18n::tr_msg(current)).small().color(lr::TEXT_DIM())).truncate());
    });
}

/// Traffic light of a result.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    Green,
    Yellow,
    Red,
}

/// Result: dot + summary, details collapsed.
pub fn outcome(ui: &mut egui::Ui, status: Verdict, summary: &str, details: &[String]) {
    let c = match status {
        Verdict::Green => crate::lr::STATE_OK(),
        Verdict::Yellow => crate::lr::STATE_WARN(),
        Verdict::Red => RED(),
    };
    ui.horizontal_top(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 16.0), egui::Sense::hover());
        ui.painter().circle_filled(r.center(), 5.0, c);
        ui.add(egui::Label::new(egui::RichText::new(crate::menu::i18n::tr_msg(summary)).color(lr::TEXT())).wrap());
    });
    if !details.is_empty() {
        egui::CollapsingHeader::new(egui::RichText::new(crate::trf!("Details ({a})", a = details.len())).small().color(lr::TEXT_DIM())).id_salt("dialog-details").default_open(false).show(ui, |ui| {
            egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                for d in details {
                    ui.add(egui::Label::new(egui::RichText::new(crate::menu::i18n::tr_msg(d)).small().monospace().color(lr::TEXT_DIM())).wrap());
                }
            });
        });
    }
}

/// A running job that keeps buttons of a dialog locked (see [`blocked`]).
#[derive(Clone, Debug, Default)]
pub struct Running {
    /// what runs, short and already translated ("Abgleich · Pictures (NAS)")
    pub what: String,
    /// running for
    pub since: std::time::Duration,
    /// share done, when the total is known
    pub fraction: Option<f32>,
    /// duration of the last run of the same kind, when known
    pub last: Option<std::time::Duration>,
}

impl Running {
    /// "läuft seit 1 Min. 5 s · noch etwa 40 s": from the progress, otherwise from the last run.
    pub fn timing(&self) -> String {
        let mut hint = crate::trf!("läuft seit {t}", t = duration(self.since));
        match (self.fraction, self.last) {
            (Some(f), _) if f > 0.02 => hint.push_str(&crate::trf!(" · noch etwa {t}", t = duration(self.since.mul_f32((1.0 - f.min(1.0)) / f)))),
            (_, Some(last)) if last > self.since => hint.push_str(&crate::trf!(" · der letzte Lauf dauerte {t}", t = duration(last))),
            (_, Some(last)) => hint.push_str(&crate::trf!(" · länger als der letzte Lauf ({t})", t = duration(last))),
            _ => hint.push_str(&crate::tr(" · Dauer nicht bekannt")),
        }
        hint
    }
}

/// Explains locked buttons: what runs, why the dialog waits for it (`why`, one sentence), since when and how much
/// longer. Refreshes itself every second.
pub fn blocked(ui: &mut egui::Ui, why: &str, r: &Running) {
    outcome(ui, Verdict::Yellow, &crate::trf!("Gerade läuft: {a}. {b}", a = r.what, b = crate::tr(why)), &[]);
    ui.label(egui::RichText::new(r.timing()).small().color(lr::TEXT_DIM()));
    ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
}

/// "3 Min. 12 s" / "45 s" for waiting hints in dialogs.
pub fn duration(d: std::time::Duration) -> String {
    let s = d.as_secs();
    if s >= 60 {
        crate::trf!("{m} Min. {s} s", m = s / 60, s = s % 60)
    } else {
        crate::trf!("{s} s", s = s)
    }
}

/// Number with thousands separator ("45 337" as in the rest of the app: thin space).
pub fn number(n: usize) -> String {
    i18n::format::integer(i18n::language(),n)
}

/// Size in MB/GB with decimal comma.
pub fn size(bytes: u64) -> String {
    i18n::format::size_decimal(i18n::language(),bytes)
}

/// Plural: "1 photo" / "3 photos".
pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", number(n), crate::tr(if n == 1 { one } else { many }))
}

// ───────────────────────────────────────────── App dialogs

impl crate::App {
    /// The export window (`export_window`) and its follow-up steps (folder, "overwrite?"), the same in every module.
    pub(crate) fn export_windows(&mut self, ctx: &egui::Context) {
        if self.show_export {
            self.export_dialog(ctx);
        }
        // folder chosen for a waiting export, "overwrite?" (export_naming_ui.rs)
        self.export_naming_step(ctx);
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ctx: &egui::Context, events: Vec<egui::Event>, lines: usize, field: bool) -> (Answer, egui::Rect) {
        let mut answer = Answer::Open;
        let mut footer = egui::Rect::NOTHING;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
        let mut text = String::new();
        let _ = crate::ui_test::run(ctx, egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
            answer = show_scrolling(
                ui.ctx(),
                "test-scrolling",
                "Test",
                600.0,
                36.0,
                |ui, part| match part {
                    Part::Body => {
                        if field {
                            let r = crate::lr::edit_field(ui, egui::TextEdit::singleline(&mut text));
                            r.request_focus();
                        }
                        for i in 0..lines {
                            ui.label(format!("row {i}"));
                        }
                    }
                    Part::Header => {}
                    Part::Footer => {
                        ui.label("footer");
                        footer = ui.min_rect();
                    }
                },
                Buttons::confirm("OK", true),
            );
        });
        (answer, footer)
    }

    fn key(k: egui::Key) -> egui::Event {
        egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }
    }

    /// A body far higher than the window scrolls; footer and buttons stay inside the window.
    #[test]
    fn long_body_keeps_footer_and_buttons_in_the_window() {
        let ctx = egui::Context::default();
        for _ in 0..3 {
            let (a, footer) = frame(&ctx, vec![], 200, false);
            assert_eq!(a, Answer::Open);
            assert!(footer.is_positive(), "{footer:?}");
            // the buttons sit below the footer: footer + buttons must end above the window's lower edge
            assert!(footer.bottom() + BUTTON_H < 720.0, "{footer:?}");
        }
    }

    /// GitHub 32: the default button of every kind of dialog. ↩ takes the main action, or the safe way out when the
    /// main action is destructive or missing; never a disabled action and never a button that stops running work.
    #[test]
    fn default_button_per_kind() {
        assert_eq!(Buttons::confirm("OK", true).default_answer(), Some(Answer::Primary));
        assert_eq!(Buttons::confirm("OK", false).default_answer(), None);
        assert_eq!(Buttons::destructive("Löschen", true).default_answer(), Some(Answer::Cancel));
        assert_eq!(Buttons::destructive("Löschen", false).default_answer(), None);
        assert_eq!(Buttons::close().default_answer(), Some(Answer::Cancel));
        assert_eq!(Buttons::stop("Abbrechen").default_answer(), None);
        assert_eq!(Buttons { cancel: "", primary: Some(("Fertig", Style::Normal, true)), enter: Enter::Auto }.default_answer(), Some(Answer::Primary));
        assert_eq!(Buttons { cancel: "", primary: Some(("Weg", Style::Destructive, true)), enter: Enter::Auto }.default_answer(), None);
    }

    fn plain(ctx: &egui::Context, events: Vec<egui::Event>, buttons: fn() -> Buttons<'static>, multiline: bool) -> Answer {
        let mut answer = Answer::Open;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
        let mut text = String::new();
        let _ = crate::ui_test::run(ctx, egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
            answer = show(
                ui.ctx(),
                "test-plain",
                "Test",
                WIDTH,
                |ui| {
                    if multiline {
                        let r = ui.add(egui::TextEdit::multiline(&mut text));
                        r.request_focus();
                    }
                },
                buttons(),
            );
        });
        answer
    }

    /// ↩ in a plain dialog: main action, close, the safe button of a destructive one, nothing for a running job and
    /// nothing while a multi-line field keeps the keyboard.
    #[test]
    fn enter_answers_the_default_button() {
        let enter = || vec![key(egui::Key::Enter)];
        for (buttons, want) in [
            (Buttons::close as fn() -> Buttons<'static>, Answer::Cancel),
            (|| Buttons::confirm("OK", true), Answer::Primary),
            (|| Buttons::destructive("Löschen", true), Answer::Cancel),
            (|| Buttons::stop("Abbrechen"), Answer::Open),
        ] {
            let ctx = egui::Context::default();
            plain(&ctx, vec![], buttons, false);
            assert_eq!(plain(&ctx, enter(), buttons, false), want);
        }
        let ctx = egui::Context::default();
        plain(&ctx, vec![], || Buttons::confirm("OK", true), true);
        plain(&ctx, vec![], || Buttons::confirm("OK", true), true);
        assert_eq!(plain(&ctx, enter(), || Buttons::confirm("OK", true), true), Answer::Open);
        // Esc cancels even a running job's dialog
        let ctx = egui::Context::default();
        plain(&ctx, vec![], || Buttons::stop("Abbrechen"), false);
        assert_eq!(plain(&ctx, vec![key(egui::Key::Escape)], || Buttons::stop("Abbrechen"), false), Answer::Cancel);
    }

    /// Esc with a menu open inside a dialog closes only the menu, the next one the dialog; both kinds of dialog.
    #[test]
    fn esc_closes_an_open_menu_before_the_dialog() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
        for scrolling in [false, true] {
            let ctx = egui::Context::default();
            let mut time = 0.0;
            let mut step = |events: Vec<egui::Event>| {
                let (mut answer, mut button) = (Answer::Open, egui::Rect::NOTHING);
                time += 0.1;
                let raw = egui::RawInput { screen_rect: Some(screen), events, time: Some(time), ..Default::default() };
                crate::escape_guard::note(&ctx, &raw);
                let _ = crate::ui_test::run(&ctx, raw, |ui| {
                    let mut combo = |ui: &mut egui::Ui| {
                        button = crate::lr::combo("esc-test").selected_text("A").show_ui(ui, |ui| ui.label("B")).response.rect;
                    };
                    answer = if scrolling {
                        show_scrolling(ui.ctx(), "esc-test", "Test", WIDTH, 20.0, |ui, part| if part == Part::Body { combo(ui) }, Buttons::confirm("OK", true))
                    } else {
                        show(ui.ctx(), "esc-test", "Test", WIDTH, combo, Buttons::confirm("OK", true))
                    };
                });
                (answer, button, egui::Popup::is_any_open(&ctx))
            };
            for _ in 0..3 {
                step(vec![]);
            }
            let pos = step(vec![]).1.center();
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            step(vec![egui::Event::PointerMoved(pos)]);
            step(vec![button(true)]);
            step(vec![button(false)]);
            assert!(step(vec![]).2, "menu open (scrolling {scrolling})");
            assert_eq!(step(vec![key(egui::Key::Escape)]).0, Answer::Open, "scrolling {scrolling}");
            let released = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: false, repeat: false, modifiers: Default::default() };
            assert!(!step(vec![released]).2, "menu closed");
            step(vec![]);
            assert_eq!(step(vec![key(egui::Key::Escape)]).0, Answer::Cancel, "scrolling {scrolling}");
        }
    }

    /// ↩ triggers the main action, Esc cancels; ↩ in a text field only confirms the field.
    #[test]
    fn enter_and_escape() {
        let ctx = egui::Context::default();
        frame(&ctx, vec![], 3, false);
        assert_eq!(frame(&ctx, vec![key(egui::Key::Enter)], 3, false).0, Answer::Primary);
        assert_eq!(frame(&ctx, vec![key(egui::Key::Escape)], 3, false).0, Answer::Cancel);
        let ctx = egui::Context::default();
        frame(&ctx, vec![], 3, true);
        frame(&ctx, vec![], 3, true);
        assert_eq!(frame(&ctx, vec![key(egui::Key::Enter)], 3, true).0, Answer::Open);
    }
}
