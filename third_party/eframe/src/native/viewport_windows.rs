//! graineo: the native window of each viewport, for what egui has no name for (colour space of the layer, monitor of
//! the window, list of monitors). Only on the thread of the event loop; weak, so nothing here keeps a window alive.

use std::cell::RefCell;
use std::sync::{Arc, Weak};

use egui::ViewportId;
use winit::window::Window;

thread_local! {
    static WINDOWS: RefCell<Vec<(ViewportId, Weak<Window>)>> = const { RefCell::new(Vec::new()) };
}

/// A window was created for `id`.
pub(crate) fn note(id: ViewportId, window: &Arc<Window>) {
    WINDOWS.with_borrow_mut(|w| {
        w.retain(|(i, window)| *i != id && window.strong_count() > 0);
        w.push((id, Arc::downgrade(window)));
    });
}

/// The window of a viewport, while it exists.
pub fn viewport_window(id: ViewportId) -> Option<Arc<Window>> {
    WINDOWS.with_borrow(|w| w.iter().find(|(i, _)| *i == id).and_then(|(_, window)| window.upgrade()))
}
