//! The one owner of the hover preview in the photo: what the image shows while the pointer rests on a preset tile or
//! on a step of the history (and, through the same two calls, on a look or a film).
//!
//! The lists never touch the preview themselves. A list *reports* what its hovered row would look like
//! ([`App::report_hover`]: the sections draw in any order, in any tray, side or zone); at the start of the next frame
//! [`App::resolve_hover`] takes the last report of the frame and turns it into the one `Job::HoverRender` and
//! `hover_preset`, or ends the preview when no list reports any more. [`App::show_hover`] and [`App::end_hover`] are
//! the one place that sends the job and sets the state, used by the looks, films and the darkroom as well.

use develop::Settings;
use engine::jobs::Job;

use crate::App;

/// Who asked for the preview (the last report of a frame wins; no list depends on the order the others are drawn in).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HoverSource {
    /// a tile of the presets
    Preset,
    /// a step of the history of the open photo
    HistoryStep,
    /// a snapshot of the open photo (`snapshots_card.rs`)
    Snapshot,
}

/// The reports of one frame and whether the preview in the image is the one this owner started.
#[derive(Default)]
pub(crate) struct HoverWish {
    reported: Option<(HoverSource, Settings)>,
    /// the preview shown now came from a report (a look or a film that owns it is left alone)
    owns: bool,
}

impl App {
    /// A list reports the state of its hovered row (`None`: nothing of it is hovered). Only a report with a state
    /// counts; the absence of any report ends the preview.
    pub(crate) fn report_hover(&mut self, source: HoverSource, state: Option<Settings>) {
        if let Some(s) = state {
            self.hover_wish.reported = Some((source, s));
        }
    }

    /// The start of a frame: apply the last report of the previous one, or end what the reports had started.
    pub(crate) fn resolve_hover(&mut self, ctx: &eframe::egui::Context) {
        let wish = self.hover_wish.reported.take();
        // never a preview from a fast preview too rough to be shown
        match wish.map(|(_, s)| s).filter(|s| !self.derived_waits(s)) {
            Some(s) => {
                self.show_hover(s);
                self.hover_wish.owns = true;
                // the rows stop reporting when the pointer leaves: look again to end the preview
                ctx.request_repaint();
            }
            None if self.hover_wish.owns => {
                self.hover_wish.owns = false;
                // a look or a film hovered at the same time keeps its preview
                if !self.film_hover {
                    self.hover_preset = None;
                }
            }
            None => {}
        }
    }

    /// Show `state` in the photo: one superseding `Job::HoverRender` (small, replaced by the next one) unless it is the
    /// state already shown or on its way.
    pub(crate) fn show_hover(&mut self, state: Settings) {
        if self.hover_preset.as_ref() == Some(&state) {
            return;
        }
        if let Some(c) = &self.current {
            self.worker.send(Job::HoverRender { index: c.index, id: c.loaded.doc(), stand: c.loaded.previews.stand, settings: state.clone(), supersede: true });
        }
        self.hover_preset = Some(state);
    }

    /// The hover preview ends: the photo shows its own state again.
    pub(crate) fn end_hover(&mut self) {
        self.hover_preset = None;
        self.film_hover = false;
        self.hover_wish.owns = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The last report of a frame wins, whichever list was drawn first; without a report the preview ends once.
    #[test]
    fn last_report_wins_and_silence_ends_the_preview() {
        let ctx = eframe::egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let _app_lock = crate::ui_test::app_lock();
        let mut app = App::new(&cc);
        let a = Settings { exposure: 0.5, ..Settings::default() };
        let b = Settings { exposure: -0.5, ..Settings::default() };
        app.report_hover(HoverSource::HistoryStep, Some(a.clone()));
        app.report_hover(HoverSource::Preset, Some(b.clone()));
        app.resolve_hover(&ctx);
        assert_eq!(app.hover_preset, Some(b));
        // a frame without any report: the preview ends
        app.resolve_hover(&ctx);
        assert_eq!(app.hover_preset, None);
        // a look that owns the preview is not ended by silence of the lists
        app.hover_preset = Some(a.clone());
        app.film_hover = true;
        app.resolve_hover(&ctx);
        assert_eq!(app.hover_preset, Some(a));
    }
}
