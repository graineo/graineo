//! Who has the keyboard: the app, a text field, or a window above the app.
//!
//! One answer for every key chain (`App::shortcuts`, `workspace_shortcuts`, `darkroom_shortcuts`, the menu commands in
//! `run_cmd`), so a key never acts behind a window and never takes a text field's key away:
//! - a window above the app ([`window_above`]: an egui modal or the preferences) keeps every key for itself;
//! - a menu shortcut pressed while typing belongs to the text ([`menu_route`]): on macOS the menu bar takes ⌘Z, ⌘⌫ and
//!   ⌘A before the text field sees them, so they are handed back to it as key events of the next frame
//!   ([`forward`], [`input`]); commands that would change photos are dropped.

use crate::menu::Cmd;
use eframe::egui;
use std::sync::Mutex;

/// A window above the app has the keyboard: an egui modal, or the preferences (a window of their own, not a modal).
pub(crate) fn window_above(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.top_modal_layer().is_some()) || crate::prefs::opened()
}

/// Who a menu command meets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Holder {
    /// nothing above the app, no text field
    App,
    /// a text field has the focus and the command came from its key (⌘ held)
    Text,
    /// the import window: its photos can be selected, nothing behind it acts
    Import,
    /// another window above the app
    Window,
}

pub(crate) fn holder(ctx: &egui::Context, import_open: bool) -> Holder {
    // a menu entry chosen with the mouse while a field still has the focus is meant for the photo; only a shortcut
    // (⌘ held) is the text's
    if ctx.text_edit_focused() && ctx.input(|i| i.modifiers.command) {
        Holder::Text
    } else if import_open {
        Holder::Import
    } else if window_above(ctx) {
        Holder::Window
    } else {
        Holder::App
    }
}

/// What becomes of a menu command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    Run,
    /// hand the key back to the text field
    Key(egui::Modifiers, egui::Key),
    Drop,
}

/// ⌘ (Ctrl on Windows and Linux) as egui's text fields expect it.
fn command() -> egui::Modifiers {
    if cfg!(target_os = "macos") {
        egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND
    } else {
        egui::Modifiers::CTRL | egui::Modifiers::COMMAND
    }
}

pub(crate) fn menu_route(cmd: Cmd, holder: Holder) -> Route {
    use crate::command_area::{changes_photos, global};
    match holder {
        Holder::App => Route::Run,
        Holder::Text => match cmd {
            Cmd::Undo => Route::Key(command(), egui::Key::Z),
            Cmd::Redo => Route::Key(command() | egui::Modifiers::SHIFT, egui::Key::Z),
            Cmd::TrashSelected => Route::Key(command(), egui::Key::Backspace),
            Cmd::SelectAll => Route::Key(command(), egui::Key::A),
            _ if changes_photos(cmd) => Route::Drop,
            _ => Route::Run,
        },
        Holder::Import if matches!(cmd, Cmd::SelectAll | Cmd::SelectNone) => Route::Run,
        Holder::Import | Holder::Window => {
            if global(cmd) {
                Route::Run
            } else {
                Route::Drop
            }
        }
    }
}

static FORWARDED: Mutex<Vec<(egui::Modifiers, egui::Key)>> = Mutex::new(Vec::new());

/// Hand a key to egui as an ordinary key event of the next frame (the widgets of this frame may already be drawn).
pub(crate) fn forward(ctx: &egui::Context, modifiers: egui::Modifiers, key: egui::Key) {
    FORWARDED.lock().unwrap_or_else(|e| e.into_inner()).push((modifiers, key));
    ctx.request_repaint();
}

/// Call from the raw input hook: adds the keys handed back since the last frame.
pub(crate) fn input(raw: &mut egui::RawInput) {
    for (modifiers, key) in std::mem::take(&mut *FORWARDED.lock().unwrap_or_else(|e| e.into_inner())) {
        for pressed in [true, false] {
            raw.events.push(egui::Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_keeps_its_keys() {
        assert!(matches!(menu_route(Cmd::Undo, Holder::Text), Route::Key(m, egui::Key::Z) if m.command && !m.shift));
        assert!(matches!(menu_route(Cmd::Redo, Holder::Text), Route::Key(m, egui::Key::Z) if m.command && m.shift));
        assert!(matches!(menu_route(Cmd::TrashSelected, Holder::Text), Route::Key(m, egui::Key::Backspace) if m.command));
        assert!(matches!(menu_route(Cmd::SelectAll, Holder::Text), Route::Key(_, egui::Key::A)));
        for cmd in [Cmd::RotateLeft, Cmd::RotateRight, Cmd::AutoTone, Cmd::PasteSettings, Cmd::ResetSettings, Cmd::SelectNone, Cmd::VirtualCopy, Cmd::Pick] {
            assert_eq!(menu_route(cmd, Holder::Text), Route::Drop, "{cmd:?}");
        }
        for cmd in [Cmd::Settings, Cmd::Quit, Cmd::Shortcuts, Cmd::CopyPhoto, Cmd::Print, Cmd::Import] {
            assert_eq!(menu_route(cmd, Holder::Text), Route::Run, "{cmd:?}");
        }
    }

    #[test]
    fn a_window_above_lets_only_global_commands_through() {
        for cmd in [Cmd::Undo, Cmd::Redo, Cmd::TrashSelected, Cmd::RotateLeft, Cmd::AutoTone, Cmd::PasteSettings, Cmd::SelectAll, Cmd::Grid, Cmd::Print, Cmd::Darkroom] {
            assert_eq!(menu_route(cmd, Holder::Window), Route::Drop, "{cmd:?}");
        }
        for cmd in [Cmd::Settings, Cmd::Quit, Cmd::Shortcuts, Cmd::UiLarger] {
            assert_eq!(menu_route(cmd, Holder::Window), Route::Run, "{cmd:?}");
        }
        assert_eq!(menu_route(Cmd::SelectAll, Holder::Import), Route::Run);
        assert_eq!(menu_route(Cmd::Undo, Holder::Import), Route::Drop);
    }

    #[test]
    fn the_app_runs_everything() {
        for cmd in crate::menu::all_commands() {
            assert_eq!(menu_route(cmd, Holder::App), Route::Run, "{cmd:?}");
        }
    }

    #[test]
    fn forwarded_keys_arrive_once() {
        let ctx = egui::Context::default();
        forward(&ctx, command(), egui::Key::Z);
        let mut raw = egui::RawInput::default();
        input(&mut raw);
        assert_eq!(raw.events.len(), 2);
        let mut raw = egui::RawInput::default();
        input(&mut raw);
        assert!(raw.events.is_empty());
    }
}
