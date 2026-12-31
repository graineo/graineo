//! Shooting data of a photo in neutral form (camera, lens, exposure, date) and how it is written as XMP paths and
//! image properties, and what goes into an exported file ([`ExportFields`], [`OwnFields`]). Reading it from X3F properties is in [`crate::x3f_shot`], from other file headers in `library::export_meta`.

use crate::capture_detail::CaptureDetail;

/// Shooting data of a photo (all optional).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shot {
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens_make: Option<String>,
    pub lens: Option<String>,
    /// "YYYY:MM:DD HH:MM:SS" (camera time, without time zone)
    pub date: Option<String>,
    /// fraction of the second and time zone of `date`
    pub date_detail: CaptureDetail,
    /// seconds
    pub exposure_time: Option<f64>,
    pub f_number: Option<f64>,
    pub iso: Option<u32>,
    /// mm
    pub focal_length: Option<f64>,
    pub focal_length_35mm: Option<u32>,
    /// EV
    pub exposure_bias: Option<f64>,
    /// EXIF ExposureProgram: 1 manual, 2 program, 3 aperture priority, 4 shutter priority
    pub exposure_program: Option<u16>,
}

impl Shot {
    pub fn is_empty(&self) -> bool {
        *self == Shot::default()
    }





    /// Fields of `self`, missing ones from `other`.
    pub fn or(self, other: Option<Shot>) -> Shot {
        let Some(o) = other else { return self };
        // fraction and zone only beside the date they describe
        let date_detail = if self.date.is_none() || self.date == o.date { self.date_detail.or(o.date_detail) } else { self.date_detail };
        Shot {
            date_detail,
            make: self.make.or(o.make),
            model: self.model.or(o.model),
            lens_make: self.lens_make.or(o.lens_make),
            lens: self.lens.or(o.lens),
            date: self.date.or(o.date),
            exposure_time: self.exposure_time.or(o.exposure_time),
            f_number: self.f_number.or(o.f_number),
            iso: self.iso.or(o.iso),
            focal_length: self.focal_length.or(o.focal_length),
            focal_length_35mm: self.focal_length_35mm.or(o.focal_length_35mm),
            exposure_bias: self.exposure_bias.or(o.exposure_bias),
            exposure_program: self.exposure_program.or(o.exposure_program),
        }
    }

    /// The fields as XMP paths (rationals as "n/d", dates ISO 8601).
    pub fn xmp_pairs(&self) -> Vec<(&'static str, String)> {
        let mut v = Vec::new();
        let mut put = |k: &'static str, val: Option<String>| {
            if let Some(val) = val {
                v.push((k, val));
            }
        };
        put("tiff:Make", self.make.clone());
        put("tiff:Model", self.model.clone());
        // also given as image properties (see `exif_properties`); TIFF takes them from here, JPEG from there
        put("exifEX:LensMake", self.lens_make.clone());
        put("exifEX:LensModel", self.lens.clone());
        let iso_date = self.date.as_deref().and_then(crate::image::exif_date).map(|d| self.date_detail.iso(&d));
        put("exif:DateTimeOriginal", iso_date.clone());
        put("exif:DateTimeDigitized", iso_date);
        put("exif:FocalLengthIn35mmFilm", self.focal_length_35mm.map(|f| f.to_string()));
        put("exif:ExposureProgram", self.exposure_program.map(|p| p.to_string()));
        put("exif:ExposureTime", self.exposure_time.map(|t| fraction(exposure_rational(t))));
        put("exif:FNumber", self.f_number.map(|f| fraction(rat(f))));
        put("exifEX:PhotographicSensitivity", self.iso.map(|i| i.to_string()));
        put("exif:FocalLength", self.focal_length.map(|f| fraction(rat(f))));
        put("exif:ExposureBiasValue", self.exposure_bias.map(|b| {
            let (n, d) = srat(b);
            format!("{n}/{d}")
        }));
        v
    }

    /// Fields ImageIO only maps into the EXIF block when set as image properties of the `{Exif}` dictionary
    /// (set through XMP paths they stay in the XMP).
    pub fn exif_properties(&self) -> Vec<(&'static str, Prop)> {
        let mut v = Vec::new();
        if let Some(d) = &self.date {
            v.push(("DateTimeOriginal", Prop::Text(d.clone())));
            v.push(("DateTimeDigitized", Prop::Text(d.clone())));
            if let Some(s) = self.date_detail.sub_sec() {
                v.push(("SubsecTimeOriginal", Prop::Text(s.clone())));
                v.push(("SubsecTimeDigitized", Prop::Text(s)));
            }
            if let Some(z) = self.date_detail.offset() {
                v.push(("OffsetTimeOriginal", Prop::Text(z.clone())));
                v.push(("OffsetTimeDigitized", Prop::Text(z)));
            }
        }
        if let Some(f) = self.focal_length_35mm {
            v.push(("FocalLenIn35mmFilm", Prop::Number(f as f64)));
        }
        if let Some(l) = &self.lens_make {
            v.push(("LensMake", Prop::Text(l.clone())));
        }
        if let Some(l) = &self.lens {
            v.push(("LensModel", Prop::Text(l.clone())));
        }
        if let Some(p) = self.exposure_program {
            v.push(("ExposureProgram", Prop::Number(p as f64)));
        }
        v
    }
}

/// Value of an image property.
#[derive(Clone, Debug, PartialEq)]
pub enum Prop {
    Text(String),
    Number(f64),
}

/// Rational for EXIF: up to 4 decimals.
pub fn rat(x: f64) -> (u32, u32) {
    let x = x.max(0.0);
    for d in [1u32, 10, 100, 1000, 10_000] {
        let n = x * d as f64;
        if (n - n.round()).abs() < 1e-6 || d == 10_000 {
            return (n.round().min(u32::MAX as f64) as u32, d);
        }
    }
    (0, 1)
}

pub fn srat(x: f64) -> (i32, i32) {
    let n = (x * 100.0).round();
    let (mut n, mut d) = (n as i32, 100);
    while d > 1 && n % 10 == 0 {
        n /= 10;
        d /= 10;
    }
    (n, d)
}

/// Exposure time as 1/n for short times, else in tenths.
pub fn exposure_rational(t: f64) -> (u32, u32) {
    if t > 0.0 && t < 0.3 {
        (1, (1.0 / t).round().max(1.0) as u32)
    } else {
        ((t * 10.0).round() as u32, 10)
    }
}

pub fn fraction((n, d): (u32, u32)) -> String {
    format!("{n}/{d}")
}

/// What goes into the file on export (see `library::export_meta`). Shooting data, creator and copyright are always
/// written; the personal fields only with `personal`, the location only with `gps`.
#[derive(Debug, Clone, Default)]
pub struct ExportFields {
    /// write stars, label, keywords, title and description (XMP)
    pub personal: bool,
    pub stars: u8,
    /// label name as in common photo apps ("Rot" …), empty = none
    pub label: String,
    /// keywords without names of people (`dc:subject`: leaves, with the parent terms if chosen)
    pub keywords: Vec<String>,
    /// full keyword paths ("Orte|Italien|Rom") for `lr:hierarchicalSubject`; empty = not written
    pub hierarchy: Vec<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    /// copyright (set in graineo, else the original's): EXIF Copyright and XMP dc:rights
    pub copyright: Option<String>,
    /// creator (set in graineo, else the original's): EXIF Artist and XMP dc:creator
    pub creator: Option<String>,
    /// further IPTC texts as (XMP name, value), already chosen by the export level (`library::text_fields::for_export`)
    pub texts: Vec<(&'static str, String)>,
    /// take over the location (GPS) of the original, if it has one
    pub gps: bool,
    /// location of the original (latitude, longitude; north and east positive) for the own writer of the platforms
    /// without ImageIO; filled by `library::export_meta::write` from the original when `gps` is on (on macOS
    /// ImageIO takes the location over itself)
    pub position: Option<(f64, f64)>,
    /// shooting data the app knows itself (X3F properties, RAW decoder); fills what the original's
    /// metadata (ImageIO) does not contain
    pub shot: Option<Shot>,
}

/// What the library's own metadata writer writes: the export fields plus the pixel size of the exported image.
#[derive(Clone, Debug, Default)]
pub struct OwnFields {
    pub fields: ExportFields,
    pub width: u32,
    pub height: u32,
}
