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
    /// text fields the file holds, each at most once, also those of [`Self::cleared`] (readers take [`Self::text`] and
    /// [`Self::fields`])
    pub texts: Vec<(FieldId, String)>,
    /// fields a packet marks as emptied by the user ([`crate::xmp::CLEARED`]) that no packet before it has a value for
    pub cleared: Vec<FieldId>,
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
    /// further texts only for the search: every text of the XMP packets (keywords, location …) and every IPTC-IIM
    /// dataset
    pub search: Vec<String>,
}

impl FileMeta {
    /// The value of a field (none when it was emptied).
    pub fn text(&self, id: FieldId) -> Option<&str> {
        self.fields().find(|(k, _)| *k == id).map(|(_, v)| v)
    }

    /// Every text field with a value, without the emptied ones.
    pub fn fields(&self) -> impl Iterator<Item = (FieldId, &str)> {
        self.texts.iter().filter(|(k, _)| !self.cleared.contains(k)).map(|(k, v)| (*k, v.as_str()))
    }

    fn put(&mut self, id: FieldId, v: Option<String>) {
        let multiline = crate::meta_fields::def(id).multiline;
        let Some(v) = v.map(|v| if multiline { clean_lines(&v) } else { clean(&v) }).filter(|v| !v.is_empty()) else { return };
        if !self.texts.iter().any(|(k, _)| *k == id) {
            self.texts.push((id, v));
        }
    }
}

/// One line, no control characters, trimmed.
fn clean(v: &str) -> String {
    v.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Several lines (multi-line fields such as the description): each line cleaned like [`clean`], CRLF/CR as line
/// breaks, blank lines at start and end dropped.
fn clean_lines(v: &str) -> String {
    v.replace("\r\n", "\n").replace('\r', "\n").split('\n').map(clean).collect::<Vec<_>>().join("\n").trim_matches('\n').to_string()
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

/// The sidecar next to the photo (`NAME.xmp` of a RAW, `NAME.EXT.xmp` of anything beside a RAW, [`crate::meta_source`]),
/// read only. A JPEG beside its RAW never reads the RAW's `NAME.xmp`.
fn sidecar_text(path: &Path) -> Option<String> {
    let format = path.file_name().and_then(|n| n.to_str()).and_then(crate::format_from_extension).unwrap_or("");
    crate::xmp::read_limited(&crate::meta_source::sidecar_on_disk(path, format)?).ok()
}

/// The fields from what the header reader found and a sidecar's text. Order of precedence per field (the catalogue
/// names the tags, [`crate::meta_fields::FIELDS`]): XMP of the sidecar, embedded XMP, IPTC-IIM, EXIF (the order
/// Lightroom and other editors keep them in step).
pub fn from_parts(h: Option<&crate::exif_header::Header>, sidecar: Option<&str>) -> FileMeta {
    use crate::meta_fields::{Kind, FIELDS};
    let mut m = FileMeta::default();
    let embedded = h.and_then(|h| h.xmp.as_deref()).map(|x| String::from_utf8_lossy(x).into_owned());
    let iptc = h.and_then(|h| h.iptc.as_deref()).map(iptc_fields).unwrap_or_default();
    let iptc_of = |ds: u8| iptc.iter().find(|(d, _)| *d == ds).map(|(_, v)| v.clone());
    let packets: Vec<&str> = [sidecar, embedded.as_deref()].into_iter().flatten().collect();
    let marks: Vec<Vec<FieldId>> = packets.iter().map(|x| crate::xmp::cleared_fields(x)).collect();
    for d in FIELDS.iter().filter(|d| matches!(d.kind, Kind::Text | Kind::List)) {
        for (x, marks) in packets.iter().zip(&marks) {
            for name in d.xmp {
                m.put(d.id, crate::xmp::named_text(x, name).map(|v| xmp_value(d.id, v)));
            }
            if marks.contains(&d.id) && !m.texts.iter().any(|(k, _)| *k == d.id) && !m.cleared.contains(&d.id) {
                m.cleared.push(d.id);
            }
        }
        match (d.id, d.iim) {
            (FieldId::DateCreated, _) => m.put(d.id, iptc_of(55).and_then(|date| iim_date(&date, iptc_of(60).as_deref()))),
            (FieldId::SubjectCodes, Some(ds)) => m.put(d.id, iptc_of(ds).map(|v| subject_codes(&v))),
            (_, Some(ds)) => m.put(d.id, iptc_of(ds)),
            _ => {}
        }
    }
    for x in &packets {
        m.search.extend(crate::xmp::text_fields(x));
    }
    m.search.extend(iptc.iter().flat_map(|(_, t)| t.split("; ").map(str::to_string)));
    if let Some(h) = h {
        let t = &h.texts;
        m.put(FieldId::Title, t.title.clone());
        m.put(FieldId::Description, t.description.clone());
        m.put(FieldId::Creator, t.artist.clone());
        m.put(FieldId::Copyright, t.copyright.clone());
        m.put(FieldId::DateCreated, h.props.capture.clone());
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

/// An XMP value as the library keeps it: a date as `YYYY-MM-DD[THH:MM:SS]` (time zone and fractions dropped).
fn xmp_value(id: FieldId, v: String) -> String {
    if id == FieldId::DateCreated {
        let t: String = v.trim().chars().take(19).collect();
        return t.trim_end_matches(|c: char| c == 'T' || c == ':').to_string();
    }
    v
}

/// IPTC-IIM Date Created (`CCYYMMDD`) with Time Created (`HHMMSS±HHMM`) as `YYYY-MM-DD[THH:MM:SS]`.
fn iim_date(date: &str, time: Option<&str>) -> Option<String> {
    let d = date.trim();
    if d.len() != 8 || !d.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut out = format!("{}-{}-{}", &d[0..4], &d[4..6], &d[6..8]);
    if let Some(t) = time.map(str::trim).filter(|t| t.len() >= 6 && t.as_bytes()[..6].iter().all(u8::is_ascii_digit)) {
        out.push_str(&format!("T{}:{}:{}", &t[0..2], &t[2..4], &t[4..6]));
    }
    Some(out)
}

/// IPTC-IIM Subject Reference (`IPTC:04000000:economy…`, repeated and joined by "; "): the eight-digit codes.
fn subject_codes(v: &str) -> String {
    v.split("; ").map(|e| e.split(':').nth(1).filter(|c| !c.is_empty()).unwrap_or(e).to_string()).collect::<Vec<_>>().join("; ")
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

    #[test]
    fn multiline_fields_keep_their_lines() {
        assert_eq!(clean_lines("  Bœuf\r\nKingdom :\t Animalia\n\n"), "Bœuf\nKingdom : Animalia");
        let mut m = FileMeta::default();
        m.put(FieldId::Description, Some("a\nb".into()));
        m.put(FieldId::Title, Some("a\nb".into()));
        assert_eq!(m.text(FieldId::Description), Some("a\nb"));
        assert_eq!(m.text(FieldId::Title), Some("a b"));
    }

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

#[cfg(test)]
mod iptc_tests {
    use super::*;
    use crate::meta_fields::{Kind, FIELDS};

    fn iim(sets: &[(u8, &str)]) -> Vec<u8> {
        let mut b = vec![0x1C, 1, 90, 0, 3, 0x1B, b'%', b'G'];
        for (ds, t) in sets {
            b.extend_from_slice(&[0x1C, 2, *ds]);
            b.extend_from_slice(&(t.len() as u16).to_be_bytes());
            b.extend_from_slice(t.as_bytes());
        }
        b
    }

    /// Every text field of the catalogue from XMP alone, from IPTC-IIM alone and with both disagreeing: XMP first,
    /// then IIM, then EXIF.
    #[test]
    fn every_field_from_xmp_iim_and_exif_in_order() {
        // XMP with every field (struct of the contact, bags of the codes)
        let mut xmp = String::from(r#"<x:xmpmeta><rdf:RDF><rdf:Description photoshop:DateCreated="2026-05-04T10:11:12+02:00">"#);
        let mut contact = String::new();
        for d in FIELDS.iter().filter(|d| matches!(d.kind, Kind::Text | Kind::List)) {
            for name in d.xmp {
                if *name == "photoshop:DateCreated" {
                    continue;
                }
                let v = format!("XMP {}", d.key);
                if name.starts_with("Iptc4xmpCore:Ci") {
                    contact.push_str(&format!("<{name}>{v}</{name}>"));
                } else if d.kind == Kind::List {
                    xmp.push_str(&format!("<{name}><rdf:Bag><rdf:li>{v} 1</rdf:li><rdf:li>{v} 2</rdf:li></rdf:Bag></{name}>"));
                } else {
                    xmp.push_str(&format!("<{name}>{v}</{name}>"));
                }
            }
        }
        xmp.push_str(&format!("<Iptc4xmpCore:CreatorContactInfo rdf:parseType=\"Resource\">{contact}</Iptc4xmpCore:CreatorContactInfo>"));
        xmp.push_str("</rdf:Description></rdf:RDF></x:xmpmeta>");
        let mut sets: Vec<(u8, String)> = FIELDS.iter().filter_map(|d| Some((d.iim?, format!("IIM {}", d.key)))).collect();
        sets.retain(|(ds, _)| *ds != 55 && *ds != 12);
        sets.extend([(55, "20250102".to_string()), (60, "030405+0100".to_string()), (12, "IPTC:04000000:economy".to_string()), (12, "IPTC:15000000:sport".to_string())]);
        let refs: Vec<(u8, &str)> = sets.iter().map(|(d, t)| (*d, t.as_str())).collect();
        let iptc = iim(&refs);
        let mut h = crate::exif_header::Header::default();
        h.texts.artist = Some("EXIF Artist".into());
        h.texts.description = Some("EXIF Description".into());
        h.texts.copyright = Some("EXIF Copyright".into());
        h.props.capture = Some("2024-01-01T00:00:00".into());
        // EXIF alone
        let m = from_parts(Some(&h), None);
        assert_eq!(m.text(FieldId::Creator), Some("EXIF Artist"));
        assert_eq!(m.text(FieldId::DateCreated), Some("2024-01-01T00:00:00"));
        // IIM and EXIF: IIM first
        h.iptc = Some(iptc.clone());
        let m = from_parts(Some(&h), None);
        for d in FIELDS.iter().filter(|d| d.iim.is_some() && !matches!(d.id, FieldId::DateCreated | FieldId::SubjectCodes)) {
            assert_eq!(m.text(d.id).map(str::to_string), Some(format!("IIM {}", d.key)), "{}", d.key);
        }
        assert_eq!(m.text(FieldId::DateCreated), Some("2025-01-02T03:04:05"));
        assert_eq!(m.text(FieldId::SubjectCodes), Some("04000000; 15000000"));
        // XMP, IIM and EXIF: XMP first
        h.xmp = Some(xmp.clone().into_bytes());
        let m = from_parts(Some(&h), None);
        for d in FIELDS.iter().filter(|d| d.kind == Kind::Text && !d.xmp.is_empty() && d.id != FieldId::DateCreated) {
            assert_eq!(m.text(d.id).map(str::to_string), Some(format!("XMP {}", d.key)), "{}", d.key);
        }
        assert_eq!(m.text(FieldId::SceneCodes), Some("XMP sceneCodes 1; XMP sceneCodes 2"));
        assert_eq!(m.text(FieldId::DateCreated), Some("2026-05-04T10:11:12"));
        // the sidecar before the embedded XMP
        let side = r#"<rdf:Description photoshop:City="Sidecar-Stadt"><Iptc4xmpCore:CreatorContactInfo Iptc4xmpCore:CiEmailWork="a@example.com"/></rdf:Description>"#;
        let m = from_parts(Some(&h), Some(side));
        assert_eq!(m.text(FieldId::City), Some("Sidecar-Stadt"));
        assert_eq!(m.text(FieldId::ContactEmail), Some("a@example.com"));
        assert_eq!(m.text(FieldId::ContactCity), Some("XMP contactCity"));
        // keywords and locations reach the search
        assert!(m.search.iter().any(|t| t == "IIM city"));
    }

    /// On the Mac and elsewhere the fields come from the same reader: a JPEG read from disk, from memory (the X3F
    /// way) and through the header pass of the library (which on the Mac also asks ImageIO) give the same fields.
    #[test]
    fn same_fields_on_every_way() {
        use crate::exif_header::tests as tf;
        let t = tf::TiffBuilder::new(true);
        let exif = t.build(vec![t.ascii(0x013B, "Artist EXIF"), t.ascii(0x8298, "© EXIF")], vec![], vec![]);
        let jpeg = tf::jpeg_with(Some(&exif));
        let xmp = r#"<x:xmpmeta><rdf:RDF><rdf:Description photoshop:AuthorsPosition="Fotografin" Iptc4xmpCore:Location="Altstadt"><Iptc4xmpCore:CreatorContactInfo rdf:parseType="Resource"><Iptc4xmpCore:CiAdrCity>Bremen</Iptc4xmpCore:CiAdrCity></Iptc4xmpCore:CreatorContactInfo></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let mut seg = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
        seg.extend_from_slice(xmp.as_bytes());
        let mut file = jpeg[..2].to_vec();
        file.extend_from_slice(&[0xFF, 0xE1]);
        file.extend_from_slice(&((seg.len() + 2) as u16).to_be_bytes());
        file.extend_from_slice(&seg);
        file.extend_from_slice(&jpeg[2..]);
        let dir = tf::scratch("meta-read-ways");
        let p = dir.join("w.jpg");
        std::fs::write(&p, &file).unwrap();
        let disk = read(&p);
        assert_eq!(disk.text(FieldId::CreatorJobTitle), Some("Fotografin"));
        assert_eq!(disk.text(FieldId::ContactCity), Some("Bremen"));
        assert_eq!(disk.text(FieldId::Sublocation), Some("Altstadt"));
        assert_eq!(disk.text(FieldId::Creator), Some("Artist EXIF"));
        assert_eq!(from_parts(crate::exif_header::read_jpeg_bytes(&file).as_ref(), None), disk);
        // the header pass stores exactly these fields
        let db = crate::db::Db::open(&dir.join("library.sqlite")).unwrap();
        let root = db.create_root(&format!("{}/", dir.display()), "t", "own", None).unwrap();
        let folder = db.create_folder(root, "", None).unwrap();
        db.conn.execute("INSERT INTO file(id, folder, name, format) VALUES(1, ?1, 'w.jpg', 'JPG')", [folder]).unwrap();
        db.conn.execute("INSERT INTO image(id, file) VALUES(1, 1)", []).unwrap();
        let pace = || crate::header_pass::Pace { priority: pools::platform::Priority::Utility, threads: 1 };
        crate::header_pass::run(&db, 10, &std::sync::atomic::AtomicBool::new(false), &pace, &|_, _| {}).unwrap();
        let stored = crate::text_fields::values(&db.conn, 1);
        assert!(stored.read);
        for d in FIELDS.iter().filter(|d| d.stored()) {
            assert_eq!(stored.get(d.id).map(|(v, _)| v), disk.text(d.id), "{}", d.key);
        }
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
