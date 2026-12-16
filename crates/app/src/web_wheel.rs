//! Browser wheel events as egui's (the device comes from the page, `demo/wheel-kind.js`).

/// A browser wheel event as egui's: unit, delta and device. `src` is what the page decided (wheel-kind.js). Pixels stay
/// pixels (a notch is 100 in Chrome/Safari, which is what scrolls lists at the browser's own pace); only the device
/// changes, because the views decide by it (a wheel zooms the photo, a trackpad swipe pans it).
pub fn wheel_event(mode: u32, src: &str, delta: egui::Vec2) -> (egui::MouseWheelUnit, egui::Vec2, egui::MouseWheelSource) {
    use egui::{MouseWheelSource as S, MouseWheelUnit as U};
    let source = match src {
        "wheel" => S::Wheel,
        "trackpad" => S::Trackpad,
        _ => S::Unknown,
    };
    match (mode, source) {
        (1, _) => (U::Line, delta, source),
        (2, _) => (U::Page, delta, source),
        _ => (U::Point, delta, source),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{MouseWheelSource as S, MouseWheelUnit as U};

    #[test]
    fn wheel_in_pixels_keeps_its_pixels_and_is_a_wheel() {
        assert_eq!(wheel_event(0, "wheel", egui::vec2(0.0, -100.0)), (U::Point, egui::vec2(0.0, -100.0), S::Wheel));
    }

    #[test]
    fn trackpad_and_unknown_stay_in_points() {
        assert_eq!(wheel_event(0, "trackpad", egui::vec2(3.0, 4.0)), (U::Point, egui::vec2(3.0, 4.0), S::Trackpad));
        assert_eq!(wheel_event(0, "", egui::vec2(0.0, 100.0)), (U::Point, egui::vec2(0.0, 100.0), S::Unknown));
    }

    #[test]
    fn lines_and_pages_keep_their_unit() {
        assert_eq!(wheel_event(1, "wheel", egui::vec2(0.0, 3.0)).0, U::Line);
        assert_eq!(wheel_event(2, "wheel", egui::vec2(0.0, 1.0)).0, U::Page);
    }
}
