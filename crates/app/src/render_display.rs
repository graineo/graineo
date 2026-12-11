//! Everything the window derives from a finished 8-bit render of the open photo, prepared on the worker that
//! rendered it: the RGBA image for the texture, the clipping mask (J), the pixels the photo shows through its frame
//! (histogram, scopes, probes), the histogram and the small live thumbnail. The UI thread only uploads textures
//! (`App::apply_rendered`); before, these steps took 28–40 ms of it per slider step.

use std::sync::Arc;

use develop::geometry::Frame;
use egui::{Color32, ColorImage};

use crate::photo_point::ShownPixels;

/// Edge of the live thumbnail shown in the grid and filmstrip while a slider is dragged (`App::live_thumb`).
pub const LIVE_THUMB_EDGE: usize = 512;

/// A render of the open photo, ready for the display.
pub struct DisplayRender {
    pub width: usize,
    pub height: usize,
    /// the render itself (8-bit RGB of the whole unturned frame), shared with ⌘C, the floating grounds and the scopes
    pub rgb: Arc<Vec<u8>>,
    /// the RGBA image of the photo texture
    pub image: ColorImage,
    /// clipping mask: blown highlights red, crushed shadows blue
    pub clip: ColorImage,
    /// what the photo shows: upright, straightened, cropped
    pub shown: ShownPixels,
    /// histogram per channel of `shown`
    pub hist: [Vec<u32>; 3],
    /// the live thumbnail through the frame, only for a render asked for while a slider is dragged (otherwise the
    /// thumbnail is reduced from the render in the background, `App::thumb_from_render`)
    pub thumb: Option<ColorImage>,
}

impl DisplayRender {
    /// Prepares a render of `width` × `height` taken through `frame` (on the worker, never on the UI thread) with the
    /// picture of a slider dragged with ⌥ in effect for its settings (`reveal`, [`develop::reveal::effective`]); `live_thumb`: with the live thumbnail. A slider dragged with ⌥ whose picture is
    /// a mapping of the finished pixels ([`develop::reveal::display_rgb8`]) changes the photo texture only: histogram,
    /// scopes and the clipping mask keep the real picture.
    pub fn build(rgb: Vec<u8>, width: usize, height: usize, frame: &Frame, live_thumb: bool, reveal: develop::reveal::Reveal) -> Self {
        let rgb = Arc::new(rgb);
        // independent of each other, so side by side: each takes 2–10 ms on a preview, one after the other they added
        // 17–26 ms between a slider step and the picture (side by side 11–16 ms)
        let ((shown, hist), (clip, (image, thumb))) = rayon::join(
            || {
                let shown = ShownPixels::of(rgb.clone(), width, height, frame);
                let hist = crate::shown_histogram(&shown);
                (shown, hist)
            },
            || {
                rayon::join(
                    || clipping_mask(&rgb, width, height),
                    || rayon::join(|| ColorImage::from_rgb([width, height], develop::reveal::display_rgb8(reveal, &rgb).as_deref().unwrap_or(&rgb)), || live_thumb.then(|| crate::frame_thumb(&rgb, width, height, frame, LIVE_THUMB_EDGE))),
                )
            },
        );
        DisplayRender { width, height, rgb, image, clip, shown, hist, thumb }
    }
}

/// Clipping mask as in common photo apps (J): blown highlights red, crushed shadows blue.
pub fn clipping_mask(rgb: &[u8], width: usize, height: usize) -> ColorImage {
    let pixels = rgb
        .chunks_exact(3)
        .map(|p| {
            if p.iter().any(|&v| v >= 254) {
                Color32::from_rgb(255, 40, 40)
            } else if p.iter().all(|&v| v <= 1) {
                Color32::from_rgb(40, 90, 255)
            } else {
                Color32::TRANSPARENT
            }
        })
        .collect();
    ColorImage { size: [width, height], source_size: egui::vec2(width as f32, height as f32), pixels }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepared_render_matches_the_direct_steps() {
        let (w, h) = (37, 23);
        let rgb: Vec<u8> = (0..w * h * 3).map(|i| ((i * 7919) % 256) as u8).collect();
        let frame = Frame::from_settings(&develop::Settings::default(), w, h, 1);
        let d = DisplayRender::build(rgb.clone(), w, h, &frame, true, develop::reveal::Reveal::Off);
        assert_eq!(d.image.pixels, ColorImage::from_rgb([w, h], &rgb).pixels);
        assert_eq!(d.clip.pixels.iter().filter(|c| **c == Color32::from_rgb(255, 40, 40)).count(), rgb.chunks_exact(3).filter(|p| p.iter().any(|&v| v >= 254)).count());
        assert_eq!(d.hist[1].iter().sum::<u32>() as usize, w * h);
        assert_eq!(*d.rgb, rgb);
        assert!(d.thumb.is_some());
        assert!(DisplayRender::build(rgb.clone(), w, h, &frame, false, develop::reveal::Reveal::Off).thumb.is_none());
        // ⌥ on exposure: the texture shows the clipped pixels only, histogram and mask stay those of the photo
        let r = DisplayRender::build(rgb.clone(), w, h, &frame, false, develop::reveal::Reveal::HighlightClip);
        assert_eq!(r.hist, d.hist);
        assert_eq!(r.clip.pixels, d.clip.pixels);
        assert!(r.image.pixels.iter().all(|c| [c.r(), c.g(), c.b()].iter().all(|&v| v == 0 || v == 255)));
        assert_ne!(r.image.pixels, d.image.pixels);
    }
}
