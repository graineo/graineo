//! Who already took the Escape key of this frame before the app's shortcut chains see it.
//!
//! egui leaves a focused text field on Esc in `begin_pass` and popups, "?" cards and the filmstrip filter close
//! themselves while they are drawn – the app's key chains (`App::shortcuts`, `darkroom_shortcuts`) run before
//! that and would otherwise also take the next layer away (e.g. jump to the grid). One Esc, one layer.
//!
//! Test aid `GRAINEO_ESC_TRACE=1` (with `GRAINEO_DATA_DIR`): every effect of Esc as one line `esc: <layer>` on stderr.

use std::sync::OnceLock;

fn id() -> egui::Id {
    egui::Id::unique("escape-guard-widget")
}

const TEXT_FIELD: &str = "text field";

/// Called from the raw input hook, before egui handles the frame's input (the focus is still the last frame's).
pub fn note(ctx: &egui::Context, raw: &egui::RawInput) {
    let esc = raw.events.iter().any(|e| matches!(e, egui::Event::Key { key: egui::Key::Escape, pressed: true, .. }));
    let owner = if esc { crate::main_focus::esc_owner(ctx) } else { None };
    if let Some(what) = owner {
        trace(what);
    }
    ctx.data_mut(|d| d.insert_temp(id(), owner));
}

/// The widget layer that takes Esc in this frame, if any.
pub(crate) fn widget_owner(ctx: &egui::Context) -> Option<&'static str> {
    if ctx.text_edit_focused() {
        Some(TEXT_FIELD)
    } else if ctx.any_popup_open() || egui::Popup::is_any_open(ctx) {
        Some("popup")
    } else if crate::help::card_open(ctx) {
        Some("help card")
    } else if crate::strip_filter::any_open(ctx) {
        Some("filmstrip filter")
    } else {
        None
    }
}

/// Did a text field, popup, card or filter take this frame's Esc? Then the app's chains leave it alone.
pub fn widget_took(ctx: &egui::Context) -> bool {
    took(ctx).is_some()
}

/// Did a popup, card or filter take this frame's Esc? Without text fields: Esc in a field of a dialog cancels the
/// dialog.
pub fn layer_took(ctx: &egui::Context) -> bool {
    took(ctx).is_some_and(|what| what != TEXT_FIELD)
}

fn took(ctx: &egui::Context) -> Option<&'static str> {
    if !ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        return None;
    }
    ctx.data(|d| d.get_temp::<Option<&'static str>>(id())).flatten()
}

fn trace_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("GRAINEO_DATA_DIR").is_some() && std::env::var("GRAINEO_ESC_TRACE").is_ok_and(|v| v == "1"))
}

/// Test aid: one line per effect of Esc.
pub fn trace(layer: &str) {
    if trace_on() {
        eprintln!("esc: {layer}");
    }
}

/// A view layer over the single photo that Esc ends (each also has its own key).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewLayer {
    Loupe,
    Measure,
    Compare,
    Before,
    CameraJpeg,
}

/// Which of these view layers are on.
#[derive(Clone, Copy, Default)]
pub struct ViewFlags {
    pub loupe: bool,
    pub measure: bool,
    pub compare: bool,
    pub before: bool,
    pub camera_jpeg: bool,
}

impl ViewLayer {
    /// The innermost layer that is on (the one the next Esc ends).
    pub fn top(f: ViewFlags) -> Option<Self> {
        [(f.loupe, Self::Loupe), (f.measure, Self::Measure), (f.compare, Self::Compare), (f.before, Self::Before), (f.camera_jpeg, Self::CameraJpeg)].into_iter().find(|(on, _)| *on).map(|(_, l)| l)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Loupe => "loupe (O)",
            Self::Measure => "measuring field (M)",
            Self::Compare => "before/after comparison (Y)",
            Self::Before => "before (⇧V)",
            Self::CameraJpeg => "camera JPEG (⇧R)",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One Esc, one layer: each Esc takes exactly the innermost view layer away, the others stay.
    #[test]
    fn esc_ends_one_view_layer_at_a_time() {
        let all = ViewFlags { loupe: true, measure: true, compare: true, before: true, camera_jpeg: true };
        let mut f = all;
        let mut order = Vec::new();
        while let Some(l) = ViewLayer::top(f) {
            order.push(l);
            match l {
                ViewLayer::Loupe => f.loupe = false,
                ViewLayer::Measure => f.measure = false,
                ViewLayer::Compare => f.compare = false,
                ViewLayer::Before => f.before = false,
                ViewLayer::CameraJpeg => f.camera_jpeg = false,
            }
        }
        assert_eq!(order, [ViewLayer::Loupe, ViewLayer::Measure, ViewLayer::Compare, ViewLayer::Before, ViewLayer::CameraJpeg]);
        let table = [
            (ViewFlags::default(), None),
            (ViewFlags { compare: true, ..Default::default() }, Some(ViewLayer::Compare)),
            (ViewFlags { compare: true, loupe: true, ..Default::default() }, Some(ViewLayer::Loupe)),
            (ViewFlags { before: true, ..Default::default() }, Some(ViewLayer::Before)),
            (ViewFlags { camera_jpeg: true, ..Default::default() }, Some(ViewLayer::CameraJpeg)),
            (ViewFlags { measure: true, camera_jpeg: true, ..Default::default() }, Some(ViewLayer::Measure)),
        ];
        for (flags, want) in table {
            assert_eq!(ViewLayer::top(flags), want);
        }
    }

    /// Esc that a widget layer takes (here: an open popup) is noted, so the app's chains leave it alone.
    #[test]
    fn esc_with_an_open_popup_belongs_to_the_popup() {
        let ctx = egui::Context::default();
        let esc = egui::RawInput { events: vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }], ..Default::default() };
        note(&ctx, &esc);
        let _ = ctx.run_ui(esc.clone(), |_| {});
        assert!(!widget_took(&ctx), "nothing open: Esc is free");
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique("hilfe-offen"), egui::Id::new("card")));
        note(&ctx, &esc);
        ctx.begin_pass(esc);
        assert!(widget_took(&ctx), "a help card is open: Esc closes only the card");
        let _ = ctx.end_pass();
    }
}
