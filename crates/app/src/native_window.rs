//! The windows of the app as the system knows them, for what egui does not pass on: the layer and its colour space, the
//! monitor a window is on, the list of monitors. UI thread only.

#[cfg(not(target_family = "wasm"))]
use eframe::egui::{Pos2, Rect, Vec2};

/// Which window of the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Which {
    Main,
    /// `second_window.rs`
    Second,
}

#[cfg(not(target_family = "wasm"))]
impl Which {
    fn viewport(self) -> eframe::egui::ViewportId {
        match self {
            Which::Main => eframe::egui::ViewportId::ROOT,
            Which::Second => crate::second_window::viewport_id(),
        }
    }

    /// The window, while it exists.
    pub fn window(self) -> Option<std::sync::Arc<winit::window::Window>> {
        eframe::viewport_window(self.viewport())
    }

    /// Where it is on the desktop (`external_screen::desktop`): the outer top left, the inner size (as it is asked for
    /// again). Wayland tells no place: in the middle of its screen.
    pub fn frame(self) -> Option<Rect> {
        let w = self.window()?;
        let unit = unit(&w);
        let size = Vec2::new(w.inner_size().width as f32, w.inner_size().height as f32) / unit;
        match w.outer_position() {
            Ok(p) => Some(Rect::from_min_size(Pos2::new(p.x as f32, p.y as f32) / unit, size)),
            Err(_) => w.current_monitor().map(|m| Rect::from_center_size(monitor_rect(&m).center(), size)),
        }
    }

    /// Moves it there ([`Self::frame`]).
    pub fn put(self, frame: Rect) {
        let Some(w) = self.window() else { return };
        if cfg!(target_os = "macos") {
            w.set_outer_position(winit::dpi::LogicalPosition::new(frame.min.x, frame.min.y));
            let _ = w.request_inner_size(winit::dpi::LogicalSize::new(frame.width(), frame.height()));
        } else {
            w.set_outer_position(winit::dpi::PhysicalPosition::new(frame.min.x.round() as i32, frame.min.y.round() as i32));
            let _ = w.request_inner_size(winit::dpi::PhysicalSize::new(frame.width().round() as u32, frame.height().round() as u32));
        }
    }

    /// Full screen on the screen `id`, also where a window cannot be placed (Wayland).
    #[cfg(not(target_os = "macos"))]
    pub fn fill(self, id: u32) {
        let Some(w) = self.window() else { return };
        let monitor = w.available_monitors().find(|m| crate::external_screen::monitor_id(m) == id);
        w.set_fullscreen(Some(winit::window::Fullscreen::Borderless(monitor)));
    }
}

/// Pixels per unit of the desktop.
#[cfg(not(target_family = "wasm"))]
fn unit(w: &winit::window::Window) -> f32 {
    if cfg!(target_os = "macos") { w.scale_factor() as f32 } else { 1.0 }
}

/// A monitor on the desktop.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn monitor_rect(m: &winit::monitor::MonitorHandle) -> Rect {
    let unit = if cfg!(target_os = "macos") { m.scale_factor() as f32 } else { 1.0 };
    let (p, s) = (m.position(), m.size());
    Rect::from_min_size(Pos2::new(p.x as f32, p.y as f32) / unit, Vec2::new(s.width as f32, s.height as f32) / unit)
}

#[cfg(target_family = "wasm")]
impl Which {
    pub fn frame(self) -> Option<eframe::egui::Rect> {
        None
    }

    pub fn put(self, _frame: eframe::egui::Rect) {}
}
