//! JPEG, PNG and TIFF decoded without the system (Windows, Linux): all bits the file has and its embedded colour profile
//! ([`graineo_color::embedded`]), as ImageIO gives them on the Mac. On macOS only tests use it, which compare the two.

#![cfg_attr(target_os = "macos", allow(dead_code))]

use crate::imageio_common::MAX_DECODE_PIXELS;
use graineo_color::embedded::Embedded;
use image::{DynamicImage, ImageDecoder, ImageReader};
use std::io::{BufRead, Seek};
use std::path::Path;

/// A decoded picture as it lies in the file (not turned) and the colour its samples are in.
pub struct Picture {
    pub image: DynamicImage,
    pub colour: Embedded,
}

/// Without the default allocation limit of the `image` crate (512 MiB): a 200 MP 8-bit RGB image needs 600 MB, a 16-bit
/// TIFF of 90 MP already more (tester report 1.8, 16320×12256 px). The size is checked from the header first.
fn limits() -> image::Limits {
    let mut l = image::Limits::no_limits();
    // up to 16-bit RGBA at the pixel limit
    l.max_alloc = Some(MAX_DECODE_PIXELS * 8 + (64 << 20));
    l
}

fn decoded<R: BufRead + Seek>(r: ImageReader<R>) -> Result<Picture, String> {
    let mut decoder = r.into_decoder().map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > MAX_DECODE_PIXELS {
        return Err(format!("image of {w}×{h} pixels is too large (at most {MAX_DECODE_PIXELS} pixels)"));
    }
    decoder.set_limits(limits()).map_err(|e| e.to_string())?;
    let icc = decoder.icc_profile().ok().flatten();
    let image = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    let colour = colour(icc.as_deref(), image.color().has_color());
    Ok(Picture { image, colour })
}

/// The colour a profile tells for samples with or without colour. One that does not fit them or cannot be read is named
/// in the log and the picture taken for sRGB, as one without a profile.
pub fn colour(icc: Option<&[u8]>, has_color: bool) -> Embedded {
    let Some(icc) = icc.filter(|b| !b.is_empty()) else { return Embedded::Srgb };
    match Embedded::of(icc) {
        Ok(Embedded::Grey(_)) if has_color => {
            eprintln!("image: a grey profile in a colour picture is left out");
            Embedded::Srgb
        }
        Ok(e) => e,
        Err(e) => {
            eprintln!("image: colour profile not usable, read as sRGB: {e}");
            Embedded::Srgb
        }
    }
}

pub fn open(path: &Path) -> Result<Picture, String> {
    decoded(ImageReader::open(path).and_then(|mut r| {
        r.limits(limits());
        r.with_guessed_format()
    }).map_err(|e| e.to_string())?)
}

pub fn from_bytes(bytes: &[u8]) -> Result<Picture, String> {
    let mut r = ImageReader::new(std::io::Cursor::new(bytes));
    r.limits(limits());
    decoded(r.with_guessed_format().map_err(|e| e.to_string())?)
}

/// RGB 8 bit with transparent parts over white (as ImageIO on the Mac does in graineo: dropping alpha would show the
/// arbitrary colour under fully transparent pixels).
fn over_white(img: &DynamicImage) -> image::RgbImage {
    if !img.color().has_alpha() {
        return img.to_rgb8();
    }
    let a = img.to_rgba8();
    image::RgbImage::from_fn(a.width(), a.height(), |x, y| {
        let p = a.get_pixel(x, y).0;
        let al = p[3] as u32;
        let mix = |c: u8| ((c as u32 * al + 255 * (255 - al) + 127) / 255) as u8;
        image::Rgb([mix(p[0]), mix(p[1]), mix(p[2])])
    })
}

/// The profile of a file in memory, without decoding it.
pub fn profile_of(bytes: &[u8]) -> Option<Vec<u8>> {
    ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_decoder().ok()?.icc_profile().ok()?
}

impl Picture {
    /// Samples of up to 8 bits? Everything else keeps what it has.
    fn eight_bits(&self) -> bool {
        let c = self.image.color();
        c.bytes_per_pixel() == c.channel_count()
    }

    /// Extended linear sRGB, transparent parts over white.
    pub fn linear(&self) -> Result<Vec<[f32; 3]>, String> {
        let img = &self.image;
        if self.eight_bits() {
            return self.colour.to_linear(over_white(img).as_raw());
        }
        let floating = matches!(img, DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_));
        match (floating, img.color().has_alpha()) {
            (false, false) => match img {
                DynamicImage::ImageRgb16(i) => self.colour.to_linear(i.as_raw()),
                _ => self.colour.to_linear(img.to_rgb16().as_raw()),
            },
            (true, false) => match img {
                DynamicImage::ImageRgb32F(i) => self.colour.to_linear(i.as_raw()),
                _ => self.colour.to_linear(img.to_rgb32f().as_raw()),
            },
            (_, true) => {
                let mixed: Vec<f32> = img.to_rgba32f().pixels().flat_map(|p| [0, 1, 2].map(|c| p[c] * p[3] + 1.0 - p[3])).collect();
                self.colour.to_linear(&mixed)
            }
        }
    }

    /// 8-bit sRGB for the screen, transparent parts over white.
    pub fn srgb8(&self) -> Option<image::RgbImage> {
        if matches!(self.colour, Embedded::Srgb) {
            return Some(over_white(&self.image));
        }
        let px = self.linear().ok()?;
        let bytes = px.iter().flat_map(|p| p.map(|v| (graineo_color::srgb_encode(v.clamp(0.0, 1.0)) * 255.0 + 0.5) as u8)).collect();
        image::RgbImage::from_raw(self.image.width(), self.image.height(), bytes)
    }
}

#[cfg(test)]
mod tests;
