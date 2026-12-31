//! The own metadata writer (all platforms, no files): EXIF (camera block, location) and XMP (copyright, personal
//! fields) built from [`OwnFields`] and put into a finished image without touching its pixels – JPEG APP1, PNG
//! `eXIf`/`iTXt`, TIFF IFD0 + EXIF/GPS IFD appended, JPEG XL boxes, WebP chunks ([`with_metadata`]). The library
//! writes files with it (`library::export_meta`, also macOS for JPEG XL/WebP containers); the computing core in the
//! browser writes the exported file in memory with it.

use crate::capture_detail::CaptureDetail;
use crate::export_meta::{exposure_rational, rat, srat, OwnFields};

/// Program name for EXIF Software / XMP CreatorTool.
pub fn software() -> String {
    format!("graineo {}", env!("CARGO_PKG_VERSION"))
}

/// The image `data` (JPEG, PNG, JPEG XL, WebP or TIFF) with the metadata of `f`; the pixels stay as they are.
pub fn with_metadata(data: &[u8], f: &OwnFields) -> Result<Vec<u8>, String> {
    let exif = exif_block(f);
    let xmp = xmp_packet(f);
    if data.starts_with(&[0xFF, 0xD8]) {
        jpeg_with(data, &exif, xmp.as_deref())
    } else if data.starts_with(b"\x89PNG") {
        png_with(data, Some(&exif), xmp.as_deref())
    } else if is_jxl(data) {
        jxl_with(data, Some(&exif), xmp.as_deref())
    } else if is_webp(data) {
        webp_with(data, Some(&exif), xmp.as_deref())
    } else {
        tiff_with(data, f, xmp.as_deref())
    }
}

#[derive(Clone)]
pub enum Val {
    Ascii(String),
    Short(u16),
    Long(u32),
    Rational((u32, u32)),
    SRational((i32, i32)),
    Undefined(Vec<u8>),
    Bytes(Vec<u8>),
    Rationals(Vec<(u32, u32)>),
    /// an entry taken over unchanged from an existing TIFF (type, count, 4 value bytes)
    Keep(u16, u32, [u8; 4]),
}

pub struct Enc {
    pub le: bool,
}

impl Enc {
    pub fn u16(&self, v: u16) -> [u8; 2] {
        if self.le { v.to_le_bytes() } else { v.to_be_bytes() }
    }
    pub fn u32(&self, v: u32) -> [u8; 4] {
        if self.le { v.to_le_bytes() } else { v.to_be_bytes() }
    }

    /// (type, count, payload) of a value.
    pub fn payload(&self, v: &Val) -> (u16, u32, Vec<u8>) {
        match v {
            Val::Ascii(s) => {
                let mut b: Vec<u8> = s.bytes().filter(|&c| c != 0).collect();
                b.push(0);
                (2, b.len() as u32, b)
            }
            Val::Short(x) => (3, 1, self.u16(*x).to_vec()),
            Val::Long(x) => (4, 1, self.u32(*x).to_vec()),
            Val::Rational((n, d)) => (5, 1, [self.u32(*n), self.u32(*d)].concat()),
            Val::SRational((n, d)) => (10, 1, [self.u32(*n as u32), self.u32(*d as u32)].concat()),
            Val::Undefined(b) => (7, b.len() as u32, b.clone()),
            Val::Bytes(b) => (1, b.len() as u32, b.clone()),
            Val::Rationals(v) => (5, v.len() as u32, v.iter().flat_map(|(n, d)| [self.u32(*n), self.u32(*d)]).flatten().collect()),
            Val::Keep(t, c, b) => (*t, *c, b.to_vec()),
        }
    }

    /// One IFD at absolute offset `at`: entries (sorted by tag), next-IFD offset, then out-of-line values.
    pub fn ifd(&self, mut entries: Vec<(u16, Val)>, at: u32, next: u32) -> Vec<u8> {
        entries.sort_by_key(|(t, _)| *t);
        entries.dedup_by_key(|(t, _)| *t);
        let n = entries.len();
        let mut data_at = at as usize + 2 + 12 * n + 4;
        let mut head = self.u16(n as u16).to_vec();
        let mut data = Vec::new();
        for (tag, v) in &entries {
            let (typ, count, bytes) = self.payload(v);
            head.extend_from_slice(&self.u16(*tag));
            head.extend_from_slice(&self.u16(typ));
            head.extend_from_slice(&self.u32(count));
            if matches!(v, Val::Keep(..)) || bytes.len() <= 4 {
                let mut b = bytes.clone();
                b.resize(4, 0);
                head.extend_from_slice(&b);
            } else {
                head.extend_from_slice(&self.u32(data_at as u32));
                data.extend_from_slice(&bytes);
                if bytes.len() % 2 == 1 {
                    data.push(0);
                }
                data_at += bytes.len().div_ceil(2) * 2;
            }
        }
        head.extend_from_slice(&self.u32(next));
        head.extend_from_slice(&data);
        head
    }
}

pub fn ifd0_and_exif(f: &OwnFields) -> (Vec<(u16, Val)>, Vec<(u16, Val)>) {
    let mut ifd0 = vec![(0x0112, Val::Short(1)), (0x0131, Val::Ascii(software()))];
    let mut exif = vec![(0x9000, Val::Undefined(b"0232".to_vec()))];
    if f.width > 0 && f.height > 0 {
        exif.push((0xA002, Val::Long(f.width)));
        exif.push((0xA003, Val::Long(f.height)));
    }
    if let Some(c) = f.fields.copyright.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        ifd0.push((0x8298, Val::Ascii(c.to_string())));
    }
    if let Some(c) = f.fields.creator.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        ifd0.push((0x013B, Val::Ascii(c.to_string())));
    }
    if let Some(s) = &f.fields.shot {
        if let Some(v) = &s.make {
            ifd0.push((0x010F, Val::Ascii(v.clone())));
        }
        if let Some(v) = &s.model {
            ifd0.push((0x0110, Val::Ascii(v.clone())));
        }
        if let Some(v) = s.exposure_time.filter(|v| *v > 0.0) {
            exif.push((0x829A, Val::Rational(exposure_rational(v))));
        }
        if let Some(v) = s.f_number {
            exif.push((0x829D, Val::Rational(rat(v))));
        }
        if let Some(v) = s.exposure_program {
            exif.push((0x8822, Val::Short(v)));
        }
        if let Some(v) = s.iso {
            exif.push((0x8827, Val::Short(v.min(65535) as u16)));
        }
        if let Some(d) = &s.date {
            exif.extend(date_entries(d, s.date_detail));
        }
        if let Some(v) = s.exposure_bias {
            exif.push((0x9204, Val::SRational(srat(v))));
        }
        if let Some(v) = s.focal_length {
            exif.push((0x920A, Val::Rational(rat(v))));
        }
        if let Some(v) = s.focal_length_35mm {
            exif.push((0xA405, Val::Short(v.min(65535) as u16)));
        }
        if let Some(v) = &s.lens_make {
            exif.push((0xA433, Val::Ascii(v.clone())));
        }
        if let Some(v) = &s.lens {
            exif.push((0xA434, Val::Ascii(v.clone())));
        }
    }
    (ifd0, exif)
}

/// EXIF entries of the capture time `date` ("YYYY:MM:DD HH:MM:SS") and what is known beyond the second:
/// DateTimeOriginal and DateTimeDigitized, their SubSecTime and OffsetTime tags.
pub fn date_entries(date: &str, detail: CaptureDetail) -> Vec<(u16, Val)> {
    let text = |tag: u16, v: &str| (tag, Val::Ascii(v.to_string()));
    let mut out = vec![text(0x9003, date), text(0x9004, date)];
    if let Some(z) = detail.offset() {
        out.extend([text(0x9011, &z), text(0x9012, &z)]);
    }
    if let Some(s) = detail.sub_sec() {
        out.extend([text(0x9291, &s), text(0x9292, &s)]);
    }
    out
}

/// GPS IFD of the location (only with the option "GPS" on and a location in the original): version 2.3, latitude and
/// longitude as degrees, minutes, seconds (1/10000 s). None: nothing to write.
pub fn gps_ifd(f: &OwnFields) -> Option<Vec<(u16, Val)>> {
    let (lat, lon) = f.fields.position.filter(|_| f.fields.gps)?;
    if !(lat.is_finite() && lon.is_finite() && lat.abs() <= 90.0 && lon.abs() <= 180.0) {
        return None;
    }
    let dms = |v: f64| {
        let v = v.abs();
        let d = v.floor();
        let m = ((v - d) * 60.0).floor();
        let s = ((v - d) * 60.0 - m) * 60.0;
        vec![(d as u32, 1), (m as u32, 1), ((s * 10_000.0).round() as u32, 10_000)]
    };
    Some(vec![
        (0x0000, Val::Bytes(vec![2, 3, 0, 0])),
        (0x0001, Val::Ascii(if lat < 0.0 { "S" } else { "N" }.into())),
        (0x0002, Val::Rationals(dms(lat))),
        (0x0003, Val::Ascii(if lon < 0.0 { "W" } else { "E" }.into())),
        (0x0004, Val::Rationals(dms(lon))),
    ])
}

/// TIFF block (little endian) with IFD0, EXIF IFD and (location chosen) GPS IFD, as in JPEG APP1 / PNG eXIf.
pub fn exif_block(f: &OwnFields) -> Vec<u8> {
    let e = Enc { le: true };
    let (mut ifd0, exif) = ifd0_and_exif(f);
    let gps = gps_ifd(f);
    // pointers as placeholders first: the size of an IFD does not depend on their values
    ifd0.push((0x8769, Val::Long(0)));
    if gps.is_some() {
        ifd0.push((0x8825, Val::Long(0)));
    }
    let len0 = e.ifd(ifd0_clone(&ifd0), 8, 0).len() as u32;
    let exif_at = 8 + len0;
    let exif_bytes = e.ifd(exif, exif_at, 0);
    let gps_at = exif_at + exif_bytes.len() as u32;
    ifd0.retain(|(t, _)| !matches!(*t, 0x8769 | 0x8825));
    ifd0.push((0x8769, Val::Long(exif_at)));
    if gps.is_some() {
        ifd0.push((0x8825, Val::Long(gps_at)));
    }
    let mut out = b"II*\0".to_vec();
    out.extend_from_slice(&e.u32(8));
    out.extend_from_slice(&e.ifd(ifd0, 8, 0));
    out.extend_from_slice(&exif_bytes);
    if let Some(g) = gps {
        out.extend_from_slice(&e.ifd(g, gps_at, 0));
    }
    out
}

pub fn ifd0_clone(v: &[(u16, Val)]) -> Vec<(u16, Val)> {
    v.iter()
        .map(|(t, v)| {
            (
                *t,
                match v {
                    Val::Ascii(s) => Val::Ascii(s.clone()),
                    Val::Short(x) => Val::Short(*x),
                    Val::Long(x) => Val::Long(*x),
                    Val::Rational(x) => Val::Rational(*x),
                    Val::SRational(x) => Val::SRational(*x),
                    Val::Undefined(b) => Val::Undefined(b.clone()),
                    Val::Bytes(b) => Val::Bytes(b.clone()),
                    Val::Rationals(v) => Val::Rationals(v.clone()),
                    Val::Keep(a, b, c) => Val::Keep(*a, *b, *c),
                },
            )
        })
        .collect()
}

pub use crate::xml_text::escape_text as xml;
use crate::xml_text::escape_attr;

/// Longest title/description in the export (characters): longer texts (Lightroom allows megabytes) would burst the
/// 64 KB segment of a JPEG, and the whole metadata would be lost.
pub const MAX_TEXT_CHARS: usize = 2000;
/// Longest keyword (characters) and largest number of keywords written to the export.
pub const MAX_KEYWORD_CHARS: usize = 200;
pub const MAX_KEYWORDS: usize = 500;

pub fn shortened(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// XMP packet with copyright and (optionally) the personal fields. None: nothing to write.
pub fn xmp_packet(f: &OwnFields) -> Option<String> {
    let copyright = f.fields.copyright.as_deref().map(str::trim).filter(|c| !c.is_empty());
    let creator = f.fields.creator.as_deref().map(str::trim).filter(|c| !c.is_empty());
    let personal = f.fields.personal.then_some(&f.fields);
    if copyright.is_none() && creator.is_none() && personal.is_none() && f.fields.texts.is_empty() {
        return None;
    }
    let mut attrs = format!(" xmp:CreatorTool=\"{}\"", escape_attr(&software()));
    let mut body = String::new();
    let alt = |name: &str, v: &str| format!("<{name}><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></{name}>", xml(v));
    if let Some(p) = personal {
        attrs.push_str(&format!(" xmp:Rating=\"{}\"", p.stars.min(5)));
        if !p.label.is_empty() {
            attrs.push_str(&format!(" xmp:Label=\"{}\"", escape_attr(&p.label)));
        }
        if !p.keywords.is_empty() {
            body.push_str("<dc:subject><rdf:Bag>");
            for k in p.keywords.iter().take(MAX_KEYWORDS) {
                body.push_str(&format!("<rdf:li>{}</rdf:li>", xml(&shortened(k, MAX_KEYWORD_CHARS))));
            }
            body.push_str("</rdf:Bag></dc:subject>");
        }
        if !p.hierarchy.is_empty() {
            body.push_str("<lr:hierarchicalSubject><rdf:Bag>");
            for k in p.hierarchy.iter().take(MAX_KEYWORDS) {
                body.push_str(&format!("<rdf:li>{}</rdf:li>", xml(&shortened(k, MAX_KEYWORD_CHARS * 4))));
            }
            body.push_str("</rdf:Bag></lr:hierarchicalSubject>");
        }
        if let Some(t) = &p.title {
            body.push_str(&alt("dc:title", &shortened(t, MAX_TEXT_CHARS)));
        }
        if let Some(t) = &p.description {
            body.push_str(&alt("dc:description", &shortened(t, MAX_TEXT_CHARS)));
        }
    }
    if let Some(c) = copyright {
        body.push_str(&alt("dc:rights", c));
    }
    if let Some(c) = creator {
        let li: String = c.split(';').map(str::trim).filter(|n| !n.is_empty()).map(|n| format!("<rdf:li>{}</rdf:li>", xml(n))).collect();
        body.push_str(&format!("<dc:creator><rdf:Seq>{li}</rdf:Seq></dc:creator>"));
    }
    // the further IPTC texts (contact parts in their struct)
    let mut contact = String::new();
    for (name, v) in &f.fields.texts {
        let v = xml(&shortened(v.trim(), MAX_TEXT_CHARS));
        if name.starts_with("Iptc4xmpCore:Ci") {
            contact.push_str(&format!("<{name}>{v}</{name}>"));
        } else if *name == "xmpRights:UsageTerms" {
            body.push_str(&format!("<{name}><rdf:Alt><rdf:li xml:lang=\"x-default\">{v}</rdf:li></rdf:Alt></{name}>"));
        } else {
            body.push_str(&format!("<{name}>{v}</{name}>"));
        }
    }
    if !contact.is_empty() {
        body.push_str(&format!("<Iptc4xmpCore:CreatorContactInfo rdf:parseType=\"Resource\">{contact}</Iptc4xmpCore:CreatorContactInfo>"));
    }
    Some(format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:lr=\"http://ns.adobe.com/lightroom/1.0/\" xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\" xmlns:Iptc4xmpCore=\"http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/\" xmlns:xmpRights=\"http://ns.adobe.com/xap/1.0/rights/\"{attrs}>{body}</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>"
    ))
}

pub const XMP_ID: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

/// JPEG: removes existing EXIF/XMP APP1 segments and inserts new ones after SOI (and after JFIF APP0).
pub fn jpeg_with(data: &[u8], exif: &[u8], xmp: Option<&str>) -> Result<Vec<u8>, String> {
    if data.get(..2) != Some(&[0xFF, 0xD8]) {
        return Err("not a JPEG".into());
    }
    let seg = |id: &[u8], payload: &[u8]| -> Result<Vec<u8>, String> {
        let len = id.len() + payload.len() + 2;
        if len > 0xFFFF {
            return Err("metadata too large".into());
        }
        Ok([&[0xFF, 0xE1][..], &(len as u16).to_be_bytes(), id, payload].concat())
    };
    let mut inserted = seg(b"Exif\0\0", exif)?;
    if let Some(x) = xmp {
        // an XMP packet that still does not fit only loses itself, never the EXIF block (with the copyright)
        if let Ok(x) = seg(XMP_ID, x.as_bytes()) {
            inserted.extend(x);
        }
    }
    let mut out = data[..2].to_vec();
    let mut i = 2;
    let mut placed = false;
    while i + 4 <= data.len() && data[i] == 0xFF {
        let m = data[i + 1];
        if m == 0xDA || m == 0xD9 || !(0xC0..=0xFE).contains(&m) {
            break;
        }
        let len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
        let end = (i + 2 + len).min(data.len());
        let body = &data[(i + 4).min(end)..end];
        if !placed && m != 0xE0 {
            out.extend_from_slice(&inserted);
            placed = true;
        }
        let drop = m == 0xE1 && (body.starts_with(b"Exif\0\0") || body.starts_with(XMP_ID));
        if !drop {
            out.extend_from_slice(&data[i..end]);
        }
        i = end;
    }
    if !placed {
        out.extend_from_slice(&inserted);
    }
    out.extend_from_slice(&data[i..]);
    Ok(out)
}

pub fn crc32(parts: &[&[u8]]) -> u32 {
    let mut c = !0u32;
    for p in parts {
        for &b in *p {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
    }
    !c
}

pub fn png_chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    [&(body.len() as u32).to_be_bytes()[..], kind, body, &crc32(&[kind, body]).to_be_bytes()].concat()
}

/// PNG: `eXIf` and/or XMP (`iTXt` "XML:com.adobe.xmp") right after IHDR; an old chunk of the same kind is removed.
pub fn png_with(data: &[u8], exif: Option<&[u8]>, xmp: Option<&str>) -> Result<Vec<u8>, String> {
    let mut out = PNG_SIG.to_vec();
    for (kind, body, whole) in png_chunks(data)? {
        let old_xmp = kind == b"iTXt" && body.starts_with(PNG_XMP);
        if !((kind == b"eXIf" && exif.is_some()) || (old_xmp && xmp.is_some())) {
            out.extend_from_slice(whole);
        }
        if kind == b"IHDR" {
            if let Some(e) = exif {
                out.extend(png_chunk(b"eXIf", e));
            }
            if let Some(x) = xmp {
                let body = [PNG_XMP, &b"\0\0\0\0"[..], x.as_bytes()].concat();
                out.extend(png_chunk(b"iTXt", &body));
            }
        }
    }
    Ok(out)
}

pub const PNG_SIG: &[u8] = b"\x89PNG\r\n\x1a\n";
pub const PNG_XMP: &[u8] = b"XML:com.adobe.xmp\0";

/// Chunks of a PNG: (kind, body, whole chunk).
pub fn png_chunks(data: &[u8]) -> Result<Vec<(&[u8], &[u8], &[u8])>, String> {
    if !data.starts_with(PNG_SIG) {
        return Err("not a PNG".into());
    }
    let mut v = Vec::new();
    let mut i = PNG_SIG.len();
    while i + 12 <= data.len() {
        let len = u32::from_be_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]) as usize;
        let end = i.checked_add(12 + len).filter(|e| *e <= data.len()).ok_or("damaged PNG")?;
        v.push((&data[i + 4..i + 8], &data[i + 8..i + 8 + len], &data[i..end]));
        i = end;
    }
    Ok(v)
}

// ─────────────────────────────────────────────────────────── JPEG XL container

/// Signature box of the JPEG XL container (ISO/IEC 18181-2).
pub const JXL_SIGNATURE: &[u8] = &[0, 0, 0, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A];
/// Start of a bare JPEG XL codestream.
pub const JXL_CODESTREAM: &[u8] = &[0xFF, 0x0A];

/// Is `data` a JPEG XL file (container or bare codestream)?
pub fn is_jxl(data: &[u8]) -> bool {
    data.starts_with(JXL_SIGNATURE) || data.starts_with(JXL_CODESTREAM)
}

/// Boxes of a JPEG XL container: (type, body, whole box).
pub fn jxl_boxes(data: &[u8]) -> Result<Vec<([u8; 4], &[u8], &[u8])>, String> {
    if !data.starts_with(JXL_SIGNATURE) {
        return Err("not a JPEG XL container".into());
    }
    let mut v = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let head = data.get(i..i + 8).ok_or("damaged JPEG XL")?;
        let kind = [head[4], head[5], head[6], head[7]];
        let (start, end) = match u32::from_be_bytes([head[0], head[1], head[2], head[3]]) {
            // size 0: the box runs to the end of the file
            0 => (i + 8, data.len()),
            // size 1: 64-bit size follows the type
            1 => {
                let b = data.get(i + 8..i + 16).ok_or("damaged JPEG XL")?;
                let n = u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
                (i + 16, usize::try_from(n).ok().and_then(|n| i.checked_add(n)).ok_or("damaged JPEG XL")?)
            }
            n => (i + 8, i.checked_add(n as usize).ok_or("damaged JPEG XL")?),
        };
        if end < start || end > data.len() {
            return Err("damaged JPEG XL".into());
        }
        v.push((kind, &data[start..end], &data[i..end]));
        i = end;
    }
    Ok(v)
}

pub fn jxl_box(kind: &[u8; 4], body: &[u8]) -> Result<Vec<u8>, String> {
    let n = u32::try_from(body.len() + 8).map_err(|_| "metadata too large")?;
    Ok([&n.to_be_bytes()[..], kind, body].concat())
}

/// Start of the codestream of a JPEG XL file (bare, `jxlc` or the first `jxlp` box).
pub fn jxl_codestream(data: &[u8]) -> Option<&[u8]> {
    if data.starts_with(JXL_CODESTREAM) {
        return Some(data);
    }
    jxl_boxes(data).ok()?.into_iter().find_map(|(k, b, _)| match &k {
        b"jxlc" => Some(b),
        b"jxlp" => b.get(4..),
        _ => None,
    })
}

/// Pixel size of a JPEG XL file (SizeHeader of the codestream, ISO/IEC 18181-1 D.2).
pub fn jxl_size(data: &[u8]) -> Option<(u32, u32)> {
    let cs = jxl_codestream(data)?;
    if !cs.starts_with(JXL_CODESTREAM) {
        return None;
    }
    // bits are read least significant first
    let mut pos = 16usize;
    let mut read = |n: usize| -> Option<u64> {
        let mut v = 0u64;
        for k in 0..n {
            let byte = *cs.get(pos / 8)?;
            v |= (((byte >> (pos % 8)) & 1) as u64) << k;
            pos += 1;
        }
        Some(v)
    };
    let small = read(1)? == 1;
    let dimension = |read: &mut dyn FnMut(usize) -> Option<u64>| -> Option<u64> {
        if small {
            return Some((read(5)? + 1) * 8);
        }
        let bits = [9, 13, 18, 30][read(2)? as usize];
        Some(read(bits)? + 1)
    };
    let height = dimension(&mut read)?;
    let ratio = read(3)?;
    let width = match ratio {
        0 => dimension(&mut read)?,
        r => {
            let (n, d) = [(1, 1), (12, 10), (4, 3), (3, 2), (16, 9), (5, 4), (2, 1)][r as usize - 1];
            height * n / d
        }
    };
    Some((u32::try_from(width).ok()?, u32::try_from(height).ok()?))
}

/// JPEG XL with new `Exif` and `xml ` boxes (old ones of the same kind removed), right after `ftyp` (and the level
/// box). A bare codestream is wrapped into a container first. The codestream itself stays byte for byte.
pub fn jxl_with(data: &[u8], exif: Option<&[u8]>, xmp: Option<&str>) -> Result<Vec<u8>, String> {
    let mut inserted = Vec::new();
    if let Some(e) = exif {
        // Exif box: 4-byte offset to the TIFF header, then the TIFF block
        inserted.extend(jxl_box(b"Exif", &[&[0u8; 4][..], e].concat())?);
    }
    if let Some(x) = xmp {
        inserted.extend(jxl_box(b"xml ", x.as_bytes())?);
    }
    if data.starts_with(JXL_CODESTREAM) {
        let mut out = JXL_SIGNATURE.to_vec();
        out.extend(jxl_box(b"ftyp", b"jxl \0\0\0\0jxl ")?);
        out.extend(inserted);
        out.extend(jxl_box(b"jxlc", data)?);
        return Ok(out);
    }
    let boxes = jxl_boxes(data)?;
    let replaced = |k: &[u8; 4], body: &[u8]| -> bool {
        // also the Brotli-compressed form ("brob" + original type) of a box we replace
        let k = if k == b"brob" { body.get(..4).unwrap_or_default() } else { &k[..] };
        (k == b"Exif" && exif.is_some()) || (k == b"xml " && xmp.is_some())
    };
    let mut out = Vec::with_capacity(data.len() + inserted.len());
    let mut placed = false;
    for (n, (kind, body, whole)) in boxes.iter().enumerate() {
        if !placed && !matches!(kind, b"JXL " | b"ftyp" | b"jxll") {
            out.extend_from_slice(&inserted);
            placed = true;
        }
        if !replaced(kind, body) {
            out.extend_from_slice(whole);
        }
        if n + 1 == boxes.len() && !placed {
            out.extend_from_slice(&inserted);
            placed = true;
        }
    }
    Ok(out)
}

/// Is `data` a WebP file (RIFF container)?
pub fn is_webp(data: &[u8]) -> bool {
    data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP"
}

/// Chunks of a WebP file: FourCC, body, whole chunk with header and padding.
pub fn webp_chunks(data: &[u8]) -> Result<Vec<([u8; 4], &[u8], &[u8])>, String> {
    if !is_webp(data) {
        return Err("not a WebP file".into());
    }
    let mut out = Vec::new();
    let mut at = 12;
    while at + 8 <= data.len() {
        let kind: [u8; 4] = data[at..at + 4].try_into().unwrap();
        let len = u32::from_le_bytes(data[at + 4..at + 8].try_into().unwrap()) as usize;
        let end = at + 8 + len;
        let body = data.get(at + 8..end).ok_or("damaged WebP chunk")?;
        let whole_end = (end + (len & 1)).min(data.len());
        out.push((kind, body, &data[at..whole_end]));
        at = whole_end;
    }
    Ok(out)
}

pub fn webp_chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = kind.to_vec();
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(body);
    if body.len() % 2 == 1 {
        out.push(0);
    }
    out
}

/// Image size of a WebP file: from `VP8X`, else from the `VP8 `/`VP8L` bitstream header.
pub fn webp_size(data: &[u8]) -> Option<(u32, u32)> {
    // a damaged `VP8 ` header can claim 0 × 0; `webp_with` subtracts 1 from both sides
    webp_size_raw(data).filter(|&(w, h)| w > 0 && h > 0)
}

pub fn webp_size_raw(data: &[u8]) -> Option<(u32, u32)> {
    let le24 = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], 0]);
    for (kind, body, _) in webp_chunks(data).ok()? {
        match &kind {
            b"VP8X" if body.len() >= 10 => return Some((le24(&body[4..7]) + 1, le24(&body[7..10]) + 1)),
            b"VP8 " if body.len() >= 10 && body[3..6] == [0x9d, 0x01, 0x2a] => {
                let w = u16::from_le_bytes([body[6], body[7]]) & 0x3fff;
                let h = u16::from_le_bytes([body[8], body[9]]) & 0x3fff;
                return Some((w as u32, h as u32));
            }
            b"VP8L" if body.len() >= 5 && body[0] == 0x2f => {
                let bits = u32::from_le_bytes(body[1..5].try_into().ok()?);
                return Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1));
            }
            _ => {}
        }
    }
    None
}

/// WebP with new `EXIF` and `XMP ` chunks at the end (old ones of the same kind removed) and the `VP8X` flags set.
/// A file in the simple format (no `VP8X`) gets the header first. The image chunks stay byte for byte.
pub fn webp_with(data: &[u8], exif: Option<&[u8]>, xmp: Option<&str>) -> Result<Vec<u8>, String> {
    const ICC: u8 = 0x20;
    const EXIF: u8 = 0x08;
    const XMP: u8 = 0x04;
    let chunks = webp_chunks(data)?;
    let (width, height) = webp_size(data).ok_or("damaged WebP")?;
    let old_flags = chunks.iter().find(|(k, ..)| k == b"VP8X").map(|(_, b, _)| b.first().copied().unwrap_or(0)).unwrap_or(0);
    let has = |k: &[u8; 4]| chunks.iter().any(|(c, ..)| c == k);
    let mut flags = old_flags & !(EXIF | XMP);
    if has(b"ICCP") {
        flags |= ICC;
    }
    if exif.is_some() || (has(b"EXIF") && old_flags & EXIF != 0) {
        flags |= EXIF;
    }
    if xmp.is_some() || (has(b"XMP ") && old_flags & XMP != 0) {
        flags |= XMP;
    }
    let mut vp8x = vec![flags, 0, 0, 0];
    vp8x.extend_from_slice(&(width - 1).to_le_bytes()[..3]);
    vp8x.extend_from_slice(&(height - 1).to_le_bytes()[..3]);
    let mut body = b"WEBP".to_vec();
    body.extend(webp_chunk(b"VP8X", &vp8x));
    // the spec's order: VP8X, ICCP, (animation/alpha/image), EXIF, XMP
    for (_, _, whole) in chunks.iter().filter(|(k, ..)| k == b"ICCP") {
        body.extend_from_slice(whole);
    }
    for (kind, _, whole) in &chunks {
        let keep = match kind {
            b"VP8X" | b"ICCP" => false,
            b"EXIF" => exif.is_none(),
            b"XMP " => xmp.is_none(),
            _ => true,
        };
        if keep {
            body.extend_from_slice(whole);
        }
    }
    if let Some(e) = exif {
        body.extend(webp_chunk(b"EXIF", e));
    }
    if let Some(x) = xmp {
        body.extend(webp_chunk(b"XMP ", x.as_bytes()));
    }
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&u32::try_from(body.len()).map_err(|_| "WebP too large")?.to_le_bytes());
    out.extend(body);
    Ok(out)
}


/// TIFF: new IFD0 (old entries + metadata) and EXIF IFD appended to the end; the header points to the new
/// IFD0. Image data and old values stay where they are.
pub fn tiff_with(data: &[u8], f: &OwnFields, xmp: Option<&str>) -> Result<Vec<u8>, String> {
    let le = match data.get(..4) {
        Some(b"II*\0") => true,
        Some(b"MM\0*") => false,
        _ => return Err("not a TIFF".into()),
    };
    let e = Enc { le };
    let r16 = |o: usize| data.get(o..o + 2).map(|b| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) });
    let r32 = |o: usize| data.get(o..o + 4).map(|b| if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) });
    let at0 = r32(4).ok_or("damaged TIFF")? as usize;
    let n = r16(at0).ok_or("damaged TIFF")? as usize;
    let next = r32(at0 + 2 + 12 * n).ok_or("damaged TIFF")?;
    let (mine0, exif) = ifd0_and_exif(f);
    let mut ifd0: Vec<(u16, Val)> = Vec::new();
    for k in 0..n {
        let p = at0 + 2 + 12 * k;
        let (tag, typ, count) = (r16(p).unwrap_or(0), r16(p + 2).unwrap_or(0), r32(p + 4).unwrap_or(0));
        // replaced: our tags, an old EXIF/GPS pointer and old XMP
        if mine0.iter().any(|(t, _)| *t == tag) || matches!(tag, 0x8769 | 0x8825 | 0x02BC) {
            continue;
        }
        let mut b = [0u8; 4];
        b.copy_from_slice(&data[p + 8..p + 12]);
        ifd0.push((tag, Val::Keep(typ, count, b)));
    }
    ifd0.extend(mine0);
    if let Some(x) = xmp {
        ifd0.push((0x02BC, Val::Undefined(x.as_bytes().to_vec())));
    }
    let mut out = data.to_vec();
    if out.len() % 2 == 1 {
        out.push(0);
    }
    let exif_at = out.len() as u32;
    let exif_bytes = e.ifd(exif, exif_at, 0);
    out.extend_from_slice(&exif_bytes);
    if out.len() % 2 == 1 {
        out.push(0);
    }
    if let Some(g) = gps_ifd(f) {
        let gps_at = out.len() as u32;
        out.extend_from_slice(&e.ifd(g, gps_at, 0));
        if out.len() % 2 == 1 {
            out.push(0);
        }
        ifd0.push((0x8825, Val::Long(gps_at)));
    }
    let ifd0_at = out.len() as u32;
    ifd0.push((0x8769, Val::Long(exif_at)));
    out.extend_from_slice(&e.ifd(ifd0, ifd0_at, next));
    out[4..8].copy_from_slice(&e.u32(ifd0_at));
    Ok(out)
}


/// Short report of the own writer.
pub fn own_report(f: &OwnFields) -> String {
    let mut parts = vec![if f.fields.shot.as_ref().is_some_and(|s| !s.is_empty()) { "shooting data" } else { "software" }.to_string()];
    if f.fields.copyright.is_some() {
        parts.push("copyright".into());
    }
    if gps_ifd(f).is_some() {
        parts.push("location".into());
    }
    if f.fields.personal {
        parts.push("stars/keywords".into());
    }
    parts.join(", ")
}

