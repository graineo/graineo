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

    /// The picture turned by `q` quarter turns clockwise.
    pub fn turned(&self, q: u8) -> Self {
        let [w, h] = self.size;
        let size = if q % 2 == 1 { [h, w] } else { [w, h] };
        let mut rgba = Vec::with_capacity(self.rgba.len());
        for y in 0..size[1] {
            for x in 0..size[0] {
                let (sx, sy) = match q % 4 {
                    0 => (x, y),
                    1 => (y, h - 1 - x),
                    2 => (w - 1 - x, h - 1 - y),
                    _ => (w - 1 - y, x),
                };
                rgba.extend_from_slice(&self.rgba[(sy * w + sx) * 4..][..4]);
            }
        }
        Pixels { size, rgba }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same turn as that of photos ([`rotate_rgb`]).
    #[test]
    fn pictures_turn_like_photos() {
        let (w, h) = (3, 2);
        let rgb: Vec<u8> = (0..w * h * 3).map(|v| v as u8).collect();
        let p = Pixels::from_rgb([w, h], &rgb);
        for q in 0..4 {
            let (tw, th, turned) = rotate_rgb(w, h, rgb.clone(), q);
            assert_eq!(p.turned(q), Pixels::from_rgb([tw, th], &turned), "{q} quarter turns");
        }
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

