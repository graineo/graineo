//! Keeps the scroll position of a side panel while its content is briefly replaced by a placeholder.
//!
//! When the photo on screen is opened again (binning switch, reload) or another photo loads, the Edit panel draws
//! only a short "loading" line for a few frames. egui clamps the scroll offset to the content height, so the whole
//! panel jumped back to the top and stayed there once the controls returned. While the content is transient, the
//! panel is padded to the height of the last real content; the offset survives and the controls come back where
//! they were. Real changes of the content (collapsing a section, another tool) are not padded.

use eframe::egui;

/// Pure rule: height of the padding to add and the remembered height for the next frame.
/// `remembered`: content height of the last real frame; `now`: height drawn this frame.
pub fn pad(remembered: Option<f32>, now: f32, transient: bool) -> (f32, Option<f32>) {
    if transient {
        let target = remembered.unwrap_or(now);
        ((target - now).max(0.0), remembered)
    } else {
        (0.0, Some(now))
    }
}

/// Runs `add_contents` inside a scroll area and pads the content as described above. `transient` is asked after
/// drawing (the content decides it, e.g. by drawing a placeholder).
pub fn scope<R>(ui: &mut egui::Ui, key: &str, add_contents: impl FnOnce(&mut egui::Ui) -> (R, bool)) -> R {
    let top = ui.min_rect().top();
    let (r, transient) = add_contents(ui);
    let id = egui::Id::new(("scroll-hold", key));
    let remembered = ui.ctx().data(|d| d.get_temp::<f32>(id));
    let now = ui.min_rect().bottom() - top;
    // Test hook (own data folder only): `GRAINEO_PANEL_HEIGHT=1` prints the content height whenever it changes
    if !transient && crate::env::var_os("GRAINEO_DATA_DIR").is_some() && crate::env::var_os("GRAINEO_PANEL_HEIGHT").is_some() && remembered.is_none_or(|h| (h - now).abs() > 0.5) {
        eprintln!("panel-height {key} {now:.0}");
    }
    let (extra, keep) = pad(remembered, now, transient);
    if extra > 0.0 {
        ui.allocate_space(egui::vec2(0.0, extra));
    }
    if let Some(h) = keep {
        ui.ctx().data_mut(|d| d.insert_temp(id, h));
    }
    r
}

/// Test hook `GRAINEO_SIDEBAR_SCROLL=<points>`: scroll offset for the first draw of a panel with real content only
/// (`ready`), held for its first 4 s; afterwards the panel scrolls normally, so a test can show that the position survives later frames.
pub fn first_offset(ui: &egui::Ui, key: &str, ready: bool) -> Option<f32> {
    if !ready {
        return None;
    }
    let px = crate::env::var("GRAINEO_SIDEBAR_SCROLL").ok()?.parse::<f32>().ok()?;
    // held for the first 4 s after the content is ready: the panel grows while sections finish their layout, and an
    // offset set on the very first frame was clamped to the shorter content
    let id = egui::Id::new(("scroll-hold-test", key));
    let now = ui.ctx().input(|i| i.time);
    let since = ui.ctx().data_mut(|d| *d.get_temp_mut_or_insert_with::<f64>(id, || now));
    if now - since > 4.0 {
        return None;
    }
    ui.ctx().request_repaint();
    Some(px)
}

#[cfg(test)]
mod tests {
    use super::pad;

    #[test]
    fn placeholder_keeps_height() {
        // real content 1800, then a loading line of 20: padded to 1800, remembered height unchanged
        let (_, m) = pad(None, 1800.0, false);
        assert_eq!(m, Some(1800.0));
        let (extra, m) = pad(m, 20.0, true);
        assert_eq!(extra, 1780.0);
        assert_eq!(m, Some(1800.0));
        // controls back: no padding, new height remembered
        assert_eq!(pad(m, 1750.0, false), (0.0, Some(1750.0)));
    }

    /// Smallest and final scroll offset of a tall panel at its top while a trackpad swipe and its momentum push past
    /// the start (natural scrolling: positive y moves the content down, i.e. towards the top).
    fn swipe_past_top(rubber_band: bool) -> (f32, f32) {
        use eframe::egui::{self, Event, MouseWheelSource, MouseWheelUnit, RawInput, TouchPhase};
        let ctx = egui::Context::default();
        ctx.global_style_mut(|s| {
            if rubber_band {
                s.spacing.scroll.kinetic.rubber_band = true;
            } else {
                crate::lr::hard_edges(&mut s.spacing.scroll);
            }
        });
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 400.0));
        let wheel = |phase, source| Event::MouseWheel { unit: MouseWheelUnit::Point, delta: egui::vec2(0.0, 40.0), phase, source, modifiers: egui::Modifiers::NONE };
        let (mut min, mut last) = (f32::MAX, 0.0);
        for frame in 0..60 {
            let mut events = vec![Event::PointerMoved(egui::pos2(150.0, 200.0))];
            match frame {
                1 => events.push(wheel(TouchPhase::Start, MouseWheelSource::Trackpad)),
                2..=5 => events.push(wheel(TouchPhase::Move, MouseWheelSource::Trackpad)),
                6 => events.push(wheel(TouchPhase::End, MouseWheelSource::Trackpad)),
                7..=12 => events.push(wheel(TouchPhase::Move, MouseWheelSource::Momentum)),
                _ => {}
            }
            let input = RawInput { time: Some(frame as f64 / 60.0), predicted_dt: 1.0 / 60.0, screen_rect: Some(screen), events, ..Default::default() };
            let mut offset = None;
            let _ = ctx.run_ui(input, |ui| {
                let out = egui::ScrollArea::vertical().id_salt("panel").auto_shrink([false; 2]).show(ui, |ui| {
                    ui.allocate_space(egui::vec2(200.0, 2000.0));
                });
                offset.get_or_insert(out.state.unclamped_offset().y);
            });
            if let Some(y) = offset {
                min = min.min(y);
                last = y;
            }
        }
        (min, last)
    }

    /// The cause of the bouncing panel (report on 1.6.0): egui's rubber band lets a trackpad swipe push a panel that is
    /// already at its top past it, and springs it back. With the app's scroll style it stands still at 0.
    #[test]
    fn panel_stops_hard_at_top() {
        let (min, last) = swipe_past_top(true);
        assert!(min < -10.0, "egui's default should overscroll here, got {min}");
        assert_eq!(last, 0.0);
        assert_eq!(swipe_past_top(false), (0.0, 0.0));
    }

    #[test]
    fn real_shrink_is_not_padded() {
        // collapsing a section is a real change: no padding
        assert_eq!(pad(Some(1800.0), 600.0, false), (0.0, Some(600.0)));
        // nothing remembered yet: nothing to pad
        assert_eq!(pad(None, 20.0, true), (0.0, None));
    }
}
