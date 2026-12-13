//! Hue histogram of the colours entering the colour mixer (the band of the colour mixer shows it): computed by the
//! render worker from the preview it just rendered, stored and drawn by the interface.

use develop::Settings;

/// Bins of the hue histogram (5° each).
pub const BINS: usize = 72;
/// Pixels with less chroma (max − min of the 8-bit channels, as a fraction) do not count in the histogram.
pub const MIN_CHROMA: f32 = 0.06;
/// Most pixels sampled for the histogram (every n-th pixel beyond that).
const SAMPLES: usize = 120_000;

/// What a preview render collects for the band besides its picture (decided by the interface when it sends the job).
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Want {
    /// nothing (band not shown, or its histogram is current)
    #[default]
    None,
    /// the histogram of the picture as rendered (the mixer is neutral: it is the picture before the mixer)
    AsRendered,
    /// render once more with the mixer neutral ([`premix_key`]) and take the histogram of that
    BeforeMixer,
}

/// The settings that decide the colours entering the mixer: all but the mixer values themselves. The histogram is
/// computed again only when these change (another white balance, exposure …) or another photo comes, never while a
/// point is dragged.
pub fn premix_key(s: &Settings) -> Settings {
    let mut k = s.clone();
    k.hsl.iter_mut().for_each(|n| *n = [0.0; 3]);
    k
}

/// HSV hue (degrees) and chroma (0 … 1) of an 8-bit colour.
pub fn hue_chroma(c: [u8; 3]) -> (f32, f32) {
    let f = c.map(|v| v as f32 / 255.0);
    let (h, _, _) = develop::look::rgb_to_hsv(f);
    let chroma = f[0].max(f[1]).max(f[2]) - f[0].min(f[1]).min(f[2]);
    (h, chroma)
}

/// Hue histogram (pixels with some colour) of an 8-bit RGB image, normalised to a maximum of 1 (all zero for a grey image).
pub fn hue_histogram(rgb: &[u8]) -> [f32; BINS] {
    let mut h = [0f32; BINS];
    let n = rgb.len() / 3;
    let stride = (n / SAMPLES).max(1);
    for i in (0..n).step_by(stride) {
        let (hue, chroma) = hue_chroma([rgb[3 * i], rgb[3 * i + 1], rgb[3 * i + 2]]);
        if chroma >= MIN_CHROMA {
            let b = ((hue.rem_euclid(360.0) / 360.0 * BINS as f32) as usize).min(BINS - 1);
            h[b] += 1.0;
        }
    }
    let max = h.iter().fold(0f32, |a, b| a.max(*b));
    if max > 0.0 {
        h.iter_mut().for_each(|v| *v /= max);
    }
    h
}

/// The histogram `want` asks for: of `rgb` (rendered with `settings`) or of the picture `render_premix` renders with
/// the mixer neutral. `None`: not wanted.
pub fn collect(want: Want, settings: &Settings, rgb: &[u8], render_premix: impl FnOnce(&Settings) -> Vec<u8>) -> Option<(Settings, Vec<f32>)> {
    let key = premix_key(settings);
    let hist = match want {
        Want::None => return None,
        Want::AsRendered => hue_histogram(rgb),
        Want::BeforeMixer => hue_histogram(&render_premix(&key)),
    };
    Some((key, hist.to_vec()))
}
