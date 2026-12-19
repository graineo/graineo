//! When the scroll bar of a side panel's main scroll room shows (left and right trays, zones, darkroom, print).
//!
//! The bar keeps its own band at the panel's inner edge (`panel_zones::edge_bar`; the room it takes is always
//! reserved, nothing moves): it only fades. It shows while something happens – the pointer is over the panel, the
//! content scrolls (wheel, trackpad, keys, a reveal), the bar is dragged – and when a tray first shows with more
//! content than fits; after [`HOLD_S`] of rest it fades out over [`FADE_S`] (user, 18.12.2026: "the bar keeps the room
//! it needs, it is only hidden while nobody scrolls or hovers"). Content that fits never gets a bar.
//!
//! One owner of the state: [`Bar`] per scroll room in the context's temp data. No idle repaint: during the rest one
//! `request_repaint_after` for the start of the fade, frames only while it fades.
//!
//! Test hook `GRAINEO_SCROLLBAR_SHOW=hover|scroll|fade|off` (with `GRAINEO_DATA_DIR`): every panel bar with content to
//! scroll shows as hovered (wide), as while scrolling (thin, full), halfway through its fade, or faded out
//! (screenshots of the fleeting states).

use egui::Rect;

/// Rest after the last activity before the bar fades: long enough to find and grab the bar after a scroll (one
/// glance from the content to the edge), short enough that it is gone when the eye is back on the controls; about
/// what macOS waits with its overlay bars.
pub const HOLD_S: f64 = 0.9;
/// Length of the fade: soft, without a lingering ghost.
pub const FADE_S: f64 = 0.25;

#[derive(Clone, Copy)]
struct Bar {
    /// time of the last activity
    active: f64,
    /// offset of the last frame
    off: f32,
}

/// How a bar is to be drawn this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// opacity factor 0 … 1 (0: not drawn)
    pub alpha: f32,
    /// drawn wide as under the pointer (test hook)
    pub wide: bool,
}

fn forced() -> Option<&'static str> {
    let v = crate::sections::test_hooks::var("GRAINEO_SCROLLBAR_SHOW")?;
    ["hover", "scroll", "fade", "off"].into_iter().find(|k| *k == v.trim())
}

/// Opacity `since` seconds after the last activity (1 during the rest, then down to 0 over the fade).
pub fn opacity(since: f64) -> f32 {
    if since <= HOLD_S {
        1.0
    } else {
        (1.0 - (since - HOLD_S) / FADE_S).clamp(0.0, 1.0) as f32
    }
}

/// The look of bar `id` of the panel `panel` (its scroll room, on `layer`) scrolled by `off`; `busy`: the bar is
/// hovered or dragged. Call once per frame while the room has content to scroll.
pub fn look(ctx: &egui::Context, id: egui::Id, panel: Rect, layer: egui::LayerId, off: f32, busy: bool) -> Look {
    let now = ctx.input(|i| i.time);
    let inside = ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| panel.contains(p) && ctx.layer_id_at(p).is_none_or(|l| l == layer));
    // first sight: flash once
    let last = ctx.data(|d| d.get_temp::<Bar>(id)).unwrap_or(Bar { active: now, off });
    let active = if inside || busy || (off - last.off).abs() > 0.01 { now } else { last.active };
    ctx.data_mut(|d| d.insert_temp(id, Bar { active, off }));
    match forced() {
        Some("hover") => return Look { alpha: 1.0, wide: true },
        Some("scroll") => return Look { alpha: 1.0, wide: false },
        Some("fade") => return Look { alpha: opacity(HOLD_S + FADE_S / 2.0), wide: false },
        Some(_) => return Look { alpha: 0.0, wide: false },
        None => {}
    }
    // frames only while needed: one wake-up at the end of the rest, then every frame of the fade
    let since = now - active;
    if since < HOLD_S {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(HOLD_S - since + 0.005));
    } else if since < HOLD_S + FADE_S {
        ctx.request_repaint();
    }
    Look { alpha: opacity(since), wide: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_rests_then_fades_out() {
        assert_eq!(opacity(0.0), 1.0);
        assert_eq!(opacity(HOLD_S), 1.0);
        assert!((opacity(HOLD_S + FADE_S / 2.0) - 0.5).abs() < 1e-4);
        assert!(opacity(HOLD_S + FADE_S) < 1e-4);
        assert_eq!(opacity(10.0), 0.0);
    }
}
