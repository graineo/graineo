//! The photo as shown, as pixels: a render of the whole image resampled through its frame (turns, fine angle,
//! perspective, crop) – what the histogram, parade, waveform and vectorscope evaluate.

use std::sync::Arc;

use develop::geometry::Frame;

/// The pixels of the photo as shown: a render of the whole, unturned frame (`photo_copy::view_of` in the app) resampled through
/// the [`Frame`] (quarter turns, fine angle, perspective, crop) at the render's own resolution, nearest pixel. Row
/// `y`, column `x` is what the photo shows there, so a column of the waveform is a column of the shown photo. Without
/// any frame (no turn, no crop) the render itself is shared, nothing is copied.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct ShownPixels {
    pub width: usize,
    pub height: usize,
    /// 8-bit RGB, `width` × `height`
    #[serde(with = "crate::frame::bulk")]
    pub rgb: Arc<Vec<u8>>,
    /// the frame the pixels were taken through (the place of a probe in the shown photo: [`Self::column_of`])
    pub frame: Frame,
    /// per pixel: inside the image (a crop shown "whole" after a strong perspective reaches beyond it); `None` = all
    #[serde(with = "crate::frame::bulk::option")]
    inside: Option<Arc<Vec<bool>>>,
}

impl ShownPixels {
    /// The shown photo from a render (`w` × `h`) of the whole frame.
    pub fn of(rgb: Arc<Vec<u8>>, w: usize, h: usize, frame: &Frame) -> Self {
        if frame.is_identity() || w == 0 || h == 0 || rgb.len() < w * h * 3 {
            let (width, height) = if rgb.len() >= w * h * 3 { (w, h) } else { (0, 0) };
            return ShownPixels { width, height, rgb, frame: *frame, inside: None };
        }
        let k = (w as f32 / frame.sw.max(1.0)).min(h as f32 / frame.sh.max(1.0));
        let (tw, th) = (((frame.w * k).round() as usize).max(1), ((frame.h * k).round() as usize).max(1));
        let mut out = vec![0u8; tw * th * 3];
        let mut inside = vec![true; tw * th];
        let mut all_inside = true;
        let (sx_k, sy_k) = (w as f32 / frame.sw, h as f32 / frame.sh);
        // without perspective or wide-angle correction the map is affine (quarter turns, fine angle, crop): three
        // points of it give every other one, far cheaper than the full map per pixel
        let affine = (!frame.has_perspective()).then(|| {
            let o = frame.to_src([0.0, 0.0]);
            let (a, b) = (frame.to_src([1.0, 0.0]), frame.to_src([0.0, 1.0]));
            (o, [a[0] - o[0], a[1] - o[1]], [b[0] - o[0], b[1] - o[1]])
        });
        let to_src = |u: [f32; 2]| match affine {
            Some((o, ex, ey)) => [o[0] + u[0] * ex[0] + u[1] * ey[0], o[1] + u[0] * ex[1] + u[1] * ey[1]],
            None => frame.to_src(u),
        };
        for y in 0..th {
            let v = (y as f32 + 0.5) / th as f32;
            for x in 0..tw {
                let p = to_src([(x as f32 + 0.5) / tw as f32, v]);
                let i = y * tw + x;
                if !(0.0..frame.sw).contains(&p[0]) || !(0.0..frame.sh).contains(&p[1]) {
                    inside[i] = false;
                    all_inside = false;
                    continue;
                }
                let sx = ((p[0] * sx_k) as usize).min(w - 1);
                let sy = ((p[1] * sy_k) as usize).min(h - 1);
                let s = (sy * w + sx) * 3;
                out[i * 3..i * 3 + 3].copy_from_slice(&rgb[s..s + 3]);
            }
        }
        ShownPixels { width: tw, height: th, rgb: Arc::new(out), frame: *frame, inside: (!all_inside).then(|| Arc::new(inside)) }
    }

    /// A picture taken as shown, without any frame (`w` × `h`, 8-bit RGB).
    pub fn plain(w: usize, h: usize, rgb: Vec<u8>) -> Self {
        Self::of(Arc::new(rgb), w, h, &Frame::full(w, h, 0))
    }

    /// Every pixel inside the image, row by row: its column and its R G B.
    pub fn for_each(&self, mut f: impl FnMut(usize, &[u8])) {
        if self.width == 0 {
            return;
        }
        let rows = self.rgb[..self.width * self.height * 3].chunks_exact(self.width * 3);
        for (y, row) in rows.enumerate() {
            let mask = self.inside.as_ref().map(|m| &m[y * self.width..(y + 1) * self.width]);
            for (x, p) in row.chunks_exact(3).enumerate() {
                if mask.is_none_or(|m| m[x]) {
                    f(x, p);
                }
            }
        }
    }

    /// Number of pixels inside the image.
    pub fn count(&self) -> usize {
        self.inside.as_ref().map_or(self.width * self.height, |m| m.iter().filter(|&&b| b).count())
    }

    /// A place in the whole image (fractions, see `photo_point::Shown::src_uv` in the app) → its column in the shown photo (0 … 1).
    pub fn column_of(&self, uv: [f32; 2]) -> f32 {
        self.frame.from_src([uv[0] * self.frame.sw, uv[1] * self.frame.sh])[0]
    }
}

