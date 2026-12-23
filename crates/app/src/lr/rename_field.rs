//! A name edited in place (a chapter title in the grid and in the fach ORDNEN, the name of a snapshot): the state the
//! owner keeps while the field is open, and the one rule of how it begins and ends.
//!
//! The field takes the keyboard in its first frame with the whole old name selected (typing replaces it). ↩ and
//! leaving the field keep the text, Esc drops it. The editing also ends when the field does not have the keyboard any
//! more without having said so (another widget took it in the same frame), and it is stale when the field was not drawn
//! for a frame (its row scrolled away, its fach was closed): the owner asks [`RenameField::stale`] before drawing.
//!
//! The owner draws the `TextEdit` itself (the places differ in font and margins) and hands the response to
//! [`RenameField::step`].

use eframe::egui;

/// The state of one open name field.
pub struct RenameField {
    /// what is being named (chapter, snapshot)
    pub id: i64,
    pub text: String,
    /// the undo step that made the named thing a moment ago (its time, `undo_order::tick`): the first name given joins
    /// that step instead of being one of its own
    pub joins: Option<u64>,
    /// the field has taken the keyboard and selected the text
    focused: bool,
    /// the last frame the field was drawn in
    drawn: Option<u64>,
}

/// What the field asks for after a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenameStep {
    Editing,
    /// keep [`RenameField::text`]
    Commit,
    /// leave the name as it was
    Cancel,
}

impl RenameField {
    pub fn new(id: i64, text: impl Into<String>) -> RenameField {
        RenameField { id, text: text.into(), joins: None, focused: false, drawn: None }
    }

    /// The first name of something made by the undo step of time `stamp`.
    pub fn joining(mut self, stamp: Option<u64>) -> RenameField {
        self.joins = stamp;
        self
    }

    /// Was the field open and then not drawn for a frame? Then it is not shown again: the owner ends the editing.
    pub fn stale(&self, ctx: &egui::Context) -> bool {
        self.drawn.is_some_and(|d| d + 1 < ctx.cumulative_frame_nr())
    }

    /// After the `TextEdit` with `field` was drawn (response `r`): focus and selection in the first frame, then how
    /// the editing goes on.
    pub fn step(&mut self, ui: &egui::Ui, field: egui::Id, r: &egui::Response) -> RenameStep {
        self.drawn = Some(ui.ctx().cumulative_frame_nr());
        if !self.focused {
            r.request_focus();
            select_all(ui.ctx(), field, &self.text);
            self.focused = true;
            return RenameStep::Editing;
        }
        let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if esc {
            RenameStep::Cancel
        } else if enter || !r.has_focus() {
            RenameStep::Commit
        } else {
            RenameStep::Editing
        }
    }
}

/// Select the whole text of the text field `field`: typing replaces it, an arrow key keeps it.
pub fn select_all(ctx: &egui::Context, field: egui::Id, text: &str) {
    let mut st = egui::text_edit::TextEditState::load(ctx, field).unwrap_or_default();
    let end = egui::text::CCursor::new(text.chars().count());
    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), end)));
    st.store(ctx, field);
}
