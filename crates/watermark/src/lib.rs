//! Watermark of an exported image: a text or an image, anchored in one of nine places or repeated over the whole image
//! (proofs), drawn into the finished pixels. The export and the preview of the export window call the same
//! [`apply`], so what the preview shows is what the file gets.
//!
//! - [`Spec`]: what the user sets (stored as presets and in export templates).
//! - [`text`]: the placeholders of the text, filled per photo.
//! - [`fonts`]: the shipped Plex fonts and the system fonts.
//! - [`Prepared`]: a spec with the text of one photo, the font bytes and the decoded image – everything [`apply`] needs.
//!
//! Sizes are shares of the short edge, so the watermark looks the same at every output size and in landscape and
//! portrait. It is blended in the encoded values of the output colour space (white, black and the colours of the
//! image are taken as they are).

pub mod fonts;
mod layer;
mod place;
pub mod spec;
pub mod text;

use std::sync::Arc;

pub use spec::{Color, Kind, Spec, Style};

/// A decoded watermark image (straight RGBA, 8 bit).
#[derive(Clone, Debug, PartialEq)]
pub struct Logo {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// Longest edge a decoded logo keeps (a larger file is scaled down on loading).
const LOGO_MAX: u32 = 2048;

impl Logo {
    /// Decode PNG (with alpha) or JPEG bytes.
    pub fn decode(bytes: &[u8]) -> Option<Logo> {
        let mut img = image::load_from_memory(bytes).ok()?;
        if img.width().max(img.height()) > LOGO_MAX {
            img = img.resize(LOGO_MAX, LOGO_MAX, image::imageops::FilterType::Lanczos3);
        }
        let rgba = img.to_rgba8();
        Some(Logo { width: rgba.width() as usize, height: rgba.height() as usize, rgba: rgba.into_raw() })
    }
}

/// What a batch of photos shares: the font bytes and the decoded image.
#[derive(Clone, Debug)]
pub struct Assets {
    /// id of the font in use (the default when the chosen one is not there)
    pub font_id: String,
    /// the chosen font was not found and the default stands in
    pub font_missing: bool,
    /// cut of the font that was asked for
    pub style: Style,
    font: Arc<Vec<u8>>,
    logo: Option<Arc<Logo>>,
}

impl PartialEq for Assets {
    fn eq(&self, o: &Assets) -> bool {
        self.font_id == o.font_id && self.style == o.style && self.font.len() == o.font.len() && self.logo.as_deref() == o.logo.as_deref()
    }
}

impl Assets {
    /// The assets of `spec`: its font (the default one, flagged, when it is gone) and `logo` for an image watermark.
    pub fn new(spec: &Spec, logo: Option<Logo>) -> Assets {
        let (font_id, font, font_missing) = match fonts::load(&spec.font, spec.style) {
            Some(f) => (spec.font.clone(), f, false),
            None => (fonts::DEFAULT.to_string(), fonts::load(fonts::DEFAULT, spec.style).expect("shipped font"), true),
        };
        Assets { font_id, font_missing, style: spec.style, font, logo: logo.map(Arc::new) }
    }

    /// Is an image there (for an image watermark)?
    pub fn has_logo(&self) -> bool {
        self.logo.is_some()
    }
}

/// A watermark ready to draw into one photo.
#[derive(Clone, Debug, PartialEq)]
pub struct Prepared {
    pub spec: Arc<Spec>,
    pub assets: Arc<Assets>,
    /// the text of this photo (placeholders filled in)
    pub text: String,
}

impl Prepared {
    /// The same watermark with the text of another photo.
    pub fn with_text(&self, text: String) -> Prepared {
        Prepared { spec: self.spec.clone(), assets: self.assets.clone(), text }
    }

    /// Does it draw anything?
    pub fn active(&self) -> bool {
        self.spec.active()
            && match self.spec.kind {
                Kind::Text => !self.text.trim().is_empty(),
                Kind::Image => self.assets.logo.is_some(),
            }
    }
}

/// A sample type of an image buffer.
pub trait Channel: Copy + Send + Sync {
    const MAX: f32;
    fn get(self) -> f32;
    fn put(v: f32) -> Self;
}

impl Channel for u8 {
    const MAX: f32 = 255.0;
    fn get(self) -> f32 {
        self as f32
    }
    fn put(v: f32) -> u8 {
        v.round().clamp(0.0, 255.0) as u8
    }
}

impl Channel for u16 {
    const MAX: f32 = 65535.0;
    fn get(self) -> f32 {
        self as f32
    }
    fn put(v: f32) -> u16 {
        v.round().clamp(0.0, 65535.0) as u16
    }
}

/// Draw the watermark into `pixels` (`width` × `height`, `channels` samples per pixel, the first three are R, G, B; a
/// fourth is left alone). Nothing happens when `p` draws nothing.
pub fn apply<T: Channel>(pixels: &mut [T], width: usize, height: usize, channels: usize, p: &Prepared) {
    if !p.active() || width == 0 || height == 0 || channels < 3 || pixels.len() < width * height * channels {
        return;
    }
    place::apply(pixels, width, height, channels, p);
}

#[cfg(test)]
mod tests;
