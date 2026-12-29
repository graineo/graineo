//! Solo mode of the section headers (user, 03.12.2026): one switch for all panels (Settings → Interface, the menu ⋮
//! and the right-click menu of every section header; stored as `sectionSolo` in `settings.json`, default off, owned by
//! `sections::runtime`). While it is on, opening a section closes the other sections of its group – the surface it
//! lies on: its tray in this view, a zone, a field alone, the groups of a tool such as the mask corrections
//! (`sections::model::Group`; since 1.8.0 a zone is a group of its own, before it was the section's tray) – as a
//! change of the model, so sections not drawn right now close as well; a click on the open one closes it as always.
//! The header clicked stays where it is on screen: while the sections above it close, the panel's scroll offset
//! follows ([`keep_in_place`]), as far as the panel can scroll. The offset is set absolutely by the tray's scroll
//! area (`sections::host::TrayHost`, [`take_held_offset`]): a relative scroll delta reaches egui's animated scroll
//! area only frames later, and correcting each frame by the whole distance seen again stacked those late deltas –
//! the header and the content below it swung up and down by 10 to 120 points for the whole time it was held (report on
//! 1.8.0-test.8, `section_scroll_test`). Every side panel with sections scrolls in such an area, the library's
//! left panel too ([`sections::host::TrayHost::list`](crate::sections::host::TrayHost::list)).
//!
//! ⌘-click on a header (all open / all closed) stays what it is: an explicit command for the whole group. "All
//! closed" fits the mode anyway; "all open" opens them all without switching the mode off, and the next single
//! opening closes the others again.

use std::cell::{Cell, RefCell};

use eframe::egui;

/// Is the solo mode on (the model, `sections::runtime`; test switch `GRAINEO_SECTION_SOLO=0|1`)?
pub fn on() -> bool {
    crate::sections::runtime::solo()
}

/// Switch the solo mode on or off and keep the choice.
pub fn set(on: bool) {
    crate::sections::runtime::set_solo(on);
}

/// The header that keeps its place on screen: its id, the top it keeps, until when (time).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Anchor {
    id: egui::Id,
    top: f32,
    until: f64,
}

/// How long the clicked header is held in place: the closing sections animate for about a fifth of a second.
const HOLD_S: f64 = 0.6;

thread_local! {
    static ANCHOR: RefCell<Option<Anchor>> = const { RefCell::new(None) };
    /// the correction the held header asked for while its tray's content was drawn this frame ([`keep_in_place`])
    static WANTED: Cell<Option<f32>> = const { Cell::new(None) };
}

/// Section `id` was opened in solo mode (the others of its group were closed in the model, `sections::runtime::
/// open_solo`): its header (now at `top`) keeps its place while they close.
pub fn opened(ctx: &egui::Context, id: egui::Id, top: f32) {
    let until = ctx.input(|i| i.time) + HOLD_S;
    ANCHOR.with(|a| *a.borrow_mut() = Some(Anchor { id, top, until }));
    ctx.request_repaint();
}

/// Scroll correction for the header `id` drawn at `top` now: how far the content has to move down so that the header
/// stands where it was clicked (0 when it is not the held header or the time is over).
fn correction(anchor: Option<Anchor>, id: egui::Id, top: f32, now: f64) -> f32 {
    match anchor {
        Some(a) if a.id == id && now <= a.until && (a.top - top).abs() > 0.5 => a.top - top,
        _ => 0.0,
    }
}

/// Keep the header `id` (its row drawn at `top`) at its place on screen while the sections above it close: the
/// correction is handed to the scroll area of its tray ([`take_held_offset`]), which shows the next frame at the
/// offset that puts the header back. A panel scrolled to its top cannot follow (there is nothing above to scroll back
/// to); the header moves up then.
pub fn keep_in_place(ui: &egui::Ui, id: egui::Id, top: f32) {
    if !ANCHOR.with(|a| a.borrow().is_some_and(|a| a.id == id)) {
        return;
    }
    let now = ui.input(|i| i.time);
    // held long enough: let go. Asking for the next frame below without an end kept the window drawing at full rate
    // for as long as the section opened last was on screen.
    if ANCHOR.with(|a| a.borrow().is_some_and(|a| now > a.until)) {
        ANCHOR.with(|a| *a.borrow_mut() = None);
        return;
    }
    let d = ANCHOR.with(|a| correction(*a.borrow(), id, top, now));
    if crate::sections::test_hooks::on("GRAINEO_TRAY_TRACE") {
        eprintln!("solo-hold t {now:.3} top {top:.1} d {d:.1}");
    }
    if d != 0.0 {
        WANTED.with(|w| w.set(Some(d)));
    }
    ui.ctx().request_repaint();
}

/// A scroll area that holds headers in place begins to draw its content: a correction asked for elsewhere (outside
/// any such area) is dropped.
pub fn begin_held_area() {
    WANTED.with(|w| w.set(None));
}

/// The scroll area whose content was drawn at offset `drawn` ends, its content scrolling up to `max`: the offset for
/// its next frame that puts the held header back where it was clicked (`None`: no header of its content asked for
/// one). Absolute, so a correction is never applied twice, whenever egui shows it.
pub fn take_held_offset(drawn: f32, max: f32) -> Option<f32> {
    WANTED.with(|w| w.take()).map(|d| held_offset(drawn, d, max))
}

/// The offset that moves the content down by `d` from offset `drawn`, within the scroll range `0..=max`: egui shows
/// an offset set beyond the range for one frame and clamps it in the next – asked for again, the header jumped by
/// that rest frame after frame (a panel scrolled to its bottom, a section below the header closing).
fn held_offset(drawn: f32, d: f32, max: f32) -> f32 {
    (drawn - d).min(max).max(0.0)
}

thread_local! {
    /// test only: where the headers outside any zone were drawn (memory key → header row, frame)
    #[cfg(test)]
    static HEADS: RefCell<std::collections::HashMap<String, (egui::Rect, u64)>> = Default::default();
}

/// Test only: the header of section `memory_key` was drawn at `rect` in frame `frame`.
#[cfg(test)]
pub fn note_head_for_test(memory_key: &str, rect: egui::Rect, frame: u64) {
    HEADS.with(|h| h.borrow_mut().insert(memory_key.to_string(), (rect, frame)));
}

/// Test only: where the header of section `memory_key` was drawn last, and in which frame.
#[cfg(test)]
pub fn head_for_test(memory_key: &str) -> Option<(egui::Rect, u64)> {
    HEADS.with(|h| h.borrow().get(memory_key).copied())
}

/// The entry "Solo-Modus" with a tick, for the menus of the section headers. Returns: switched.
pub fn menu_item(ui: &mut egui::Ui) -> bool {
    let on = on();
    let clicked = crate::lr::menu_item_check(ui, crate::tr("Solo-Modus"), on);
    if clicked {
        set(!on);
    }
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u32) -> egui::Id {
        egui::Id::new(n)
    }

    #[test]
    fn the_clicked_header_is_held_while_the_others_close() {
        let a = Some(Anchor { id: id(10), top: 300.0, until: 2.0 });
        assert_eq!(correction(a, id(10), 260.0, 1.0), 40.0, "moved up 40: the content goes down 40");
        assert_eq!(correction(a, id(10), 300.2, 1.0), 0.0, "in place");
        assert_eq!(correction(a, id(11), 260.0, 1.0), 0.0, "another header");
        assert_eq!(correction(a, id(10), 260.0, 2.5), 0.0, "time over");
    }

    /// The window comes to rest once the header was held long enough (it drew without a pause until another section
    /// was opened or the header left the screen).
    #[test]
    fn holding_a_header_ends() {
        let ctx = egui::Context::default();
        let frame = |time: f64, open: bool| {
            let input = egui::RawInput { time: Some(time), ..Default::default() };
            let out = ctx.run_ui(input, |ui| {
                if open {
                    opened(ui.ctx(), id(10), 300.0);
                }
                keep_in_place(ui, id(10), 300.0);
            });
            out.viewport_output.values().map(|v| v.repaint_delay).min().unwrap()
        };
        for n in 0..5 {
            frame(n as f64 * 0.1, false); // egui's own first frames
        }
        assert_eq!(frame(1.0, true), std::time::Duration::ZERO, "held: the next frame follows at once");
        assert_eq!(frame(1.3, false), std::time::Duration::ZERO, "still held");
        for n in 0..3 {
            frame(1.0 + HOLD_S + 0.1 + n as f64 * 0.1, false);
        }
        assert!(frame(3.0, false) > std::time::Duration::from_secs(1), "let go: no further frame asked for");
    }

    /// The held header's correction is an absolute offset: seen again before it is shown (egui shows a scroll delta
    /// frames later), it gives the same offset instead of adding the same distance once more.
    #[test]
    fn the_held_offset_is_absolute() {
        // drawn at 230, the header 40 points above its place: the next frame at 190
        assert_eq!(held_offset(230.0, 40.0, 500.0), 190.0);
        // the same frame seen twice (the correction not shown yet): still 190, not 150
        assert_eq!(held_offset(230.0, 40.0, 500.0), held_offset(230.0, 40.0, 500.0));
        // never above the top
        assert_eq!(held_offset(20.0, 40.0, 500.0), 0.0);
        // never below the bottom: the content shrank below the room, the header one point too low stays there
        assert_eq!(held_offset(0.0, -1.0, 0.0), 0.0);
        assert_eq!(held_offset(100.0, -30.0, 120.0), 120.0);
        begin_held_area();
        assert_eq!(take_held_offset(100.0, 500.0), None, "nothing asked");
        WANTED.with(|w| w.set(Some(-10.0)));
        assert_eq!(take_held_offset(100.0, 500.0), Some(110.0));
        assert_eq!(take_held_offset(100.0, 500.0), None, "taken once");
    }
}
