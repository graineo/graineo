//! Saving the open photo while it stays open. Before, a change of the open photo reached the library only when another
//! photo was opened or the app quit through its own path (`App::on_exit`, the close request). When the process ended
//! any other way – "Beenden" from the Dock or a logout ending the app through AppKit without the window's close
//! request, a crash, a forced quit – the last photo's change was lost without a word, while its developed previews
//! (written right away) already showed it.
//!
//! Now a change is saved shortly after the last edit ([`DELAY`] without a further change, never while the pointer is
//! held down, e.g. while dragging a slider). Only an actual difference to the state saved last is written, so an
//! unchanged photo costs nothing.

/// Quiet time after the last change before it is saved (seconds).
pub const DELAY: f64 = 1.0;
/// How often the open photo is compared with its saved state (seconds; the comparison clones its settings).
pub const CHECK_EVERY: f64 = 0.25;

/// When the open photo got its unsaved change (the same change seen again keeps the time).
#[derive(Default)]
pub struct AutoSave {
    /// first moment the current unsaved state was seen, and that state
    seen: Option<(f64, crate::Settings)>,
    last_check: f64,
    /// tests: no saving after a quiet moment (to check the other ways a change is saved)
    #[cfg(test)]
    pub paused: bool,
}

impl AutoSave {
    /// Is it time to save? `unsaved`: the open photo's settings now when they differ from the saved state (else
    /// `None`); `busy`: the pointer is held down (a slider is being dragged). Called every frame; compares at most every
    /// [`CHECK_EVERY`] seconds.
    pub fn due(&mut self, now: f64, busy: bool, unsaved: impl FnOnce() -> Option<crate::Settings>) -> bool {
        #[cfg(test)]
        if self.paused {
            return false;
        }
        if now - self.last_check < CHECK_EVERY && now >= self.last_check {
            return false;
        }
        self.last_check = now;
        let Some(state) = unsaved() else {
            self.seen = None;
            return false;
        };
        match &self.seen {
            Some((_, s)) if *s == state => {}
            _ => self.seen = Some((now, state)),
        }
        let since = self.seen.as_ref().map_or(now, |(t, _)| *t);
        if busy || now - since < DELAY {
            return false;
        }
        self.seen = None;
        true
    }
}

impl crate::App {
    /// Index of the open photo's entry, found by its image id (the stable identity), not only by the index the list had
    /// when it was opened.
    pub(crate) fn current_entry(&self) -> Option<usize> {
        let c = self.current.as_ref()?;
        if self.entries.get(c.index).is_some_and(|e| e.image == c.image) {
            return Some(c.index);
        }
        self.entries.iter().position(|e| e.image == c.image)
    }

    /// The open photo's settings, when they differ from the state saved (or read) last.
    pub(crate) fn current_unsaved(&self) -> Option<crate::Settings> {
        let e = &self.entries[self.current_entry()?];
        if !e.loaded {
            return None;
        }
        let now = crate::sidecar_settings(&e.settings);
        let same = self.saved.get(&e.image).is_some_and(|(s, m)| *s == now && *m == e.meta);
        (!same).then_some(now)
    }

    /// Every frame: save the open photo shortly after its last change (see the module).
    pub(crate) fn autosave(&mut self, ctx: &eframe::egui::Context) {
        let now = ctx.input(|i| i.time);
        let busy = ctx.input(|i| i.pointer.any_down());
        let mut a = std::mem::take(&mut self.autosave);
        let due = a.due(now, busy, || self.current_unsaved());
        self.autosave = a;
        if due {
            self.save_current();
        }
        if self.autosave.seen.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(CHECK_EVERY));
        }
    }

    /// A change of the open photo not saved yet goes to the library now (before the list is rebuilt, the photo is
    /// closed or the app ends).
    pub(crate) fn save_if_unsaved(&mut self) {
        if self.current_unsaved().is_some() {
            self.save_current();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_after_a_quiet_moment_never_while_dragging() {
        let mut a = AutoSave::default();
        let changed = crate::Settings { monochrome: true, ..Default::default() };
        assert!(!a.due(0.0, false, || None), "nothing changed");
        assert!(!a.due(1.0, false, || Some(changed.clone())), "just changed");
        assert!(!a.due(1.5, false, || Some(changed.clone())), "still within the quiet time");
        assert!(!a.due(2.1, true, || Some(changed.clone())), "pointer held down");
        assert!(a.due(2.4, false, || Some(changed.clone())), "quiet long enough");
        // another change restarts the quiet time
        let other = crate::Settings { exposure: 0.5, ..changed.clone() };
        assert!(!a.due(3.0, false, || Some(changed.clone())));
        assert!(!a.due(3.5, false, || Some(other.clone())));
        assert!(!a.due(4.0, false, || Some(other.clone())));
        assert!(a.due(4.6, false, || Some(other.clone())));
        // checks are rate-limited
        assert!(!a.due(4.65, false, || panic!("compared too often")));
    }
}
