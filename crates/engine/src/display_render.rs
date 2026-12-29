//! Everything the window derives from a finished 8-bit render of the open photo, prepared on the worker that
//! rendered it: the RGBA picture for the texture, the clipping mask (J), the pixels the photo shows through its frame
//! (histogram, scopes, probes), the histogram and the small live thumbnail. The interface only uploads textures;
//! before, these steps took 28–40 ms of the UI thread per slider step.

use std::sync::Arc;

use develop::geometry::Frame;

use crate::pixels::Pixels;
use crate::shown_pixels::ShownPixels;

/// Edge of the live thumbnail shown in the grid and filmstrip while a slider is dragged.
pub const LIVE_THUMB_EDGE: usize = 512;

/// A render of the open photo, ready for the display.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct DisplayRender {
    pub width: usize,
    pub height: usize,
    /// the render itself (8-bit RGB of the whole unturned frame), shared with ⌘C, the floating grounds and the scopes
    #[serde(with = "crate::frame::bulk")]
    pub rgb: Arc<Vec<u8>>,
    /// the RGBA picture of the photo texture
    pub image: Pixels,
    /// clipping mask: blown highlights red, crushed shadows blue
    pub clip: Pixels,
    /// what the photo shows: upright, straightened, cropped
    pub shown: ShownPixels,
    /// histogram per channel of `shown`
    pub hist: [Vec<u32>; 3],
    /// the live thumbnail through the frame, only for a render asked for while a slider is dragged (otherwise the
    /// thumbnail is reduced from the render in the background, `App::thumb_from_render`)
    pub thumb: Option<Pixels>,
    /// the settings ask for the neural denoising and the render was made without it (its image is not there yet): not
    /// the photo as set, so nothing made from it is stored
    #[serde(default)]
    pub lacks_ai: bool,
}

impl DisplayRender {
    /// Prepares a render of `width` × `height` taken through `frame` (on the worker, never on the UI thread) with the
    /// picture of a slider dragged with ⌥ in effect for its settings (`reveal`, [`develop::reveal::effective`]);
    /// `live_thumb`: with the live thumbnail. A slider dragged with ⌥ whose picture is a mapping of the finished pixels
    /// ([`develop::reveal::display_rgb8`]) changes the photo texture only: histogram, scopes and the clipping mask keep
    /// the real picture.
    pub fn build(rgb: Vec<u8>, width: usize, height: usize, frame: &Frame, live_thumb: bool, reveal: develop::reveal::Reveal) -> Self {
        let rgb = Arc::new(rgb);
        // independent of each other, so side by side: each takes 2–10 ms on a preview, one after the other they added
        // 17–26 ms between a slider step and the picture (side by side 11–16 ms)
        let ((shown, hist), (clip, (image, thumb))) = rayon::join(
            || {
                let shown = ShownPixels::of(rgb.clone(), width, height, frame);
                let hist = shown_histogram(&shown);
                (shown, hist)
            },
            || {
                rayon::join(
                    || clipping_mask(&rgb, width, height),
                    || rayon::join(|| Pixels::from_rgb([width, height], develop::reveal::display_rgb8(reveal, &rgb).as_deref().unwrap_or(&rgb)), || live_thumb.then(|| frame_thumb(&rgb, width, height, frame, LIVE_THUMB_EDGE))),
                )
            },
        );
        DisplayRender { width, height, rgb, image, clip, shown, hist, thumb, lacks_ai: false }
    }
}

/// Clipping mask as in common photo apps (J): blown highlights red, crushed shadows blue, the rest transparent.
pub fn clipping_mask(rgb: &[u8], width: usize, height: usize) -> Pixels {
    let mut rgba = Vec::with_capacity(width * height * 4);
    for p in rgb.chunks_exact(3) {
        rgba.extend_from_slice(&if p.iter().any(|&v| v >= 254) {
            [255, 40, 40, 255]
        } else if p.iter().all(|&v| v <= 1) {
            [40, 90, 255, 255]
        } else {
            [0, 0, 0, 0]
        });
    }
    Pixels { size: [width, height], rgba }
}

/// Histogram per channel of what the photo shows.
pub fn shown_histogram(px: &ShownPixels) -> [Vec<u32>; 3] {
    let mut h: [Vec<u32>; 3] = std::array::from_fn(|_| vec![0; 256]);
    px.for_each(|_, p| {
        h[0][p[0] as usize] += 1;
        h[1][p[1] as usize] += 1;
        h[2][p[2] as usize] += 1;
    });
    h
}

/// 8-bit grey of the area outside the photo, as the export fills it (`develop::geometry::OUTSIDE_U16` = 0x2020).
pub const OUTSIDE_GRAY: u8 = 0x20;

/// Small picture of what the photo shows through `frame` (longest edge `edge`).
pub fn frame_thumb(rgb: &[u8], w: usize, h: usize, frame: &Frame, edge: usize) -> Pixels {
    let small = downscale_rgb(rgb, w, h, edge * 2);
    let [sw, sh] = small.size;
    let k = (edge as f32 / frame.w.max(frame.h)).min(1.0);
    let (tw, th) = (((frame.w * k).round() as usize).max(1), ((frame.h * k).round() as usize).max(1));
    let mut rgba = Vec::with_capacity(tw * th * 4);
    for y in 0..th {
        for x in 0..tw {
            let p = frame.to_src([(x as f32 + 0.5) / tw as f32, (y as f32 + 0.5) / th as f32]);
            // outside the photo (margins of a correction, a crop over the edge): the grey of the export
            if p[0] < -1.0 || p[1] < -1.0 || p[0] > frame.sw + 1.0 || p[1] > frame.sh + 1.0 {
                rgba.extend_from_slice(&[OUTSIDE_GRAY, OUTSIDE_GRAY, OUTSIDE_GRAY, 255]);
                continue;
            }
            let sx = ((p[0] / frame.sw * sw as f32) as usize).min(sw - 1);
            let sy = ((p[1] / frame.sh * sh as f32) as usize).min(sh - 1);
            let i = (sy * sw + sx) * 4;
            rgba.extend_from_slice(&small.rgba[i..i + 4]);
        }
    }
    Pixels { size: [tw, th], rgba }
}

/// Box-filtered reduction of an 8-bit RGB image to at most `edge` pixels on the longer side (integer factor).
pub fn downscale_rgb(rgb: &[u8], w: usize, h: usize, edge: usize) -> Pixels {
    let f = w.max(h).div_ceil(edge).max(1);
    let (tw, th) = (w / f, h / f);
    let mut out = Vec::with_capacity(tw * th * 3);
    for ty in 0..th {
        for tx in 0..tw {
            let mut acc = [0u32; 3];
            for y in ty * f..ty * f + f {
                for x in tx * f..tx * f + f {
                    let i = (y * w + x) * 3;
                    for c in 0..3 {
                        acc[c] += rgb[i + c] as u32;
                    }
                }
            }
            let n = (f * f) as u32;
            out.extend(acc.map(|a| (a / n) as u8));
        }
    }
    Pixels::from_rgb([tw, th], &out)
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
        assert_eq!(d.image, Pixels::from_rgb([w, h], &rgb));
        let red = d.clip.rgba.chunks_exact(4).filter(|c| *c == [255, 40, 40, 255]).count();
        assert_eq!(red, rgb.chunks_exact(3).filter(|p| p.iter().any(|&v| v >= 254)).count());
        assert_eq!(d.hist[1].iter().sum::<u32>() as usize, w * h);
        assert_eq!(*d.rgb, rgb);
        assert!(d.thumb.is_some());
        assert!(DisplayRender::build(rgb.clone(), w, h, &frame, false, develop::reveal::Reveal::Off).thumb.is_none());
        // ⌥ on exposure: the texture shows the clipped pixels only, histogram and mask stay those of the photo
        let r = DisplayRender::build(rgb.clone(), w, h, &frame, false, develop::reveal::Reveal::HighlightClip);
        assert_eq!(r.hist, d.hist);
        assert_eq!(r.clip, d.clip);
        assert!(r.image.rgba.chunks_exact(4).all(|c| c[..3].iter().all(|&v| v == 0 || v == 255)));
        assert_ne!(r.image, d.image);
    }
}
