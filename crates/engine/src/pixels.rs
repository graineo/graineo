//! A small 8-bit picture as plain data, for results of the engine that the interface shows as a texture (overlays,
//! previews): serialisable, so that it can cross a message boundary (web version), unlike a texture image of the interface (`render_display::pixels_image` makes one).

use serde::{Deserialize, Serialize};

/// 8-bit RGBA picture, premultiplied alpha, rows from the top.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pixels {
    pub size: [usize; 2],
    /// `size[0] · size[1] · 4` bytes
    #[serde(with = "crate::frame::bulk")]
    pub rgba: Vec<u8>,
}

impl Pixels {
    /// Opaque picture from 8-bit RGB.
    pub fn from_rgb(size: [usize; 2], rgb: &[u8]) -> Self {
        let mut rgba = Vec::with_capacity(size[0] * size[1] * 4);
        for p in rgb.chunks_exact(3) {
            rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
        }
        Pixels { size, rgba }
    }
}

/// Rotates an RGB image by `q` quarter turns clockwise ([`raw::rgb8::rotate`], the one pixel rotation).
pub fn rotate_rgb(w: usize, h: usize, rgb: Vec<u8>, q: u8) -> (usize, usize, Vec<u8>) {
    if q % 4 == 0 {
        return (w, h, rgb);
    }
    let Some(img) = image::RgbImage::from_raw(w as u32, h as u32, rgb) else { return (0, 0, Vec::new()) };
    let img = raw::rgb8::rotate(img, q);
    (img.width() as usize, img.height() as usize, img.into_raw())
}

