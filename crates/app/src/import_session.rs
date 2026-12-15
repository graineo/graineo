//! The import session (concept "Import/Export", sections 6, 10 and 19, step 3): **one** owner of the source being read
//! and of everything chosen for it – counts (new / already there / at another place), template, mode, target, the
//! settings of this import, the chosen photos and the hints. The import tray and the import window are two views of the
//! same session: the window opens the tray's session instead of reading the source again, and the tray keeps showing
//! the session (and the history) while the window is open.
//!
//! Running work never belongs to the session: an import is started through the import service
//! (`LibraryView::import_start`), which owns the order; window, tray and activity only show it.
//!
//! A new source replaces the session's contents (the source is read again); the session itself lives as long as the
//! library view. Closing the window keeps the session and only drops what belongs to the window's run (its result).
//!
//! Transition rule while the window shows a running import of its own (progress, then the result): the tray shows the
//! same session but does not change it (source, template and quick import are dimmed); the history stays usable.

/// What the session needs to know about its state when the window closes.
pub(crate) trait WindowState {
    /// The window is closed: forget the window's run (its order and result) and the window-only view state.
    fn window_closed(&mut self);
    /// The window shows the progress of its own order (not finished yet): the session must not change under it.
    fn window_busy(&self) -> bool;
}

/// The one import session of the library view, shared by tray and window.
pub(crate) struct Session<T> {
    state: Option<T>,
    /// the import window shows the session
    window: bool,
}

impl<T> Default for Session<T> {
    fn default() -> Self {
        Self { state: None, window: false }
    }
}

impl<T: WindowState> Session<T> {
    /// Is the import window shown?
    pub fn window_open(&self) -> bool {
        self.window && self.state.is_some()
    }

    /// The session as the window sees it (`None` without a window).
    pub fn window(&self) -> Option<&T> {
        self.state.as_ref().filter(|_| self.window)
    }

    pub fn window_mut(&mut self) -> Option<&mut T> {
        if self.window {
            self.state.as_mut()
        } else {
            None
        }
    }

    /// The window shows a running order of its own.
    pub fn window_busy(&self) -> bool {
        self.window().is_some_and(T::window_busy)
    }

    /// Take the session out (tests); [`Self::put`] gives it back. The window flag stays.
    #[cfg(test)]
    pub fn take(&mut self) -> Option<T> {
        self.state.take()
    }

    /// Give the session back after a frame (or build it: the tray's first frame).
    pub fn put(&mut self, state: T) {
        self.state = Some(state);
    }

    /// Take the session for the window's frame (`None` without a window).
    pub fn take_window(&mut self) -> Option<T> {
        if self.window {
            self.state.take()
        } else {
            None
        }
    }

    /// A new session (another source, a drop, a selection of a viewed folder) shown in the window; it replaces the
    /// current one.
    pub fn open(&mut self, state: T) {
        self.state = Some(state);
        self.window = true;
    }

    /// Show the current session in the window ("Sichten …", menu "Importieren …"). False: there is none yet.
    pub fn show_window(&mut self) -> bool {
        self.window = self.state.is_some();
        self.window
    }

    /// Close the window; the session stays (the tray goes on with it).
    pub fn close_window(&mut self) {
        if std::mem::take(&mut self.window) {
            if let Some(s) = self.state.as_mut() {
                s.window_closed();
            }
        }
    }

    /// Close the window after it was taken for a frame ([`Self::take_window`]) and give the session back.
    pub fn put_closed(&mut self, mut state: T) {
        if std::mem::take(&mut self.window) {
            state.window_closed();
        }
        self.state = Some(state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default, Debug, PartialEq)]
    struct Fake {
        source: &'static str,
        order: Option<u32>,
        finished: bool,
        closed: u32,
    }

    impl WindowState for Fake {
        fn window_closed(&mut self) {
            self.order = None;
            self.finished = false;
            self.closed += 1;
        }
        fn window_busy(&self) -> bool {
            self.order.is_some() && !self.finished
        }
    }

    #[test]
    fn the_window_opens_the_trays_session_instead_of_reading_again() {
        let mut s = Session::default();
        assert!(!s.show_window(), "no session: nothing to show");
        s.put(Fake { source: "card", ..Default::default() });
        assert!(s.window().is_none() && !s.window_open());
        assert!(s.show_window());
        assert_eq!(s.window().map(|f| f.source), Some("card"));
        // tray and window take turns on the very same state
        let mut tray = s.take().unwrap();
        tray.source = "camera";
        s.put(tray);
        assert_eq!(s.window().map(|f| f.source), Some("camera"));
    }

    #[test]
    fn closing_the_window_keeps_the_session_but_forgets_its_run() {
        let mut s = Session::default();
        s.open(Fake { source: "folder", order: Some(7), finished: true, ..Default::default() });
        let w = s.take_window().unwrap();
        s.put_closed(w);
        let f = s.take().unwrap();
        assert_eq!((f.source, f.order, f.finished, f.closed), ("folder", None, false, 1));
        s.put(f);
        // closing twice does nothing more
        s.close_window();
        assert_eq!(s.take().unwrap().closed, 1);
    }

    #[test]
    fn the_window_is_busy_only_with_its_own_running_order() {
        let mut s = Session::default();
        s.put(Fake { order: Some(1), ..Default::default() });
        assert!(!s.window_busy(), "without a window the order belongs to the service only");
        s.show_window();
        assert!(s.window_busy());
        s.window_mut().unwrap().finished = true;
        assert!(!s.window_busy());
    }

    #[test]
    fn a_new_source_replaces_the_session() {
        let mut s = Session::default();
        s.put(Fake { source: "card", ..Default::default() });
        s.open(Fake { source: "drop", ..Default::default() });
        assert_eq!(s.window().map(|f| f.source), Some("drop"));
        assert!(s.take_window().is_some() && s.take_window().is_none());
    }
}
