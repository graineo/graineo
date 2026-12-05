//! The one mapping from a point of the photo on screen to the photo's pixels, for every probe and loupe on the photo:
//! colours on the photo (C, `color_adjust.rs`), white balance picker and its loupe (W, `wb_picker.rs`), tones on the
//! photo (T, `tone_eq_ui.rs`), the mixer's pipette (`color_band.rs`) and the readout of the display at the top of the
//! tray (`histogram_pin.rs`).
//!
//! The photo on screen is the crop of the upright image: camera orientation (EXIF / `ROTATION`) and the user's
//! quarter turns ([`develop::geometry::quarters`]), crop, fine angle and perspective, all held by one
//! [`Frame`]. The renders and previews the probes read (`photo_copy::view_of`, the sensor preview) hold the whole
//! image as it comes from the sensor, unturned and uncropped. A fraction of the shown rect is therefore never a
//! fraction of those images; it always goes through the frame here.
//!
//! The other way round, [`ShownPixels`] is the one resampling of such a render into the photo as shown (upright,
//! straightened, perspective-corrected, cropped): what the histogram, parade, waveform and vectorscope evaluate.

use std::sync::Arc;

use develop::geometry::Frame;

/// The photo as shown: its rect on screen (the crop, also when zoomed beyond the view) and the frame mapping it.
#[derive(Clone, Copy, Debug)]
pub struct Shown {
    pub rect: egui::Rect,
    pub frame: Frame,
}

impl Shown {
    pub fn new(rect: egui::Rect, frame: Frame) -> Self {
        Shown { rect, frame }
    }

    /// Point on screen → place in the whole, unturned image as fractions (0 … 1 per axis; outside the image beyond).
    /// Every render or preview of the whole image (any size) is addressed with these fractions.
    pub fn src_uv(&self, p: egui::Pos2) -> [f32; 2] {
        let u = (p - self.rect.min) / self.rect.size();
        let q = self.frame.to_src([u.x, u.y]);
        [q[0] / self.frame.sw.max(1.0), q[1] / self.frame.sh.max(1.0)]
    }

    /// Place in the whole image (fractions, see [`Self::src_uv`]) → point on screen.
    pub fn screen_of(&self, uv: [f32; 2]) -> egui::Pos2 {
        let q = self.frame.from_src([uv[0] * self.frame.sw, uv[1] * self.frame.sh]);
        self.rect.min + egui::vec2(q[0], q[1]) * self.rect.size()
    }

    /// The pixel under the point in an image of `w` × `h` of the whole frame; `None` outside it.
    pub fn pixel(&self, p: egui::Pos2, w: usize, h: usize) -> Option<(usize, usize)> {
        pixel_of(self.src_uv(p), w, h)
    }

    /// A neighbourhood of `pt` screen points → its extent in the fractions of [`Self::src_uv`] (with a quarter turn the
    /// width on screen is a height in the image).
    pub fn src_span(&self, pt: f32) -> [f32; 2] {
        let c = self.rect.center();
        let (a, b) = (self.src_uv(c), self.src_uv(c + egui::Vec2::splat(pt)));
        [(b[0] - a[0]).abs(), (b[1] - a[1]).abs()]
    }

    /// Steps in the image's pixels for one step right and one step down on screen, each rounded to the nearest axis
    /// (the quarter turns; a fine angle up to 45° stays). A loupe of whole pixels laid out with these shows the image as
    /// it stands on screen.
    pub fn axes(&self) -> Axes {
        let c = self.rect.center();
        let (w, h) = (self.frame.sw, self.frame.sh);
        let at = |p: egui::Pos2| {
            let q = self.src_uv(p);
            [q[0] * w, q[1] * h]
        };
        let o = at(c);
        let step = |d: egui::Vec2| {
            let q = at(c + d);
            axis([q[0] - o[0], q[1] - o[1]])
        };
        Axes { right: step(egui::vec2(1.0, 0.0)), down: step(egui::vec2(0.0, 1.0)) }
    }
}

/// The pixels of the photo as shown: a render of the whole, unturned frame (`photo_copy::view_of`) resampled through
/// the [`Frame`] (quarter turns, fine angle, perspective, crop) at the render's own resolution, nearest pixel. Row
/// `y`, column `x` is what the photo shows there, so a column of the waveform is a column of the shown photo. Without
/// any frame (no turn, no crop) the render itself is shared, nothing is copied.
#[derive(Clone)]
pub struct ShownPixels {
    pub width: usize,
    pub height: usize,
    /// 8-bit RGB, `width` × `height`
    pub rgb: Arc<Vec<u8>>,
    /// the frame the pixels were taken through (the place of a probe in the shown photo: [`Self::column_of`])
    pub frame: Frame,
    /// per pixel: inside the image (a crop shown "whole" after a strong perspective reaches beyond it); `None` = all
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

    /// A place in the whole image (fractions, see [`Shown::src_uv`]) → its column in the shown photo (0 … 1).
    pub fn column_of(&self, uv: [f32; 2]) -> f32 {
        self.frame.from_src([uv[0] * self.frame.sw, uv[1] * self.frame.sh])[0]
    }
}

/// Fractions of the whole image → pixel of a `w` × `h` image of it.
pub fn pixel_of(uv: [f32; 2], w: usize, h: usize) -> Option<(usize, usize)> {
    let (x, y) = (uv[0] * w as f32, uv[1] * h as f32);
    (x >= 0.0 && y >= 0.0 && x < w as f32 && y < h as f32).then_some((x as usize, y as usize))
}

/// The nearest axis direction of `d` as a unit step.
fn axis(d: [f32; 2]) -> [i64; 2] {
    if d[0].abs() >= d[1].abs() {
        [if d[0] < 0.0 { -1 } else { 1 }, 0]
    } else {
        [0, if d[1] < 0.0 { -1 } else { 1 }]
    }
}

/// Screen axes in the image's pixels (see [`Shown::axes`]): an orthogonal map of whole steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Axes {
    pub right: [i64; 2],
    pub down: [i64; 2],
}

impl Axes {
    /// As stored: right is right, down is down.
    pub const UPRIGHT: Axes = Axes { right: [1, 0], down: [0, 1] };

    /// Cell `(dx, dy)` on screen (from the centre cell) → offset in the image's pixels.
    pub fn to_image(&self, d: [i64; 2]) -> [i64; 2] {
        [d[0] * self.right[0] + d[1] * self.down[0], d[0] * self.right[1] + d[1] * self.down[1]]
    }

    /// Offset in the image's pixels → cell on screen (the map is orthogonal: its inverse is its transpose).
    pub fn to_screen(&self, o: [i64; 2]) -> [i64; 2] {
        [o[0] * self.right[0] + o[1] * self.right[1], o[0] * self.down[0] + o[1] * self.down[1]]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use develop::Settings;

    /// Sensor image of the test: four quadrants in distinct colours (top left red, top right green, bottom left
    /// blue, bottom right white), as the render of the whole frame holds them.
    const W: usize = 60;
    const H: usize = 40;
    const RED: [u8; 3] = [255, 0, 0];
    const GREEN: [u8; 3] = [0, 255, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    const WHITE: [u8; 3] = [255, 255, 255];

    fn sensor() -> Vec<[u8; 3]> {
        (0..W * H).map(|i| quadrant(i % W, i / W, W, H)).collect()
    }

    fn quadrant(x: usize, y: usize, w: usize, h: usize) -> [u8; 3] {
        match (x < w / 2, y < h / 2) {
            (true, true) => RED,
            (false, true) => GREEN,
            (true, false) => BLUE,
            (false, false) => WHITE,
        }
    }

    /// The upright image built by hand: the sensor image turned `q` quarter turns clockwise.
    fn upright(px: &[[u8; 3]], q: u8) -> (usize, usize, Vec<[u8; 3]>) {
        let (mut w, mut h, mut img) = (W, H, px.to_vec());
        for _ in 0..q {
            // clockwise: new (x, y) = (h - 1 - y, x) of the old
            let mut out = vec![[0; 3]; w * h];
            for y in 0..h {
                for x in 0..w {
                    out[x * h + (h - 1 - y)] = img[y * w + x];
                }
            }
            (w, h, img) = (h, w, out);
        }
        (w, h, img)
    }

    /// EXIF orientation → quarter turns to straighten, as the formats read it (mirrored codes count as their turn).
    fn camera_quarters(exif: u16) -> u8 {
        library::preview::exif_quarters(exif)
    }

    /// Every probe on the photo reads the colour shown at the pointer: EXIF orientations 1–8, the user's quarter turns,
    /// without crop, with a crop and with a crop at a fine angle. Points sit in the middle of the four quadrants of
    /// the crop; the colour expected there comes from the upright image built by hand.
    #[test]
    fn probe_reads_what_is_shown() {
        let px = sensor();
        let rect = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(300.0, 300.0));
        // crop: centre and size relative to the upright image, angle in degrees
        // (the crop off the centre fails without a turn as well: the shown crop is not the whole render)
        let crops: [([f32; 4], f32); 4] = [([0.5, 0.5, 1.0, 1.0], 0.0), ([0.5, 0.5, 0.6, 0.7], 0.0), ([0.3, 0.3, 0.5, 0.5], 0.0), ([0.5, 0.5, 0.6, 0.6], 5.0)];
        let mut total = 0;
        let mut failures = Vec::new();
        for exif in 1..=8u16 {
            for rotate in 0..4u8 {
                for (crop, angle) in crops {
                    let s = Settings { rotate, crop, crop_angle: angle, ..Settings::default() };
                    let cam = camera_quarters(exif);
                    let frame = Frame::from_settings(&s, W, H, cam);
                    let shown = Shown::new(rect, frame);
                    let q = develop::geometry::quarters(&s, cam);
                    let (uw, uh, up) = upright(&px, q);
                    for (u, v) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                        let p = rect.min + egui::vec2(u, v) * rect.size();
                        // the crop's point in the upright image (the fine angle keeps it within its quadrant)
                        let ux = (crop[0] + (u - 0.5) * crop[2]) * uw as f32;
                        let uy = (crop[1] + (v - 0.5) * crop[3]) * uh as f32;
                        let want = up[uy as usize * uw + ux as usize];
                        let got = shown.pixel(p, W, H).map(|(x, y)| px[y * W + x]);
                        total += 1;
                        if got != Some(want) {
                            failures.push(format!("exif {exif} rotate {rotate} crop {crop:?}@{angle}°: ({u}, {v}) shows {want:?}, probe reads {got:?}"));
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{} of {total} probes wrong:\n{}", failures.len(), failures.join("\n"));
    }

    /// The shown pixels are the photo as it stands on screen, for EXIF orientations 1–8, the user's quarter turns,
    /// crops and fine angles (the affine way) and a perspective (the full map): in the middle of each quadrant of
    /// the crop the colour of the upright image built by hand; the affine way picks the same pixels as the full map.
    #[test]
    fn shown_pixels_are_the_upright_crop() {
        let px = sensor();
        let flat: Vec<u8> = px.iter().flatten().copied().collect();
        let crops: [([f32; 4], f32); 4] = [([0.5, 0.5, 1.0, 1.0], 0.0), ([0.5, 0.5, 0.6, 0.7], 0.0), ([0.3, 0.3, 0.5, 0.5], 0.0), ([0.5, 0.5, 0.6, 0.6], 5.0)];
        let mut failures = Vec::new();
        for exif in 1..=8u16 {
            for rotate in 0..4u8 {
                for (crop, angle) in crops {
                    let s = Settings { rotate, crop, crop_angle: angle, ..Settings::default() };
                    let cam = camera_quarters(exif);
                    let frame = Frame::from_settings(&s, W, H, cam);
                    let shown = ShownPixels::of(Arc::new(flat.clone()), W, H, &frame);
                    let (uw, uh, up) = upright(&px, develop::geometry::quarters(&s, cam));
                    let at = |x: usize, y: usize| -> [u8; 3] {
                        let i = (y * shown.width + x) * 3;
                        [shown.rgb[i], shown.rgb[i + 1], shown.rgb[i + 2]]
                    };
                    for (u, v) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                        let ux = (crop[0] + (u - 0.5) * crop[2]) * uw as f32;
                        let uy = (crop[1] + (v - 0.5) * crop[3]) * uh as f32;
                        let want = up[uy as usize * uw + ux as usize];
                        let got = at((u * shown.width as f32) as usize, (v * shown.height as f32) as usize);
                        if got != want {
                            failures.push(format!("exif {exif} rotate {rotate} crop {crop:?}@{angle}°: ({u}, {v}) shows {want:?}, pixels hold {got:?}"));
                        }
                    }
                    // the affine way against the full map, pixel by pixel
                    let (tw, th) = (shown.width, shown.height);
                    let mut differ = 0;
                    for y in 0..th {
                        for x in 0..tw {
                            let p = frame.to_src([(x as f32 + 0.5) / tw as f32, (y as f32 + 0.5) / th as f32]);
                            let (sx, sy) = ((p[0] as usize).min(W - 1), (p[1] as usize).min(H - 1));
                            if px[sy * W + sx] != at(x, y) {
                                differ += 1;
                            }
                        }
                    }
                    if differ * 200 > tw * th {
                        failures.push(format!("exif {exif} rotate {rotate} crop {crop:?}@{angle}°: {differ} of {} pixels differ from the full map", tw * th));
                    }
                }
            }
        }
        // a perspective (full map per pixel): the shown photo is as large as the crop, its middle the image middle
        let s = Settings { perspective_v: 0.4, ..Settings::default() };
        let frame = Frame::from_settings(&s, W, H, 0);
        assert!(frame.has_perspective());
        let shown = ShownPixels::of(Arc::new(flat.clone()), W, H, &frame);
        assert!(shown.count() > 0 && shown.count() <= shown.width * shown.height);
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// The loupe shows the image as it stands on screen: one cell right / down on screen is the image pixel that lies
    /// right / down of the centre on screen, for every turn (also under a fine angle and a crop).
    #[test]
    fn loupe_axes_follow_the_screen() {
        for exif in 1..=8u16 {
            for rotate in 0..4u8 {
                for angle in [0.0, 12.0, -30.0] {
                    let s = Settings { rotate, crop: [0.5, 0.5, 0.8, 0.8], crop_angle: angle, ..Settings::default() };
                    let frame = Frame::from_settings(&s, W, H, camera_quarters(exif));
                    // the photo on screen keeps the crop's proportions (as the view fits it)
                    let shown = Shown::new(egui::Rect::from_min_size(egui::pos2(20.0, 10.0), egui::vec2(frame.w, frame.h) * 5.0), frame);
                    let a = shown.axes();
                    let c = [W as f32 / 2.0, H as f32 / 2.0];
                    let on_screen = |d: [i64; 2]| {
                        let o = a.to_image(d);
                        shown.screen_of([(c[0] + o[0] as f32) / W as f32, (c[1] + o[1] as f32) / H as f32]) - shown.screen_of([c[0] / W as f32, c[1] / H as f32])
                    };
                    let (r, d) = (on_screen([1, 0]), on_screen([0, 1]));
                    let ctx = format!("exif {exif} rotate {rotate} angle {angle}: {a:?}, right → {r:?}, down → {d:?}");
                    assert!(r.x > 0.0 && r.x > r.y.abs(), "{ctx}");
                    assert!(d.y > 0.0 && d.y > d.x.abs(), "{ctx}");
                    for o in [[1, 0], [0, 1], [-2, 3]] {
                        assert_eq!(a.to_image(a.to_screen(o)), o, "{ctx}");
                    }
                }
            }
        }
        // no turn: the image as stored
        let shown = Shown::new(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0)), Frame::from_settings(&Settings::default(), W, H, 0));
        assert_eq!(shown.axes(), Axes::UPRIGHT);
    }

    /// The neighbourhood of a probe keeps its size on screen: with a quarter turn the screen width is an image height.
    #[test]
    fn span_turns_with_the_photo() {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 600.0));
        let flat = Shown::new(rect, Frame::from_settings(&Settings::default(), 600, 400, 0)).src_span(20.0);
        let turned = Shown::new(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 600.0)), Frame::from_settings(&Settings::default(), 600, 400, 1)).src_span(20.0);
        assert!((turned[0] - 20.0 / 600.0).abs() < 1e-4 && (turned[1] - 20.0 / 400.0).abs() < 1e-4, "{turned:?}");
        assert!((flat[0] - 20.0 / 400.0).abs() < 1e-4 && (flat[1] - 20.0 / 600.0).abs() < 1e-4, "{flat:?}");
    }
}
