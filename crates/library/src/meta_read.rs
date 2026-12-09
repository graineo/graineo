//! The fields of the metadata catalogue ([`crate::meta_fields`]) that the library does not store, read from a photo's
//! file: EXIF texts (artist, copyright, description, software, serial numbers), further shooting data (metering,
//! flash, white balance, 35 mm focal length, program), IPTC-IIM and XMP (embedded and the sidecar `NAME.xmp`).
//!
//! The same reader on every platform (`exif_header`, the file header only: 64–192 KiB for most formats); X3F: the EXIF,
//! XMP and IPTC at the start of the embedded JPEG. Reading only, never writing. Called on a helper thread.

use std::path::Path;

use crate::meta_fields::FieldId;

/// What the file says about the fields; enumerations stay codes (the app names them in the user's language).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileMeta {
    /// text fields, each at most once
    pub texts: Vec<(FieldId, String)>,
    /// EXIF ExposureProgram
    pub program: Option<u16>,
    /// EXIF MeteringMode
    pub metering: Option<u16>,
    /// EXIF Flash
    pub flash: Option<u16>,
    /// EXIF WhiteBalance
    pub white_balance: Option<u16>,
    /// EXIF FocalLengthIn35mmFilm in mm
    pub focal35: Option<u32>,
    /// GPS position from EXIF
    pub gps: Option<(f64, f64)>,
}

impl FileMeta {
    pub fn text(&self, id: FieldId) -> Option<&str> {
        self.texts.iter().find(|(k, _)| *k == id).map(|(_, v)| v.as_str())
    }

    fn put(&mut self, id: FieldId, v: Option<String>) {
        let Some(v) = v.map(|v| clean(&v)).filter(|v| !v.is_empty()) else { return };
        if self.text(id).is_none() {
            self.texts.push((id, v));
        }
    }
}

/// One line, no control characters, trimmed.
fn clean(v: &str) -> String {
    v.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Read the fields of `path` (empty when nothing is readable).
pub fn read(path: &Path) -> FileMeta {
    let x3f = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("x3f") || e.eq_ignore_ascii_case("x3i"));
    let header = if x3f {
        x3f::read_embedded_jpeg_up_to(path, true, 192 * 1024).ok().and_then(|jpg| crate::exif_header::read_jpeg_bytes(&jpg))
    } else {
        crate::exif_header::read(path)
    };
    let sidecar = sidecar_text(path);
    from_parts(header.as_ref(), sidecar.as_deref())
}

/// The sidecar `NAME.xmp` next to the photo (also `NAME.EXT.xmp`), read only.
fn sidecar_text(path: &Path) -> Option<String> {
    let mut candidates = vec![path.with_extension("xmp")];
    if let Some(n) = path.file_name() {
        let mut s = n.to_os_string();
        s.push(".xmp");
        candidates.push(path.with_file_name(s));
    }
    candidates.into_iter().filter(|p| p.is_file()).find_map(|p| crate::xmp::read_limited(&p).ok())
}

/// The fields from what the header reader found and a sidecar's text. Order of precedence per field: XMP of the
/// sidecar, embedded XMP, IPTC, EXIF (the order Lightroom and other editors keep them in step).
pub fn from_parts(h: Option<&crate::exif_header::Header>, sidecar: Option<&str>) -> FileMeta {
    let mut m = FileMeta::default();
    let embedded = h.and_then(|h| h.xmp.as_deref()).map(|x| String::from_utf8_lossy(x).into_owned());
    let iptc = h.and_then(|h| h.iptc.as_deref()).map(iptc_fields).unwrap_or_default();
    let iptc_of = |ds: u8| iptc.iter().find(|(d, _)| *d == ds).map(|(_, v)| v.clone());
    const XMP: &[(FieldId, &str)] = &[
        (FieldId::Title, "dc:title"),
        (FieldId::Description, "dc:description"),
        (FieldId::Creator, "dc:creator"),
        (FieldId::Copyright, "dc:rights"),
        (FieldId::UsageTerms, "xmpRights:UsageTerms"),
        (FieldId::Headline, "photoshop:Headline"),
        (FieldId::Credit, "photoshop:Credit"),
        (FieldId::Source, "photoshop:Source"),
        (FieldId::Instructions, "photoshop:Instructions"),
        (FieldId::City, "photoshop:City"),
        (FieldId::State, "photoshop:State"),
        (FieldId::Country, "photoshop:Country"),
    ];
    for x in [sidecar, embedded.as_deref()].into_iter().flatten() {
        for (id, name) in XMP {
            m.put(*id, crate::xmp::named_text(x, name));
        }
    }
    const IPTC: &[(FieldId, u8)] = &[
        (FieldId::Title, 5),
        (FieldId::Instructions, 40),
        (FieldId::Creator, 80),
        (FieldId::City, 90),
        (FieldId::State, 95),
        (FieldId::Country, 101),
        (FieldId::Headline, 105),
        (FieldId::Credit, 110),
        (FieldId::Source, 115),
        (FieldId::Copyright, 116),
        (FieldId::Description, 120),
    ];
    for (id, ds) in IPTC {
        m.put(*id, iptc_of(*ds));
    }
    if let Some(h) = h {
        let t = &h.texts;
        m.put(FieldId::Description, t.description.clone());
        m.put(FieldId::Creator, t.artist.clone());
        m.put(FieldId::Copyright, t.copyright.clone());
        m.put(FieldId::Software, t.software.clone());
        m.put(FieldId::CameraSerial, t.body_serial.clone());
        m.put(FieldId::LensSerial, t.lens_serial.clone());
        m.program = h.exposure_program;
        m.metering = t.metering;
        m.flash = t.flash;
        m.white_balance = t.white_balance;
        m.focal35 = h.focal_length_35mm;
        m.gps = h.gps;
    }
    m
}

/// Datasets of record 2 of an IPTC-IIM block (dataset number, text); repeated datasets (keywords, several creators)
/// joined by "; ". Texts in UTF-8, otherwise read as Latin-1.
pub fn iptc_fields(b: &[u8]) -> Vec<(u8, String)> {
    let mut out: Vec<(u8, String)> = Vec::new();
    let mut i = 0usize;
    while i + 5 <= b.len() && b[i] == 0x1C {
        let (record, ds) = (b[i + 1], b[i + 2]);
        let len = u16::from_be_bytes([b[i + 3], b[i + 4]]) as usize;
        // extended datasets (length > 32767) carry no texts we show
        if len & 0x8000 != 0 {
            break;
        }
        let Some(data) = b.get(i + 5..i + 5 + len) else { break };
        if record == 2 && ds != 0 {
            let text = match std::str::from_utf8(data) {
                Ok(s) => s.to_string(),
                Err(_) => data.iter().map(|&c| c as char).collect(),
            };
            let text = text.trim_matches(char::from(0)).trim().to_string();
            if !text.is_empty() {
                match out.iter_mut().find(|(d, _)| *d == ds) {
                    Some((_, v)) => {
                        v.push_str("; ");
                        v.push_str(&text);
                    }
                    None => out.push((ds, text)),
                }
            }
        }
        i += 5 + len;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iim(sets: &[(u8, &str)]) -> Vec<u8> {
        let mut b = vec![0x1C, 1, 90, 0, 3, 0x1B, b'%', b'G'];
        for (ds, t) in sets {
            b.extend_from_slice(&[0x1C, 2, *ds]);
            b.extend_from_slice(&(t.len() as u16).to_be_bytes());
            b.extend_from_slice(t.as_bytes());
        }
        b
    }

    /// APP13 segment with the IPTC block as Photoshop image resource 0x0404.
    fn app13(iptc: &[u8]) -> Vec<u8> {
        let mut r = b"Photoshop 3.0\0".to_vec();
        r.extend_from_slice(b"8BIM");
        r.extend_from_slice(&0x0404u16.to_be_bytes());
        r.extend_from_slice(&[0, 0]);
        r.extend_from_slice(&(iptc.len() as u32).to_be_bytes());
        r.extend_from_slice(iptc);
        if iptc.len() % 2 == 1 {
            r.push(0);
        }
        let mut seg = vec![0xFF, 0xED];
        seg.extend_from_slice(&((r.len() + 2) as u16).to_be_bytes());
        seg.extend_from_slice(&r);
        seg
    }

    fn app1_xmp(x: &str) -> Vec<u8> {
        let mut r = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
        r.extend_from_slice(x.as_bytes());
        let mut seg = vec![0xFF, 0xE1];
        seg.extend_from_slice(&((r.len() + 2) as u16).to_be_bytes());
        seg.extend_from_slice(&r);
        seg
    }

    #[test]
    fn iptc_datasets_are_named_and_repeated_ones_joined() {
        let f = iptc_fields(&iim(&[(80, "Anna"), (80, "Ben"), (116, "© 2026 Anna"), (120, "Libelle am Teich")]));
        assert_eq!(f, vec![(80, "Anna; Ben".to_string()), (116, "© 2026 Anna".to_string()), (120, "Libelle am Teich".to_string())]);
        // broken lengths stop quietly
        assert!(iptc_fields(&[0x1C, 2, 80, 0x00, 0x40, b'x']).is_empty());
    }

    /// A small JPEG written here: EXIF Artist/Copyright/ImageDescription/serial, XMP and IPTC; the reader takes XMP
    /// before IPTC before EXIF and names every field once.
    #[test]
    fn jpeg_with_exif_xmp_and_iptc() {
        use crate::exif_header::tests as tf;
        let t = tf::TiffBuilder::new(true);
        let exif = t.build(
            vec![t.ascii(0x010F, "SIGMA"), t.ascii(0x0110, "DP3 Merrill"), t.ascii(0x010E, "Beschreibung EXIF"), t.ascii(0x013B, "Artist EXIF"), t.ascii(0x8298, "Copyright EXIF"), t.ascii(0x0131, "Firmware 1.02")],
            vec![t.ascii(0xA431, "9180123"), t.short(0x9207, 5), t.short(0x9209, 16), t.short(0xA403, 0), t.short(0xA405, 75), t.short(0x8822, 3)],
            vec![],
        );
        let jpeg = tf::jpeg_with(Some(&exif));
        let xmp = r#"<x:xmpmeta><rdf:RDF><rdf:Description photoshop:City="Hamburg"><dc:creator><rdf:Seq><rdf:li>Artist XMP</rdf:li></rdf:Seq></dc:creator><dc:title><rdf:Alt><rdf:li xml:lang="x-default">Libelle</rdf:li></rdf:Alt></dc:title></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        // the segments go in right after SOI
        let mut file = jpeg[..2].to_vec();
        file.extend(app1_xmp(xmp));
        file.extend(app13(&iim(&[(80, "Artist IPTC"), (116, "Copyright IPTC"), (110, "Credit IPTC")])));
        file.extend_from_slice(&jpeg[2..]);
        let p = tf::scratch("meta-read").join("a.jpg");
        std::fs::write(&p, &file).unwrap();
        let m = read(&p);
        assert_eq!(m.text(FieldId::Creator), Some("Artist XMP"));
        assert_eq!(m.text(FieldId::Title), Some("Libelle"));
        assert_eq!(m.text(FieldId::City), Some("Hamburg"));
        assert_eq!(m.text(FieldId::Copyright), Some("Copyright IPTC"));
        assert_eq!(m.text(FieldId::Credit), Some("Credit IPTC"));
        assert_eq!(m.text(FieldId::Description), Some("Beschreibung EXIF"));
        assert_eq!(m.text(FieldId::Software), Some("Firmware 1.02"));
        assert_eq!(m.text(FieldId::CameraSerial), Some("9180123"));
        assert_eq!((m.metering, m.flash, m.white_balance, m.focal35, m.program), (Some(5), Some(16), Some(0), Some(75), Some(3)));
        // the same from memory (the X3F way)
        let h = crate::exif_header::read_jpeg_bytes(&file).unwrap();
        assert_eq!(from_parts(Some(&h), None), m);
        // a sidecar's XMP comes first
        let side = r#"<rdf:Description><dc:creator><rdf:Seq><rdf:li>Artist Sidecar</rdf:li></rdf:Seq></dc:creator></rdf:Description>"#;
        std::fs::write(p.with_extension("xmp"), side).unwrap();
        assert_eq!(read(&p).text(FieldId::Creator), Some("Artist Sidecar"));
        let _ = std::fs::remove_file(p.with_extension("xmp"));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn nothing_readable_gives_nothing() {
        assert_eq!(read(Path::new("/nonexistent/x.jpg")), FileMeta::default());
    }
}
